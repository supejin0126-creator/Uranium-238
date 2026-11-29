use std::collections::HashMap;

use crate::engine::arena::NodeId;
use crate::engine::css::{Length, Overflow, Position, Visibility};
use crate::engine::display_list_paint::{
    is_sr_only_clip, paint_borders, paint_inline_bg_frag, paint_inline_text_frag,
    paint_scrollbar, push_vector_cmd_shifted, resolve_radius, subtree_has_visible_descendant,
};
use crate::engine::layout::sticky::{
    compute_sticky_offset, resolve_box_transform, shift_rect, transform_rect_y_bounds,
    StickyViewport,
};
use crate::engine::layout::{
    collect_fixed_boxes, ordered_child_indices, BoxType, InlineFragment, LayoutBox,
};
use crate::engine::motion::NodeMotionOverride;
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DisplayCommand, Rect};

#[derive(Clone, Copy)]
struct PaintEnv<'a> {
    styles: &'a [ComputedStyle],
    scroll_offsets: &'a HashMap<NodeId, f32>,
    motion_overrides: Option<&'a HashMap<NodeId, NodeMotionOverride>>,
    vp: StickyViewport,
    allow_fixed: bool,
    allow_parallel: bool,
}

/// Generates a flat, paint-ordered [`DisplayCommand`] list from a laid-out tree.
pub fn build_display_list(root: &LayoutBox, styles: &[ComputedStyle]) -> Vec<DisplayCommand> {
    let empty = HashMap::new();
    build_display_list_ex(root, styles, &empty)
}

/// Generates a paint-ordered [`DisplayCommand`] list applying per-element inner `scroll_offsets`.
pub fn build_display_list_ex(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
) -> Vec<DisplayCommand> {
    let vp = StickyViewport {
        scroll_y: 0.0,
        viewport_w: root.rect.width.max(1.0),
        viewport_h: root.rect.height.clamp(1.0, 800.0),
    };
    build_display_list_motion(root, styles, scroll_offsets, vp, None)
}

fn estimate_subtree_cmds(lb: &LayoutBox, depth: usize) -> usize {
    let own = 2 + lb.inline_items.len();
    let n = lb.children.len();
    if n == 0 {
        return own;
    }
    if depth >= 6 {
        return own + n * 6;
    }
    if n <= 8 {
        let mut sum = own;
        for c in &lb.children {
            sum += estimate_subtree_cmds(c, depth + 1);
        }
        return sum;
    }
    let s0 = estimate_subtree_cmds(&lb.children[0], depth + 1);
    let sm = estimate_subtree_cmds(&lb.children[n / 2], depth + 1);
    let sl = estimate_subtree_cmds(&lb.children[n - 1], depth + 1);
    let est_child = ((s0 + sm + sl) / 3).max(s0.max(sm).max(sl) / 2);
    own + est_child * n
}

