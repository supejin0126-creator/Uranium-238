use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use super::{
    resolve_single_node_style_inner, ComputedStyle, RuleIndex, StyleContext, StyleScratch,
};
use crate::engine::arena::NodeId;
use crate::engine::css::Position;
use crate::engine::dom::{DomTree, ElementData, NodeKind};

/// Zero-dependency FNV-1a hasher for small CSS identifier/bucket keys.
pub(super) struct FnvHasher(u64);

impl Default for FnvHasher {
    #[inline]
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for FnvHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.0 = h;
    }
}

pub(super) type FnvHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FnvHasher>>;
pub(super) type FnvHashSet<K> = HashSet<K, BuildHasherDefault<FnvHasher>>;

const STYLE_CACHE_SLOTS: usize = 4096;
const PARENT_CTX_SLOTS: usize = 256;
const LEAF_CACHE_SLOTS: usize = 1024;

#[inline]
fn fnv_mix_u64(mut h: u64, v: u64) -> u64 {
    h ^= v;
    h.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

#[inline]
fn fnv_mix_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[inline]
fn key_hash(parent_key: u64, tag: &str, classes: &[String], has_href: bool) -> u64 {
    let mut h = fnv_mix_u64(0xcbf2_9ce4_8422_2325, parent_key);
    h = fnv_mix_u64(h, has_href as u64);
    h = fnv_mix_bytes(h, tag.as_bytes());
    h = fnv_mix_u64(h, classes.len() as u64);
    for c in classes {
        h = fnv_mix_bytes(h, c.as_bytes());
        h ^= 0xff;
    }
    h
}

#[inline]
fn style_sig(st: &ComputedStyle) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    h = fnv_mix_u64(h, st.display as u64);
    h = fnv_mix_u64(h, st.position as u64);
    h = fnv_mix_u64(h, u32::from_le_bytes([st.color.r, st.color.g, st.color.b, st.color.a]) as u64);
    h = fnv_mix_u64(
        h,
        u32::from_le_bytes([
            st.background_color.r,
            st.background_color.g,
            st.background_color.b,
            st.background_color.a,
        ]) as u64,
    );
    h = fnv_mix_u64(
        h,
        u32::from_le_bytes([
            st.border_color.r,
            st.border_color.g,
            st.border_color.b,
            st.border_color.a,
        ]) as u64,
    );
    h = fnv_mix_u64(h, st.font_size.to_bits() as u64);
    h = fnv_mix_u64(h, st.bold as u64 | ((st.italic as u64) << 1));
    h
}

#[inline]
fn classes_eq(cached: &[String], el_classes: &[String]) -> bool {
    cached.len() == el_classes.len() && cached.iter().zip(el_classes.iter()).all(|(a, b)| a == b)
}

#[inline]
fn copy_classes(dst: &mut Vec<String>, src: &[String]) {
    dst.truncate(src.len());
    for (i, s) in src.iter().enumerate() {
        if i < dst.len() {
            dst[i].clear();
            dst[i].push_str(s);
        } else {
            dst.push(s.clone());
        }
    }
}

struct StyleShareEntry {
    parent_key: u64,
    tag: String,
    classes: Vec<String>,
    has_href: bool,
    style: ComputedStyle,
    child_inline_op: f32,
    next_root_fs: f32,
    self_key: u64,
}

struct ParentCtxEntry {
    parent_key: u64,
    tag: String,
    classes: Vec<String>,
    has_href: bool,
    style: ComputedStyle,
    child_inline_op: f32,
    next_root_fs: f32,
    self_key: u64,
}

struct LeafCacheEntry {
    parent_key: u64,
    inline_op_bits: u32,
    style: ComputedStyle,
}

/// Worker-local direct-mapped style sharing cache (`4096` slots) plus parent-context & leaf interners.
pub(super) struct StyleShareCache {
    slots: Vec<Option<Box<StyleShareEntry>>>,
    parent_slots: Vec<Option<Box<ParentCtxEntry>>>,
    leaf_slots: Vec<Option<LeafCacheEntry>>,
    next_key: u64,
}

impl StyleShareCache {
    pub(super) fn new() -> Self {
        Self {
            slots: Vec::new(),
            parent_slots: Vec::new(),
            leaf_slots: Vec::new(),
            next_key: 2,
        }
    }

