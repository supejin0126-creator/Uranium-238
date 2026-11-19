use super::text::{char_advance, measure_text};
use super::{InlineFragment, LayoutBox};
use crate::engine::arena::NodeId;
use crate::engine::css::{Overflow, Position, Visibility};
use crate::engine::dom::{DomTree, NodeKind};
use crate::engine::style::ComputedStyle;
use crate::engine::{DisplayCommand, HitTestResult, Rect, TextMatch};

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
// Spatial Hit-Testing (Document + Viewport / Fixed Layers)
// ============================================================================

pub fn hit_test_layout(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    doc_x: f32,
    doc_y: f32,
) -> Option<HitTestResult> {
    hit_test_viewport(dom, styles, root, doc_x, doc_y, 0.0)
}

pub fn hit_test_viewport(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
) -> Option<HitTestResult> {
    let (hit_node, fallback_rect) =
        hit_test_raw_viewport(dom, styles, root, vp_x, vp_y, scroll_y)?;
    promote_to_hit_result(dom, root, hit_node, fallback_rect)
}

pub fn hit_test_raw_element_viewport(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
) -> Option<NodeId> {
    let (hit_node, _) = hit_test_raw_viewport(dom, styles, root, vp_x, vp_y, scroll_y)?;
    let mut cur = Some(hit_node);
    while let Some(id) = cur {
        if matches!(dom.node(id).kind, NodeKind::Element(_)) {
            return Some(id);
        }
        cur = dom.node(id).parent;
    }
    None
}

fn hit_test_raw_viewport(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    scroll_y: f32,
) -> Option<(NodeId, Rect)> {
    // 1. Fixed layers in reverse paint order (topmost fixed element first)
    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        for (_, _, fbox) in fixed.into_iter().rev() {
            if let Some(hit) = hit_test_box(dom, styles, fbox, vp_x, vp_y, true) {
                return Some(hit);
            }
        }
    }

    // 2. Scrollable document layers at (vp_x, vp_y + scroll_y)
    hit_test_box(dom, styles, root, vp_x, vp_y + scroll_y, false)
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
) -> Option<HitTestResult> {
    let (interactive, nearest_elem) = find_interactive_target(dom, hit_node);
    let target_id = interactive.or(nearest_elem)?;
    let el = dom.node(target_id).as_element()?;
    let rect = find_node_rect(dom, root, target_id).unwrap_or(fallback_rect);
    let text = dom.collect_text(target_id).trim().to_owned();

    Some(HitTestResult {
        node_id: target_id.0,
        tag: el.tag.clone(),
        href: el.attr("href").map(str::to_owned),
        text,
        rect,
    })
}

