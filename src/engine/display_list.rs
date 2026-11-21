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
    paint_box(root, styles, 0.0, scroll_offsets, false, &mut cmds);

    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        cmds.push(DisplayCommand::PushFixed);
        for (_, _, fbox) in fixed {
            paint_box(fbox, styles, 0.0, scroll_offsets, true, &mut cmds);
        }
        cmds.push(DisplayCommand::PopFixed);
    }

    cmds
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

fn paint_box(
    lb: &LayoutBox,
    styles: &[ComputedStyle],
    scroll_y: f32,
    scroll_offsets: &HashMap<NodeId, f32>,
    allow_fixed: bool,
    cmds: &mut Vec<DisplayCommand>,
) {
    if lb.is_fixed && !allow_fixed {
        return;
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

    for frag in &lb.inline_items {
        match frag {
            InlineFragment::BoxBg {
                rect,
                bg_color,
                border_color,
                border_width,
                border_radius,
                ..
            } => {
                if visible {
                    let r = shift_rect_y(*rect, -child_scroll);
                    if bg_color.a > 0 && r.width > 0.0 && r.height > 0.0 {
                        cmds.push(DisplayCommand::SolidRect {
                            rect: r,
                            color: *bg_color,
                            border_radius: *border_radius,
                        });
                    }
                    if *border_width > 0.0 && border_color.a > 0 {
                        cmds.push(DisplayCommand::Border {
                            rect: r,
                            width: *border_width,
                            color: *border_color,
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
                let text_vis = styles[node_id.0].visibility == Visibility::Visible;
                if text_vis && !text.is_empty() {
                    let text_op = styles[node_id.0].inline_opacity;
                    let col = scale_alpha(*color, text_op);
                    if col.a > 0 {
                        let r = shift_rect_y(*rect, -child_scroll);
                        cmds.push(DisplayCommand::Text {
                            rect: r,
                            text: text.clone(),
                            color: col,
                            font_size: *font_size,
                            bold: *bold,
                        });
                        if *underline {
                            cmds.push(DisplayCommand::SolidRect {
                                rect: Rect::new(r.x, r.y + font_size + 1.0, r.width, 1.0),
                                color: col,
                                border_radius: 0.0,
                            });
                        }
                        if *line_through {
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
                paint_box(ib, styles, child_scroll, scroll_offsets, allow_fixed, cmds);
            }
            InlineFragment::Vector(vcmd) => {
                if visible {
                    push_vector_cmd_shifted(vcmd, -child_scroll, 1.0, cmds);
                }
            }
        }
    }

    for idx in ordered_child_indices(&lb.children, styles) {
        paint_box(
            &lb.children[idx],
            styles,
            child_scroll,
            scroll_offsets,
            allow_fixed,
            cmds,
        );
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
mod tests {
    use super::*;
    use crate::engine::css::parse_stylesheet;
    use crate::engine::html::parse_html;
    use crate::engine::layout::layout_document;
    use crate::engine::style::resolve_styles;

    #[test]
    fn emits_clip_border_solid_and_text_commands() {
        let html = r#"
        <html>
          <style>
            .card { background: #ffffff; border: 2px solid #cbd5e1; border-radius: 8px; overflow: hidden; padding: 12px; }
            .accent { border-left: 4px solid #3b82f6; padding-left: 8px; }
          </style>
          <body>
            <div class="card">
              <div class="accent"><a href="twfwb://bench">Benchmark</a></div>
            </div>
          </body>
        </html>"#;
        let dom = parse_html(html);
        let sheet = parse_stylesheet(&dom.extract_styles());
        let styles = resolve_styles(&dom, &sheet);
        let layout = layout_document(&dom, &styles, 800.0, 600.0);
        let cmds = build_display_list(&layout.root, &styles);

        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::Border { .. })));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::PushRoundedClip { border_radius, .. } if *border_radius > 5.5
        )));
        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PopClip)));
        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "Benchmark")));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::SolidRect { rect, color, .. }
                if (rect.width - 4.0).abs() < 0.01 && *color == Color::rgb(0x3b, 0x82, 0xf6)
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::SolidRect { rect, .. } if (rect.height - 1.0).abs() < 0.01
        )));
    }

    #[test]
    fn emits_image_fixed_layer_and_z_index_paint_order() {
        let html = r#"
        <html>
          <style>
            body { margin: 0; }
            .fixed-hdr { position: fixed; top: 0; left: 0; width: 200px; height: 30px; background: #111111; }
            .front { position: relative; z-index: 5; background: #ff0000; width: 50px; height: 50px; }
            .back { position: relative; z-index: 1; background: #00ff00; width: 50px; height: 50px; }
          </style>
          <body>
            <div class="fixed-hdr">Bar</div>
            <div class="front">Front</div>
            <div class="back">Back</div>
            <img src="twfwb://logo.png" width="48" height="48" style="border-radius: 6px;" />
          </body>
        </html>"#;
        let dom = parse_html(html);
        let sheet = parse_stylesheet(&dom.extract_styles());
        let styles = resolve_styles(&dom, &sheet);
        let layout = layout_document(&dom, &styles, 800.0, 600.0);
        let cmds = build_display_list(&layout.root, &styles);

        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::Image { src, border_radius, .. }
                if src == "twfwb://logo.png" && (*border_radius - 6.0).abs() < 0.01
        )));
        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PushFixed)));
        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PopFixed)));

        // .back (z-index: 1) must paint before .front (z-index: 5)
        let back_pos = cmds
            .iter()
            .position(|c| matches!(c, DisplayCommand::SolidRect { color, .. } if *color == Color::rgb(0, 255, 0)))
            .unwrap();
        let front_pos = cmds
            .iter()
            .position(|c| matches!(c, DisplayCommand::SolidRect { color, .. } if *color == Color::rgb(255, 0, 0)))
            .unwrap();
        assert!(back_pos < front_pos);
    }

    #[test]
    fn emits_box_shadow_linear_gradient_current_color_and_scrollbar() {
        let html = r#"
        <html>
          <style>
            body { margin: 0; }
            .card {
              color: #0ea5e9;
              box-shadow: 0 8px 16px 2px;
              background: linear-gradient(135deg, #1d4ed8, #0891b2);
              border-radius: 12px;
              width: 220px;
              height: 60px;
              overflow: auto;
            }
            .tall { height: 240px; }
          </style>
          <body>
            <div class="card"><div class="tall">ScrollMe</div></div>
          </body>
        </html>"#;
        let dom = parse_html(html);
        let sheet = parse_stylesheet(&dom.extract_styles());
        let styles = resolve_styles(&dom, &sheet);
        let layout = layout_document(&dom, &styles, 800.0, 600.0);
        let card_id = dom.find_first_tag(dom.root, "div").unwrap();

        let mut offsets = HashMap::new();
        offsets.insert(card_id, 40.0);
        let cmds = build_display_list_ex(&layout.root, &styles, &offsets);

        let shadow_idx = cmds
            .iter()
            .position(|c| {
                matches!(
                    c,
                    DisplayCommand::BoxShadow { color, blur_radius, .. }
                        if *color == Color::rgb(0x0e, 0xa5, 0xe9) && (*blur_radius - 16.0).abs() < 0.01
                )
            })
            .expect("BoxShadow must emit with currentColor fallback");
        let grad_idx = cmds
            .iter()
            .position(|c| matches!(c, DisplayCommand::LinearGradient { angle_deg, .. } if (*angle_deg - 135.0).abs() < 0.01))
            .expect("LinearGradient must emit");
        assert!(shadow_idx < grad_idx, "box-shadow must paint before background gradient");

        // Inner text shifted up by scroll offset 40px
        let cmds_zero = build_display_list(&layout.root, &styles);
        let y0 = cmds_zero
            .iter()
            .find_map(|c| match c {
                DisplayCommand::Text { rect, text, .. } if text == "ScrollMe" => Some(rect.y),
                _ => None,
            })
            .unwrap();
        let y40 = cmds
            .iter()
            .find_map(|c| match c {
                DisplayCommand::Text { rect, text, .. } if text == "ScrollMe" => Some(rect.y),
                _ => None,
            })
            .unwrap();
        assert!((y0 - y40 - 40.0).abs() < 0.1);

        // Slim scrollbar track/thumb rendered inside clip (width=4px)
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::SolidRect { rect, border_radius, .. }
                if (rect.width - 4.0).abs() < 0.01 && (*border_radius - 2.0).abs() < 0.01
        )));
    }
}
