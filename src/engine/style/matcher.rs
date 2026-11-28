use std::collections::{HashMap, HashSet};

use super::StyleContext;
use crate::engine::arena::NodeId;
use crate::engine::css::{
    AttrOp, Combinator, CompoundSelector, Declaration, Property, PseudoClass, Selector, Stylesheet,
};
use crate::engine::dom::{DomTree, ElementData, NodeKind};

#[derive(Debug, Clone)]
pub(super) struct IndexedSelector<'a> {
    pub(super) selector: &'a Selector,
    pub(super) declarations: &'a [Declaration],
    pub(super) source_order: usize,
    pub(super) has_custom_vars: bool,
    pub(super) has_font_size: bool,
    pub(super) has_important: bool,
}

pub(super) struct RuleIndex<'a> {
    by_id: HashMap<&'a str, Vec<IndexedSelector<'a>>>,
    by_class: HashMap<&'a str, Vec<IndexedSelector<'a>>>,
    by_tag: HashMap<&'a str, Vec<IndexedSelector<'a>>>,
    universal: Vec<IndexedSelector<'a>>,
    pub(super) has_ancestor_nth_child: bool,
}

impl<'a> RuleIndex<'a> {
    pub(super) fn build_for_viewport(stylesheet: &'a Stylesheet, vw: f32, vh: f32) -> Self {
        let mut idx = Self {
            by_id: HashMap::new(),
            by_class: HashMap::new(),
            by_tag: HashMap::new(),
            universal: Vec::new(),
            has_ancestor_nth_child: false,
        };
        for rule in &stylesheet.rules {
            if !stylesheet.media_matches(&rule.media_chain, vw, vh) {
                continue;
            }
            let mut has_custom_vars = false;
            let mut has_font_size = false;
            let mut has_important = false;
            for d in &rule.declarations {
                if d.important {
                    has_important = true;
                }
                match d.property {
                    Property::CustomVar { .. } => has_custom_vars = true,
                    Property::FontSize(_) => has_font_size = true,
                    Property::DeferredVar { ref prop, .. } if prop == "font-size" => {
                        has_font_size = true;
                    }
                    _ => {}
                }
            }
            for sel in &rule.selectors {
                if sel.segments.len() > 1 {
                    for (_, comp) in &sel.segments[..sel.segments.len() - 1] {
                        if comp.pseudos.iter().any(|p| {
                            matches!(
                                p,
                                PseudoClass::NthChild(_, _)
                                    | PseudoClass::FirstChild
                                    | PseudoClass::LastChild
                            )
                        }) {
                            idx.has_ancestor_nth_child = true;
                        }
                    }
                }
                let entry = IndexedSelector {
                    selector: sel,
                    declarations: &rule.declarations,
                    source_order: rule.source_order,
                    has_custom_vars,
                    has_font_size,
                    has_important,
                };
                if let Some(subj) = sel.subject() {
                    if let Some(ref id) = subj.id {
                        idx.by_id.entry(id.as_str()).or_default().push(entry);
                    } else if let Some(first_cls) = subj.classes.first() {
                        idx.by_class
                            .entry(first_cls.as_str())
                            .or_default()
                            .push(entry);
                    } else if let Some(ref tag) = subj.tag {
                        idx.by_tag.entry(tag.as_str()).or_default().push(entry);
                    } else {
                        idx.universal.push(entry);
                    }
                }
            }
        }
        idx
    }

    pub(super) fn collect_candidates<'b>(&'b self, el: &ElementData, out: &mut Vec<&'b IndexedSelector<'a>>) {
        out.clear();
        if let Some(ref id) = el.id {
            if let Some(list) = self.by_id.get(id.as_str()) {
                out.extend(list.iter());
            }
        }
        for cls in &el.classes {
            if let Some(list) = self.by_class.get(cls.as_str()) {
                out.extend(list.iter());
            }
        }
        if let Some(list) = self.by_tag.get(el.tag.as_str()) {
            out.extend(list.iter());
        }
        out.extend(self.universal.iter());
    }
}

/// Returns `true` if `node` or any of its element ancestors matches any `:hover` selector
/// segment under the active `@media` state.
pub fn hover_chain_could_match(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    node: NodeId,
    vw: f32,
    vh: f32,
    focused: Option<NodeId>,
) -> bool {
    let empty = HashSet::new();
    hover_chain_could_match_with_state(dom, stylesheet, node, vw, vh, focused, &empty)
}

pub fn hover_chain_could_match_with_state(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    node: NodeId,
    vw: f32,
    vh: f32,
    focused: Option<NodeId>,
    checked: &HashSet<NodeId>,
) -> bool {
    let mut hits = Vec::new();
    collect_matching_hover_roots(dom, stylesheet, node, vw, vh, focused, checked, &mut hits);
    !hits.is_empty()
}

