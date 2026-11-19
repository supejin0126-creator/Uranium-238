use crate::engine::css::{Length, Overflow, Visibility};
use crate::engine::layout::{
    collect_fixed_boxes, ordered_child_indices, BoxType, InlineFragment, LayoutBox,
};
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DisplayCommand, Rect};

/// Generates a flat, paint-ordered [`DisplayCommand`] list from a laid-out tree.
pub fn build_display_list(root: &LayoutBox, styles: &[ComputedStyle]) -> Vec<DisplayCommand> {
    let mut cmds = Vec::with_capacity(128);
    paint_box(root, styles, false, &mut cmds);

    let mut fixed = Vec::new();
    collect_fixed_boxes(root, &mut fixed);
    if !fixed.is_empty() {
        fixed.sort_by_key(|&(z, ord, _)| (z, ord));
        cmds.push(DisplayCommand::PushFixed);
        for (_, _, fbox) in fixed {
            paint_box(fbox, styles, true, &mut cmds);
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
        _ => 0.0,
    }
}

fn paint_box(
    lb: &LayoutBox,
    styles: &[ComputedStyle],
    allow_fixed: bool,
    cmds: &mut Vec<DisplayCommand>,
) {
    if lb.is_fixed && !allow_fixed {
        return;
    }

    let style = lb.node_id.map(|id| &styles[id.0]);
    let visible = style.map(|s| s.visibility == Visibility::Visible).unwrap_or(true);
    let opacity = style.map(|s| s.effective_opacity).unwrap_or(1.0);
    let overflow_clip = lb.box_type == BoxType::FormControl
        || style
            .map(|s| matches!(s.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto))
            .unwrap_or(false);

    if visible {
        if let Some(st) = style {
            let radius = resolve_radius(st, lb.rect);
            let bg = scale_alpha(st.background_color, opacity);
            if bg.a > 0 && lb.rect.width > 0.0 && lb.rect.height > 0.0 {
                cmds.push(DisplayCommand::SolidRect {
                    rect: lb.rect,
                    color: bg,
                    border_radius: radius,
                });
            }

            if lb.box_type == BoxType::Image {
                if let Some(ref src) = lb.image_src {
                    if !src.is_empty() && lb.content_rect.width > 0.0 && lb.content_rect.height > 0.0
                    {
                        cmds.push(DisplayCommand::Image {
                            rect: lb.content_rect,
                            src: src.clone(),
                            border_radius: radius,
                        });
                    }
                }
            }

            paint_borders(lb, scale_alpha(st.border_color, opacity), cmds);
        }
    }

    if overflow_clip {
        cmds.push(DisplayCommand::PushClip {
            rect: lb.padding_rect,
        });
    }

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
                    if bg_color.a > 0 && rect.width > 0.0 && rect.height > 0.0 {
                        cmds.push(DisplayCommand::SolidRect {
                            rect: *rect,
                            color: *bg_color,
                            border_radius: *border_radius,
                        });
                    }
                    if *border_width > 0.0 && border_color.a > 0 {
                        cmds.push(DisplayCommand::Border {
                            rect: *rect,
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
                    let text_op = styles[node_id.0].effective_opacity;
                    let col = scale_alpha(*color, text_op);
                    if col.a > 0 {
                        cmds.push(DisplayCommand::Text {
                            rect: *rect,
                            text: text.clone(),
                            color: col,
                            font_size: *font_size,
                            bold: *bold,
                        });
                        if *underline {
                            cmds.push(DisplayCommand::SolidRect {
                                rect: Rect::new(
                                    rect.x,
                                    rect.y + font_size + 1.0,
                                    rect.width,
                                    1.0,
                                ),
                                color: col,
                                border_radius: 0.0,
                            });
                        }
                        if *line_through {
                            cmds.push(DisplayCommand::SolidRect {
                                rect: Rect::new(
                                    rect.x,
                                    rect.y + font_size * 0.55,
                                    rect.width,
                                    1.0,
                                ),
                                color: col,
                                border_radius: 0.0,
                            });
                        }
                    }
                }
            }
            InlineFragment::InlineBox(ib) => {
                paint_box(ib, styles, allow_fixed, cmds);
            }
        }
    }

    for idx in ordered_child_indices(&lb.children, styles) {
        paint_box(&lb.children[idx], styles, allow_fixed, cmds);
    }

    if overflow_clip {
        cmds.push(DisplayCommand::PopClip);
    }
}

fn paint_borders(lb: &LayoutBox, color: Color, cmds: &mut Vec<DisplayCommand>) {
    if color.a == 0 || lb.rect.width <= 0.0 || lb.rect.height <= 0.0 {
        return;
    }
    let b = lb.border;
    if b.top <= 0.0 && b.right <= 0.0 && b.bottom <= 0.0 && b.left <= 0.0 {
        return;
    }
    if (b.top - b.right).abs() < 0.01
        && (b.top - b.bottom).abs() < 0.01
        && (b.top - b.left).abs() < 0.01
        && b.top > 0.0
    {
        cmds.push(DisplayCommand::Border {
            rect: lb.rect,
            width: b.top,
            color,
        });
        return;
    }
    if b.top > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(lb.rect.x, lb.rect.y, lb.rect.width, b.top),
            color,
            border_radius: 0.0,
        });
    }
    if b.bottom > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(
                lb.rect.x,
                lb.rect.y + lb.rect.height - b.bottom,
                lb.rect.width,
                b.bottom,
            ),
            color,
            border_radius: 0.0,
        });
    }
    if b.left > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(lb.rect.x, lb.rect.y, b.left, lb.rect.height),
            color,
            border_radius: 0.0,
        });
    }
    if b.right > 0.0 {
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(
                lb.rect.x + lb.rect.width - b.right,
                lb.rect.y,
                b.right,
                lb.rect.height,
            ),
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
        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::PushClip { .. })));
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
}
