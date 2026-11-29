use std::collections::{HashMap, HashSet};

use super::hit_test::{box_inner_scroll, promote_to_hit_result};
use super::{collect_fixed_boxes, ordered_child_indices, InlineFragment, LayoutBox};
use crate::engine::arena::NodeId;
use crate::engine::css::{
    CalcLength, Length, LengthOrAuto, Overflow, Position, TransformOp, TransformOrigin, Visibility,
};
use crate::engine::dom::{DomTree, NodeKind};
use crate::engine::motion::NodeMotionOverride;
use crate::engine::style::ComputedStyle;
use crate::engine::{HitTestResult, Rect};

/// Row-major 2D affine identity `[a, b, c, d, tx, ty]`.
pub const IDENTITY_MATRIX: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Viewport context used for `position: sticky` clamping and `vw`/`vh` transform units.
#[derive(Debug, Clone, Copy)]
pub struct StickyViewport {
    pub scroll_y: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
}

impl StickyViewport {
    #[inline]
    pub fn scrollport_rect(self) -> Rect {
        Rect::new(0.0, self.scroll_y, self.viewport_w.max(1.0), self.viewport_h.max(1.0))
    }
}

/// Multiplies two row-major 2D affine matrices `lhs * rhs`.
#[inline]
pub fn mul_affine(l: [f32; 6], r: [f32; 6]) -> [f32; 6] {
    [
        l[0] * r[0] + l[1] * r[2],
        l[0] * r[1] + l[1] * r[3],
        l[2] * r[0] + l[3] * r[2],
        l[2] * r[1] + l[3] * r[3],
        l[0] * r[4] + l[1] * r[5] + l[4],
        l[2] * r[4] + l[3] * r[5] + l[5],
    ]
}

#[inline]
pub fn transform_point(m: &[f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[1] * y + m[4], m[2] * x + m[3] * y + m[5])
}

/// Applies the inverse of row-major 2D affine matrix `m` to `(x, y)`.
/// Returns `None` if the matrix is singular (non-invertible, e.g. `scale(0)`).
#[inline]
pub fn inverse_transform_point(m: &[f32; 6], x: f32, y: f32) -> Option<(f32, f32)> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-6 {
        return None;
    }
    let dx = x - m[4];
    let dy = y - m[5];
    let inv = 1.0 / det;
    Some(((m[3] * dx - m[1] * dy) * inv, (-m[2] * dx + m[0] * dy) * inv))
}

/// Computes tight vertical bounds `(min_y, max_y)` of `r` transformed by `m`.
#[inline]
pub fn transform_rect_y_bounds(m: &[f32; 6], r: Rect) -> (f32, f32) {
    let corners = [
        (r.x, r.y),
        (r.x + r.width, r.y),
        (r.x, r.y + r.height),
        (r.x + r.width, r.y + r.height),
    ];
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for (cx, cy) in corners {
        let (_, ty) = transform_point(m, cx, cy);
        lo = lo.min(ty);
        hi = hi.max(ty);
    }
    (lo, hi)
}

#[inline]
fn resolve_box_len(len: Length, pct_base: f32, vw: f32, vh: f32) -> f32 {
    match len {
        Length::Px(px) => px,
        Length::Percent(p) => pct_base * (p / 100.0),
        Length::Vw(v) => vw * (v / 100.0),
        Length::Vh(v) => vh * (v / 100.0),
        Length::Em(e) => e * 16.0,
        Length::Rem(r) => r * 16.0,
        Length::Calc(id) => CalcLength::get(id).eval(pct_base, vw, vh),
    }
}

