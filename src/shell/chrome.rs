use crate::engine::{Color, DisplayCommand, Rect};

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
    pub(super) home_rect: Rect,
    pub(super) address_rect: Rect,
    pub(super) bookmarks_bar_btn_rect: Rect,
    pub(super) zoom_rect: Rect,
    pub(super) bookmark_rect: Rect,
    pub(super) devtools_rect: Rect,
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
        let home_rect = Rect::new(118.0, nav_y, 32.0, btn_h);

        let go_w = 40.0;
        let go_rect = Rect::new(self.viewport_w - go_w - 8.0, nav_y, go_w, btn_h);
        let dev_w = 42.0;
        let devtools_rect = Rect::new(go_rect.x - dev_w - 6.0, nav_y, dev_w, btn_h);
        let bm_w = 30.0;
        let bookmark_rect = Rect::new(devtools_rect.x - bm_w - 6.0, nav_y, bm_w, btn_h);
        let zoom_w = 48.0;
        let zoom_rect = Rect::new(bookmark_rect.x - zoom_w - 6.0, nav_y, zoom_w, btn_h);
        let bar_w = 34.0;
        let bookmarks_bar_btn_rect = Rect::new(zoom_rect.x - bar_w - 6.0, nav_y, bar_w, btn_h);
        let addr_x = 156.0;
        let addr_w = (bookmarks_bar_btn_rect.x - addr_x - 6.0).max(60.0);
        let address_rect = Rect::new(addr_x, nav_y, addr_w, btn_h);

        ChromeLayout {
            tab_rects,
            tab_close_rects,
            new_tab_rect,
            back_rect,
            fwd_rect,
            reload_rect,
            home_rect,
            address_rect,
            bookmarks_bar_btn_rect,
            zoom_rect,
            bookmark_rect,
            devtools_rect,
            go_rect,
        }
    }

    pub(super) fn find_bar_rect(&self) -> Rect {
        let w = 360.0f32.min((self.viewport_w - 24.0).max(220.0));
        Rect::new(self.viewport_w - w - 14.0, self.chrome_top_height() + 8.0, w, 36.0)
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

    pub(super) fn append_find_bar_commands(&self, cmds: &mut Vec<DisplayCommand>) {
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

    pub(super) fn append_chrome_commands(&self, cmds: &mut Vec<DisplayCommand>) {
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
        draw_nav_button(cmds, layout.home_rect, "H", true);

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

        // Zoom percentage badge (click resets to 100%)
        let zoom_pct = (active.zoom * 100.0).round() as i32;
        let zoomed = (active.zoom - 1.0).abs() > 0.01;
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.zoom_rect,
            color: if zoomed {
                Color::rgb(30, 58, 138)
            } else {
                Color::rgb(51, 65, 85)
            },
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                layout.zoom_rect.x + 6.0,
                layout.zoom_rect.y + 6.0,
                layout.zoom_rect.width - 10.0,
                18.0,
            ),
            text: format!("{zoom_pct}%"),
            color: Color::rgb(226, 232, 240),
            font_size: 11.5,
            bold: zoomed,
        });

        // Bookmarks bar toggle button (Ctrl+Shift+B)
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.bookmarks_bar_btn_rect,
            color: if self.show_bookmarks_bar {
                Color::rgb(14, 116, 144)
            } else {
                Color::rgb(51, 65, 85)
            },
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                layout.bookmarks_bar_btn_rect.x + 6.0,
                layout.bookmarks_bar_btn_rect.y + 6.0,
                layout.bookmarks_bar_btn_rect.width - 10.0,
                18.0,
            ),
            text: "Bar".to_string(),
            color: Color::rgb(226, 232, 240),
            font_size: 11.5,
            bold: self.show_bookmarks_bar,
        });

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
                layout.bookmark_rect.x + 8.0,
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

        // DevTools toggle button (F12)
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.devtools_rect,
            color: if self.devtools.open {
                Color::rgb(14, 116, 144)
            } else {
                Color::rgb(51, 65, 85)
            },
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                layout.devtools_rect.x + 8.0,
                layout.devtools_rect.y + 6.0,
                32.0,
                18.0,
            ),
            text: "Dev".to_string(),
            color: Color::rgb(241, 245, 249),
            font_size: 12.0,
            bold: self.devtools.open,
        });

        // Go button
        cmds.push(DisplayCommand::SolidRect {
            rect: layout.go_rect,
            color: Color::rgb(37, 99, 235),
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(layout.go_rect.x + 10.0, layout.go_rect.y + 6.0, 28.0, 20.0),
            text: "Go".to_string(),
            color: Color::rgb(255, 255, 255),
            font_size: 13.0,
            bold: true,
        });
    }

    pub(super) fn append_status_hud(&self, cmds: &mut Vec<DisplayCommand>) {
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
        let zoom_pct = (tab.zoom * 100.0).round() as i32;
        let dl_count = self.storage.downloads().len();
        let dl_suffix = if let Some(banner) = &self.last_download_banner {
            format!(" | {} (DL: {})", truncate_chars(banner, 36), dl_count)
        } else if dl_count > 0 {
            format!(" | Downloads: {dl_count}")
        } else {
            String::new()
        };
        let hud_text = if tab.is_loading {
            format!("Loading {} ...", tab.url)
        } else if let Some(href) = &self.hover_href {
            format!(
                "Link: {}   |   Zoom: {}% | Engine: {}us (HTML {}us / CSS {}us / Style {}us / Layout {}us / DL {}us) | GPU: {}us{dl_suffix}",
                truncate_chars(href, 42),
                zoom_pct,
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
                "Net: {}us | HTML: {}us | CSS: {}us | Style: {}us | Layout: {}us | DL: {}us | Total: {}us | GPU: {}us | DOM: {} | Boxes: {} | Cmds: {} | Zoom: {}%{dl_suffix}",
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
                zoom_pct,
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

    pub(super) fn refresh_find_matches(&mut self) {
        if !self.find_bar_open || self.find_query.is_empty() {
            self.find_matches.clear();
            self.find_active_idx = 0;
            return;
        }
        self.find_matches = self.active().doc.find_text_matches(&self.find_query);
        self.find_active_idx = 0;
        self.scroll_to_active_match();
    }

    pub fn step_find_match(&mut self, delta: isize) {
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len() as isize;
        let next = (self.find_active_idx as isize + delta).rem_euclid(len);
        self.find_active_idx = next as usize;
        self.scroll_to_active_match();
    }

    fn scroll_to_active_match(&mut self) {
        let Some(m) = self.find_matches.get(self.find_active_idx) else {
            return;
        };
        let (_, ch) = self.layout_dimensions_for(self.tabs[self.active_tab].zoom);
        let tab = &mut self.tabs[self.active_tab];
        let max_scroll = (tab.doc.content_height() - ch).max(0.0);
        if m.rect.y < tab.scroll_y + 20.0 || m.rect.y + m.rect.height > tab.scroll_y + ch - 20.0 {
            tab.clear_smooth_scroll();
            tab.scroll_y = (m.rect.y - ch * 0.35).clamp(0.0, max_scroll);
        }
        self.sync_active_viewport_scroll();
    }

    pub(super) fn close_find_bar(&mut self) {
        self.find_bar_open = false;
        self.find_focused = false;
        self.find_matches.clear();
        self.find_active_idx = 0;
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

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}
