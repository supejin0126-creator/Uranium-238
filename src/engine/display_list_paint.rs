use crate::engine::css::Length;
use crate::engine::layout::EdgeOffsets;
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
        Length::Calc(c) => c.eval(rect.width.min(rect.height), 1280.0, 800.0).max(0.0),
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