/// Generates a paint-ordered [`DisplayCommand`] list applying inner scroll, sticky, and live motion.
pub(crate) fn build_display_list_motion(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
    vp: StickyViewport,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Vec<DisplayCommand> {
    let raw_est = estimate_subtree_cmds(root, 0);
    let est = (raw_est + raw_est / 8).clamp(128, 1_500_000);
    let mut cmds = Vec::with_capacity(est);
    let allow_par = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        > 1;
    let env = PaintEnv {
        styles,
        scroll_offsets,
        motion_overrides,
        vp,
        allow_fixed: false,
        allow_parallel: allow_par,
    };
    paint_box(root, env, 0.0, 0.0, root.content_rect, vp.scrollport_rect(), None, None, &mut cmds);
    append_fixed_boxes(root, env, None, &mut cmds);
    cmds
}

/// Generates a viewport-culled [`DisplayCommand`] list in document space for flow boxes
/// intersecting `[scroll_y - margin, scroll_y + viewport_h + margin]`, while preserving
/// viewport-anchored `PushFixed`..`PopFixed` layers and balanced clip/opacity/transform stacks.
pub fn build_display_list_viewport(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
    scroll_y: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> Vec<DisplayCommand> {
    let vp = StickyViewport {
        scroll_y,
        viewport_w,
        viewport_h,
    };
    build_display_list_viewport_motion(root, styles, scroll_offsets, vp, None)
}

pub(crate) fn build_display_list_viewport_motion(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
    vp: StickyViewport,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Vec<DisplayCommand> {
    let margin = 32.0_f32;
    let vh = vp.viewport_h.max(1.0);
    let flow_cull = Some((vp.scroll_y - margin, vp.scroll_y + vh + margin));
    let fixed_cull = Some((-margin, vh + margin));
    let mut cmds = Vec::with_capacity(256);
    let env = PaintEnv {
        styles,
        scroll_offsets,
        motion_overrides,
        vp,
        allow_fixed: false,
        allow_parallel: false,
    };
    paint_box(
        root,
        env,
        0.0,
        0.0,
        root.content_rect,
        vp.scrollport_rect(),
        flow_cull,
        None,
        &mut cmds,
    );
    append_fixed_boxes(root, env, fixed_cull, &mut cmds);
    cmds
}

fn append_fixed_boxes(
    root: &LayoutBox,
    env: PaintEnv<'_>,
    cull_y: Option<(f32, f32)>,
    cmds: &mut Vec<DisplayCommand>,
) {
    if !root.cull.has_fixed {
        return;
    }
    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        let fixed_env = PaintEnv {
            allow_fixed: true,
            allow_parallel: false,
            ..env
        };
        let fixed_sp = Rect::new(0.0, 0.0, env.vp.viewport_w.max(1.0), env.vp.viewport_h.max(1.0));
        cmds.push(DisplayCommand::PushFixed);
        for (_, _, fbox) in fixed {
            let hidden_by_ancestor_op = fbox.node_id.is_some_and(|id| {
                let has_ov_op = env
                    .motion_overrides
                    .and_then(|m| m.get(&id))
                    .and_then(|o| o.opacity)
                    .is_some();
                !has_ov_op && env.styles[id.0].effective_opacity <= 0.001
            });
            if !hidden_by_ancestor_op {
                paint_box(fbox, fixed_env, 0.0, 0.0, fixed_sp, fixed_sp, cull_y, None, cmds);
            }
        }
        cmds.push(DisplayCommand::PopFixed);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_box(
    lb: &LayoutBox,
    env: PaintEnv<'_>,
    acc_dx: f32,
    acc_dy: f32,
    cb_rect: Rect,
    scrollport: Rect,
    cull_y: Option<(f32, f32)>,
    inherited_color_ov: Option<Color>,
    cmds: &mut Vec<DisplayCommand>,
) {
    if lb.is_fixed && !env.allow_fixed {
        return;
    }

    let style = lb.node_id.map(|id| &env.styles[id.0]);
    let ov = lb
        .node_id
        .and_then(|id| env.motion_overrides.and_then(|m| m.get(&id)));

    let (sdx, sdy) = match style {
        Some(st) if st.position == Position::Sticky => compute_sticky_offset(
            st,
            shift_rect(lb.rect, acc_dx, acc_dy),
            cb_rect,
            scrollport,
            env.vp.viewport_w,
            env.vp.viewport_h,
        ),
        _ => (0.0, 0.0),
    };
    let cur_dx = acc_dx + sdx;
    let cur_dy = acc_dy + sdy;
    let box_rect = shift_rect(lb.rect, cur_dx, cur_dy);

    let transform_mat = if env.motion_overrides.is_some()
        || style.is_some_and(|st| st.motion.is_some())
    {
        resolve_box_transform(
            lb,
            style,
            box_rect,
            env.motion_overrides,
            env.vp.viewport_w,
            env.vp.viewport_h,
        )
    } else {
        None
    };

    if let Some((min_y, max_y)) = cull_y {
        if !lb.cull.has_sticky && !lb.cull.has_transform && transform_mat.is_none() {
            let box_min = lb.cull.min_y.min(lb.rect.y) + cur_dy;
            let box_max = lb.cull.max_y.max(lb.rect.y + lb.rect.height) + cur_dy;
            if box_max < min_y || box_min > max_y {
                return;
            }
        } else if lb.children.is_empty() && lb.inline_items.is_empty() {
            let (box_min, box_max) = if let Some(ref m) = transform_mat {
                transform_rect_y_bounds(m, box_rect)
            } else {
                (
                    lb.cull.min_y.min(lb.rect.y) + cur_dy,
                    lb.cull.max_y.max(lb.rect.y + lb.rect.height) + cur_dy,
                )
            };
            if box_max < min_y || box_min > max_y {
                return;
            }
        }
    }

    let own_opacity = ov
        .and_then(|o| o.opacity)
        .unwrap_or_else(|| style.map(|s| s.own_opacity).unwrap_or(1.0));
    if style.is_some_and(|s| s.clip_empty) {
        return;
    }
    let visible = style.map(|s| s.visibility == Visibility::Visible).unwrap_or(true);
    if !visible && !subtree_has_visible_descendant(lb, env.styles) {
        return;
    }
    let pushed_opacity = own_opacity > 0.001 && own_opacity < 0.999;
    if pushed_opacity {
        cmds.push(DisplayCommand::PushOpacity { opacity: own_opacity });
    }

    let pushed_transform = if let Some(matrix) = transform_mat {
        cmds.push(DisplayCommand::PushTransform { matrix });
        true
    } else {
        false
    };

    let is_scrollable_box = lb.max_scroll_y > 0.0
        && style.is_some_and(|s| matches!(s.overflow, Overflow::Scroll | Overflow::Auto));
    let css_clip = style
        .is_some_and(|s| matches!(s.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto));
    let pad_rect = shift_rect(lb.padding_rect, cur_dx, cur_dy);
    let content_rect = shift_rect(lb.content_rect, cur_dx, cur_dy);
    let overflow_clip = (matches!(lb.box_type, BoxType::FormControl | BoxType::Svg) || css_clip)
        && pad_rect.width > 0.5
        && pad_rect.height > 0.5;
    let collapsed_overflow = style.is_some_and(|st| is_sr_only_clip(st, box_rect));
    let mut clip_radius = 0.0_f32;

    if let Some(st) = style {
        let radius = if let Some(r) = ov.and_then(|o| o.border_radius) {
            r
        } else if let Length::Px(r) = st.border_radius {
            r.max(0.0)
        } else {
            resolve_radius(st, box_rect)
        };
        if css_clip && radius > 0.5 {
            let min_border = lb.border.top.min(lb.border.right).min(lb.border.bottom).min(lb.border.left);
            clip_radius = (radius - min_border).max(0.0);
        }

        if visible {
            let (bg_col, bd_col, fg_col) = if let Some(o) = ov {
                (
                    o.background_color.unwrap_or(st.background_color),
                    o.border_color.unwrap_or(st.border_color),
                    o.color.unwrap_or(st.color),
                )
            } else {
                (st.background_color, st.border_color, st.color)
            };

            if let Some(sh) = st.box_shadow.as_deref() {
                if box_rect.width > 0.0 && box_rect.height > 0.0 {
                    let sh_col = sh.color.unwrap_or(fg_col);
                    if sh_col.a > 0 {
                        cmds.push(DisplayCommand::BoxShadow {
                            rect: box_rect,
                            offset_x: sh.offset_x,
                            offset_y: sh.offset_y,
                            blur_radius: sh.blur_radius,
                            spread_radius: sh.spread_radius,
                            border_radius: radius,
                            color: sh_col,
                        });
                    }
                }
            }
            if bg_col.a > 0 && box_rect.width > 0.0 && box_rect.height > 0.0 {
                cmds.push(DisplayCommand::SolidRect {
                    rect: box_rect,
                    color: bg_col,
                    border_radius: radius,
                });
            }
            if let Some(lg) = st.background_image.as_deref() {
                if box_rect.width > 0.0
                    && box_rect.height > 0.0
                    && (lg.start_color.a > 0 || lg.end_color.a > 0)
                {
                    cmds.push(DisplayCommand::LinearGradient {
                        rect: box_rect,
                        angle_deg: lg.angle_deg,
                        start_color: lg.start_color,
                        end_color: lg.end_color,
                        border_radius: radius,
                    });
                }
            }
            if lb.box_type == BoxType::Image {
                if let Some(ref src) = lb.image_src {
                    if !src.is_empty() && content_rect.width > 0.0 && content_rect.height > 0.0 {
                        cmds.push(DisplayCommand::Image {
                            rect: content_rect,
                            src: src.clone(),
                            border_radius: radius,
                        });
                    }
                }
            }
            if bd_col.a > 0
                && (lb.border.top > 0.0
                    || lb.border.right > 0.0
                    || lb.border.bottom > 0.0
                    || lb.border.left > 0.0)
            {
                paint_borders(box_rect, lb.border, bd_col, cmds);
            }
            if st.is_focused && box_rect.width > 0.0 && box_rect.height > 0.0 {
                cmds.push(DisplayCommand::Border {
                    rect: Rect::new(
                        box_rect.x - 2.0,
                        box_rect.y - 2.0,
                        box_rect.width + 4.0,
                        box_rect.height + 4.0,
                    ),
                    width: 2.0,
                    color: Color::rgb(59, 130, 246),
                });
            }
        }
    }

    if collapsed_overflow {
        if pushed_transform {
            cmds.push(DisplayCommand::PopTransform);
        }
        if pushed_opacity {
            cmds.push(DisplayCommand::PopOpacity);
        }
        return;
    }

    if overflow_clip {
        if css_clip && clip_radius > 0.5 {
            cmds.push(DisplayCommand::PushRoundedClip {
                rect: pad_rect,
                border_radius: clip_radius,
            });
        } else {
            cmds.push(DisplayCommand::PushClip { rect: pad_rect });
        }
    }

    let inner_scroll = if is_scrollable_box {
        lb.node_id
            .and_then(|id| env.scroll_offsets.get(&id).copied())
            .unwrap_or(0.0)
            .clamp(0.0, lb.max_scroll_y)
    } else {
        0.0
    };
    let child_dy = cur_dy - inner_scroll;
    let mut child_cb = shift_rect(lb.content_rect, cur_dx, child_dy);
    if lb.max_scroll_y > 0.0 {
        child_cb.height += lb.max_scroll_y;
    }
    let child_sp = if style.is_some_and(|s| matches!(s.overflow, Overflow::Scroll | Overflow::Auto)) {
        pad_rect
    } else {
        scrollport
    };
    let child_cull = if pushed_transform {
        None
    } else if overflow_clip {
        cull_y.map(|(lo, hi)| (lo.max(pad_rect.y), hi.min(pad_rect.y + pad_rect.height)))
    } else {
        cull_y
    };
    let child_color_ov = ov.and_then(|o| o.color).or(inherited_color_ov);

    let is_form_ctl = lb.box_type == BoxType::FormControl;
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::BoxBg {
                node_id, rect, bg_color, border_color, border_width, border_radius,
            } => {
                paint_inline_bg_frag(
                    env.styles, env.motion_overrides, *node_id, *rect, *bg_color, *border_color,
                    *border_width, *border_radius, cur_dx, child_dy, is_form_ctl, cmds,
                );
            }
            InlineFragment::Text {
                node_id, rect, text, color, font_size, bold, underline, line_through,
            } => {
                paint_inline_text_frag(
                    env.styles, env.motion_overrides, *node_id, *rect, text, *color, *font_size,
                    *bold, *underline, *line_through, cur_dx, child_dy, is_form_ctl,
                    child_color_ov, cmds,
                );
            }
            InlineFragment::InlineBox(ib) => {
                let ib_env = PaintEnv { allow_parallel: false, ..env };
                paint_box(ib, ib_env, cur_dx, child_dy, child_cb, child_sp, child_cull, child_color_ov, cmds);
            }
            InlineFragment::Vector(vcmd) if visible => {
                push_vector_cmd_shifted(vcmd, cur_dx, child_dy, 1.0, cmds);
            }
            _ => {}
        }
    }

    if lb.children.len() == 1 {
        paint_box(
            &lb.children[0],
            env,
            cur_dx,
            child_dy,
            child_cb,
            child_sp,
            child_cull,
            child_color_ov,
            cmds,
        );
    } else if !lb.children.is_empty() {
        let can_fast_seq = !lb.cull.has_sticky
            && !lb.children.iter().any(|c| c.has_z_index && c.z_index != 0);
        let par_ok = env.allow_parallel
            && child_cull.is_none()
            && (lb.children.len() >= 64
                || (lb.children.len() >= 16 && !lb.children[0].children.is_empty()));
        if par_ok {
            let n_ch = lb.children.len();
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(n_ch / 16)
                .max(1);
            let worker_env = PaintEnv { allow_parallel: false, ..env };
            let sample_est = |a: &LayoutBox, b: &LayoutBox, c: &LayoutBox| {
                ((estimate_subtree_cmds(a, 1)
                    + estimate_subtree_cmds(b, 1)
                    + estimate_subtree_cmds(c, 1))
                    / 3)
                    .max(16)
            };
            if can_fast_seq {
                let per_child_est = sample_est(
                    &lb.children[0],
                    &lb.children[n_ch / 2],
                    &lb.children[n_ch - 1],
                );
                paint_children_parallel(&lb.children, workers, per_child_est, |child, local| {
                    paint_box(
                        child, worker_env, cur_dx, child_dy, child_cb, child_sp, None,
                        child_color_ov, local,
                    );
                }, cmds);
            } else {
                let indices: Vec<usize> = ordered_child_indices(&lb.children, env.styles).collect();
                let m = indices.len();
                let per_child_est = sample_est(
                    &lb.children[indices[0]],
                    &lb.children[indices[m / 2]],
                    &lb.children[indices[m - 1]],
                );
                paint_children_parallel(&indices, workers, per_child_est, |&idx, local| {
                    paint_box(
                        &lb.children[idx], worker_env, cur_dx, child_dy, child_cb, child_sp, None,
                        child_color_ov, local,
                    );
                }, cmds);
            }
        } else if can_fast_seq {
            for child in &lb.children {
                paint_box(
                    child,
                    env,
                    cur_dx,
                    child_dy,
                    child_cb,
                    child_sp,
                    child_cull,
                    child_color_ov,
                    cmds,
                );
            }
        } else {
            for idx in ordered_child_indices(&lb.children, env.styles) {
                paint_box(
                    &lb.children[idx],
                    env,
                    cur_dx,
                    child_dy,
                    child_cb,
                    child_sp,
                    child_cull,
                    child_color_ov,
                    cmds,
                );
            }
        }
    }

    if visible && is_scrollable_box {
        paint_scrollbar(pad_rect, inner_scroll, lb.max_scroll_y, cmds);
    }
    if overflow_clip {
        cmds.push(DisplayCommand::PopClip);
    }
    if pushed_transform {
        cmds.push(DisplayCommand::PopTransform);
    }
    if pushed_opacity {
        cmds.push(DisplayCommand::PopOpacity);
    }
}

fn paint_children_parallel<T: Sync>(
    items: &[T],
    workers: usize,
    per_child_est: usize,
    worker_fn: impl Fn(&T, &mut Vec<DisplayCommand>) + Sync,
    cmds: &mut Vec<DisplayCommand>,
) {
    let chunk_sz = items.len().div_ceil(workers);
    let wf = &worker_fn;
    let parts: Vec<Vec<DisplayCommand>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for chunk in items.chunks(chunk_sz) {
            handles.push(s.spawn(move || {
                let mut local = Vec::with_capacity(chunk.len() * per_child_est);
                for item in chunk {
                    wf(item, &mut local);
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("display list worker panicked"))
            .collect()
    });
    cmds.reserve(parts.iter().map(Vec::len).sum());
    for part in parts {
        cmds.extend(part);
    }
}

#[cfg(test)]
#[path = "display_list_tests.rs"]
mod tests;
