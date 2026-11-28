use crate::engine::{Color, DisplayCommand, Rect};
use crate::net;

use super::{BrowserShell, ShellAction};

const MENU_WIDTH: f32 = 216.0;
const MENU_ITEM_H: f32 = 26.0;
const MENU_PAD_Y: f32 = 6.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextMenuAction {
    Back,
    Forward,
    Reload,
    CopyText(String),
    OpenLinkInNewTab(String),
    CopyLink(String),
    ToggleBookmark,
    ToggleBookmarksBar,
    ViewPageSource,
    ResetZoom,
    InspectElement(Option<usize>),
    ReopenClosedTab,
    DuplicateTab,
    CopyPageUrl,
    ToggleReaderMode,
    ScrollToTop,
}

#[derive(Debug, Clone)]
pub struct ContextMenuItem {
    pub label: String,
    pub enabled: bool,
    pub action: ContextMenuAction,
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub x: f32,
    pub y: f32,
    pub items: Vec<ContextMenuItem>,
}

impl ContextMenuState {
    pub fn rect(&self) -> Rect {
        let h = MENU_PAD_Y * 2.0 + self.items.len() as f32 * MENU_ITEM_H;
        Rect::new(self.x, self.y, MENU_WIDTH, h)
    }
}

impl BrowserShell {
    /// Opens the floating context menu at screen coordinates `(x, y)` inside the page viewport.
    pub fn handle_right_click(&mut self, x: f32, y: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        self.address_focused = false;
        self.address_selected_all = false;
        self.find_focused = false;

        let pv = self.page_viewport_rect();
        if !pv.contains(x, y) {
            self.context_menu = None;
            return ShellAction::Redraw;
        }

        let active = self.active();
        let can_back = active.can_go_back();
        let can_fwd = active.can_go_forward();
        let page_url = active.url.clone();
        let base_url = active.effective_base_url().to_string();
        let can_scroll_top = active.scroll_y > 0.5;
        let reader_active = active.reader_mode;
        let has_closed = !self.closed_tabs.is_empty();
        let is_bookmarked = self.storage.is_bookmarked(&page_url);
        let zoom_changed = (active.zoom - 1.0).abs() > 0.01;
        let hit = self.hit_test_at_screen(x, y);
        let inspect_node = self.inspect_node_id_at_screen(x, y);

        let mut items = vec![
            ContextMenuItem {
                label: "Back".to_string(),
                enabled: can_back,
                action: ContextMenuAction::Back,
            },
            ContextMenuItem {
                label: "Forward".to_string(),
                enabled: can_fwd,
                action: ContextMenuAction::Forward,
            },
            ContextMenuItem {
                label: "Reload".to_string(),
                enabled: true,
                action: ContextMenuAction::Reload,
            },
            ContextMenuItem {
                label: "Reopen Closed Tab".to_string(),
                enabled: has_closed,
                action: ContextMenuAction::ReopenClosedTab,
            },
            ContextMenuItem {
                label: "Duplicate Tab".to_string(),
                enabled: true,
                action: ContextMenuAction::DuplicateTab,
            },
            ContextMenuItem {
                label: "Copy Text".to_string(),
                enabled: !self.selected_text.is_empty(),
                action: ContextMenuAction::CopyText(self.selected_text.clone()),
            },
            ContextMenuItem {
                label: "Copy Page URL".to_string(),
                enabled: !page_url.is_empty(),
                action: ContextMenuAction::CopyPageUrl,
            },
        ];

        if let Some(href) = hit.and_then(|h| h.href) {
            let resolved = net::resolve_url(&base_url, &href);
            let allowed = net::is_link_navigation_allowed(&page_url, &resolved);
            items.push(ContextMenuItem {
                label: "Open Link in New Tab".to_string(),
                enabled: allowed,
                action: ContextMenuAction::OpenLinkInNewTab(resolved.clone()),
            });
            items.push(ContextMenuItem {
                label: "Copy Link Address".to_string(),
                enabled: true,
                action: ContextMenuAction::CopyLink(resolved),
            });
        }

        items.push(ContextMenuItem {
            label: if is_bookmarked {
                "Remove Bookmark".to_string()
            } else {
                "Bookmark This Page".to_string()
            },
            enabled: true,
            action: ContextMenuAction::ToggleBookmark,
        });
        items.push(ContextMenuItem {
            label: "Reset Zoom (100%)".to_string(),
            enabled: zoom_changed,
            action: ContextMenuAction::ResetZoom,
        });
        items.push(ContextMenuItem {
            label: if self.show_bookmarks_bar {
                "Hide Bookmarks Bar"
            } else {
                "Toggle Bookmarks Bar"
            }
            .to_string(),
            enabled: true,
            action: ContextMenuAction::ToggleBookmarksBar,
        });
        items.push(ContextMenuItem {
            label: if reader_active {
                "Exit Reader View".to_string()
            } else {
                "Toggle Reader View".to_string()
            },
            enabled: true,
            action: ContextMenuAction::ToggleReaderMode,
        });
        items.push(ContextMenuItem {
            label: "Scroll to Top".to_string(),
            enabled: can_scroll_top,
            action: ContextMenuAction::ScrollToTop,
        });
        items.push(ContextMenuItem {
            label: "View Page Source".to_string(),
            enabled: true,
            action: ContextMenuAction::ViewPageSource,
        });
        items.push(ContextMenuItem {
            label: "Inspect Element".to_string(),
            enabled: true,
            action: ContextMenuAction::InspectElement(inspect_node),
        });

        let raw_h = MENU_PAD_Y * 2.0 + items.len() as f32 * MENU_ITEM_H;
        let clamped_x = x.clamp(4.0, (self.viewport_w - MENU_WIDTH - 4.0).max(4.0));
        let clamped_y = y.clamp(4.0, (self.viewport_h - raw_h - 4.0).max(4.0));
        self.context_menu = Some(ContextMenuState {
            x: clamped_x,
            y: clamped_y,
            items,
        });
        ShellAction::Redraw
    }

