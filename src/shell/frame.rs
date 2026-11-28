use crate::engine::{Color, DisplayCommand, Rect};
use crate::net;

use super::{BrowserShell, MAX_ZOOM, MIN_ZOOM};

impl BrowserShell {
    /// Build the full list of `DisplayCommand`s for the current frame.
    /// Rewrites `DisplayCommand::Image { src }` to resolved URLs so GPU textures never collide across pages.
    pub fn build_frame_commands(&self) -> Vec<DisplayCommand> {
        let tab = self.active();
        let content_rect = self.page_viewport_rect();
        let z = tab.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let page_cmds = tab.doc.display_list_for_viewport(
            tab.scroll_y,
            content_rect.width / z,
            content_rect.height / z,
        );
        let mut cmds = Vec::with_capacity(page_cmds.len() + 128);

        // 1. Page content (clipped to viewport left of DevTools, below chrome, above status bar)
        cmds.push(DisplayCommand::SolidRect {
            rect: content_rect,
            color: Color::rgb(11, 17, 32),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::PushClip { rect: content_rect });

        let flow_offset_y = -tab.scroll_y;
        let base_url = tab.effective_base_url();
        let mut fixed_depth = 0usize;
        let mut transform_depth = 0usize;

        for cmd in &page_cmds {
            match cmd {
                DisplayCommand::PushFixed => {
                    fixed_depth += 1;
                    continue;
                }
                DisplayCommand::PopFixed => {
                    fixed_depth = fixed_depth.saturating_sub(1);
                    continue;
                }
                DisplayCommand::PushTransform { .. } => {
                    transform_depth += 1;
                    let dy = if fixed_depth > 0 { 0.0 } else { flow_offset_y };
                    cmds.push(transform_command(cmd, content_rect, dy, z, base_url));
                    continue;
                }
                DisplayCommand::PopTransform => {
                    transform_depth = transform_depth.saturating_sub(1);
                    cmds.push(DisplayCommand::PopTransform);
                    continue;
                }
                _ => {}
            }
            let dy = if fixed_depth > 0 { 0.0 } else { flow_offset_y };
            if fixed_depth > 0
                || transform_depth > 0
                || should_emit_page_command(cmd, content_rect, dy, z)
            {
                cmds.push(transform_command(cmd, content_rect, dy, z, base_url));
            }
        }

        // Drag text selection highlights
        for sel in &self.selection_rects {
            let shifted = map_rect(*sel, content_rect, flow_offset_y, z);
            if shifted.y + shifted.height >= content_rect.y
                && shifted.y <= content_rect.y + content_rect.height
            {
                cmds.push(DisplayCommand::SolidRect {
                    rect: shifted,
                    color: Color::rgba(56, 189, 248, 85),
                    border_radius: 2.0 * z,
                });
            }
        }

        // Ctrl+F find-in-page highlights
        for (idx, m) in self.find_matches.iter().enumerate() {
            let shifted = map_rect(m.rect, content_rect, flow_offset_y, z);
            if shifted.y + shifted.height >= content_rect.y
                && shifted.y <= content_rect.y + content_rect.height
            {
                let is_active = idx == self.find_active_idx;
                cmds.push(DisplayCommand::SolidRect {
                    rect: shifted,
                    color: if is_active {
                        Color::rgba(249, 115, 22, 140)
                    } else {
                        Color::rgba(250, 204, 21, 90)
                    },
                    border_radius: 2.0 * z,
                });
            }
        }

        // Slim scrollbar thumb if document overflows page viewport
        let total_h_px = tab.doc.content_height() * z;
        let ch_px = content_rect.height;
        if total_h_px > ch_px + 1.0 {
            let track_h = ch_px - 8.0;
            let thumb_h = ((ch_px / total_h_px) * track_h).clamp(28.0, track_h);
            let max_scroll_px = (total_h_px - ch_px).max(1.0);
            let thumb_y =
                content_rect.y + 4.0 + ((tab.scroll_y * z) / max_scroll_px) * (track_h - thumb_h);
            cmds.push(DisplayCommand::SolidRect {
                rect: Rect::new(
                    content_rect.x + content_rect.width - 8.0,
                    thumb_y,
                    5.0,
                    thumb_h,
                ),
                color: Color::rgba(148, 163, 184, 150),
                border_radius: 2.5,
            });
        }
        cmds.push(DisplayCommand::PopClip);

        // 2. DevTools Element box-model overlay on the page viewport + docked panel
        self.append_devtools_highlight(&mut cmds);
        self.append_devtools_panel(&mut cmds);

        // 3. Top browser chrome (Tab bar + Nav/Address bar + Zoom + Bookmark + Dev)
        self.append_chrome_commands(&mut cmds);
        self.append_bookmarks_bar_commands(&mut cmds);

        // 4. Optional floating Ctrl+F Find Bar
        if self.find_bar_open {
            self.append_find_bar_commands(&mut cmds);
        }

        // 5. Bottom Microsecond Perf HUD & Hover Status Bar + HUD Toast
        self.append_status_hud(&mut cmds);
        self.append_toast_commands(&mut cmds);

        // 6. Floating Omnibox Autocomplete & right-click Context Menu overlays
        self.append_autocomplete_commands(&mut cmds);
        self.append_context_menu_commands(&mut cmds);

        cmds
    }
}

fn map_rect(r: Rect, origin: Rect, doc_dy: f32, z: f32) -> Rect {
    Rect::new(
        origin.x + r.x * z,
        origin.y + (r.y + doc_dy) * z,
        r.width * z,
        r.height * z,
    )
}

fn should_emit_page_command(cmd: &DisplayCommand, pv: Rect, doc_dy: f32, z: f32) -> bool {
    let clip_top = pv.y;
    let clip_bottom = pv.y + pv.height;
    match cmd {
        DisplayCommand::SolidRect { rect, .. }
        | DisplayCommand::Border { rect, .. }
        | DisplayCommand::Text { rect, .. }
        | DisplayCommand::Image { rect, .. }
        | DisplayCommand::LinearGradient { rect, .. } => {
            let top = pv.y + (rect.y + doc_dy) * z;
            let bottom = top + rect.height * z;
            bottom >= clip_top - 4.0 && top <= clip_bottom + 4.0
        }
        DisplayCommand::BoxShadow {
            rect,
            offset_y,
            blur_radius,
            spread_radius,
            ..
        } => {
            let pad = (blur_radius.max(0.0) * 1.5 + spread_radius.max(0.0)) * z + 4.0;
            let top = pv.y + (rect.y + offset_y + doc_dy) * z - pad;
            let bottom = top + rect.height * z + pad * 2.0;
            bottom >= clip_top && top <= clip_bottom
        }
        DisplayCommand::Circle {
            cy,
            ry,
            stroke_width,
            ..
        } => {
            let pad = (ry + stroke_width * 0.5) * z + 4.0;
            let center_y = pv.y + (cy + doc_dy) * z;
            center_y + pad >= clip_top && center_y - pad <= clip_bottom
        }
        DisplayCommand::Line {
            y1, y2, width, ..
        } => {
            let pad = width * 0.5 * z + 4.0;
            let top = pv.y + (y1.min(*y2) + doc_dy) * z - pad;
            let bottom = pv.y + (y1.max(*y2) + doc_dy) * z + pad;
            bottom >= clip_top && top <= clip_bottom
        }
        DisplayCommand::PushClip { .. }
        | DisplayCommand::PushRoundedClip { .. }
        | DisplayCommand::PopClip
        | DisplayCommand::PushOpacity { .. }
        | DisplayCommand::PopOpacity
        | DisplayCommand::PushTransform { .. }
        | DisplayCommand::PopTransform
        | DisplayCommand::PushFontFamily { .. }
        | DisplayCommand::PopFontFamily
        | DisplayCommand::PushFixed
        | DisplayCommand::PopFixed => true,
    }
}

fn transform_command(
    cmd: &DisplayCommand,
    pv: Rect,
    doc_dy: f32,
    z: f32,
    page_url: &str,
) -> DisplayCommand {
    match cmd {
        DisplayCommand::SolidRect {
            rect,
            color,
            border_radius,
        } => DisplayCommand::SolidRect {
            rect: map_rect(*rect, pv, doc_dy, z),
            color: *color,
            border_radius: *border_radius * z,
        },
        DisplayCommand::Border { rect, width, color } => DisplayCommand::Border {
            rect: map_rect(*rect, pv, doc_dy, z),
            width: *width * z,
            color: *color,
        },
        DisplayCommand::BoxShadow {
            rect,
            offset_x,
            offset_y,
            blur_radius,
            spread_radius,
            border_radius,
            color,
        } => DisplayCommand::BoxShadow {
            rect: map_rect(*rect, pv, doc_dy, z),
            offset_x: *offset_x * z,
            offset_y: *offset_y * z,
            blur_radius: *blur_radius * z,
            spread_radius: *spread_radius * z,
            border_radius: *border_radius * z,
            color: *color,
        },
        DisplayCommand::LinearGradient {
            rect,
            angle_deg,
            start_color,
            end_color,
            border_radius,
        } => DisplayCommand::LinearGradient {
            rect: map_rect(*rect, pv, doc_dy, z),
            angle_deg: *angle_deg,
            start_color: *start_color,
            end_color: *end_color,
            border_radius: *border_radius * z,
        },
        DisplayCommand::Circle {
            cx,
            cy,
            rx,
            ry,
            fill,
            stroke,
            stroke_width,
        } => DisplayCommand::Circle {
            cx: pv.x + *cx * z,
            cy: pv.y + (cy + doc_dy) * z,
            rx: *rx * z,
            ry: *ry * z,
            fill: *fill,
            stroke: *stroke,
            stroke_width: *stroke_width * z,
        },
        DisplayCommand::Line {
            x1,
            y1,
            x2,
            y2,
            color,
            width,
        } => DisplayCommand::Line {
            x1: pv.x + *x1 * z,
            y1: pv.y + (y1 + doc_dy) * z,
            x2: pv.x + *x2 * z,
            y2: pv.y + (y2 + doc_dy) * z,
            color: *color,
            width: *width * z,
        },
        DisplayCommand::Text {
            rect,
            text,
            color,
            font_size,
            bold,
        } => DisplayCommand::Text {
            rect: map_rect(*rect, pv, doc_dy, z),
            text: text.clone(),
            color: *color,
            font_size: *font_size * z,
            bold: *bold,
        },
        DisplayCommand::Image {
            rect,
            src,
            border_radius,
        } => DisplayCommand::Image {
            rect: map_rect(*rect, pv, doc_dy, z),
            src: net::resolve_url(page_url, src),
            border_radius: *border_radius * z,
        },
        DisplayCommand::PushClip { rect } => DisplayCommand::PushClip {
            rect: map_rect(*rect, pv, doc_dy, z),
        },
        DisplayCommand::PushRoundedClip {
            rect,
            border_radius,
        } => DisplayCommand::PushRoundedClip {
            rect: map_rect(*rect, pv, doc_dy, z),
            border_radius: *border_radius * z,
        },
        DisplayCommand::PopClip => DisplayCommand::PopClip,
        DisplayCommand::PushOpacity { opacity } => DisplayCommand::PushOpacity {
            opacity: *opacity,
        },
        DisplayCommand::PopOpacity => DisplayCommand::PopOpacity,
        DisplayCommand::PushFixed => DisplayCommand::PushFixed,
        DisplayCommand::PopFixed => DisplayCommand::PopFixed,
        DisplayCommand::PushTransform { matrix } => {
            let [a, b, c, d, tx, ty] = *matrix;
            let oy = pv.y + doc_dy * z;
            DisplayCommand::PushTransform {
                matrix: [
                    a,
                    b,
                    c,
                    d,
                    pv.x + tx * z - a * pv.x - b * oy,
                    pv.y + (ty + doc_dy) * z - c * pv.x - d * oy,
                ],
            }
        }
        DisplayCommand::PopTransform => DisplayCommand::PopTransform,
        DisplayCommand::PushFontFamily { family } => DisplayCommand::PushFontFamily {
            family: std::sync::Arc::clone(family),
        },
        DisplayCommand::PopFontFamily => DisplayCommand::PopFontFamily,
    }
}
