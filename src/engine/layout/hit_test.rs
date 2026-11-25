use std::collections::HashMap;

use super::{EdgeOffsets, InlineFragment, LayoutBox};
use crate::engine::arena::NodeId;
use crate::engine::css::{Overflow, Position, Visibility};
use crate::engine::dom::{DomTree, NodeKind};
use crate::engine::style::ComputedStyle;
use crate::engine::{HitTestResult, Rect};

/// Zero-allocation child paint-order iterator (back-to-front by CSS `z-index`).
pub enum ChildPaintOrder {
    Sequential(std::ops::Range<usize>),
    Sorted(std::vec::IntoIter<usize>),
}

impl Iterator for ChildPaintOrder {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Sequential(r) => r.next(),
            Self::Sorted(it) => it.next(),
        }
    }
}

impl DoubleEndedIterator for ChildPaintOrder {
    #[inline]
    fn next_back(&mut self) -> Option<usize> {
        match self {
            Self::Sequential(r) => r.next_back(),
            Self::Sorted(it) => it.next_back(),
        }
    }
}

/// Returns child indices ordered back-to-front by CSS `z-index` stacking rules
/// without heap allocation when no child uses non-zero `z-index`.
pub fn ordered_child_indices(children: &[LayoutBox], styles: &[ComputedStyle]) -> ChildPaintOrder {
    if children.len() <= 1 || !children.iter().any(|c| c.has_z_index && c.z_index != 0) {
        return ChildPaintOrder::Sequential(0..children.len());
    }
    let mut neg: Vec<(i32, usize)> = Vec::new();
    let mut normal: Vec<usize> = Vec::new();
    let mut pos: Vec<(i32, usize)> = Vec::new();
    for (idx, c) in children.iter().enumerate() {
        let positioned = c
            .node_id
            .map(|nid| styles[nid.0].position != Position::Static)
            .unwrap_or(false);
        if (positioned || c.has_z_index) && c.z_index < 0 {
            neg.push((c.z_index, idx));
        } else if (positioned || c.has_z_index) && c.z_index > 0 {
            pos.push((c.z_index, idx));
        } else {
            normal.push(idx);
        }
    }
    neg.sort_by_key(|&(z, idx)| (z, idx));
    pos.sort_by_key(|&(z, idx)| (z, idx));
    let mut out = Vec::with_capacity(children.len());
    out.extend(neg.into_iter().map(|(_, i)| i));
    out.extend(normal);
    out.extend(pos.into_iter().map(|(_, i)| i));
    ChildPaintOrder::Sorted(out.into_iter())
}

pub fn collect_fixed_boxes<'a>(lb: &'a LayoutBox, out: &mut Vec<(i32, usize, &'a LayoutBox)>) {
    if !lb.cull.has_fixed && !lb.is_fixed {
        return;
    }
    if lb.is_fixed {
        let ord = out.len();
        out.push((lb.z_index, ord, lb));
        return;
    }
    for frag in &lb.inline_items {
        if let InlineFragment::InlineBox(ib) = frag {
            collect_fixed_boxes(ib, out);
        }
    }
    for child in &lb.children {
        collect_fixed_boxes(child, out);
    }
}

// ============================================================================
// Spatial Hit-Testing (Document + Viewport / Fixed Layers + Inner Overflow)
// ============================================================================

