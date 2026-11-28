use std::collections::HashMap;
use std::sync::Arc;

use crate::engine::arena::NodeId;
use crate::engine::css::{Length, Overflow, Visibility};
use crate::engine::display_list_paint::{
    paint_borders, paint_scrollbar, push_vector_cmd_shifted, resolve_radius, scale_alpha,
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

/// Generates a paint-ordered [`DisplayCommand`] list applying inner scroll, sticky, and live motion.
pub(crate) fn build_display_list_motion(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
    vp: StickyViewport,
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
) -> Vec<DisplayCommand> {
    let mut cmds = Vec::with_capacity(128);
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
            paint_box(fbox, fixed_env, 0.0, 0.0, fixed_sp, fixed_sp, cull_y, None, cmds);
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

    let pre_rect = shift_rect(lb.rect, acc_dx, acc_dy);
    let (sdx, sdy) = style
        .map(|st| {
            compute_sticky_offset(
                st,
                pre_rect,
                cb_rect,
                scrollport,
                env.vp.viewport_w,
                env.vp.viewport_h,
            )
        })
        .unwrap_or((0.0, 0.0));
    let cur_dx = acc_dx + sdx;
    let cur_dy = acc_dy + sdy;
    let box_rect = shift_rect(lb.rect, cur_dx, cur_dy);

    let transform_mat = resolve_box_transform(
        lb,
        style,
        box_rect,
        env.motion_overrides,
        env.vp.viewport_w,
        env.vp.viewport_h,
    );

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
    if own_opacity <= 0.001 || style.is_some_and(|s| s.clip_empty) {
        return;
    }
    let pushed_opacity = own_opacity < 0.999;
    if pushed_opacity {
        cmds.push(DisplayCommand::PushOpacity { opacity: own_opacity });
    }

    let pushed_transform = if let Some(matrix) = transform_mat {
        cmds.push(DisplayCommand::PushTransform { matrix });
        true
    } else {
        false
    };

    let visible = style.map(|s| s.visibility == Visibility::Visible).unwrap_or(true);
    let is_scrollable_box = lb.max_scroll_y > 0.0
        && style.is_some_and(|s| matches!(s.overflow, Overflow::Scroll | Overflow::Auto));
    let css_clip = style
        .is_some_and(|s| matches!(s.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto));
    let overflow_clip = matches!(lb.box_type, BoxType::FormControl | BoxType::Svg) || css_clip;

    let pad_rect = shift_rect(lb.padding_rect, cur_dx, cur_dy);
    let content_rect = shift_rect(lb.content_rect, cur_dx, cur_dy);
    let mut clip_radius = 0.0_f32;

    if let Some(st) = style {
        let radius = ov
            .and_then(|o| o.border_radius)
            .unwrap_or_else(|| resolve_radius(st, box_rect));
        let min_border = lb.border.top.min(lb.border.right).min(lb.border.bottom).min(lb.border.left);
        clip_radius = (radius - min_border).max(0.0);

        if visible {
            let bg_col = ov.and_then(|o| o.background_color).unwrap_or(st.background_color);
            let bd_col = ov.and_then(|o| o.border_color).unwrap_or(st.border_color);
            let fg_col = ov.and_then(|o| o.color).unwrap_or(st.color);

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
            paint_borders(box_rect, lb.border, bd_col, cmds);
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
                node_id,
                rect,
                bg_color,
                border_color,
                border_width,
                border_radius,
            } if visible => {
                let r = shift_rect(*rect, cur_dx, child_dy);
                let st = &env.styles[node_id.0];
                let iov = env.motion_overrides.and_then(|m| m.get(node_id));
                let live_op = iov.and_then(|o| o.opacity).unwrap_or(st.inline_opacity);
                let live_bg = if is_form_ctl {
                    *bg_color
                } else {
                    scale_alpha(iov.and_then(|o| o.background_color).unwrap_or(st.background_color), live_op)
                };
                let synth_focus = st.is_focused
                    && ((matches!(st.border_top_width, Length::Px(w) if w < 1.5)
                        && matches!(st.border_left_width, Length::Px(w) if w < 1.5))
                        || (*border_width >= 1.5 && st.border_color.a == 0));
                let live_bc = if is_form_ctl {
                    *border_color
                } else if synth_focus {
                    scale_alpha(Color::rgb(59, 130, 246), live_op)
                } else {
                    scale_alpha(iov.and_then(|o| o.border_color).unwrap_or(st.border_color), live_op)
                };
                let rad = iov.and_then(|o| o.border_radius).unwrap_or(*border_radius);
                if live_bg.a > 0 && r.width > 0.0 && r.height > 0.0 {
                    cmds.push(DisplayCommand::SolidRect { rect: r, color: live_bg, border_radius: rad });
                }
                if *border_width > 0.0 && live_bc.a > 0 {
                    cmds.push(DisplayCommand::Border { rect: r, width: *border_width, color: live_bc });
                }
            }
            InlineFragment::Text {
                node_id,
                rect,
                text,
                color,
                font_size,
                bold,
                underline,
                line_through,
            } => {
                let tstyle = &env.styles[node_id.0];
                if tstyle.visibility == Visibility::Visible && !text.is_empty() {
                    let tov = env.motion_overrides.and_then(|m| m.get(node_id));
                    let base_col = if is_form_ctl {
                        *color
                    } else {
                        tov.and_then(|o| o.color).or(child_color_ov).unwrap_or(tstyle.color)
                    };
                    let live_op = tov.and_then(|o| o.opacity).unwrap_or(tstyle.inline_opacity);
                    let col = scale_alpha(base_col, live_op);
                    if col.a > 0 {
                        let r = shift_rect(*rect, cur_dx, child_dy);
                        let ul = if is_form_ctl {
                            *underline
                        } else {
                            tstyle.text_decoration == crate::engine::css::TextDecoration::Underline
                        };
                        let lt = if is_form_ctl {
                            *line_through
                        } else {
                            tstyle.text_decoration == crate::engine::css::TextDecoration::LineThrough
                        };
                        if let Some(ref fam) = tstyle.font_family {
                            cmds.push(DisplayCommand::PushFontFamily {
                                family: Arc::clone(fam),
                            });
                        }
                        cmds.push(DisplayCommand::Text {
                            rect: r,
                            text: text.clone(),
                            color: col,
                            font_size: *font_size,
                            bold: *bold,
                        });
                        if tstyle.font_family.is_some() {
                            cmds.push(DisplayCommand::PopFontFamily);
                        }
                        if ul {
                            cmds.push(DisplayCommand::SolidRect {
                                rect: Rect::new(r.x, r.y + font_size + 1.0, r.width, 1.0),
                                color: col,
                                border_radius: 0.0,
                            });
                        }
                        if lt {
                            cmds.push(DisplayCommand::SolidRect {
                                rect: Rect::new(r.x, r.y + font_size * 0.55, r.width, 1.0),
                                color: col,
                                border_radius: 0.0,
                            });
                        }
                    }
                }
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

    let ordered = ordered_child_indices(&lb.children, env.styles);
    if env.allow_parallel && child_cull.is_none() && lb.children.len() >= 64 {
        let indices: Vec<usize> = ordered.collect();
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(indices.len() / 16)
            .max(1);
        let chunk_sz = indices.len().div_ceil(workers);
        let worker_env = PaintEnv { allow_parallel: false, ..env };
        let parts: Vec<Vec<DisplayCommand>> = std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(workers);
            for chunk in indices.chunks(chunk_sz) {
                handles.push(s.spawn(move || {
                    let mut local = Vec::with_capacity(chunk.len() * 16);
                    for &idx in chunk {
                        paint_box(
                            &lb.children[idx],
                            worker_env,
                            cur_dx,
                            child_dy,
                            child_cb,
                            child_sp,
                            None,
                            child_color_ov,
                            &mut local,
                        );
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
    } else {
        for idx in ordered {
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

#[cfg(test)]
#[path = "display_list_tests.rs"]
mod tests;