/// Evaluates a list of CSS `TransformOp`s around `origin` of `box_rect` into a single
/// row-major 2D affine matrix `[a, b, c, d, tx, ty]` in the same coordinate space as `box_rect`.
pub fn eval_transform_ops(
    ops: &[TransformOp],
    box_rect: Rect,
    origin: TransformOrigin,
    vw: f32,
    vh: f32,
) -> [f32; 6] {
    if ops.is_empty() {
        return IDENTITY_MATRIX;
    }
    let mut m = IDENTITY_MATRIX;
    for &op in ops {
        let step = match op {
            TransformOp::Translate(lx, ly) => {
                let tx = resolve_box_len(lx, box_rect.width, vw, vh);
                let ty = resolve_box_len(ly, box_rect.height, vw, vh);
                [1.0, 0.0, 0.0, 1.0, tx, ty]
            }
            TransformOp::Scale(sx, sy) => [sx, 0.0, 0.0, sy, 0.0, 0.0],
            TransformOp::Rotate(rad) => {
                let (s, c) = rad.sin_cos();
                [c, -s, s, c, 0.0, 0.0]
            }
            TransformOp::Skew(ax, ay) => [1.0, ax.tan(), ay.tan(), 1.0, 0.0, 0.0],
            TransformOp::Matrix(mat) => mat,
        };
        m = mul_affine(m, step);
    }

    let ox = resolve_box_len(origin.x, box_rect.width, vw, vh);
    let oy = resolve_box_len(origin.y, box_rect.height, vw, vh);
    let px = box_rect.x + ox;
    let py = box_rect.y + oy;

    // T(px, py) * M * T(-px, -py)
    [
        m[0],
        m[1],
        m[2],
        m[3],
        m[4] + px - m[0] * px - m[1] * py,
        m[5] + py - m[2] * px - m[3] * py,
    ]
}

/// Resolves the active transform matrix for `lb` from runtime `motion_overrides` or static style.
#[inline]
pub fn resolve_box_transform(
    lb: &LayoutBox,
    style: Option<&ComputedStyle>,
    box_rect: Rect,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
    vw: f32,
    vh: f32,
) -> Option<[f32; 6]> {
    let ops = lb
        .node_id
        .and_then(|nid| motion_overrides.and_then(|map| map.get(&nid)))
        .and_then(|ov| ov.transform.as_deref())
        .or_else(|| {
            style
                .and_then(|st| st.motion.as_deref())
                .filter(|m| !m.transform.is_empty())
                .map(|m| m.transform.as_slice())
        })?;
    if ops.is_empty() {
        return None;
    }
    let origin = style
        .and_then(|st| st.motion.as_deref())
        .map(|m| m.transform_origin)
        .unwrap_or_default();
    Some(eval_transform_ops(ops, box_rect, origin, vw, vh))
}

/// Computes the `(dx, dy)` offset for a `position: sticky` box at current painted `box_rect`
/// clamped inside `cb_rect` (containing block) and `scrollport` (viewport or scroll ancestor).
pub fn compute_sticky_offset(
    style: &ComputedStyle,
    box_rect: Rect,
    cb_rect: Rect,
    scrollport: Rect,
    vw: f32,
    vh: f32,
) -> (f32, f32) {
    if style.position != Position::Sticky {
        return (0.0, 0.0);
    }

    let dy = if let LengthOrAuto::Length(top_len) = style.top {
        let top_px = resolve_box_len(top_len, scrollport.height, vw, vh);
        let desired = (scrollport.y + top_px).max(box_rect.y);
        let max_y = (cb_rect.y + cb_rect.height - box_rect.height).max(box_rect.y);
        desired.min(max_y) - box_rect.y
    } else if let LengthOrAuto::Length(bot_len) = style.bottom {
        let bot_px = resolve_box_len(bot_len, scrollport.height, vw, vh);
        let desired = (scrollport.y + scrollport.height - bot_px - box_rect.height).min(box_rect.y);
        let min_y = cb_rect.y.min(box_rect.y);
        desired.max(min_y) - box_rect.y
    } else {
        0.0
    };

    let dx = if let LengthOrAuto::Length(left_len) = style.left {
        let left_px = resolve_box_len(left_len, scrollport.width, vw, vh);
        let desired = (scrollport.x + left_px).max(box_rect.x);
        let max_x = (cb_rect.x + cb_rect.width - box_rect.width).max(box_rect.x);
        desired.min(max_x) - box_rect.x
    } else if let LengthOrAuto::Length(right_len) = style.right {
        let right_px = resolve_box_len(right_len, scrollport.width, vw, vh);
        let desired = (scrollport.x + scrollport.width - right_px - box_rect.width).min(box_rect.x);
        let min_x = cb_rect.x.min(box_rect.x);
        desired.max(min_x) - box_rect.x
    } else {
        0.0
    };

    (dx, dy)
}

#[inline]
pub fn shift_rect(mut r: Rect, dx: f32, dy: f32) -> Rect {
    r.x += dx;
    r.y += dy;
    r
}