    pub(super) fn handle_context_menu_click(&mut self, x: f32, y: f32) -> bool {
        let Some(menu) = self.context_menu.clone() else {
            return false;
        };
        let rect = menu.rect();
        self.context_menu = None;
        if !rect.contains(x, y) {
            return false;
        }
        let rel_y = y - rect.y - MENU_PAD_Y;
        if rel_y < 0.0 {
            return true;
        }
        let idx = (rel_y / MENU_ITEM_H).floor() as usize;
        let Some(item) = menu.items.get(idx) else {
            return true;
        };
        if !item.enabled {
            return true;
        }
        match &item.action {
            ContextMenuAction::Back => {
                self.go_back();
            }
            ContextMenuAction::Forward => {
                self.go_forward();
            }
            ContextMenuAction::Reload => {
                self.reload();
            }
            ContextMenuAction::CopyText(txt) | ContextMenuAction::CopyLink(txt) => {
                if !txt.is_empty() {
                    self.pending_clipboard_text = Some(txt.clone());
                    self.show_toast("Copied to clipboard");
                }
            }
            ContextMenuAction::OpenLinkInNewTab(url) => {
                let page_url = self.active().url.clone();
                if net::is_link_navigation_allowed(&page_url, url) {
                    self.new_tab(url);
                }
            }
            ContextMenuAction::ToggleBookmark => {
                self.toggle_bookmark_active();
            }
            ContextMenuAction::ToggleBookmarksBar => {
                self.toggle_bookmarks_bar();
            }
            ContextMenuAction::ViewPageSource => {
                self.open_view_source_tab();
            }
            ContextMenuAction::ResetZoom => {
                self.reset_zoom();
            }
            ContextMenuAction::InspectElement(node_id) => {
                self.open_devtools_on_node(*node_id);
            }
            ContextMenuAction::ReopenClosedTab => {
                self.reopen_closed_tab();
            }
            ContextMenuAction::DuplicateTab => {
                self.duplicate_current_tab();
            }
            ContextMenuAction::CopyPageUrl => {
                self.copy_page_url();
            }
            ContextMenuAction::ToggleReaderMode => {
                self.toggle_reader_mode();
            }
            ContextMenuAction::ScrollToTop => {
                self.scroll_to_top();
            }
        }
        true
    }

    pub(super) fn append_context_menu_commands(&self, cmds: &mut Vec<DisplayCommand>) {
        let Some(menu) = &self.context_menu else {
            return;
        };
        let r = menu.rect();
        cmds.push(DisplayCommand::SolidRect {
            rect: r,
            color: Color::rgb(30, 41, 59),
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Border {
            rect: r,
            width: 1.0,
            color: Color::rgb(71, 85, 105),
        });

        let (mx, my) = self.last_mouse_pos;
        for (i, item) in menu.items.iter().enumerate() {
            let ir = Rect::new(
                r.x + 4.0,
                r.y + MENU_PAD_Y + i as f32 * MENU_ITEM_H,
                r.width - 8.0,
                MENU_ITEM_H - 2.0,
            );
            if item.enabled && ir.contains(mx, my) {
                cmds.push(DisplayCommand::SolidRect {
                    rect: ir,
                    color: Color::rgb(37, 99, 235),
                    border_radius: 4.0,
                });
            }
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(ir.x + 8.0, ir.y + 4.0, ir.width - 14.0, 18.0),
                text: item.label.clone(),
                color: if item.enabled {
                    Color::rgb(241, 245, 249)
                } else {
                    Color::rgb(100, 116, 139)
                },
                font_size: 12.5,
                bold: false,
            });
        }
    }
}
