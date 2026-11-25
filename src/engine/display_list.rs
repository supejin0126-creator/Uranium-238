use std::collections::HashMap;

use crate::engine::arena::NodeId;
use crate::engine::css::{Length, Overflow, Visibility};
use crate::engine::layout::{
    collect_fixed_boxes, ordered_child_indices, BoxType, EdgeOffsets, InlineFragment, LayoutBox,
};
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DisplayCommand, Rect};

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
    let mut cmds = Vec::with_capacity(128);
    let allow_par = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        > 1;
    paint_box(root, styles, 0.0, scroll_offsets, false, None, allow_par, &mut cmds);
    append_fixed_boxes(root, styles, scroll_offsets, None, &mut cmds);
    cmds
}

/// Generates a viewport-culled [`DisplayCommand`] list in document space for flow boxes
/// intersecting `[scroll_y - margin, scroll_y + viewport_h + margin]`, while preserving
/// viewport-anchored `PushFixed`..`PopFixed` layers and balanced clip/opacity stacks.
pub fn build_display_list_viewport(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
    scroll_y: f32,
    _viewport_w: f32,
    viewport_h: f32,
) -> Vec<DisplayCommand> {
    let margin = 32.0_f32;
    let flow_cull = Some((scroll_y - margin, scroll_y + viewport_h.max(1.0) + margin));
    let fixed_cull = Some((-margin, viewport_h.max(1.0) + margin));
    let mut cmds = Vec::with_capacity(256);
    paint_box(root, styles, 0.0, scroll_offsets, false, flow_cull, false, &mut cmds);
    append_fixed_boxes(root, styles, scroll_offsets, fixed_cull, &mut cmds);
    cmds
}

fn append_fixed_boxes(
    root: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_offsets: &HashMap<NodeId, f32>,
    cull_y: Option<(f32, f32)>,
    cmds: &mut Vec<DisplayCommand>,
) {
    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        cmds.push(DisplayCommand::PushFixed);
        for (_, _, fbox) in fixed {
            paint_box(fbox, styles, 0.0, scroll_offsets, true, cull_y, false, cmds);
        }
        cmds.push(DisplayCommand::PopFixed);
    }
}

#[inline]
fn scale_alpha(mut color: Color, opacity: f32) -> Color {
    if opacity < 0.999 {
        color.a = ((color.a as f32) * opacity).round().clamp(0.0, 255.0) as u8;
    }
    color
}

#[inline]
fn resolve_radius(st: &ComputedStyle, rect: Rect) -> f32 {
    match st.border_radius {
        Length::Px(r) => r.max(0.0),
        Length::Percent(p) => rect.width.min(rect.height) * (p / 100.0),
        Length::Calc(c) => c.eval(rect.width.min(rect.height), 1280.0, 800.0).max(0.0),
        _ => 0.0,
    }
}

#[inline]
fn shift_rect_y(mut r: Rect, dy: f32) -> Rect {
    r.y += dy;
    r
}

