use crate::engine::{DisplayCommand, Rect};

use super::batch::{ClipState, DrawBatch, QuadInstance, ViewportMetrics};

pub(super) const IDENTITY_XFORM: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

#[inline]
pub(super) fn is_identity_xform(m: [f32; 6]) -> bool {
    m == IDENTITY_XFORM
}

/// Compose `parent` affine matrix after `local`: `(x, y) -> parent(local(x, y))`.
#[inline]
pub(super) fn mul_affine(parent: [f32; 6], local: [f32; 6]) -> [f32; 6] {
    [
        parent[0] * local[0] + parent[1] * local[2],
        parent[0] * local[1] + parent[1] * local[3],
        parent[2] * local[0] + parent[3] * local[2],
        parent[2] * local[1] + parent[3] * local[3],
        parent[0] * local[4] + parent[1] * local[5] + parent[4],
        parent[2] * local[4] + parent[3] * local[5] + parent[5],
    ]
}

pub(super) fn advance_transform_stack(stack: &mut Vec<[f32; 6]>, cmd: &DisplayCommand) {
    match cmd {
        DisplayCommand::PushTransform { matrix } => {
            let parent = *stack.last().unwrap_or(&IDENTITY_XFORM);
            stack.push(mul_affine(parent, *matrix));
        }
        DisplayCommand::PopTransform if stack.len() > 1 => {
            stack.pop();
        }
        _ => {}
    }
}

/// Compute the axis-aligned bounding box of all 4 transformed corners of `r`.
#[inline]
pub(super) fn transform_rect_aabb(m: [f32; 6], r: Rect) -> Rect {
    if is_identity_xform(m) {
        return r;
    }
    let x0 = r.x;
    let y0 = r.y;
    let x1 = r.x + r.width;
    let y1 = r.y + r.height;
    let p0x = m[0] * x0 + m[1] * y0 + m[4];
    let p0y = m[2] * x0 + m[3] * y0 + m[5];
    let p1x = m[0] * x1 + m[1] * y0 + m[4];
    let p1y = m[2] * x1 + m[3] * y0 + m[5];
    let p2x = m[0] * x0 + m[1] * y1 + m[4];
    let p2y = m[2] * x0 + m[3] * y1 + m[5];
    let p3x = m[0] * x1 + m[1] * y1 + m[4];
    let p3y = m[2] * x1 + m[3] * y1 + m[5];
    let min_x = p0x.min(p1x).min(p2x).min(p3x);
    let max_x = p0x.max(p1x).max(p2x).max(p3x);
    let min_y = p0y.min(p1y).min(p2y).min(p3y);
    let max_y = p0y.max(p1y).max(p2y).max(p3y);
    Rect::new(min_x, min_y, (max_x - min_x).max(0.0), (max_y - min_y).max(0.0))
}

#[inline]
pub(super) fn xform_uniforms(m: [f32; 6]) -> ([f32; 4], [f32; 4]) {
    ([m[0], m[1], m[2], m[3]], [m[4], m[5], 0.0, 0.0])
}

#[inline]
pub(super) fn quad_screen_bounds(inst: &QuadInstance) -> [f32; 4] {
    let r = transform_rect_aabb(
        [
            inst.xform_mat[0],
            inst.xform_mat[1],
            inst.xform_mat[2],
            inst.xform_mat[3],
            inst.xform_trans[0],
            inst.xform_trans[1],
        ],
        Rect::new(inst.rect[0], inst.rect[1], inst.rect[2], inst.rect[3]),
    );
    [r.x, r.y, r.x + r.width, r.y + r.height]
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(super) fn make_quad(
    rect: [f32; 4],
    uv_rect: [f32; 4],
    color: [f32; 4],
    color2: [f32; 4],
    params: [f32; 4],
    clip: &ClipState,
    xform: [f32; 6],
) -> QuadInstance {
    let (clip_rect, clip_params) = clip.clip_uniforms();
    let (xform_mat, xform_trans) = xform_uniforms(xform);
    QuadInstance {
        rect,
        uv_rect,
        color,
        color2,
        params,
        clip_rect,
        clip_params,
        xform_mat,
        xform_trans,
    }
}

pub(super) fn advance_clip_scissor(
    clip_stack: &mut Vec<ClipState>,
    cmd: &DisplayCommand,
    root: ClipState,
    viewport: ViewportMetrics,
    xform: [f32; 6],
) -> [u32; 4] {
    update_clip_stack(clip_stack, cmd, root, xform);
    rect_to_physical_scissor(
        clip_stack.last().unwrap_or(&root).rect,
        viewport.phys_w,
        viewport.phys_h,
        viewport.scale_factor,
    )
}

pub(super) fn update_clip_stack(
    clip_stack: &mut Vec<ClipState>,
    cmd: &DisplayCommand,
    root: ClipState,
    xform: [f32; 6],
) {
    match cmd {
        DisplayCommand::PushClip { rect } => {
            let prev = *clip_stack.last().unwrap_or(&root);
            let mapped = transform_rect_aabb(xform, *rect);
            clip_stack.push(ClipState {
                rect: intersect_rects(prev.rect, mapped),
                rounded: prev.rounded,
            });
        }
        DisplayCommand::PushRoundedClip {
            rect,
            border_radius,
        } => {
            let prev = *clip_stack.last().unwrap_or(&root);
            let mapped = transform_rect_aabb(xform, *rect);
            let next_rect = intersect_rects(prev.rect, mapped);
            let axis_aligned = xform[1].abs() < 1e-4 && xform[2].abs() < 1e-4;
            let rounded = if *border_radius > 0.5 && axis_aligned {
                let s = ((xform[0].abs() + xform[3].abs()) * 0.5).max(0.0);
                Some((mapped, *border_radius * s))
            } else {
                prev.rounded
            };
            clip_stack.push(ClipState {
                rect: next_rect,
                rounded,
            });
        }
        DisplayCommand::PopClip if clip_stack.len() > 1 => {
            clip_stack.pop();
        }
        _ => {}
    }
}

pub(super) fn flush_batch(
    batches: &mut Vec<DrawBatch>,
    scissor: [u32; 4],
    image_slot: Option<usize>,
    start: u32,
    end: u32,
) {
    if end > start && scissor[2] > 0 && scissor[3] > 0 {
        batches.push(DrawBatch {
            scissor,
            start,
            end,
            image_slot,
        });
    }
}

#[inline]
pub(super) fn intersect_rects(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

pub(super) fn rect_to_physical_scissor(
    rect: Rect,
    phys_w: u32,
    phys_h: u32,
    scale_factor: f32,
) -> [u32; 4] {
    let scale = scale_factor.max(1.0);
    let x0 = (rect.x * scale).floor().max(0.0) as u32;
    let y0 = (rect.y * scale).floor().max(0.0) as u32;
    let x1 = ((rect.x + rect.width) * scale).ceil().max(0.0) as u32;
    let y1 = ((rect.y + rect.height) * scale).ceil().max(0.0) as u32;

    let cx0 = x0.min(phys_w);
    let cy0 = y0.min(phys_h);
    let cx1 = x1.min(phys_w);
    let cy1 = y1.min(phys_h);
    [cx0, cy0, cx1.saturating_sub(cx0), cy1.saturating_sub(cy0)]
}