/// Propagates `cull.has_transform` / `cull.has_sticky` only along the `O(depth)` DOM ancestor
/// paths of nodes that dynamically gained transform/animation/sticky styles without relayout.
pub(crate) fn mark_motion_cull_ancestors(
    root: &mut LayoutBox,
    dom: &DomTree,
    transform_nodes: &[NodeId],
    sticky_nodes: &[NodeId],
) {
    if transform_nodes.is_empty() && sticky_nodes.is_empty() {
        return;
    }
    let mut tf_anc = HashSet::new();
    for &nid in transform_nodes {
        let mut cur = Some(nid);
        while let Some(id) = cur {
            if !tf_anc.insert(id) {
                break;
            }
            cur = dom.node(id).parent;
        }
    }
    let mut st_anc = HashSet::new();
    for &nid in sticky_nodes {
        let mut cur = Some(nid);
        while let Some(id) = cur {
            if !st_anc.insert(id) {
                break;
            }
            cur = dom.node(id).parent;
        }
    }
    mark_cull_dfs(root, &tf_anc, &st_anc);
}

fn mark_cull_dfs(lb: &mut LayoutBox, tf_anc: &HashSet<NodeId>, st_anc: &HashSet<NodeId>) {
    let mut enter = lb.node_id.is_none();
    if let Some(nid) = lb.node_id {
        if tf_anc.contains(&nid) {
            lb.cull.has_transform = true;
            enter = true;
        }
        if st_anc.contains(&nid) {
            lb.cull.has_sticky = true;
            enter = true;
        }
    }
    if !enter {
        return;
    }
    for frag in &mut lb.inline_items {
        if let InlineFragment::InlineBox(ib) = frag {
            mark_cull_dfs(ib, tf_anc, st_anc);
        }
    }
    for child in &mut lb.children {
        mark_cull_dfs(child, tf_anc, st_anc);
    }
}