fn push_vector_cmd_shifted(cmd: &DisplayCommand, dy: f32, opacity: f32, cmds: &mut Vec<DisplayCommand>) {
    match cmd.clone() {
        DisplayCommand::SolidRect {
            mut rect,
            color,
            border_radius,
        } => {
            rect.y += dy;
            let c = scale_alpha(color, opacity);
            if c.a > 0 {
                cmds.push(DisplayCommand::SolidRect {
                    rect,
                    color: c,
                    border_radius,
                });
            }
        }
        DisplayCommand::Border { rect: mut r, width, color } => {
            r.y += dy;
            let c = scale_alpha(color, opacity);
            if c.a > 0 {
                cmds.push(DisplayCommand::Border {
                    rect: r,
                    width,
                    color: c,
                });
            }
        }
        DisplayCommand::Circle {
            cx,
            mut cy,
            rx,
            ry,
            fill,
            stroke,
            stroke_width,
        } => {
            cy += dy;
            let fill = scale_alpha(fill, opacity);
            let stroke = scale_alpha(stroke, opacity);
            if fill.a > 0 || (stroke.a > 0 && stroke_width > 0.0) {
                cmds.push(DisplayCommand::Circle {
                    cx,
                    cy,
                    rx,
                    ry,
                    fill,
                    stroke,
                    stroke_width,
                });
            }
        }
        DisplayCommand::Line {
            x1,
            mut y1,
            x2,
            mut y2,
            color,
            width,
        } => {
            y1 += dy;
            y2 += dy;
            let color = scale_alpha(color, opacity);
            if color.a > 0 && width > 0.0 {
                cmds.push(DisplayCommand::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    color,
                    width,
                });
            }
        }
        other => cmds.push(other),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_box(
    lb: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
    allow_fixed: bool,
    cull_y: Option<(f32, f32)>,
    allow_parallel: bool,
    cmds: &mut Vec<DisplayCommand>,
) {
    if lb.is_fixed && !allow_fixed {
        return;
    }
    if let Some((min_y, max_y)) = cull_y {
        let box_min = lb.cull.min_y.min(lb.rect.y) - scroll_y;
        let box_max = lb.cull.max_y.max(lb.rect.y + lb.rect.height) - scroll_y;
        if box_max < min_y || box_min > max_y {
            return;
        }
    }

    let style = lb.node_id.map(|id| &styles[id.0]);
    let own_opacity = style.map(|s| s.own_opacity).unwrap_or(1.0);
    if own_opacity <= 0.001 {
        return;
    }
    let pushed_opacity = own_opacity < 0.999;
    if pushed_opacity {
        cmds.push(DisplayCommand::PushOpacity {
            opacity: own_opacity,
        });
    }

    let visible = style.map(|s| s.visibility == Visibility::Visible).unwrap_or(true);
    let is_scrollable_box = lb.max_scroll_y > 0.0
        && style.is_some_and(|s| matches!(s.overflow, Overflow::Scroll | Overflow::Auto));
    let css_clip = style
        .is_some_and(|s| matches!(s.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto));
    let overflow_clip = matches!(lb.box_type, BoxType::FormControl | BoxType::Svg) || css_clip;

    let box_rect = shift_rect_y(lb.rect, -scroll_y);
    let pad_rect = shift_rect_y(lb.padding_rect, -scroll_y);
    let content_rect = shift_rect_y(lb.content_rect, -scroll_y);
    let mut clip_radius = 0.0_f32;

    if let Some(st) = style {
        let radius = resolve_radius(st, box_rect);
        let min_border = lb
            .border
            .top
            .min(lb.border.right)
            .min(lb.border.bottom)
            .min(lb.border.left);
        clip_radius = (radius - min_border).max(0.0);

        if visible {
            if let Some(sh) = st.box_shadow.as_deref() {
                if box_rect.width > 0.0 && box_rect.height > 0.0 {
                    let sh_col = sh.color.unwrap_or(st.color);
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

            if st.background_color.a > 0 && box_rect.width > 0.0 && box_rect.height > 0.0 {
                cmds.push(DisplayCommand::SolidRect {
                    rect: box_rect,
                    color: st.background_color,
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

            paint_borders(box_rect, lb.border, st.border_color, cmds);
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
            .and_then(|id| scroll_offsets.get(&id).copied())
            .unwrap_or(0.0)
            .clamp(0.0, lb.max_scroll_y)
    } else {
        0.0
    };
    let child_scroll = scroll_y + inner_scroll;
    let child_cull = if overflow_clip {
        cull_y.map(|(lo, hi)| (lo.max(pad_rect.y), hi.min(pad_rect.y + pad_rect.height)))
    } else {
        cull_y
    };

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
            } => {
                if visible {
                    let r = shift_rect_y(*rect, -child_scroll);
                    let st = &styles[node_id.0];
                    let live_bg = if is_form_ctl {
                        *bg_color
                    } else {
                        scale_alpha(st.background_color, st.inline_opacity)
                    };
                    let synth_focus = st.is_focused
                        && ((matches!(st.border_top_width, Length::Px(w) if w < 1.5)
                            && matches!(st.border_left_width, Length::Px(w) if w < 1.5))
                            || (*border_width >= 1.5 && st.border_color.a == 0));
                    let live_bc = if is_form_ctl {
                        *border_color
                    } else if synth_focus {
                        scale_alpha(Color::rgb(59, 130, 246), st.inline_opacity)
                    } else {
                        scale_alpha(st.border_color, st.inline_opacity)
                    };
                    if live_bg.a > 0 && r.width > 0.0 && r.height > 0.0 {
                        cmds.push(DisplayCommand::SolidRect {
                            rect: r,
                            color: live_bg,
                            border_radius: *border_radius,
                        });
                    }
                    if *border_width > 0.0 && live_bc.a > 0 {
                        cmds.push(DisplayCommand::Border {
                            rect: r,
                            width: *border_width,
                            color: live_bc,
                        });
                    }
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
                let tstyle = &styles[node_id.0];
                let text_vis = tstyle.visibility == Visibility::Visible;
                if text_vis && !text.is_empty() {
                    let base_col = if is_form_ctl { *color } else { tstyle.color };
                    let col = scale_alpha(base_col, tstyle.inline_opacity);
                    if col.a > 0 {
                        let r = shift_rect_y(*rect, -child_scroll);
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
                        cmds.push(DisplayCommand::Text {
                            rect: r,
                            text: text.clone(),
                            color: col,
                            font_size: *font_size,
                            bold: *bold,
                        });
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
                paint_box(ib, styles, child_scroll, scroll_offsets, allow_fixed, child_cull, false, cmds);
            }
            InlineFragment::Vector(vcmd) => {
                if visible {
                    push_vector_cmd_shifted(vcmd, -child_scroll, 1.0, cmds);
                }
            }
        }
    }

    let ordered = ordered_child_indices(&lb.children, styles);
    if allow_parallel && child_cull.is_none() && lb.children.len() >= 64 {
        let indices: Vec<usize> = ordered.collect();
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(indices.len() / 16)
            .max(1);
        let chunk_sz = indices.len().div_ceil(workers);
        let parts: Vec<Vec<DisplayCommand>> = std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(workers);
            for chunk in indices.chunks(chunk_sz) {
                handles.push(s.spawn(move || {
                    let mut local = Vec::with_capacity(chunk.len() * 16);
                    for &idx in chunk {
                        paint_box(
                            &lb.children[idx],
                            styles,
                            child_scroll,
                            scroll_offsets,
                            allow_fixed,
                            None,
                            false,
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
        let total: usize = parts.iter().map(Vec::len).sum();
        cmds.reserve(total);
        for part in parts {
            cmds.extend(part);
        }
    } else {
        for idx in ordered {
            paint_box(
                &lb.children[idx],
                styles,
                child_scroll,
                scroll_offsets,
                allow_fixed,
                child_cull,
                allow_parallel,
                cmds,
            );
        }
    }

    if visible && is_scrollable_box && pad_rect.width > 10.0 && pad_rect.height > 10.0 {
        let track_h = (pad_rect.height - 4.0).max(4.0);
        let track_x = pad_rect.x + pad_rect.width - 6.0;
        let track_y = pad_rect.y + 2.0;
        let ratio = (pad_rect.height / (pad_rect.height + lb.max_scroll_y)).clamp(0.1, 1.0);
        let thumb_h = (track_h * ratio).max(16.0_f32.min(track_h));
        let thumb_y = track_y + (track_h - thumb_h) * (inner_scroll / lb.max_scroll_y);
        let track_col = Color::rgba(15, 23, 42, 96);
        let thumb_col = Color::rgba(148, 163, 184, 185);
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(track_x, track_y, 4.0, track_h),
            color: track_col,
            border_radius: 2.0,
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(track_x, thumb_y, 4.0, thumb_h),
            color: thumb_col,
            border_radius: 2.0,
        });
    }

    if overflow_clip {
        cmds.push(DisplayCommand::PopClip);
    }
    if pushed_opacity {
        cmds.push(DisplayCommand::PopOpacity);
    }
}

fn paint_borders(rect: Rect, b: EdgeOffsets, color: Color, cmds: &mut Vec<DisplayCommand>) {
    if color.a == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    if b.top <= 0.0 && b.right <= 0.0 && b.bottom <= 0.0 && b.left <= 0.0 {
        return;
    }
    if (b.top - b.right).abs() < 0.01
        && (b.top - b.bottom).abs() < 0.01
        && (b.top - b.left).abs() < 0.01
        && b.top > 0.0
    {
        cmds.push(DisplayCommand::Border {
            rect,
            width: b.top,
            color,
        });
        return;
    }
    if b.top > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(rect.x, rect.y, rect.width, b.top),
            color,
            border_radius: 0.0,
        });
    }
    if b.bottom > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(
                rect.x,
                rect.y + rect.height - b.bottom,
                rect.width,
                b.bottom,
            ),
            color,
            border_radius: 0.0,
        });
    }
    if b.left > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(rect.x, rect.y, b.left, rect.height),
            color,
            border_radius: 0.0,
        });
    }
    if b.right > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(rect.x + rect.width - b.right, rect.y, b.right, rect.height),
            color,
            border_radius: 0.0,
        });
    }
}

#[cfg(test)]
#[path = "display_list_tests.rs"]
mod tests;