fn hit_test_box(
    dom: &DomTree,
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    x: f32,
    y: f32,
    allow_fixed: bool,
) -> Option<(NodeId, Rect)> {
    if lb.is_fixed && !allow_fixed {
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

    // Reverse paint order (z-index + tree order)
    let order = ordered_child_indices(&lb.children, styles);
    for idx in order.into_iter().rev() {
        if let Some(hit) = hit_test_box(dom, styles, &lb.children[idx], x, y, allow_fixed) {
            return Some(hit);
        }
    }

    for frag in lb.inline_items.iter().rev() {
        match frag {
            InlineFragment::InlineBox(ib) => {
                if let Some(hit) = hit_test_box(dom, styles, ib, x, y, allow_fixed) {
                    return Some(hit);
                }
            }
            InlineFragment::Text { node_id, rect, .. }
            | InlineFragment::BoxBg { node_id, rect, .. } => {
                if styles[node_id.0].visibility == Visibility::Visible && rect.contains(x, y) {
                    return Some((*node_id, *rect));
                }
            }
        }
    }

    if let Some(nid) = lb.node_id {
        if styles[nid.0].visibility == Visibility::Visible
            && matches!(dom.node(nid).kind, NodeKind::Element(_))
            && lb.rect.contains(x, y)
        {
            return Some((nid, lb.rect));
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
    if lb.node_id == Some(target) {
        return Some(lb.rect);
    }
    for child in &lb.children {
        if let Some(r) = find_node_rect(dom, child, target) {
            return Some(r);
        }
    }
    let mut union: Option<Rect> = None;
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::InlineBox(ib) => {
                if let Some(r) = find_node_rect(dom, ib, target) {
                    return Some(r);
                }
            }
            InlineFragment::Text { node_id, rect, .. }
            | InlineFragment::BoxBg { node_id, rect, .. } => {
                if *node_id == target || is_ancestor(dom, target, *node_id) {
                    union = Some(match union {
                        None => *rect,
                        Some(u) => union_rect(u, *rect),
                    });
                }
            }
        }
    }
    union
}

#[inline]
fn union_rect(a: Rect, b: Rect) -> Rect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = (a.x + a.width).max(b.x + b.width);
    let max_y = (a.y + a.height).max(b.y + b.height);
    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

// ============================================================================
// Find-in-Page & Text Drag Selection (UTF-8 / Korean-safe)
// ============================================================================

pub fn find_text_matches_in_display_list(
    commands: &[DisplayCommand],
    query: &str,
) -> Vec<TextMatch> {
    if query.is_empty() {
        return Vec::new();
    }
    let q_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if q_lower.is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    let mut fixed_depth = 0usize;

    for cmd in commands {
        match cmd {
            DisplayCommand::PushFixed => fixed_depth += 1,
            DisplayCommand::PopFixed => fixed_depth = fixed_depth.saturating_sub(1),
            DisplayCommand::Text {
                rect,
                text,
                font_size,
                bold,
                ..
            } if fixed_depth == 0 => {
                let mut t_chars: Vec<(usize, usize, char)> = Vec::with_capacity(text.len());
                for (b_idx, ch) in text.char_indices() {
                    let b_end = b_idx + ch.len_utf8();
                    for lc in ch.to_lowercase() {
                        t_chars.push((b_idx, b_end, lc));
                    }
                }
                if t_chars.len() < q_lower.len() {
                    continue;
                }
                let mut i = 0usize;
                while i + q_lower.len() <= t_chars.len() {
                    let mut eq = true;
                    for (k, &qc) in q_lower.iter().enumerate() {
                        if t_chars[i + k].2 != qc {
                            eq = false;
                            break;
                        }
                    }
                    if eq {
                        let start_byte = t_chars[i].0;
                        let end_byte = t_chars[i + q_lower.len() - 1].1;
                        let matched_slice = &text[start_byte..end_byte];
                        let pre_w = measure_text(&text[..start_byte], *font_size, *bold);
                        let sub_w = measure_text(matched_slice, *font_size, *bold);
                        matches.push(TextMatch {
                            rect: Rect::new(rect.x + pre_w, rect.y, sub_w, rect.height),
                            text: matched_slice.to_owned(),
                        });
                        i += q_lower.len();
                    } else {
                        i += 1;
                    }
                }
            }
            _ => {}
        }
    }

    matches
}

pub fn select_text_in_display_list(
    commands: &[DisplayCommand],
    start_doc_x: f32,
    start_doc_y: f32,
    end_doc_x: f32,
    end_doc_y: f32,
) -> (Vec<Rect>, String) {
    let ((ax, ay), (bx, by)) = if start_doc_y < end_doc_y - 2.0
        || ((start_doc_y - end_doc_y).abs() <= 2.0 && start_doc_x <= end_doc_x)
    {
        ((start_doc_x, start_doc_y), (end_doc_x, end_doc_y))
    } else {
        ((end_doc_x, end_doc_y), (start_doc_x, start_doc_y))
    };

    if (ax - bx).abs() < 1.0 && (ay - by).abs() < 1.0 {
        return (Vec::new(), String::new());
    }

    struct TextItem<'a> {
        rect: Rect,
        text: &'a str,
        font_size: f32,
        bold: bool,
    }

    let mut items = Vec::new();
    let mut fixed_depth = 0usize;
    for cmd in commands {
        match cmd {
            DisplayCommand::PushFixed => fixed_depth += 1,
            DisplayCommand::PopFixed => fixed_depth = fixed_depth.saturating_sub(1),
            DisplayCommand::Text {
                rect,
                text,
                font_size,
                bold,
                ..
            } if fixed_depth == 0
                && !text.is_empty()
                && rect.y + rect.height >= ay
                && rect.y <= by =>
            {
                items.push(TextItem {
                    rect: *rect,
                    text,
                    font_size: *font_size,
                    bold: *bold,
                });
            }
            _ => {}
        }
    }

    items.sort_by(|u, v| {
        let dy = u.rect.y - v.rect.y;
        if dy.abs() <= 4.0 {
            u.rect.x.total_cmp(&v.rect.x)
        } else {
            u.rect.y.total_cmp(&v.rect.y)
        }
    });

    let mut rects = Vec::new();
    let mut out_text = String::new();
    let mut last_line_y: Option<f32> = None;

    for item in items {
        let r = item.rect;
        let same_line_drag = (ay - by).abs() <= r.height * 0.65;
        let start_on_line = ay >= r.y - 2.0 && ay <= r.y + r.height + 2.0;
        let end_on_line = by >= r.y - 2.0 && by <= r.y + r.height + 2.0;

        let (sel_x0, sel_x1) = if same_line_drag || (start_on_line && end_on_line) {
            (ax.min(bx), ax.max(bx))
        } else if start_on_line {
            (ax, f32::INFINITY)
        } else if end_on_line {
            (f32::NEG_INFINITY, bx)
        } else {
            (f32::NEG_INFINITY, f32::INFINITY)
        };

        let mut pen_x = r.x;
        let mut byte_start: Option<usize> = None;
        let mut byte_end = 0usize;
        let mut x_start = pen_x;
        let mut x_end = pen_x;

        for (b_idx, ch) in item.text.char_indices() {
            let adv = char_advance(ch, item.font_size, item.bold);
            let cx = pen_x + adv * 0.5;
            if cx >= sel_x0 && cx <= sel_x1 {
                if byte_start.is_none() {
                    byte_start = Some(b_idx);
                    x_start = pen_x;
                }
                byte_end = b_idx + ch.len_utf8();
                x_end = pen_x + adv;
            }
            pen_x += adv;
        }

        if let Some(bs) = byte_start {
            if byte_end > bs && x_end > x_start {
                if let Some(prev_y) = last_line_y {
                    if (r.y - prev_y).abs() > 4.0 {
                        out_text.push('\n');
                    } else if !out_text.ends_with(' ') {
                        out_text.push(' ');
                    }
                }
                last_line_y = Some(r.y);
                out_text.push_str(&item.text[bs..byte_end]);
                rects.push(Rect::new(x_start, r.y, x_end - x_start, r.height));
            }
        }
    }

    (rects, out_text)
}
