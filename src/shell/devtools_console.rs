use std::collections::{BTreeMap, HashMap};

use crate::engine::{Color, ConsoleLevel, DisplayCommand, FormSubmission, JsEventResult, PageDocument, Rect};
use crate::storage::origin_for_url;

use super::devtools::{draw_tab_btn, truncate_chars};
use super::{BrowserShell, DevToolsTab, ShellAction};

impl BrowserShell {
    pub(super) fn render_doc_with_tab_storage(
        &mut self,
        tab_idx: usize,
        final_url: &str,
        html: &str,
        extra_css: &str,
        content_w: f32,
        content_h: f32,
    ) -> PageDocument {
        if tab_idx == self.active_tab {
            self.devtools.console_results.clear();
            self.devtools.console_scroll_rows = 0;
        }
        let origin = origin_for_url(final_url);
        let local_map: HashMap<String, String> = self
            .storage
            .list_local(Some(&origin))
            .into_iter()
            .map(|(_, k, v)| (k, v))
            .collect();
        let session_map: HashMap<String, String> = self
            .tabs
            .get(tab_idx)
            .and_then(|t| t.session_storage.get(&origin))
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();

        let cw = content_w.max(100.0);
        let ch = content_h.max(100.0);
        if self.text_measurer.is_some()
            && extra_css.is_empty()
            && local_map.is_empty()
            && session_map.is_empty()
        {
            return PageDocument::render_page_with_measurer(
                html,
                cw,
                ch,
                self.text_measurer.clone(),
            );
        }

        let mut doc =
            PageDocument::render_page_with_storage(html, extra_css, cw, ch, local_map, session_map);
        if let Some(m) = &self.text_measurer {
            doc.set_text_measurer(Some(std::sync::Arc::clone(m)));
            doc.relayout(cw, ch);
        }
        doc
    }

    pub(super) fn sync_tab_js_storage_if_dirty(&mut self, tab_idx: usize) {
        if !self.tabs[tab_idx].doc.take_js_storage_dirty() {
            return;
        }
        let origin = origin_for_url(&self.tabs[tab_idx].url);
        let local_entries: Vec<(String, String)> = self.tabs[tab_idx]
            .doc
            .js_local_storage()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.storage.replace_local_origin(&origin, local_entries);

        let sess_map: BTreeMap<String, String> = self.tabs[tab_idx]
            .doc
            .js_session_storage()
            .iter()
            .filter(|(k, v)| {
                !k.is_empty()
                    && !k.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
                    && !v.bytes().any(|b| b == 0)
            })
            .take(super::MAX_WEB_STORAGE_KEYS_PER_ORIGIN)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if sess_map.is_empty() {
            self.tabs[tab_idx].session_storage.remove(&origin);
        } else {
            self.tabs[tab_idx].session_storage.insert(origin, sess_map);
        }
    }

    pub(super) fn dispatch_js_event_and_sync(
        &mut self,
        node_id: usize,
        event_type: &str,
    ) -> JsEventResult {
        let tab_idx = self.active_tab;
        let res = self.tabs[tab_idx].doc.dispatch_js_event(node_id, event_type);
        if res.mutated {
            let doc_title = self.tabs[tab_idx].doc.title().trim().to_string();
            if !doc_title.is_empty() {
                self.tabs[tab_idx].title = doc_title;
            }
            if self.find_bar_open {
                self.refresh_find_matches();
            }
        }
        self.sync_tab_js_storage_if_dirty(tab_idx);
        res
    }

    pub(super) fn submit_form_with_js_event(&mut self, node_id: usize, sub: FormSubmission) {
        let sub_res = self.dispatch_js_event_and_sync(node_id, "submit");
        if !sub_res.prevent_default {
            self.submit_form(sub);
        }
    }

    pub(super) fn try_submit_form_for_node_with_js(&mut self, node_id: usize) -> bool {
        let Some(sub) = self.tabs[self.active_tab]
            .doc
            .submit_form_for_node(node_id)
        else {
            return false;
        };
        let sub_res = self.dispatch_js_event_and_sync(node_id, "submit");
        if !sub_res.prevent_default {
            let latest = self.tabs[self.active_tab]
                .doc
                .submit_form_for_node(node_id)
                .unwrap_or(sub);
            self.submit_form(latest);
        }
        true
    }

