use crate::engine::{Color, DisplayCommand, Rect};
use crate::net;

use super::{BrowserShell, CHROME_TOP_HEIGHT};

impl BrowserShell {
    /// Build the full list of `DisplayCommand`s for the current frame.
    /// Rewrites `DisplayCommand::Image { src }` to resolved URLs so GPU textures never collide across pages.
    pub fn build_frame_commands(&self) -> Vec<DisplayCommand> {
        let tab = self.active();
        let page_cmds = tab.doc.display_list();
        let mut cmds = Vec::with_capacity(page_cmds.len() + 96);

        let (cw, ch) = Self::content_dimensions(self.viewport_w, self.viewport_h);
        let content_rect = Rect::new(0.0, CHROME_TOP_HEIGHT, cw, ch);

        // 1. Page content (clipped to viewport below chrome and above status bar)
        cmds.push(DisplayCommand::SolidRect {
            rect: content_rect,
            color: Color::rgb(11, 17, 32),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::PushClip { rect: content_rect });

        let scroll_dy = CHROME_TOP_HEIGHT - tab.scroll_y;
        let fixed_dy = CHROME_TOP_HEIGHT;
        let mut fixed_depth = 0usize;

        for cmd in page_cmds {
            match cmd {
                DisplayCommand::PushFixed => {
                    fixed_depth += 1;
                    continue;
                }
                DisplayCommand::PopFixed => {
                    fixed_depth = fixed_depth.saturating_sub(1);
                    continue;
                }
                _ => {}
            }
            let dy = if fixed_depth > 0 { fixed_dy } else { scroll_dy };
            if fixed_depth > 0
                || should_emit_page_command(cmd, dy, CHROME_TOP_HEIGHT, CHROME_TOP_HEIGHT + ch)
            {
                cmds.push(offset_command(cmd, dy, &tab.url));
            }
        }

        // Drag text selection highlights
        for sel in &self.selection_rects {
            let shifted = Rect::new(sel.x, sel.y + scroll_dy, sel.width, sel.height);
            if shifted.y + shifted.height >= CHROME_TOP_HEIGHT && shifted.y <= CHROME_TOP_HEIGHT + ch
            {
                cmds.push(DisplayCommand::SolidRect {
                    rect: shifted,
                    color: Color::rgba(56, 189, 248, 85),
                    border_radius: 2.0,
                });
            }
        }

        // Ctrl+F find-in-page highlights
        for (idx, m) in self.find_matches.iter().enumerate() {
            let shifted = Rect::new(m.rect.x, m.rect.y + scroll_dy, m.rect.width, m.rect.height);
            if shifted.y + shifted.height >= CHROME_TOP_HEIGHT && shifted.y <= CHROME_TOP_HEIGHT + ch
            {
                let is_active = idx == self.find_active_idx;
                cmds.push(DisplayCommand::SolidRect {
                    rect: shifted,
                    color: if is_active {
                        Color::rgba(249, 115, 22, 140)
                    } else {
                        Color::rgba(250, 204, 21, 90)
                    },
                    border_radius: 2.0,
                });
            }
        }

        // Slim scrollbar thumb if document overflows viewport
        let total_h = tab.doc.content_height();
        if total_h > ch + 1.0 {
            let track_h = ch - 8.0;
            let thumb_h = ((ch / total_h) * track_h).clamp(28.0, track_h);
            let max_scroll = (total_h - ch).max(1.0);
            let thumb_y =
                CHROME_TOP_HEIGHT + 4.0 + (tab.scroll_y / max_scroll) * (track_h - thumb_h);
            cmds.push(DisplayCommand::SolidRect {
                rect: Rect::new(self.viewport_w - 8.0, thumb_y, 5.0, thumb_h),
                color: Color::rgba(148, 163, 184, 150),
                border_radius: 2.5,
            });
        }
        cmds.push(DisplayCommand::PopClip);

        // 2. Top browser chrome (Tab bar + Nav/Address bar + Bookmark star)
        self.append_chrome_commands(&mut cmds);

        // 3. Optional floating Ctrl+F Find Bar
        if self.find_bar_open {
            self.append_find_bar_commands(&mut cmds);
        }

        // 4. Bottom Microsecond Perf HUD & Hover Status Bar
        self.append_status_hud(&mut cmds);

        cmds
    }
}

fn should_emit_page_command(cmd: &DisplayCommand, dy: f32, clip_top: f32, clip_bottom: f32) -> bool {
    match cmd {
        DisplayCommand::SolidRect { rect, .. }
        | DisplayCommand::Border { rect, .. }
        | DisplayCommand::Text { rect, .. }
        | DisplayCommand::Image { rect, .. }
        | DisplayCommand::LinearGradient { rect, .. } => {
            let top = rect.y + dy;
            let bottom = top + rect.height;
            bottom >= clip_top - 4.0 && top <= clip_bottom + 4.0
        }
        DisplayCommand::BoxShadow {
            rect,
            offset_y,
            blur_radius,
            spread_radius,
            ..
        } => {
            let pad = blur_radius.max(0.0) * 1.5 + spread_radius.max(0.0) + 4.0;
            let top = rect.y + offset_y + dy - pad;
            let bottom = rect.y + offset_y + rect.height + dy + pad;
            bottom >= clip_top && top <= clip_bottom
        }
        DisplayCommand::Circle {
            cy,
            ry,
            stroke_width,
            ..
        } => {
            let pad = ry + stroke_width * 0.5 + 4.0;
            let center_y = cy + dy;
            center_y + pad >= clip_top && center_y - pad <= clip_bottom
        }
        DisplayCommand::Line {
            y1, y2, width, ..
        } => {
            let pad = width * 0.5 + 4.0;
            let top = y1.min(*y2) + dy - pad;
            let bottom = y1.max(*y2) + dy + pad;
            bottom >= clip_top && top <= clip_bottom
        }
        DisplayCommand::PushClip { .. }
        | DisplayCommand::PopClip
        | DisplayCommand::PushFixed
        | DisplayCommand::PopFixed => true,
    }
}

fn offset_command(cmd: &DisplayCommand, dy: f32, page_url: &str) -> DisplayCommand {
    match cmd {
        DisplayCommand::SolidRect {
            rect,
            color,
            border_radius,
        } => DisplayCommand::SolidRect {
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
            color: *color,
            border_radius: *border_radius,
        },
        DisplayCommand::Border { rect, width, color } => DisplayCommand::Border {
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
            width: *width,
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
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
            offset_x: *offset_x,
            offset_y: *offset_y,
            blur_radius: *blur_radius,
            spread_radius: *spread_radius,
            border_radius: *border_radius,
            color: *color,
        },
        DisplayCommand::LinearGradient {
            rect,
            angle_deg,
            start_color,
            end_color,
            border_radius,
        } => DisplayCommand::LinearGradient {
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
            angle_deg: *angle_deg,
            start_color: *start_color,
            end_color: *end_color,
            border_radius: *border_radius,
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
            cx: *cx,
            cy: cy + dy,
            rx: *rx,
            ry: *ry,
            fill: *fill,
            stroke: *stroke,
            stroke_width: *stroke_width,
        },
        DisplayCommand::Line {
            x1,
            y1,
            x2,
            y2,
            color,
            width,
        } => DisplayCommand::Line {
            x1: *x1,
            y1: y1 + dy,
            x2: *x2,
            y2: y2 + dy,
            color: *color,
            width: *width,
        },
        DisplayCommand::Text {
            rect,
            text,
            color,
            font_size,
            bold,
        } => DisplayCommand::Text {
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
            text: text.clone(),
            color: *color,
            font_size: *font_size,
            bold: *bold,
        },
        DisplayCommand::Image {
            rect,
            src,
            border_radius,
        } => DisplayCommand::Image {
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
            src: net::resolve_url(page_url, src),
            border_radius: *border_radius,
        },
        DisplayCommand::PushClip { rect } => DisplayCommand::PushClip {
            rect: Rect::new(rect.x, rect.y + dy, rect.width, rect.height),
        },
        DisplayCommand::PopClip => DisplayCommand::PopClip,
        DisplayCommand::PushFixed => DisplayCommand::PushFixed,
        DisplayCommand::PopFixed => DisplayCommand::PopFixed,
    }
}
