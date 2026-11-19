use crate::engine::{Color, DisplayCommand, Rect};
use crate::net;

use super::{
    BrowserShell, CHROME_TOP_HEIGHT, NAV_BAR_HEIGHT, STATUS_BAR_HEIGHT, TAB_BAR_HEIGHT,
};

pub(super) struct ChromeLayout {
    pub(super) tab_rects: Vec<Rect>,
    pub(super) tab_close_rects: Vec<Rect>,
    pub(super) new_tab_rect: Rect,
    pub(super) back_rect: Rect,
    pub(super) fwd_rect: Rect,
    pub(super) reload_rect: Rect,
    pub(super) address_rect: Rect,
    pub(super) bookmark_rect: Rect,
    pub(super) go_rect: Rect,
}

pub(super) struct FindBarLayout {
    pub(super) panel_rect: Rect,
    pub(super) input_rect: Rect,
    pub(super) count_rect: Rect,
    pub(super) prev_rect: Rect,
    pub(super) next_rect: Rect,
    pub(super) close_rect: Rect,
}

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

    pub(super) fn compute_chrome_layout(&self) -> ChromeLayout {
        let tab_count = self.tabs.len().max(1);
        let avail_tab_w = (self.viewport_w - 46.0).max(80.0);
        let tab_w = (avail_tab_w / tab_count as f32).clamp(72.0, 200.0);

        let mut tab_rects = Vec::with_capacity(tab_count);
        let mut tab_close_rects = Vec::with_capacity(tab_count);
        for i in 0..tab_count {
            let x = 6.0 + i as f32 * (tab_w + 4.0);
            let r = Rect::new(x, 5.0, tab_w, TAB_BAR_HEIGHT - 6.0);
            let close_r = Rect::new(r.x + r.width - 22.0, r.y + 4.0, 18.0, r.height - 8.0);
            tab_rects.push(r);
            tab_close_rects.push(close_r);
        }
        let new_tab_x = 6.0 + tab_count as f32 * (tab_w + 4.0);
        let new_tab_rect = Rect::new(
            new_tab_x.min(self.viewport_w - 34.0),
            6.0,
            28.0,
            TAB_BAR_HEIGHT - 10.0,
        );

        let nav_y = TAB_BAR_HEIGHT + 6.0;
        let btn_h = NAV_BAR_HEIGHT - 12.0;
        let back_rect = Rect::new(8.0, nav_y, 32.0, btn_h);
        let fwd_rect = Rect::new(44.0, nav_y, 32.0, btn_h);
        let reload_rect = Rect::new(80.0, nav_y, 34.0, btn_h);

        let go_w = 46.0;
        let go_rect = Rect::new(self.viewport_w - go_w - 8.0, nav_y, go_w, btn_h);
        let bm_w = 32.0;
        let bookmark_rect = Rect::new(go_rect.x - bm_w - 6.0, nav_y, bm_w, btn_h);
        let addr_x = 122.0;
        let addr_w = (bookmark_rect.x - addr_x - 6.0).max(80.0);
        let address_rect = Rect::new(addr_x, nav_y, addr_w, btn_h);

        ChromeLayout {
            tab_rects,
            tab_close_rects,
            new_tab_rect,
            back_rect,
            fwd_rect,
            reload_rect,
            address_rect,
            bookmark_rect,
            go_rect,
        }
    }

    pub(super) fn find_bar_rect(&self) -> Rect {
        let w = 360.0f32.min((self.viewport_w - 24.0).max(220.0));
        Rect::new(self.viewport_w - w - 14.0, CHROME_TOP_HEIGHT + 8.0, w, 36.0)
    }

    pub(super) fn find_bar_layout(&self) -> FindBarLayout {
        let r = self.find_bar_rect();
        let close_rect = Rect::new(r.x + r.width - 30.0, r.y + 5.0, 24.0, 26.0);
        let next_rect = Rect::new(close_rect.x - 28.0, r.y + 5.0, 24.0, 26.0);
        let prev_rect = Rect::new(next_rect.x - 28.0, r.y + 5.0, 24.0, 26.0);
        let count_w = 56.0;
        let input_w = (prev_rect.x - r.x - count_w - 14.0).max(80.0);
        let input_rect = Rect::new(r.x + 8.0, r.y + 5.0, input_w, 26.0);
        let count_rect = Rect::new(input_rect.x + input_rect.width + 6.0, r.y + 8.0, count_w, 20.0);
        FindBarLayout {
            panel_rect: r,
            input_rect,
            count_rect,
            prev_rect,
            next_rect,
            close_rect,
        }
    }

    fn append_find_bar_commands(&self, cmds: &mut Vec<DisplayCommand>) {
        let fb = self.find_bar_layout();
        cmds.push(DisplayCommand::SolidRect {
            rect: fb.panel_rect,
            color: Color::rgb(30, 41, 59),
            border_radius: 8.0,
        });
        cmds.push(DisplayCommand::Border {
            rect: fb.panel_rect,
            width: 1.0,
            color: Color::rgb(56, 189, 248),
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: fb.input_rect,
            color: Color::rgb(15, 23, 42),
            border_radius: 5.0,
        });
        cmds.push(DisplayCommand::PushClip { rect: fb.input_rect });
        let label = if self.find_query.is_empty() && !self.find_focused {
            "찾기 (Ctrl+F)...".to_string()
        } else if self.find_focused {
            format!("{}|", self.find_query)
        } else {
            self.find_query.clone()
        };
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                fb.input_rect.x + 6.0,
                fb.input_rect.y + 4.0,
                fb.input_rect.width - 12.0,
                18.0,
            ),
            text: label,
            color: Color::rgb(241, 245, 249),
            font_size: 12.5,
            bold: false,
        });
        cmds.push(DisplayCommand::PopClip);

        let count_label = if self.find_matches.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", self.find_active_idx + 1, self.find_matches.len())
        };
        cmds.push(DisplayCommand::Text {
            rect: fb.count_rect,
            text: count_label,
            color: Color::rgb(148, 163, 184),
            font_size: 11.5,
            bold: false,
        });

        draw_small_button(cmds, fb.prev_rect, "<");
        draw_small_button(cmds, fb.next_rect, ">");
        draw_small_button(cmds, fb.close_rect, "x");
    }

    fn append_chrome_commands(&self, cmds: &mut Vec<DisplayCommand>) {
        let layout = self.compute_chrome_layout();

        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(0.0, 0.0, self.viewport_w, TAB_BAR_HEIGHT),
            color: Color::rgb(15, 23, 42),
            border_radius: 0.0,
        });

        for (idx, tab) in self.tabs.iter().enumerate() {
            let rect = layout.tab_rects[idx];
            let is_active = idx == self.active_tab;
            cmds.push(DisplayCommand::SolidRect {
                rect,
                color: if is_active {
                    Color::rgb(30, 41, 59)
                } else {
                    Color::rgb(20, 29, 47)
                },
                border_radius: 6.0,
            });
            if is_active {
                cmds.push(DisplayCommand::Border {
                    rect,
                    width: 1.0,
                    color: Color::rgb(59, 130, 246),
                });
            }

            cmds.push(DisplayCommand::PushClip {
                rect: Rect::new(rect.x + 8.0, rect.y, (rect.width - 30.0).max(4.0), rect.height),
            });
            let prefix = if tab.is_loading { "⏳ " } else { "" };
            let label = truncate_chars(&format!("{prefix}{}", tab.title), 22);
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(rect.x + 8.0, rect.y + 6.0, rect.width - 30.0, 18.0),
                text: label,
                color: if is_active {
                    Color::rgb(248, 250, 252)
                } else {
                    Color::rgb(148, 163, 184)
                },
                font_size: 12.5,
                bold: is_active,
            });
            cmds.push(DisplayCommand::PopClip);

            let cr = layout.tab_close_rects[idx];
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(cr.x + 4.0, cr.y + 1.0, cr.width, cr.height),
                text: "x".to_string(),
                color: Color::rgb(148, 163, 184),
                font_size: 12.0,
                bold: false,
            });
        }

        cmds.push(DisplayCommand::SolidRect {
            rect: layout.new_tab_rect,
            color: Color::rgb(30, 41, 59),
            border_radius: 6.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                layout.new_tab_rect.x + 9.0,
                layout.new_tab_rect.y + 3.0,
                18.0,
                20.0,
            ),
            text: "+".to_string(),
            color: Color::rgb(226, 232, 240),
            font_size: 15.0,
            bold: true,
        });

        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(0.0, TAB_BAR_HEIGHT, self.viewport_w, NAV_BAR_HEIGHT),
            color: Color::rgb(30, 41, 59),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(0.0, CHROME_TOP_HEIGHT - 1.0, self.viewport_w, 1.0),
            color: Color::rgb(51, 65, 85),
            border_radius: 0.0,
        });

        let active = self.active();
        draw_nav_button(cmds, layout.back_rect, "<", active.can_go_back());
        draw_nav_button(cmds, layout.fwd_rect, ">", active.can_go_forward());
        draw_nav_button(cmds, layout.reload_rect, "R", true);

        // Address bar
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.address_rect,
            color: Color::rgb(15, 23, 42),
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Border {
            rect: layout.address_rect,
            width: if self.address_focused { 1.5 } else { 1.0 },
            color: if self.address_focused {
                Color::rgb(56, 189, 248)
            } else {
                Color::rgb(51, 65, 85)
            },
        });
        cmds.push(DisplayCommand::PushClip {
            rect: Rect::new(
                layout.address_rect.x + 8.0,
                layout.address_rect.y + 2.0,
                (layout.address_rect.width - 16.0).max(4.0),
                layout.address_rect.height - 4.0,
            ),
        });
        if self.address_focused && self.address_selected_all && !self.address_input.is_empty() {
            let approx_w = self.address_input.chars().count() as f32 * 8.5;
            cmds.push(DisplayCommand::SolidRect {
                rect: Rect::new(
                    layout.address_rect.x + 8.0,
                    layout.address_rect.y + 4.0,
                    (layout.address_rect.width - 16.0).min(approx_w),
                    layout.address_rect.height - 8.0,
                ),
                color: Color::rgba(37, 99, 235, 140),
                border_radius: 3.0,
            });
        }
        let display_addr = if self.address_focused {
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            let mut s = String::with_capacity(self.address_input.len() + 1);
            s.push_str(&self.address_input[..idx]);
            s.push('|');
            s.push_str(&self.address_input[idx..]);
            s
        } else {
            self.address_input.clone()
        };
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                layout.address_rect.x + 10.0,
                layout.address_rect.y + 6.0,
                layout.address_rect.width - 20.0,
                20.0,
            ),
            text: display_addr,
            color: Color::rgb(241, 245, 249),
            font_size: 13.5,
            bold: false,
        });
        cmds.push(DisplayCommand::PopClip);

        // Bookmark star toggle button (★)
        let bookmarked = self.storage.is_bookmarked(&active.url);
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.bookmark_rect,
            color: if bookmarked {
                Color::rgb(120, 53, 15)
            } else {
                Color::rgb(51, 65, 85)
            },
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                layout.bookmark_rect.x + 9.0,
                layout.bookmark_rect.y + 5.0,
                20.0,
                20.0,
            ),
            text: if bookmarked { "★" } else { "☆" }.to_string(),
            color: if bookmarked {
                Color::rgb(251, 191, 36)
            } else {
                Color::rgb(203, 213, 225)
            },
            font_size: 14.5,
            bold: true,
        });

        // Go button
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.go_rect,
            color: Color::rgb(37, 99, 235),
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(layout.go_rect.x + 13.0, layout.go_rect.y + 6.0, 30.0, 20.0),
            text: "Go".to_string(),
            color: Color::rgb(255, 255, 255),
            font_size: 13.0,
            bold: true,
        });
    }

    fn append_status_hud(&self, cmds: &mut Vec<DisplayCommand>) {
        let y = self.viewport_h - STATUS_BAR_HEIGHT;
        let bar_rect = Rect::new(0.0, y, self.viewport_w, STATUS_BAR_HEIGHT);
        cmds.push(DisplayCommand::SolidRect {
            rect: bar_rect,
            color: Color::rgb(15, 23, 42),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(0.0, y, self.viewport_w, 1.0),
            color: Color::rgb(51, 65, 85),
            border_radius: 0.0,
        });

        let tab = self.active();
        let m = tab.doc.metrics();
        let hud_text = if tab.is_loading {
            format!("Loading {} ...", tab.url)
        } else if let Some(href) = &self.hover_href {
            format!(
                "Link: {}   |   Engine: {}us (HTML {}us / CSS {}us / Style {}us / Layout {}us / DL {}us) | GPU: {}us",
                truncate_chars(href, 44),
                m.total_us,
                m.html_parse_us,
                m.css_parse_us,
                m.style_us,
                m.layout_us,
                m.display_list_us,
                self.gpu_last_frame_us,
            )
        } else {
            format!(
                "Net: {}us | HTML: {}us | CSS: {}us | Style: {}us | Layout: {}us | DL: {}us | Total: {}us | GPU: {}us | DOM: {} | Boxes: {} | Cmds: {}",
                tab.fetch_us,
                m.html_parse_us,
                m.css_parse_us,
                m.style_us,
                m.layout_us,
                m.display_list_us,
                m.total_us,
                self.gpu_last_frame_us,
                m.dom_nodes,
                m.layout_boxes,
                m.display_commands,
            )
        };

        cmds.push(DisplayCommand::PushClip { rect: bar_rect });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(10.0, y + 5.0, self.viewport_w - 20.0, 18.0),
            text: hud_text,
            color: if self.hover_href.is_some() || tab.is_loading {
                Color::rgb(56, 189, 248)
            } else {
                Color::rgb(148, 163, 184)
            },
            font_size: 11.5,
            bold: false,
        });
        cmds.push(DisplayCommand::PopClip);
    }
}