/// Walks `node` and its element ancestors (including `body`/`html`), pushing into `out` ONLY
/// those nodes that actually match a `:hover` selector segment under the active `@media` state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_matching_hover_roots(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    node: NodeId,
    vw: f32,
    vh: f32,
    focused: Option<NodeId>,
    checked: &HashSet<NodeId>,
    out: &mut Vec<NodeId>,
) {
    if stylesheet.hover_segments.is_empty() {
        return;
    }
    let ctx = StyleContext {
        dom,
        vw,
        vh,
        hovered_chain: Vec::new(),
        focused,
        checked,
        force_hover: true,
    };
    let mut cur = Some(node);
    while let Some(nid) = cur {
        if matches!(dom.node(nid).kind, NodeKind::Element(_)) {
            for &(r_idx, sel_idx, seg_idx) in &stylesheet.hover_segments {
                let rule = &stylesheet.rules[r_idx];
                if stylesheet.media_matches(&rule.media_chain, vw, vh) {
                    let seg_comp = &rule.selectors[sel_idx].segments[seg_idx].1;
                    if matches_compound(&ctx, &[], nid, None, seg_comp)
                        && match_segments_back(
                            &ctx,
                            &[],
                            nid,
                            &rule.selectors[sel_idx].segments,
                            seg_idx,
                        )
                    {
                        if !out.contains(&nid) {
                            out.push(nid);
                        }
                        break;
                    }
                }
            }
        }
        cur = dom.node(nid).parent;
    }
}

pub(super) fn selector_matches(
    ctx: &StyleContext<'_>,
    elem_indices: &[u32],
    node_id: NodeId,
    elem_index: usize,
    sel: &Selector,
) -> bool {
    selector_matches_opt(ctx, elem_indices, node_id, Some(elem_index), sel)
}

fn selector_matches_opt(
    ctx: &StyleContext<'_>,
    elem_indices: &[u32],
    node_id: NodeId,
    known_elem_index: Option<usize>,
    sel: &Selector,
) -> bool {
    let Some(last) = sel.segments.last() else {
        return false;
    };
    if !matches_compound(ctx, elem_indices, node_id, known_elem_index, &last.1) {
        return false;
    }
    match_segments_back(
        ctx,
        elem_indices,
        node_id,
        &sel.segments,
        sel.segments.len() - 1,
    )
}

fn match_segments_back(
    ctx: &StyleContext<'_>,
    elem_indices: &[u32],
    cur_id: NodeId,
    segments: &[(Option<Combinator>, CompoundSelector)],
    idx: usize,
) -> bool {
    if idx == 0 {
        return true;
    }
    let Some(comb) = segments[idx].0 else {
        return true;
    };
    let prev_comp = &segments[idx - 1].1;
    let dom = ctx.dom;

    match comb {
        Combinator::Child => {
            if let Some(pid) = element_parent(dom, cur_id) {
                matches_compound(ctx, elem_indices, pid, None, prev_comp)
                    && match_segments_back(ctx, elem_indices, pid, segments, idx - 1)
            } else {
                false
            }
        }
        Combinator::Descendant => {
            let mut anc = element_parent(dom, cur_id);
            while let Some(aid) = anc {
                if matches_compound(ctx, elem_indices, aid, None, prev_comp)
                    && match_segments_back(ctx, elem_indices, aid, segments, idx - 1)
                {
                    return true;
                }
                anc = element_parent(dom, aid);
            }
            false
        }
        Combinator::AdjacentSibling => {
            if let Some(sid) = dom.prev_element_sibling(cur_id) {
                matches_compound(ctx, elem_indices, sid, None, prev_comp)
                    && match_segments_back(ctx, elem_indices, sid, segments, idx - 1)
            } else {
                false
            }
        }
        Combinator::GeneralSibling => {
            let mut sib = dom.prev_element_sibling(cur_id);
            while let Some(sid) = sib {
                if matches_compound(ctx, elem_indices, sid, None, prev_comp)
                    && match_segments_back(ctx, elem_indices, sid, segments, idx - 1)
                {
                    return true;
                }
                sib = dom.prev_element_sibling(sid);
            }
            false
        }
    }
}

#[inline]
fn element_parent(dom: &DomTree, id: NodeId) -> Option<NodeId> {
    let pid = dom.node(id).parent?;
    if matches!(dom.node(pid).kind, NodeKind::Element(_)) {
        Some(pid)
    } else {
        None
    }
}

#[inline]
fn count_elem_index(dom: &DomTree, id: NodeId) -> usize {
    let mut pos = 1usize;
    let mut cur = dom.prev_element_sibling(id);
    while let Some(pid) = cur {
        pos += 1;
        cur = dom.prev_element_sibling(pid);
    }
    pos
}