    pub(super) fn notify_focused_text_input_changed(&mut self) {
        if let Some(nid) = self.active().doc.focused_node_info().map(|h| h.node_id) {
            let _ = self.dispatch_js_event_and_sync(nid, "input");
            let _ = self.dispatch_js_event_and_sync(nid, "change");
        }
    }

    pub(super) fn handle_page_click(&mut self, x: f32, y: f32) -> ShellAction {
        self.address_focused = false;
        self.address_selected_all = false;
        self.find_focused = false;
        self.devtools.console_focused = false;

        let raw_nid = self.screen_to_page_coords(x, y).and_then(|(vx, vy)| {
            let tab = self.active();
            tab.doc.inspect_node_id_at(vx, vy, tab.scroll_y)
        });
        let hit = self.hit_test_at_screen(x, y);

        let mut activated_nid = None;
        if let Some(h) = &hit {
            if h.href.is_none() {
                let tab = &mut self.tabs[self.active_tab];
                tab.doc.focus_node(Some(h.node_id));
                if tab.doc.activate_control(h.node_id) {
                    activated_nid = Some(h.node_id);
                }
            }
        } else {
            self.tabs[self.active_tab].doc.focus_node(None);
        }

        let click_target = activated_nid
            .or(raw_nid)
            .or_else(|| hit.as_ref().map(|h| h.node_id));
        let click_res = click_target
            .map(|nid| self.dispatch_js_event_and_sync(nid, "click"))
            .unwrap_or_default();
        if click_res.prevent_default {
            return ShellAction::Redraw;
        }

        if let Some(nid) = activated_nid {
            let _ = self.dispatch_js_event_and_sync(nid, "input");
            let _ = self.dispatch_js_event_and_sync(nid, "change");
        }

        if let Some(hit) = hit {
            if let Some(href) = hit.href {
                let dl_override = self.link_download_override(hit.node_id);
                self.follow_or_download_link(&href, dl_override);
                return ShellAction::Redraw;
            }
            let _ = self.try_submit_form_for_node_with_js(hit.node_id);
        }
        ShellAction::Redraw
    }

    pub(super) fn devtools_console_is_focused(&self) -> bool {
        self.devtools.open
            && self.devtools.active_tab == DevToolsTab::Console
            && self.devtools.console_focused
    }

    /// Evaluates the current DevTools Console REPL input line against the active document's JS VM.
    pub fn eval_devtools_console_input(&mut self) -> ShellAction {
        let code = self.devtools.console_input.trim().to_string();
        if code.is_empty() {
            return ShellAction::None;
        }
        self.devtools.console_input.clear();
        let tab_idx = self.active_tab;
        let res = self.tabs[tab_idx].doc.eval_js(&code);
        let doc_title = self.tabs[tab_idx].doc.title().trim().to_string();
        if !doc_title.is_empty() {
            self.tabs[tab_idx].title = doc_title;
        }
        if self.find_bar_open {
            self.refresh_find_matches();
        }
        self.sync_tab_js_storage_if_dirty(tab_idx);
        self.devtools.console_results.push((code, res));
        if self.devtools.console_results.len() > 128 {
            let _ = self.devtools.console_results.remove(0);
        }
        ShellAction::Redraw
    }

    pub(super) fn console_clear_btn_rect(body_rect: Rect) -> Rect {
        Rect::new(
            body_rect.x + body_rect.width - 58.0,
            body_rect.y + 4.0,
            50.0,
            20.0,
        )
    }

    pub(super) fn console_input_rect(body_rect: Rect) -> Rect {
        Rect::new(
            body_rect.x + 6.0,
            body_rect.y + body_rect.height - 30.0,
            (body_rect.width - 12.0).max(40.0),
            24.0,
        )
    }

    pub(super) fn handle_devtools_console_click(
        &mut self,
        body_rect: Rect,
        x: f32,
        y: f32,
    ) -> ShellAction {
        let clear_btn = Self::console_clear_btn_rect(body_rect);
        if clear_btn.contains(x, y) {
            self.tabs[self.active_tab].doc.clear_console_logs();
            self.devtools.console_results.clear();
            self.devtools.console_scroll_rows = 0;
            return ShellAction::Redraw;
        }
        let input_rect = Self::console_input_rect(body_rect);
        if input_rect.contains(x, y) || body_rect.contains(x, y) {
            self.devtools.console_focused = true;
            self.tabs[self.active_tab].doc.focus_node(None);
        }
        ShellAction::Redraw
    }

