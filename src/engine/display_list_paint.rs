use std::collections::HashMap;
use std::sync::Arc;

use crate::engine::arena::NodeId;
use crate::engine::css::{CalcLength, Length, Overflow, TextDecoration, Visibility};
use crate::engine::layout::sticky::shift_rect;
use crate::engine::layout::{EdgeOffsets, InlineFragment, LayoutBox};
use crate::engine::motion::NodeMotionOverride;
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DisplayCommand, Rect};

#[inline]
pub(super) fn scale_alpha(mut color: Color, opacity: f32) -> Color {
    if opacity < 0.999 {
        color.a = ((color.a as f32) * opacity).round().clamp(0.0, 255.0) as u8;
    }
    color
}

#[inline]
pub(super) fn resolve_radius(st: &ComputedStyle, rect: Rect) -> f32 {
    match st.border_radius {
        Length::Px(r) => r.max(0.0),
        Length::Percent(p) => rect.width.min(rect.height) * (p / 100.0),
        Length::Calc(id) => CalcLength::get(id).eval(rect.width.min(rect.height), 1280.0, 800.0).max(0.0),
        _ => 0.0,
    }
}

pub(super) fn push_vector_cmd_shifted(
    cmd: &DisplayCommand,
    dx: f32,
    dy: f32,
    opacity: f32,
    cmds: &mut Vec<DisplayCommand>,
) {
    match cmd.clone() {
        DisplayCommand::SolidRect {
            mut rect,
            color,
            border_radius,
        } => {
            rect.x += dx;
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
        DisplayCommand::Border {
            rect: mut r,
            width,
            color,
        } => {
            r.x += dx;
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
            mut cx,
            mut cy,
            rx,
            ry,
            fill,
            stroke,
            stroke_width,
        } => {
            cx += dx;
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
            mut x1,
            mut y1,
            mut x2,
            mut y2,
            color,
            width,
        } => {
            x1 += dx;
            y1 += dy;
            x2 += dx;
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

#[inline]
pub(super) fn paint_borders(
    rect: Rect,
    b: EdgeOffsets,
    color: Color,
    cmds: &mut Vec<DisplayCommand>,
) {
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
            rect: Rect::new(rect.x, rect.y + rect.height - b.bottom, rect.width, b.bottom),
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

pub(super) fn paint_scrollbar(
    pad_rect: Rect,
    inner_scroll: f32,
    max_scroll_y: f32,
    cmds: &mut Vec<DisplayCommand>,
) {
    if pad_rect.width <= 10.0 || pad_rect.height <= 10.0 {
        return;
    }
    let track_h = (pad_rect.height - 4.0).max(4.0);
    let track_x = pad_rect.x + pad_rect.width - 6.0;
    let track_y = pad_rect.y + 2.0;
    let ratio = (pad_rect.height / (pad_rect.height + max_scroll_y)).clamp(0.1, 1.0);
    let thumb_h = (track_h * ratio).max(16.0_f32.min(track_h));
    let thumb_y = track_y + (track_h - thumb_h) * (inner_scroll / max_scroll_y);
    cmds.push(DisplayCommand::SolidRect {
        rect: Rect::new(track_x, track_y, 4.0, track_h),
        color: Color::rgba(15, 23, 42, 96),
        border_radius: 2.0,
    });
    cmds.push(DisplayCommand::SolidRect {
        rect: Rect::new(track_x, thumb_y, 4.0, thumb_h),
        color: Color::rgba(148, 163, 184, 185),
        border_radius: 2.0,
    });
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_inline_bg_frag(
    styles: &[ComputedStyle],
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
    node_id: NodeId,
    rect: Rect,
    bg_color: Color,
    border_color: Color,
    border_width: f32,
    border_radius: f32,
    cur_dx: f32,
    child_dy: f32,
    is_form_ctl: bool,
    cmds: &mut Vec<DisplayCommand>,
) {
    let r = shift_rect(rect, cur_dx, child_dy);
    let st = &styles[node_id.0];
    if st.visibility != Visibility::Visible || st.clip_empty {
        return;
    }
    let iov = motion_overrides.and_then(|m| m.get(&node_id));
    let live_op = iov.and_then(|o| o.opacity).unwrap_or(st.inline_opacity);
    if live_op <= 0.001 {
        return;
    }
    let live_bg = if is_form_ctl {
        bg_color
    } else {
        scale_alpha(iov.and_then(|o| o.background_color).unwrap_or(st.background_color), live_op)
    };
    let synth_focus = st.is_focused
        && ((matches!(st.border_top_width, Length::Px(w) if w < 1.5)
            && matches!(st.border_left_width, Length::Px(w) if w < 1.5))
            || (border_width >= 1.5 && st.border_color.a == 0));
    let live_bc = if is_form_ctl {
        border_color
    } else if synth_focus {
        scale_alpha(Color::rgb(59, 130, 246), live_op)
    } else {
        scale_alpha(iov.and_then(|o| o.border_color).unwrap_or(st.border_color), live_op)
    };
    let rad = iov.and_then(|o| o.border_radius).unwrap_or(border_radius);
    if live_bg.a > 0 && r.width > 0.0 && r.height > 0.0 {
        cmds.push(DisplayCommand::SolidRect { rect: r, color: live_bg, border_radius: rad });
    }
    if border_width > 0.0 && live_bc.a > 0 {
        cmds.push(DisplayCommand::Border { rect: r, width: border_width, color: live_bc });
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_inline_text_frag(
    styles: &[ComputedStyle],
    motion_overrides: Option<&HashMap<NodeId, NodeMotionOverride>>,
    node_id: NodeId,
    rect: Rect,
    text: &str,
    color: Color,
    font_size: f32,
    bold: bool,
    underline: bool,
    line_through: bool,
    cur_dx: f32,
    child_dy: f32,
    is_form_ctl: bool,
    child_color_ov: Option<Color>,
    cmds: &mut Vec<DisplayCommand>,
) {
    let tstyle = &styles[node_id.0];
    if tstyle.visibility != Visibility::Visible || tstyle.clip_empty || text.is_empty() {
        return;
    }
    let tov = motion_overrides.and_then(|m| m.get(&node_id));
    let live_op = tov.and_then(|o| o.opacity).unwrap_or(tstyle.inline_opacity);
    if live_op <= 0.001 {
        return;
    }
    let col = if is_form_ctl {
        scale_alpha(color, live_op)
    } else if motion_overrides.is_none() && live_op >= 0.999 {
        child_color_ov.unwrap_or(tstyle.color)
    } else {
        let base_col = tov.and_then(|o| o.color).or(child_color_ov).unwrap_or(tstyle.color);
        scale_alpha(base_col, live_op)
    };
    if col.a == 0 {
        return;
    }
    let r = shift_rect(rect, cur_dx, child_dy);
    let ul = if is_form_ctl { underline } else { tstyle.text_decoration == TextDecoration::Underline };
    let lt = if is_form_ctl { line_through } else { tstyle.text_decoration == TextDecoration::LineThrough };
    if let Some(ref fam) = tstyle.font_family {
        cmds.push(DisplayCommand::PushFontFamily { family: Arc::clone(fam) });
    }
    cmds.push(DisplayCommand::Text { rect: r, text: text.to_owned(), color: col, font_size, bold });
    if tstyle.font_family.is_some() {
        cmds.push(DisplayCommand::PopFontFamily);
    }
    if ul {
        cmds.push(DisplayCommand::SolidRect { rect: Rect::new(r.x, r.y + font_size + 1.0, r.width, 1.0), color: col, border_radius: 0.0 });
    }
    if lt {
        cmds.push(DisplayCommand::SolidRect { rect: Rect::new(r.x, r.y + font_size * 0.55, r.width, 1.0), color: col, border_radius: 0.0 });
    }
}

/// Returns `true` if any non-fixed descendant inside `lb` explicitly overrides `visibility: visible`.
pub(super) fn subtree_has_visible_descendant(lb: &LayoutBox, styles: &[ComputedStyle]) -> bool {
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::Text { node_id, .. } | InlineFragment::BoxBg { node_id, .. } => {
                if styles[node_id.0].visibility == Visibility::Visible {
                    return true;
                }
            }
            InlineFragment::InlineBox(ib)
                if !ib.is_fixed
                    && (ib.node_id.is_some_and(|id| styles[id.0].visibility == Visibility::Visible)
                        || subtree_has_visible_descendant(ib, styles)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    for child in &lb.children {
        if child.is_fixed {
            continue;
        }
        if child.node_id.is_some_and(|id| styles[id.0].visibility == Visibility::Visible)
            || subtree_has_visible_descendant(child, styles)
        {
            return true;
        }
    }
    false
}

/// Returns `true` when an `overflow: hidden` (or `clip`) box is collapsed to zero size,
/// has `max-height: 0`, or matches the `.sr-only` / `.visually-hidden` (`<= 1.5px x 1.5px`)
/// pattern so its descendants never leak into the DisplayList.
#[inline]
pub(super) fn is_collapsed_overflow_clip(
    st: &ComputedStyle,
    box_rect: Rect,
    pad_rect: Rect,
) -> bool {
    if st.overflow != Overflow::Hidden {
        return false;
    }
    if pad_rect.height <= 0.5 || pad_rect.width <= 0.5 {
        return true;
    }
    if box_rect.width <= 1.5 && box_rect.height <= 1.5 {
        return true;
    }
    matches!(
        st.max_height,
        Some(
            Length::Px(v)
                | Length::Em(v)
                | Length::Rem(v)
                | Length::Percent(v)
                | Length::Vh(v)
                | Length::Vw(v)
        ) if v <= 0.5
    )
}