fn matches_compound(
    ctx: &StyleContext<'_>,
    elem_indices: &[u32],
    id: NodeId,
    known_elem_index: Option<usize>,
    comp: &CompoundSelector,
) -> bool {
    let dom = ctx.dom;
    let Some(el) = dom.node(id).as_element() else {
        return false;
    };
    if let Some(ref tag) = comp.tag {
        if &el.tag != tag {
            return false;
        }
    }
    if let Some(ref req_id) = comp.id {
        if el.id.as_ref() != Some(req_id) {
            return false;
        }
    }
    for cls in &comp.classes {
        if !el.has_class(cls) {
            return false;
        }
    }
    for attr in &comp.attrs {
        let Some(val) = el.attr(&attr.name) else {
            return false;
        };
        let ok = match attr.op {
            AttrOp::Exists => true,
            AttrOp::Equals => val == attr.value,
            AttrOp::Prefix => val.starts_with(&attr.value),
            AttrOp::Suffix => val.ends_with(&attr.value),
            AttrOp::Contains => val.contains(&attr.value),
        };
        if !ok {
            return false;
        }
    }
    for pseudo in &comp.pseudos {
        match pseudo {
            PseudoClass::NeverMatch => return false,
            PseudoClass::Root => {
                if el.tag != "html" {
                    return false;
                }
            }
            PseudoClass::Link => {
                if el.tag != "a" || el.attr("href").is_none() {
                    return false;
                }
            }
            PseudoClass::Hover => {
                if !ctx.force_hover && !ctx.hovered_chain.contains(&id) {
                    return false;
                }
            }
            PseudoClass::Focus => {
                if ctx.focused != Some(id) {
                    return false;
                }
            }
            PseudoClass::Checked => {
                if !ctx.checked.contains(&id) {
                    return false;
                }
            }
            PseudoClass::FirstChild => {
                if dom.prev_element_sibling(id).is_some() {
                    return false;
                }
            }
            PseudoClass::LastChild => {
                if dom.next_element_sibling(id).is_some() {
                    return false;
                }
            }
            PseudoClass::NthChild(a, b) => {
                let pos = known_elem_index
                    .or_else(|| {
                        elem_indices
                            .get(id.0)
                            .copied()
                            .filter(|&v| v > 0)
                            .map(|v| v as usize)
                    })
                    .unwrap_or_else(|| count_elem_index(dom, id));
                let n = pos as i32;
                if *a == 0 {
                    if n != *b {
                        return false;
                    }
                } else {
                    let diff = n - *b;
                    if diff % *a != 0 || diff / *a < 0 {
                        return false;
                    }
                }
            }
            PseudoClass::Is(sels) | PseudoClass::Where(sels) => {
                if !sels
                    .iter()
                    .any(|s| selector_matches_opt(ctx, elem_indices, id, known_elem_index, s))
                {
                    return false;
                }
            }
            PseudoClass::Not(sels) => {
                if sels
                    .iter()
                    .any(|s| selector_matches_opt(ctx, elem_indices, id, known_elem_index, s))
                {
                    return false;
                }
            }
        }
    }
    true
}

/// Evaluates `selector_str` against all descendants of `scope_root` in document order.
pub(crate) fn query_selector_dom(
    dom: &DomTree,
    scope_root: NodeId,
    selector_str: &str,
    first_only: bool,
    checked: &HashSet<NodeId>,
    focused: Option<NodeId>,
) -> Vec<NodeId> {
    let selectors = crate::engine::css::parse_selector_list(selector_str);
    if selectors.is_empty() {
        return Vec::new();
    }
    let ctx = StyleContext {
        dom,
        vw: 1280.0,
        vh: 800.0,
        hovered_chain: Vec::new(),
        focused,
        checked,
        force_hover: false,
    };
    let mut out = Vec::new();
    let mut stack: Vec<(NodeId, usize)> = Vec::new();
    push_children_indexed(dom, scope_root, &mut stack);
    while let Some((nid, elem_idx)) = stack.pop() {
        if elem_idx > 0
            && selectors
                .iter()
                .any(|sel| selector_matches(&ctx, &[], nid, elem_idx, sel))
        {
            out.push(nid);
            if first_only {
                return out;
            }
        }
        push_children_indexed(dom, nid, &mut stack);
    }
    out
}

#[inline]
fn push_children_indexed(dom: &DomTree, parent: NodeId, stack: &mut Vec<(NodeId, usize)>) {
    let start = stack.len();
    let mut elem_idx = 0usize;
    let mut ch = dom.node(parent).first_child;
    while let Some(cid) = ch {
        if dom.node(cid).as_element().is_some() {
            elem_idx += 1;
            stack.push((cid, elem_idx));
        } else {
            stack.push((cid, 0));
        }
        ch = dom.node(cid).next_sibling;
    }
    stack[start..].reverse();
}
