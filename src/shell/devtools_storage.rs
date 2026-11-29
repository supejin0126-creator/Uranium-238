use crate::engine::{Color, DisplayCommand, Rect};
use crate::storage::origin_for_url;

use super::devtools::{draw_tab_btn, truncate_chars, DEVTOOLS_HEADER_H};
use super::{BrowserShell, ShellAction};

impl BrowserShell {
    pub(super) fn compute_devtools_storage_buttons(
        &self,
        panel: Rect,
    ) -> (Option<Rect>, Option<Rect>, Option<Rect>) {
        let by = panel.y + DEVTOOLS_HEADER_H + 8.0;
        let btn_w = ((panel.width - 28.0) / 3.0).clamp(72.0, 108.0);
        (
            Some(Rect::new(panel.x + 8.0, by, btn_w, 22.0)),
            Some(Rect::new(panel.x + 14.0 + btn_w, by, btn_w, 22.0)),
            Some(Rect::new(panel.x + 20.0 + btn_w * 2.0, by, btn_w, 22.0)),
        )
    }

    pub(super) fn handle_devtools_storage_action(
        &mut self,
        clear_cookies_btn: Option<Rect>,
        clear_history_btn: Option<Rect>,
        clear_storage_btn: Option<Rect>,
        x: f32,
        y: f32,
    ) -> Option<ShellAction> {
        if clear_cookies_btn.is_some_and(|r| r.contains(x, y)) {
            self.storage.clear_cookies();
            return Some(ShellAction::Redraw);
        }
        if clear_history_btn.is_some_and(|r| r.contains(x, y)) {
            self.storage.clear_history();
            if self.active().url.eq_ignore_ascii_case("uranium://history") {
                self.reload();
            }
            return Some(ShellAction::Redraw);
        }
        if clear_storage_btn.is_some_and(|r| r.contains(x, y)) {
            let origin = origin_for_url(&self.active().url);
            self.storage.clear_local_origin(&origin);
            self.tabs[self.active_tab].session_storage.remove(&origin);
            if self.active().url.eq_ignore_ascii_case("uranium://storage") {
                self.reload();
            }
            return Some(ShellAction::Redraw);
        }
        None
    }

    pub(super) fn append_devtools_storage_panel(
        &self,
        cmds: &mut Vec<DisplayCommand>,
        panel: Rect,
        clear_cookies_btn: Option<Rect>,
        clear_history_btn: Option<Rect>,
        clear_storage_btn: Option<Rect>,
    ) {
        let cookies = self.storage.cookie_snapshot();
        let origin = origin_for_url(&self.active().url);
        let local_items = self.storage.list_local(Some(&origin));
        let session_items = self.session_storage_entries(&origin);

        let top_y = panel.y + DEVTOOLS_HEADER_H + 8.0;
        if let Some(btn) = clear_cookies_btn {
            draw_tab_btn(cmds, btn, "Clear Cookies", false);
        }
        if let Some(btn) = clear_history_btn {
            draw_tab_btn(cmds, btn, "Clear History", false);
        }
        if let Some(btn) = clear_storage_btn {
            draw_tab_btn(cmds, btn, "Clear Storage", false);
        }

        let mut y = top_y + 30.0;
        let max_y = panel.y + panel.height;
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(panel.x + 8.0, y, panel.width - 16.0, 16.0),
            text: format!(
                "Cookies ({}) · Bookmarks ({}) · History ({})",
                cookies.len(),
                self.storage.bookmarks().len(),
                self.storage.history().len()
            ),
            color: Color::rgb(56, 189, 248),
            font_size: 11.5,
            bold: true,
        });
        y += 18.0;

        for c in cookies.iter().take(10) {
            if y + 16.0 > max_y {
                return;
            }
            let flags = format!(
                "{}{}",
                if c.secure { " Sec" } else { "" },
                if c.http_only { " HttpOnly" } else { "" }
            );
            let line = format!("{}={} ({}{}){flags}", c.name, c.value, c.domain, c.path);
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(panel.x + 8.0, y, panel.width - 16.0, 16.0),
                text: truncate_chars(&line, 50),
                color: Color::rgb(226, 232, 240),
                font_size: 11.0,
                bold: false,
            });
            y += 16.0;
        }

        y += 6.0;
        if y + 18.0 <= max_y {
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(panel.x + 8.0, y, panel.width - 16.0, 16.0),
                text: truncate_chars(
                    &format!(
                        "Web Storage [{origin}]: local ({}) · session ({})",
                        local_items.len(),
                        session_items.len()
                    ),
                    52,
                ),
                color: Color::rgb(167, 243, 208),
                font_size: 11.5,
                bold: true,
            });
            y += 18.0;
        }

        for (_, k, v) in local_items.iter().take(10) {
            if y + 16.0 > max_y {
                return;
            }
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(panel.x + 10.0, y, panel.width - 20.0, 16.0),
                text: truncate_chars(&format!("[local] {k} = {v}"), 50),
                color: Color::rgb(226, 232, 240),
                font_size: 11.0,
                bold: false,
            });
            y += 16.0;
        }
        for (k, v) in session_items.iter().take(10) {
            if y + 16.0 > max_y {
                return;
            }
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(panel.x + 10.0, y, panel.width - 20.0, 16.0),
                text: truncate_chars(&format!("[session] {k} = {v}"), 50),
                color: Color::rgb(253, 230, 138),
                font_size: 11.0,
                bold: false,
            });
            y += 16.0;
        }
    }
}
