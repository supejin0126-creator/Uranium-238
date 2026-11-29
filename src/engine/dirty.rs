use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use super::{DisplayCommand, PageDocument, TextMeasurer};
use crate::engine::arena::NodeId;
use crate::engine::display_list::{
    build_display_list_motion, build_display_list_viewport_motion,
};
use crate::engine::dom::DomTree;
use crate::engine::layout::{
    layout_document_with_measurer_id, InlineFragment, LayoutBox, StickyViewport,
};
use crate::engine::style::{
    collect_matching_hover_roots, resolve_styles_incremental, resolve_styles_with_state,
};

pub(crate) const DIRTY_STYLE: u8 = 1 << 0;
pub(crate) const DIRTY_LAYOUT: u8 = 1 << 1;
pub(crate) const DIRTY_DESCENDANTS: u8 = 1 << 2;

static NEXT_MEASURER_ID: AtomicU64 = AtomicU64::new(1);

#[inline]
pub(crate) fn next_measurer_id() -> u64 {
    NEXT_MEASURER_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Default)]
pub(crate) struct MeasurerSlot {
    measurer: Option<Arc<dyn TextMeasurer>>,
    id: u64,
}

impl MeasurerSlot {
    #[inline]
    pub(crate) fn new(measurer: Option<Arc<dyn TextMeasurer>>) -> Self {
        let id = if measurer.is_some() {
            next_measurer_id()
        } else {
            0
        };
        Self { measurer, id }
    }

    #[inline]
    pub(crate) fn as_dyn(&self) -> Option<&dyn TextMeasurer> {
        self.measurer.as_deref()
    }

    #[inline]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    #[inline]
    pub(crate) fn bump_id(&mut self) {
        if self.measurer.is_some() {
            self.id = next_measurer_id();
        }
    }
}

impl fmt::Debug for MeasurerSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeasurerSlot")
            .field("present", &self.measurer.is_some())
            .field("id", &self.id)
            .finish()
    }
}