#[inline]
fn box_inner_scroll(
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> f32 {
    if lb.max_scroll_y <= 0.0 {
        return 0.0;
    }
    let Some(nid) = lb.node_id else {
        return 0.0;
    };
    if !matches!(styles[nid.0].overflow, Overflow::Scroll | Overflow::Auto) {
        return 0.0;
    }
    scroll_offsets
        .get(&nid)
        .copied()
        .unwrap_or(0.0)
        .clamp(0.0, lb.max_scroll_y)
}

pub fn hit_test_layout(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    doc_x: f32,
    doc_y: f32,
) -> Option<HitTestResult> {
    hit_test_viewport(dom, styles, root, doc_x, doc_y, 0.0)
}

pub fn hit_test_layout_with_scroll(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    doc_x: f32,
    doc_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<HitTestResult> {
    hit_test_viewport_with_scroll(dom, styles, root, doc_x, doc_y, 0.0, scroll_offsets)
}

pub fn hit_test_viewport(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
) -> Option<HitTestResult> {
    let empty = HashMap::new();
    hit_test_viewport_with_scroll(dom, styles, root, vp_x, vp_y, scroll_y, &empty)
}

pub fn hit_test_viewport_with_scroll(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<HitTestResult> {
    let (hit_node, fallback_rect) =
        hit_test_raw_viewport(dom, styles, root, vp_x, vp_y, scroll_y, scroll_offsets)?;
    promote_to_hit_result(dom, root, hit_node, fallback_rect, scroll_offsets)
}

pub fn hit_test_raw_element_viewport(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
) -> Option<NodeId> {
    let empty = HashMap::new();
    hit_test_raw_element_viewport_with_scroll(dom, styles, root, vp_x, vp_y, scroll_y, &empty)
}

pub fn hit_test_raw_element_viewport_with_scroll(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<NodeId> {
    let (hit_node, _) =
        hit_test_raw_viewport(dom, styles, root, vp_x, vp_y, scroll_y, scroll_offsets)?;
    let mut cur = Some(hit_node);
    while let Some(id) = cur {
        if matches!(dom.node(id).kind, NodeKind::Element(_)) {
            return Some(id);
        }
        cur = dom.node(id).parent;
    }
    None
}

/// Returns `(node_id, max_scroll_y)` for scrollable (`overflow: auto|scroll`) containers under the
/// viewport point `(vp_x, vp_y)` ordered from innermost to outermost.
pub fn find_scrollable_chain_at_viewport(
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    page_scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Vec<(NodeId, f32)> {
    let mut chain = Vec::new();
    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        for (_, _, fbox) in fixed.into_iter().rev() {
            if collect_scrollable_box(styles, fbox, vp_x, vp_y, true, scroll_offsets, &mut chain) {
                return chain;
            }
        }
    }
    collect_scrollable_box(
        styles,
        root,
        vp_x,
        vp_y + page_scroll_y,
        false,
        scroll_offsets,
        &mut chain,
    );
    chain
}

fn collect_scrollable_box(
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    x: f32,
    y: f32,
    allow_fixed: bool,
    scroll_offsets: &HashMap<NodeId, f32>,
    out_chain: &mut Vec<(NodeId, f32)>,
) -> bool {
    if lb.is_fixed && !allow_fixed {
        return false;
    }
    let clipped = lb
        .node_id
        .is_some_and(|nid| matches!(styles[nid.0].overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto));
    if clipped && !lb.padding_rect.contains(x, y) {
        return false;
    }

    let inner_scroll = box_inner_scroll(styles, lb, scroll_offsets);
    let cy = y + inner_scroll;
    let mut hit_anywhere = lb.rect.contains(x, y);

    let order = ordered_child_indices(&lb.children, styles);
    for idx in order.into_iter().rev() {
        if collect_scrollable_box(
            styles,
            &lb.children[idx],
            x,
            cy,
            allow_fixed,
            scroll_offsets,
            out_chain,
        ) {
            hit_anywhere = true;
            break;
        }
    }
    if !hit_anywhere {
        for frag in lb.inline_items.iter().rev() {
            if let InlineFragment::InlineBox(ib) = frag {
                if collect_scrollable_box(styles, ib, x, cy, allow_fixed, scroll_offsets, out_chain)
                {
                    hit_anywhere = true;
                    break;
                }
            }
        }
    }

    if !hit_anywhere {
        return false;
    }
    if lb.max_scroll_y > 0.0 {
        if let Some(nid) = lb.node_id {
            if matches!(styles[nid.0].overflow, Overflow::Scroll | Overflow::Auto)
                && lb.padding_rect.contains(x, y)
            {
                out_chain.push((nid, lb.max_scroll_y));
            }
        }
    }
    true
}

fn hit_test_raw_viewport(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<(NodeId, Rect)> {
    // 1. Fixed layers in reverse paint order (topmost fixed element first)
    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        for (_, _, fbox) in fixed.into_iter().rev() {
            if let Some(hit) =
                hit_test_box(dom, styles, fbox, vp_x, vp_y, 0.0, true, scroll_offsets)
            {
                return Some(hit);
            }
        }
    }

    // 2. Scrollable document layers at (vp_x, vp_y + scroll_y)
    hit_test_box(
        dom,
        styles,
        root,
        vp_x,
        vp_y + scroll_y,
        0.0,
        false,
        scroll_offsets,
    )
}

fn find_interactive_target(dom: &DomTree, start: NodeId) -> (Option<NodeId>, Option<NodeId>) {
    let mut cur = Some(start);
    let mut interactive: Option<NodeId> = None;
    let mut nearest_elem: Option<NodeId> = None;

    while let Some(id) = cur {
        if let Some(el) = dom.node(id).as_element() {
            if nearest_elem.is_none() {
                nearest_elem = Some(id);
            }
            if (el.tag == "a" && el.attr("href").is_some())
                || el.tag == "button"
                || el.tag == "input"
                || el.tag == "textarea"
                || el.tag == "select"
            {
                interactive = Some(id);
                break;
            }
        }
        cur = dom.node(id).parent;
    }

    (interactive, nearest_elem)
}

#[inline]
pub fn hover_href_for_node(dom: &DomTree, start: NodeId) -> Option<String> {
    let (interactive, nearest_elem) = find_interactive_target(dom, start);
    let target_id = interactive.or(nearest_elem)?;
    dom.node(target_id)
        .as_element()
        .and_then(|el| el.attr("href").map(str::to_owned))
}

fn promote_to_hit_result(
    dom: &DomTree,
    root: &LayoutBox,
    hit_node: NodeId,
    fallback_rect: Rect,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<HitTestResult> {
    let (interactive, nearest_elem) = find_interactive_target(dom, hit_node);
    let target_id = interactive.or(nearest_elem)?;
    let el = dom.node(target_id).as_element()?;
    let rect = find_node_rect_with_scroll(dom, root, target_id, scroll_offsets).unwrap_or(fallback_rect);
    let text = dom.collect_text(target_id).trim().to_owned();

    Some(HitTestResult {
        node_id: target_id.0,
        tag: el.tag.clone(),
        href: el.attr("href").map(str::to_owned),
        text,
        rect,
    })
}

#[allow(clippy::too_many_arguments)]
fn hit_test_box(
    dom: &DomTree,
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    x: f32,
    y: f32,
    acc_scroll_y: f32,
    allow_fixed: bool,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<(NodeId, Rect)> {
    if lb.is_fixed && !allow_fixed {
        return None;
    }
    if y < lb.cull.min_y.min(lb.rect.y) || y > lb.cull.max_y.max(lb.rect.y + lb.rect.height) {
        return None;
    }
    if let Some(nid) = lb.node_id {
        if matches!(
            styles[nid.0].overflow,
            Overflow::Hidden | Overflow::Scroll | Overflow::Auto
        ) && !lb.padding_rect.contains(x, y)
        {
            return None;
        }
    }

    let inner_scroll = box_inner_scroll(styles, lb, scroll_offsets);
    let cy = y + inner_scroll;
    let child_acc = acc_scroll_y + inner_scroll;

    // Reverse paint order (z-index + tree order)
    let order = ordered_child_indices(&lb.children, styles);
    for idx in order.into_iter().rev() {
        if let Some(hit) = hit_test_box(
            dom,
            styles,
            &lb.children[idx],
            x,
            cy,
            child_acc,
            allow_fixed,
            scroll_offsets,
        ) {
            return Some(hit);
        }
    }

    for frag in lb.inline_items.iter().rev() {
        match frag {
            InlineFragment::InlineBox(ib) => {
                if let Some(hit) =
                    hit_test_box(dom, styles, ib, x, cy, child_acc, allow_fixed, scroll_offsets)
                {
                    return Some(hit);
                }
            }
            InlineFragment::Text { node_id, rect, .. }
            | InlineFragment::BoxBg { node_id, rect, .. } => {
                if styles[node_id.0].visibility == Visibility::Visible && rect.contains(x, cy) {
                    let mut r = *rect;
                    r.y -= child_acc;
                    return Some((*node_id, r));
                }
            }
            InlineFragment::Vector(_) => {}
        }
    }

    if let Some(nid) = lb.node_id {
        if styles[nid.0].visibility == Visibility::Visible
            && matches!(dom.node(nid).kind, NodeKind::Element(_))
            && lb.rect.contains(x, y)
        {
            let mut r = lb.rect;
            r.y -= acc_scroll_y;
            return Some((nid, r));
        }
    }

    None
}

#[inline]
fn is_ancestor(dom: &DomTree, ancestor: NodeId, mut node: NodeId) -> bool {
    while let Some(p) = dom.node(node).parent {
        if p == ancestor {
            return true;
        }
        node = p;
    }
    false
}

pub fn find_node_rect(dom: &DomTree, lb: &LayoutBox, target: NodeId) -> Option<Rect> {
    let empty = HashMap::new();
    find_node_rect_with_scroll(dom, lb, target, &empty)
}

pub fn find_node_rect_with_scroll(
    dom: &DomTree,
    lb: &LayoutBox,
    target: NodeId,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<Rect> {
    find_node_rect_inner(dom, lb, target, 0.0, scroll_offsets)
}

fn find_node_rect_inner(
    dom: &DomTree,
    lb: &LayoutBox,
    target: NodeId,
    acc_scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<Rect> {
    if lb.node_id == Some(target) {
        let mut r = lb.rect;
        r.y -= acc_scroll_y;
        return Some(r);
    }
    let child_scroll = acc_scroll_y
        + lb.node_id
            .filter(|_| lb.max_scroll_y > 0.0)
            .and_then(|nid| scroll_offsets.get(&nid).copied())
            .unwrap_or(0.0)
            .clamp(0.0, lb.max_scroll_y);

    for child in &lb.children {
        if let Some(r) = find_node_rect_inner(dom, child, target, child_scroll, scroll_offsets) {
            return Some(r);
        }
    }
    let mut union: Option<Rect> = None;
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::InlineBox(ib) => {
                if let Some(r) = find_node_rect_inner(dom, ib, target, child_scroll, scroll_offsets)
                {
                    return Some(r);
                }
            }
            InlineFragment::Text { node_id, rect, .. }
            | InlineFragment::BoxBg { node_id, rect, .. } => {
                if *node_id == target || is_ancestor(dom, target, *node_id) {
                    let mut r = *rect;
                    r.y -= child_scroll;
                    union = Some(match union {
                        None => r,
                        Some(u) => union_rect(u, r),
                    });
                }
            }
            InlineFragment::Vector(_) => {}
        }
    }
    union
}

#[derive(Debug, Clone, Copy)]
pub struct NodeLayoutInfo {
    pub rect: Rect,
    pub content_rect: Rect,
    pub margin: EdgeOffsets,
    pub padding: EdgeOffsets,
    pub border: EdgeOffsets,
}

/// Finds scroll-adjusted box-model geometry for `target` inside the laid-out tree.
pub fn find_node_box_with_scroll(
    dom: &DomTree,
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    target: NodeId,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<NodeLayoutInfo> {
    find_node_box_inner(dom, styles, lb, target, 0.0, scroll_offsets)
}

fn find_node_box_inner(
    dom: &DomTree,
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    target: NodeId,
    acc_scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Option<NodeLayoutInfo> {
    let eff_scroll = if lb.is_fixed { 0.0 } else { acc_scroll_y };
    if lb.node_id == Some(target) {
        let mut rect = lb.rect;
        rect.y -= eff_scroll;
        let mut content_rect = lb.content_rect;
        content_rect.y -= eff_scroll;
        return Some(NodeLayoutInfo {
            rect,
            content_rect,
            margin: lb.margin,
            padding: lb.padding,
            border: lb.border,
        });
    }
    let child_scroll = eff_scroll + box_inner_scroll(styles, lb, scroll_offsets);

    for child in &lb.children {
        if let Some(info) =
            find_node_box_inner(dom, styles, child, target, child_scroll, scroll_offsets)
        {
            return Some(info);
        }
    }

    let mut union: Option<Rect> = None;
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::InlineBox(ib) => {
                if let Some(info) =
                    find_node_box_inner(dom, styles, ib, target, child_scroll, scroll_offsets)
                {
                    return Some(info);
                }
                if ib.node_id.is_some_and(|id| is_ancestor(dom, target, id)) {
                    let mut r = ib.rect;
                    r.y -= child_scroll;
                    union = Some(match union {
                        None => r,
                        Some(u) => union_rect(u, r),
                    });
                }
            }
            InlineFragment::Text { node_id, rect, .. }
            | InlineFragment::BoxBg { node_id, rect, .. } => {
                if *node_id == target || is_ancestor(dom, target, *node_id) {
                    let mut r = *rect;
                    r.y -= child_scroll;
                    union = Some(match union {
                        None => r,
                        Some(u) => union_rect(u, r),
                    });
                }
            }
            InlineFragment::Vector(_) => {}
        }
    }

    union.map(|rect| NodeLayoutInfo {
        rect,
        content_rect: rect,
        margin: EdgeOffsets::default(),
        padding: EdgeOffsets::default(),
        border: EdgeOffsets::default(),
    })
}

#[inline]
fn union_rect(a: Rect, b: Rect) -> Rect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = (a.x + a.width).max(b.x + b.width);
    let max_y = (a.y + a.height).max(b.y + b.height);
    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}