fn draw_nav_button(cmds: &mut Vec<DisplayCommand>, rect: Rect, label: &str, enabled: bool) {
    cmds.push(DisplayCommand::SolidRect {
        rect,
        color: if enabled {
            Color::rgb(51, 65, 85)
        } else {
            Color::rgb(36, 47, 66)
        },
        border_radius: 6.0,
    });
    cmds.push(DisplayCommand::Text {
        rect: Rect::new(rect.x + 10.0, rect.y + 6.0, rect.width - 12.0, 20.0),
        text: label.to_string(),
        color: if enabled {
            Color::rgb(241, 245, 249)
        } else {
            Color::rgb(100, 116, 139)
        },
        font_size: 13.5,
        bold: true,
    });
}

fn draw_small_button(cmds: &mut Vec<DisplayCommand>, rect: Rect, label: &str) {
    cmds.push(DisplayCommand::SolidRect {
        rect,
        color: Color::rgb(51, 65, 85),
        border_radius: 4.0,
    });
    cmds.push(DisplayCommand::Text {
        rect: Rect::new(rect.x + 7.0, rect.y + 4.0, rect.width - 8.0, 18.0),
        text: label.to_string(),
        color: Color::rgb(241, 245, 249),
        font_size: 12.0,
        bold: true,
    });
}

fn should_emit_page_command(cmd: &DisplayCommand, dy: f32, clip_top: f32, clip_bottom: f32) -> bool {
    let rect = match cmd {
        DisplayCommand::SolidRect { rect, .. }
        | DisplayCommand::Border { rect, .. }
        | DisplayCommand::Text { rect, .. }
        | DisplayCommand::Image { rect, .. } => rect,
        DisplayCommand::PushClip { .. }
        | DisplayCommand::PopClip
        | DisplayCommand::PushFixed
        | DisplayCommand::PopFixed => return true,
    };
    let top = rect.y + dy;
    let bottom = top + rect.height;
    bottom >= clip_top - 4.0 && top <= clip_bottom + 4.0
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

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}
