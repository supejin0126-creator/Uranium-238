use crate::engine::{Color, DisplayCommand, Rect};
use crate::net;

use super::{BrowserShell, ShellAction, BOOKMARK_BAR_HEIGHT, CHROME_TOP_HEIGHT};

pub(super) struct BookmarksBarItem {
    pub(super) rect: Rect,
    pub(super) url: String,
    pub(super) label: String,
}

impl BrowserShell {
    /// Toggles the horizontal Bookmarks Bar (`Ctrl+Shift+B`) and relayouts viewport height.
    pub fn toggle_bookmarks_bar(&mut self) -> ShellAction {
        self.show_bookmarks_bar = !self.show_bookmarks_bar;
        self.context_menu = None;
        self.relayout_active_for_viewport_change();
        ShellAction::Redraw
    }

    pub(super) fn bookmarks_bar_rect(&self) -> Option<Rect> {
        self.show_bookmarks_bar
            .then_some(Rect::new(0.0, CHROME_TOP_HEIGHT, self.viewport_w, BOOKMARK_BAR_HEIGHT))
    }

    pub(super) fn compute_bookmarks_bar_items(&self) -> Vec<BookmarksBarItem> {
        let Some(bar) = self.bookmarks_bar_rect() else {
            return Vec::new();
        };
        let mut sources: Vec<(String, String)> = self
            .storage
            .bookmarks()
            .iter()
            .map(|b| {
                let lbl = if b.title.trim().is_empty() {
                    b.url.clone()
                } else {
                    b.title.clone()
                };
                (b.url.clone(), lbl)
            })
            .collect();
        if sources.is_empty() {
            sources = vec![
                ("uranium://welcome".to_string(), "Welcome".to_string()),
                ("uranium://lab".to_string(), "CSS Lab".to_string()),
                ("uranium://js-lab".to_string(), "JS Lab".to_string()),
                ("uranium://async-lab".to_string(), "Async Lab".to_string()),
                ("uranium://motion-lab".to_string(), "Motion Lab".to_string()),
                ("uranium://bench-100k".to_string(), "100k Bench".to_string()),
                ("uranium://downloads".to_string(), "Downloads".to_string()),
            ];
        }

        let mut items = Vec::new();
        let mut x = 8.0f32;
        let y = bar.y + 4.0;
        let h = BOOKMARK_BAR_HEIGHT - 8.0;
        for (url, label) in sources {
            let short = truncate_label(&label, 18);
            let pill_w = ((short.chars().count() as f32) * 7.5 + 16.0).clamp(64.0, 168.0);
            if x + pill_w > self.viewport_w - 8.0 {
                break;
            }
            items.push(BookmarksBarItem {
                rect: Rect::new(x, y, pill_w, h),
                url,
                label: short,
            });
            x += pill_w + 6.0;
        }
        items
    }

    pub(super) fn handle_bookmarks_bar_click(&mut self, x: f32, y: f32) -> ShellAction {
        let items = self.compute_bookmarks_bar_items();
        for item in items {
            if item.rect.contains(x, y) {
                let page_url = self.active().url.clone();
                if net::is_link_navigation_allowed(&page_url, &item.url) {
                    self.navigate_or_async(&item.url);
                }
                return ShellAction::Redraw;
            }
        }
        ShellAction::Redraw
    }

    pub(super) fn append_bookmarks_bar_commands(&self, cmds: &mut Vec<DisplayCommand>) {
        let Some(bar) = self.bookmarks_bar_rect() else {
            return;
        };
        cmds.push(DisplayCommand::SolidRect {
            rect: bar,
            color: Color::rgb(22, 31, 48),
            border_radius: 0.0,
        });
        cmds.push(DisplayCommand::SolidRect {
            rect: Rect::new(0.0, bar.y + bar.height - 1.0, self.viewport_w, 1.0),
            color: Color::rgb(51, 65, 85),
            border_radius: 0.0,
        });
        for item in self.compute_bookmarks_bar_items() {
            cmds.push(DisplayCommand::SolidRect {
                rect: item.rect,
                color: Color::rgb(37, 49, 71),
                border_radius: 5.0,
            });
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(item.rect.x + 8.0, item.rect.y + 3.0, item.rect.width - 14.0, 16.0),
                text: item.label,
                color: Color::rgb(226, 232, 240),
                font_size: 11.5,
                bold: false,
            });
        }
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}