    #[inline]
    pub(super) fn get_or_insert_leaf(
        &mut self,
        parent_key: u64,
        parent_style: &ComputedStyle,
        inline_op: f32,
    ) -> ComputedStyle {
        if parent_key == 0 {
            return ComputedStyle::inherit_for_leaf(parent_style, inline_op);
        }
        if self.leaf_slots.is_empty() {
            self.leaf_slots.resize_with(LEAF_CACHE_SLOTS, || None);
        }
        let op_bits = inline_op.to_bits();
        let idx = (fnv_mix_u64(parent_key, op_bits as u64) as usize) & (LEAF_CACHE_SLOTS - 1);
        if let Some(ref entry) = self.leaf_slots[idx] {
            if entry.parent_key == parent_key && entry.inline_op_bits == op_bits {
                return entry.style.clone();
            }
        }
        let style = ComputedStyle::inherit_for_leaf(parent_style, inline_op);
        self.leaf_slots[idx] = Some(LeafCacheEntry {
            parent_key,
            inline_op_bits: op_bits,
            style: style.clone(),
        });
        style
    }

    #[inline]
    pub(super) fn alloc_key(&mut self) -> u64 {
        let k = self.next_key;
        self.next_key = self.next_key.wrapping_add(1).max(2);
        k
    }