#[inline]
pub(crate) fn hash_css_str(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Compact per-node dirty bitset and document-level invalidation tracker
/// for incremental restyle and relayout.
#[derive(Debug, Default, Clone)]
pub(crate) struct DirtyTracker {
    node_count: usize,
    flags: Vec<u8>,
    doc_style_dirty: bool,
    doc_layout_dirty: bool,
    dirty_style_roots: Vec<NodeId>,
}

impl DirtyTracker {
    pub(crate) fn new(node_count: usize) -> Self {
        Self {
            node_count,
            flags: Vec::new(),
            doc_style_dirty: false,
            doc_layout_dirty: false,
            dirty_style_roots: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn sync_len(&mut self, node_count: usize) {
        self.node_count = node_count;
        if !self.flags.is_empty() && self.flags.len() != node_count {
            self.flags.resize(node_count, 0);
        }
    }

    #[inline]
    fn ensure_flags(&mut self) {
        if self.flags.len() != self.node_count {
            self.flags.resize(self.node_count, 0);
        }
    }

    #[inline]
    pub(crate) fn is_dirty(&self) -> bool {
        self.doc_style_dirty || self.doc_layout_dirty || !self.dirty_style_roots.is_empty()
    }

    #[inline]
    pub(crate) fn mark_all_style(&mut self) {
        self.doc_style_dirty = true;
        self.doc_layout_dirty = true;
    }

    #[inline]
    pub(crate) fn mark_all_layout(&mut self) {
        self.doc_layout_dirty = true;
    }

    pub(crate) fn mark_node_style(&mut self, dom: &DomTree, nid: NodeId) {
        self.node_count = dom.node_count();
        self.ensure_flags();
        if nid.0 >= self.flags.len() {
            return;
        }
        self.flags[nid.0] |= DIRTY_STYLE | DIRTY_LAYOUT;
        if !self.dirty_style_roots.contains(&nid) {
            self.dirty_style_roots.push(nid);
        }
        let mut cur = dom.node(nid).parent;
        while let Some(pid) = cur {
            if (self.flags[pid.0] & DIRTY_DESCENDANTS) != 0 {
                break;
            }
            self.flags[pid.0] |= DIRTY_DESCENDANTS;
            cur = dom.node(pid).parent;
        }
    }

    pub(crate) fn clear_all(&mut self) {
        if !self.flags.is_empty() {
            for root in self.dirty_style_roots.drain(..) {
                if root.0 < self.flags.len() {
                    self.flags[root.0] = 0;
                }
            }
            if self.doc_style_dirty || self.doc_layout_dirty {
                self.flags.fill(0);
            }
        } else {
            self.dirty_style_roots.clear();
        }
        self.doc_style_dirty = false;
        self.doc_layout_dirty = false;
    }

    pub(crate) fn take_style_roots(&mut self, dom: &DomTree) -> Vec<NodeId> {
        let roots = std::mem::take(&mut self.dirty_style_roots);
        for &r in &roots {
            if r.0 < self.flags.len() {
                self.flags[r.0] &= !DIRTY_STYLE;
            }
            let mut cur = dom.node(r).parent;
            while let Some(pid) = cur {
                if pid.0 < self.flags.len() {
                    self.flags[pid.0] &= !DIRTY_DESCENDANTS;
                }
                cur = dom.node(pid).parent;
            }
        }
        roots
    }
}

impl PageDocument {
    /// Attach or detach a real `TextMeasurer` (e.g. `FontAtlas::text_measurer()`).
    pub fn set_text_measurer(&mut self, measurer: Option<Arc<dyn TextMeasurer>>) {
        self.text_measurer = MeasurerSlot::new(measurer);
        self.dirty.mark_all_layout();
    }

    /// Build a viewport-culled display list in document coordinates for flow boxes
    /// intersecting `[scroll_y - margin, scroll_y + viewport_h + margin]`, keeping
    /// `PushFixed`..`PopFixed` elements viewport-anchored and all clip/opacity stacks balanced.
    pub fn display_list_for_viewport(
        &self,
        scroll_y: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Vec<DisplayCommand> {
        let vp = StickyViewport {
            scroll_y,
            viewport_w,
            viewport_h,
        };
        build_display_list_viewport_motion(
            &self.layout_root,
            &self.styles,
            &self.scroll_offsets,
            vp,
            self.motion_overrides(),
        )
    }

    /// Returns `true` if any dirty-style or dirty-layout flag is currently pending flush.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty.is_dirty()
    }

    /// Mark the entire document's styles as dirty for subsequent incremental/full updates.
    #[inline]
    pub fn mark_dirty_style(&mut self) {
        self.dirty.mark_all_style();
    }

    /// Incrementally restyles `roots` (plus any previously queued dirty nodes) in place,
    /// skipping full relayout whenever only paint-only properties changed.
    pub(super) fn restyle_dirty_roots_and_sync(
        &mut self,
        roots: &[NodeId],
        force_layout: bool,
    ) -> bool {
        for &nid in roots {
            self.dirty.mark_node_style(&self.dom, nid);
        }
        if self.dom.node_count() != self.styles.len() || self.dirty.doc_style_dirty {
            self.recompute_styles_and_layout();
            return true;
        }
        let queued = self.dirty.take_style_roots(&self.dom);
        if queued.is_empty() && !force_layout {
            self.dirty.clear_all();
            return false;
        }

        let t_style = Instant::now();
        let outcome = resolve_styles_incremental(
            &self.dom,
            &self.stylesheet,
            self.viewport_width,
            self.viewport_height,
            self.hovered_node,
            self.focused_node,
            &self.checked_nodes,
            &queued,
            &mut self.styles,
        );
        self.metrics.style_us = t_style.elapsed().as_micros() as u64;

        if !outcome.any_changed && !force_layout {
            self.dirty.clear_all();
            return false;
        }

        self.sync_motion_incremental(&outcome.changed_motion);

        if outcome.layout_changed || force_layout {
            self.relayout_with_current_styles();
        } else {
            self.rebuild_display_list_only();
        }
        true
    }

    pub(super) fn rebuild_display_list_only(&mut self) {
        let t_dl = Instant::now();
        let vp = StickyViewport {
            scroll_y: self.page_scroll_y,
            viewport_w: self.viewport_width,
            viewport_h: self.viewport_height,
        };
        self.display_commands = build_display_list_motion(
            &self.layout_root,
            &self.styles,
            &self.scroll_offsets,
            vp,
            self.motion_overrides(),
        );
        self.metrics.display_list_us = t_dl.elapsed().as_micros() as u64;
        self.metrics.display_commands = self.display_commands.len();
        self.dirty.clear_all();
    }

    pub fn relayout(&mut self, viewport_width: f32, viewport_height: f32) {
        self.viewport_width = viewport_width;
        self.viewport_height = viewport_height;

        if self.stylesheet.has_media_queries()
            || self.dirty.doc_style_dirty
            || self.styles.len() != self.dom.node_count()
        {
            let t_style = Instant::now();
            let new_styles = resolve_styles_with_state(
                &self.dom,
                &self.stylesheet,
                viewport_width,
                viewport_height,
                self.hovered_node,
                self.focused_node,
                &self.checked_nodes,
            );
            let old_styles = std::mem::replace(&mut self.styles, new_styles);
            self.metrics.style_us = t_style.elapsed().as_micros() as u64;
            self.sync_motion_full(&old_styles);
        }

        self.relayout_with_current_styles();
    }

    pub(super) fn relayout_with_current_styles(&mut self) {
        let t_layout = Instant::now();
        let layout_res = layout_document_with_measurer_id(
            &self.dom,
            &self.styles,
            self.viewport_width,
            self.viewport_height,
            &self.image_sizes,
            &self.form_values,
            self.focused_node,
            &self.checked_nodes,
            &self.select_values,
            self.text_measurer.as_dyn(),
            self.text_measurer.id(),
        );
        let layout_us = t_layout.elapsed().as_micros() as u64;

        clamp_scroll_offsets(&layout_res.root, &mut self.scroll_offsets);

        let t_dl = Instant::now();
        let vp = StickyViewport {
            scroll_y: self.page_scroll_y,
            viewport_w: self.viewport_width,
            viewport_h: self.viewport_height,
        };
        let display_commands = build_display_list_motion(
            &layout_res.root,
            &self.styles,
            &self.scroll_offsets,
            vp,
            self.motion_overrides(),
        );
        let display_list_us = t_dl.elapsed().as_micros() as u64;

        self.layout_root = layout_res.root;
        self.content_height = layout_res.content_height;
        self.display_commands = display_commands;
        self.metrics.layout_us = layout_us;
        self.metrics.display_list_us = display_list_us;
        self.metrics.layout_boxes = layout_res.box_count;
        self.metrics.display_commands = self.display_commands.len();
        self.metrics.total_us = self.metrics.html_parse_us
            + self.metrics.css_parse_us
            + self.metrics.style_us
            + layout_us
            + display_list_us;
        self.dirty.clear_all();
    }

    pub(super) fn recompute_styles_and_layout(&mut self) {
        let t_style = Instant::now();
        let new_styles = resolve_styles_with_state(
            &self.dom,
            &self.stylesheet,
            self.viewport_width,
            self.viewport_height,
            self.hovered_node,
            self.focused_node,
            &self.checked_nodes,
        );
        let old_styles = std::mem::replace(&mut self.styles, new_styles);
        self.metrics.style_us = t_style.elapsed().as_micros() as u64;
        self.sync_motion_full(&old_styles);
        self.relayout_with_current_styles();
    }

    pub(super) fn set_hover_target(&mut self, new_hover: Option<NodeId>) -> bool {
        if new_hover == self.hovered_node {
            return false;
        }
        let prev_hover = self.hovered_node;
        self.hovered_node = new_hover;
        if !self.stylesheet.has_hover_rules() {
            return false;
        }

        // Collect ONLY ancestors along prev_hover/new_hover that actually match a `:hover`
        // selector segment (including `body`/`html` if matched, never blindly dirtying `<main>`).
        let mut dirty_roots = Vec::with_capacity(4);
        for nid in [prev_hover, new_hover].into_iter().flatten() {
            collect_matching_hover_roots(
                &self.dom,
                &self.stylesheet,
                nid,
                self.viewport_width,
                self.viewport_height,
                self.focused_node,
                &self.checked_nodes,
                &mut dirty_roots,
            );
        }
        if dirty_roots.is_empty() {
            return false;
        }
        self.restyle_dirty_roots_and_sync(&dirty_roots, false)
    }
}

fn clamp_scroll_offsets(root: &LayoutBox, scroll_offsets: &mut HashMap<NodeId, f32>) {
    if scroll_offsets.is_empty() {
        return;
    }
    let mut max_by_node: HashMap<NodeId, f32> = HashMap::new();
    collect_max_scrolls(root, &mut max_by_node);
    scroll_offsets.retain(|nid, off| {
        if let Some(&max_y) = max_by_node.get(nid) {
            if max_y > 0.0 {
                *off = off.clamp(0.0, max_y);
                return true;
            }
        }
        false
    });
}

fn collect_max_scrolls(lb: &LayoutBox, out: &mut HashMap<NodeId, f32>) {
    if lb.max_scroll_y > 0.0 {
        if let Some(nid) = lb.node_id {
            out.insert(nid, lb.max_scroll_y);
        }
    }
    for c in &lb.children {
        collect_max_scrolls(c, out);
    }
    for frag in &lb.inline_items {
        if let InlineFragment::InlineBox(ib) = frag {
            collect_max_scrolls(ib, out);
        }
    }
}