    pub(super) fn handle_devtools_console_scroll(&mut self, step: isize) -> ShellAction {
        let total =
            self.active().doc.console_logs().len() + self.devtools.console_results.len() * 2;
        let max_off = total.saturating_sub(6);
        let next =
            (self.devtools.console_scroll_rows as isize + step).clamp(0, max_off as isize) as usize;
        if next != self.devtools.console_scroll_rows {
            self.devtools.console_scroll_rows = next;
            ShellAction::Redraw
        } else {
            ShellAction::None
        }
    }

    pub(super) fn append_devtools_console_panel(
        &self,
        cmds: &mut Vec<DisplayCommand>,
        body_rect: Rect,
    ) {
        let logs = self.active().doc.console_logs();
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(body_rect.x + 8.0, body_rect.y + 6.0, body_rect.width - 72.0, 16.0),
            text: format!("JS Console ({} logs)", logs.len()),
            color: Color::rgb(56, 189, 248),
            font_size: 11.5,
            bold: true,
        });
        draw_tab_btn(cmds, Self::console_clear_btn_rect(body_rect), "Clear", false);

        let input_rect = Self::console_input_rect(body_rect);
        let mut rows: Vec<(String, Color)> = Vec::with_capacity(logs.len() + self.devtools.console_results.len() * 2);
        for entry in logs {
            let (badge, col) = match entry.level {
                ConsoleLevel::Log => ("[LOG]", Color::rgb(226, 232, 240)),
                ConsoleLevel::Info => ("[INFO]", Color::rgb(56, 189, 248)),
                ConsoleLevel::Warn => ("[WARN]", Color::rgb(251, 191, 36)),
                ConsoleLevel::Error => ("[ERR]", Color::rgb(248, 113, 113)),
            };
            rows.push((format!("{badge} {}", entry.message), col));
        }
        for (cmd, res) in &self.devtools.console_results {
            rows.push((format!("> {cmd}"), Color::rgb(148, 163, 184)));
            match res {
                Ok(val) => rows.push((format!("<- {val}"), Color::rgb(167, 243, 208))),
                Err(err) => rows.push((format!("[ERR] {err}"), Color::rgb(248, 113, 113))),
            }
        }

        let mut y = body_rect.y + 28.0;
        let max_y = input_rect.y - 6.0;
        if rows.is_empty() && y + 16.0 <= max_y {
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(body_rect.x + 8.0, y, body_rect.width - 16.0, 16.0),
                text: "(No console output yet)".to_string(),
                color: Color::rgb(100, 116, 139),
                font_size: 11.0,
                bold: false,
            });
        } else {
            for (line, color) in rows.into_iter().skip(self.devtools.console_scroll_rows) {
                if y + 16.0 > max_y {
                    break;
                }
                cmds.push(DisplayCommand::Text {
                    rect: Rect::new(body_rect.x + 8.0, y, body_rect.width - 16.0, 16.0),
                    text: truncate_chars(&line, 54),
                    color,
                    font_size: 11.0,
                    bold: false,
                });
                y += 17.0;
            }
        }

        // Bottom live JS REPL input box
        cmds.push(DisplayCommand::SolidRect {
            rect: input_rect,
            color: Color::rgb(11, 17, 32),
            border_radius: 4.0,
        });
        cmds.push(DisplayCommand::Border {
            rect: input_rect,
            width: 1.0,
            color: if self.devtools.console_focused {
                Color::rgb(56, 189, 248)
            } else {
                Color::rgb(51, 65, 85)
            },
        });
        let (prompt_txt, prompt_col) =
            if self.devtools.console_input.is_empty() && !self.devtools.console_focused {
                (
                    "> Evaluate JS (Enter to run)...".to_string(),
                    Color::rgb(100, 116, 139),
                )
            } else {
                let caret = if self.devtools.console_focused { "|" } else { "" };
                (
                    format!("> {}{caret}", self.devtools.console_input),
                    Color::rgb(248, 250, 252),
                )
            };
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(
                input_rect.x + 6.0,
                input_rect.y + 4.0,
                input_rect.width - 12.0,
                16.0,
            ),
            text: truncate_chars(&prompt_txt, 52),
            color: prompt_col,
            font_size: 11.5,
            bold: false,
        });
    }
}