// ============================================================================
// Motion & Sticky-Aware Spatial Hit-Testing
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub fn hit_test_viewport_with_motion(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    vp: StickyViewport,
    scroll_offsets: &HashMap<NodeId, f32>,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Option<HitTestResult> {
    let (hit_node, fallback_rect) = hit_test_raw_viewport_motion(
        dom,
        styles,
        root,
        vp_x,
        vp_y,
        vp,
        scroll_offsets,
        motion_overrides,
    )?;
    promote_to_hit_result(dom, root, hit_node, fallback_rect, scroll_offsets)
}

#[allow(clippy::too_many_arguments)]
pub fn hit_test_raw_element_viewport_with_motion(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    vp: StickyViewport,
    scroll_offsets: &HashMap<NodeId, f32>,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Option<NodeId> {
    let (hit_node, _) = hit_test_raw_viewport_motion(
        dom,
        styles,
        root,
        vp_x,
        vp_y,
        vp,
        scroll_offsets,
        motion_overrides,
    )?;
    let mut cur = Some(hit_node);
    while let Some(id) = cur {
        if matches!(dom.node(id).kind, NodeKind::Element(_)) {
            return Some(id);
        }
        cur = dom.node(id).parent;
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(super) fn hit_test_raw_viewport_motion(
    dom: &DomTree,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    vp_x: f32,
    vp_y: f32,
    vp: StickyViewport,
    scroll_offsets: &HashMap<NodeId, f32>,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Option<(NodeId, Rect)> {
    let fixed_sp = Rect::new(0.0, 0.0, vp.viewport_w.max(1.0), vp.viewport_h.max(1.0));
    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        for (_, _, fbox) in fixed.into_iter().rev() {
            if let Some(hit) = hit_test_box_motion(
                dom,
                styles,
                fbox,
                vp_x,
                vp_y,
                0.0,
                0.0,
                fixed_sp,
                fixed_sp,
                vp,
                true,
                scroll_offsets,
                motion_overrides,
            ) {
                return Some(hit);
            }
        }
    }

    let doc_sp = vp.scrollport_rect();
    hit_test_box_motion(
        dom,
        styles,
        root,
        vp_x,
        vp_y + vp.scroll_y,
        0.0,
        0.0,
        root.content_rect,
        doc_sp,
        vp,
        false,
        scroll_offsets,
        motion_overrides,
    )
}

#[allow(clippy::too_many_arguments)]
fn hit_test_box_motion(
    dom: &DomTree,
    styles: &[ComputedStyle],
    lb: &LayoutBox,
    x: f32,
    y: f32,
    acc_dx: f32,
    acc_dy: f32,
    cb_rect: Rect,
    scrollport: Rect,
    vp: StickyViewport,
    allow_fixed: bool,
    scroll_offsets: &HashMap<NodeId, f32>,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Option<(NodeId, Rect)> {
    if lb.is_fixed && !allow_fixed {
        return None;
    }

    let style = lb.node_id.map(|nid| &styles[nid.0]);
    if style.is_some_and(|s| s.clip_empty) {
        return None;
    }
    let pre_rect = shift_rect(lb.rect, acc_dx, acc_dy);
    let (sdx, sdy) = style
        .map(|st| compute_sticky_offset(st, pre_rect, cb_rect, scrollport, vp.viewport_w, vp.viewport_h))
        .unwrap_or((0.0, 0.0));
    let cur_dx = acc_dx + sdx;
    let cur_dy = acc_dy + sdy;
    let box_rect = shift_rect(lb.rect, cur_dx, cur_dy);

    let mat = resolve_box_transform(
        lb,
        style,
        box_rect,
        motion_overrides,
        vp.viewport_w,
        vp.viewport_h,
    );

    let (local_x, local_y) = if let Some(ref m) = mat {
        inverse_transform_point(m, x, y)?
    } else {
        (x, y)
    };

    // Fast O(1) vertical cull when neither this subtree nor its own transform can escape cull bounds.
    if mat.is_none() && !lb.cull.has_sticky && !lb.cull.has_transform {
        let min_y = lb.cull.min_y.min(lb.rect.y) + cur_dy;
        let max_y = lb.cull.max_y.max(lb.rect.y + lb.rect.height) + cur_dy;
        if local_y < min_y || local_y > max_y {
            return None;
        }
    }

    let pad_rect = shift_rect(lb.padding_rect, cur_dx, cur_dy);
    let is_clipped = style.is_some_and(|s| {
        matches!(s.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
    });
    if is_clipped && !pad_rect.contains(local_x, local_y) {
        return None;
    }

    let inner_scroll = box_inner_scroll(styles, lb, scroll_offsets);
    let child_dy = cur_dy - inner_scroll;
    let mut child_cb = shift_rect(lb.content_rect, cur_dx, child_dy);
    if lb.max_scroll_y > 0.0 {
        child_cb.height += lb.max_scroll_y;
    }
    let is_scroll_port = style
        .is_some_and(|s| matches!(s.overflow, Overflow::Scroll | Overflow::Auto));
    let child_sp = if is_scroll_port { pad_rect } else { scrollport };

    // Reverse paint order (z-index + sticky stacking + tree order)
    let order = ordered_child_indices(&lb.children, styles);
    for idx in order.into_iter().rev() {
        if let Some(hit) = hit_test_box_motion(
            dom,
            styles,
            &lb.children[idx],
            local_x,
            local_y,
            cur_dx,
            child_dy,
            child_cb,
            child_sp,
            vp,
            allow_fixed,
            scroll_offsets,
            motion_overrides,
        ) {
            return Some(hit);
        }
    }

    for frag in lb.inline_items.iter().rev() {
        match frag {
            InlineFragment::InlineBox(ib) => {
                if let Some(hit) = hit_test_box_motion(
                    dom,
                    styles,
                    ib,
                    local_x,
                    local_y,
                    cur_dx,
                    child_dy,
                    child_cb,
                    child_sp,
                    vp,
                    allow_fixed,
                    scroll_offsets,
                    motion_overrides,
                ) {
                    return Some(hit);
                }
            }
            InlineFragment::Text { node_id, rect, .. }
            | InlineFragment::BoxBg { node_id, rect, .. } => {
                let shifted = shift_rect(*rect, cur_dx, child_dy);
                if styles[node_id.0].visibility == Visibility::Visible
                    && shifted.contains(local_x, local_y)
                {
                    return Some((*node_id, shifted));
                }
            }
            InlineFragment::Vector(_) => {}
        }
    }

    if let Some(nid) = lb.node_id {
        if styles[nid.0].visibility == Visibility::Visible
            && matches!(dom.node(nid).kind, NodeKind::Element(_))
            && box_rect.contains(local_x, local_y)
        {
            return Some((nid, box_rect));
        }
    }

    None
}