    #[inline]
    pub(super) fn get(
        &self,
        parent_key: u64,
        el: &ElementData,
        has_href: bool,
    ) -> Option<(&ComputedStyle, f32, f32, u64)> {
        if parent_key == 0 || self.slots.is_empty() {
            return None;
        }
        let idx = (key_hash(parent_key, &el.tag, &el.classes, has_href) as usize)
            & (STYLE_CACHE_SLOTS - 1);
        let entry = self.slots[idx].as_deref()?;
        if entry.parent_key == parent_key
            && entry.has_href == has_href
            && entry.tag == el.tag
            && classes_eq(&entry.classes, &el.classes)
        {
            Some((
                &entry.style,
                entry.child_inline_op,
                entry.next_root_fs,
                entry.self_key,
            ))
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn insert(
        &mut self,
        parent_key: u64,
        el: &ElementData,
        has_href: bool,
        style: &ComputedStyle,
        child_inline_op: f32,
        next_root_fs: f32,
    ) -> u64 {
        if self.slots.is_empty() {
            self.slots.resize_with(STYLE_CACHE_SLOTS, || None);
        }
        let self_key = self.alloc_key();
        let idx = (key_hash(parent_key, &el.tag, &el.classes, has_href) as usize)
            & (STYLE_CACHE_SLOTS - 1);
        match self.slots[idx].as_deref_mut() {
            Some(entry) => {
                entry.parent_key = parent_key;
                entry.tag.clear();
                entry.tag.push_str(&el.tag);
                copy_classes(&mut entry.classes, &el.classes);
                entry.has_href = has_href;
                entry.style = style.clone();
                entry.child_inline_op = child_inline_op;
                entry.next_root_fs = next_root_fs;
                entry.self_key = self_key;
            }
            None => {
                self.slots[idx] = Some(Box::new(StyleShareEntry {
                    parent_key,
                    tag: el.tag.clone(),
                    classes: el.classes.clone(),
                    has_href,
                    style: style.clone(),
                    child_inline_op,
                    next_root_fs,
                    self_key,
                }));
            }
        }
        self_key
    }

    /// Deduplicates uncached parents (e.g. `.card:nth-child(even)`) so identical odd/even
    /// parents share one `self_key` and allow all identical descendants to hit `StyleShareCache`.
    pub(super) fn intern_parent(
        &mut self,
        parent_key: u64,
        el: &ElementData,
        has_href: bool,
        style: &ComputedStyle,
        child_inline_op: f32,
        next_root_fs: f32,
    ) -> u64 {
        if self.parent_slots.is_empty() {
            self.parent_slots.resize_with(PARENT_CTX_SLOTS, || None);
        }
        let h = fnv_mix_u64(
            key_hash(parent_key, &el.tag, &el.classes, has_href),
            style_sig(style),
        );
        let idx = (h as usize) & (PARENT_CTX_SLOTS - 1);
        if let Some(entry) = self.parent_slots[idx].as_deref() {
            if entry.parent_key == parent_key
                && entry.has_href == has_href
                && entry.child_inline_op == child_inline_op
                && entry.next_root_fs == next_root_fs
                && entry.tag == el.tag
                && classes_eq(&entry.classes, &el.classes)
                && entry.style == *style
            {
                return entry.self_key;
            }
        }
        let self_key = self.alloc_key();
        match self.parent_slots[idx].as_deref_mut() {
            Some(entry) => {
                entry.parent_key = parent_key;
                entry.tag.clear();
                entry.tag.push_str(&el.tag);
                copy_classes(&mut entry.classes, &el.classes);
                entry.has_href = has_href;
                entry.style = style.clone();
                entry.child_inline_op = child_inline_op;
                entry.next_root_fs = next_root_fs;
                entry.self_key = self_key;
            }
            None => {
                self.parent_slots[idx] = Some(Box::new(ParentCtxEntry {
                    parent_key,
                    tag: el.tag.clone(),
                    classes: el.classes.clone(),
                    has_href,
                    style: style.clone(),
                    child_inline_op,
                    next_root_fs,
                    self_key,
                }));
            }
        }
        self_key
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_single_node_cached<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: Option<&ComputedStyle>,
    parent_key: u64,
    parent_inline_op: f32,
    root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    elem_indices: &[u32],
    scratch: &mut StyleScratch<'a, 'idx>,
    has_inline_motion: &mut bool,
) -> (ComputedStyle, f32, f32, u64) {
    let NodeKind::Element(ref el) = ctx.dom.node(node_id).kind else {
        let style = match parent_style {
            Some(p) => scratch
                .share_cache
                .get_or_insert_leaf(parent_key, p, parent_inline_op),
            None => ComputedStyle::fresh_default(),
        };
        return (style, parent_inline_op, root_font_size, 0);
    };

    let has_href = el.tag == "a" && el.attr("href").is_some();
    let cacheable = !index.has_sensitive_ancestor_selectors
        && parent_key != 0
        && index.is_element_cacheable(el, node_id, ctx);
    if cacheable {
        if let Some((st, op, rfs, self_key)) = scratch.share_cache.get(parent_key, el, has_href) {
            return (st.clone(), op, rfs, self_key);
        }
    }

    let mut had_inline = false;
    let (style, child_op, next_rfs) = resolve_single_node_style_inner(
        ctx,
        node_id,
        elem_index,
        parent_style,
        parent_inline_op,
        root_font_size,
        index,
        elem_indices,
        scratch,
        &mut had_inline,
    );
    if had_inline && (style.position == Position::Sticky || style.motion.is_some()) {
        *has_inline_motion = true;
    }

    let self_key = if cacheable {
        scratch
            .share_cache
            .insert(parent_key, el, has_href, &style, child_op, next_rfs)
    } else if parent_key != 0 && !index.has_sensitive_ancestor_selectors && el.tag != "input" {
        scratch
            .share_cache
            .intern_parent(parent_key, el, has_href, &style, child_op, next_rfs)
    } else {
        0
    };
    (style, child_op, next_rfs, self_key)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_node_seq<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: Option<&ComputedStyle>,
    parent_key: u64,
    parent_inline_op: f32,
    root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    scratch: &mut StyleScratch<'a, 'idx>,
    elem_indices: &mut [u32],
    styles: &mut [ComputedStyle],
    has_inline_motion: &mut bool,
) {
    if !elem_indices.is_empty() {
        elem_indices[node_id.0] = elem_index as u32;
    }
    let (style, child_inline_op, next_root_fs, self_key) = resolve_single_node_cached(
        ctx,
        node_id,
        elem_index,
        parent_style,
        parent_key,
        parent_inline_op,
        root_font_size,
        index,
        elem_indices,
        scratch,
        has_inline_motion,
    );

    let mut child = ctx.dom.node(node_id).first_child;
    let mut child_elem_idx = 0usize;
    while let Some(cid) = child {
        let next_idx = if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) {
            child_elem_idx += 1;
            child_elem_idx
        } else {
            1
        };
        resolve_node_seq(
            ctx,
            cid,
            next_idx,
            Some(&style),
            self_key,
            child_inline_op,
            next_root_fs,
            index,
            scratch,
            elem_indices,
            styles,
            has_inline_motion,
        );
        child = ctx.dom.node(cid).next_sibling;
    }

    styles[node_id.0] = style;
}

pub(super) fn build_style_ctx<'a>(
    dom: &'a DomTree,
    viewport_width: f32,
    viewport_height: f32,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    checked: &'a HashSet<NodeId>,
) -> StyleContext<'a> {
    let mut hovered_chain = Vec::new();
    let mut cur = hovered;
    while let Some(id) = cur {
        hovered_chain.push(id);
        cur = dom.node(id).parent;
    }
    StyleContext {
        dom,
        vw: viewport_width,
        vh: viewport_height,
        hovered_chain,
        focused,
        checked,
        force_hover: false,
    }
}

pub(super) fn collect_dom_checked(dom: &DomTree) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    for idx in 0..dom.node_count() {
        let nid = NodeId(idx);
        if let Some(el) = dom.node(nid).as_element() {
            if el.tag == "input"
                && el
                    .attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio"))
                && el.attr("checked").is_some()
            {
                set.insert(nid);
            }
        }
    }
    set
}
