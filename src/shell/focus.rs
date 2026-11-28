use crate::net;

use super::{BrowserShell, KeyAction, ShellAction};

impl BrowserShell {
    /// Moves DOM focus cleanly via `Tab` / `Shift+Tab` and keeps the focused node scrolled into view.
    pub(super) fn handle_tab_focus(&mut self, backwards: bool) -> ShellAction {
        self.address_focused = false;
        self.address_selected_all = false;
        self.dismiss_autocomplete();
        self.find_focused = false;
        self.devtools.console_focused = false;
        self.context_menu = None;
        let focused = self.tabs[self.active_tab].doc.focus_next_interactive(backwards);
        if focused {
            self.scroll_focused_into_view();
        }
        ShellAction::Redraw
    }

    pub(super) fn scroll_focused_into_view(&mut self) {
        let Some(hit) = self.active().doc.focused_node_info() else {
            return;
        };
        if self.active().doc.is_node_fixed(hit.node_id) {
            return;
        }
        let zoom = self.active().zoom;
        let (_, lh) = self.layout_dimensions_for(zoom);
        let tab = &mut self.tabs[self.active_tab];
        let max_scroll = (tab.doc.content_height() - lh).max(0.0);
        let pad = 24.0;
        if hit.rect.y < tab.scroll_y + pad {
            tab.clear_smooth_scroll();
            tab.scroll_y = (hit.rect.y - pad).clamp(0.0, max_scroll);
        } else if hit.rect.y + hit.rect.height > tab.scroll_y + lh - pad {
            tab.clear_smooth_scroll();
            tab.scroll_y = (hit.rect.y + hit.rect.height + pad - lh).clamp(0.0, max_scroll);
        }
        self.sync_active_viewport_scroll();
    }

    pub(super) fn handle_enter_focused(&mut self) -> ShellAction {
        let Some(hit) = self.active().doc.focused_node_info() else {
            return ShellAction::None;
        };
        let nid = hit.node_id;
        let click_res = self.dispatch_js_event_and_sync(nid, "click");
        if click_res.prevent_default {
            return ShellAction::Redraw;
        }
        if let Some(href) = hit.href {
            let dl_override = self.link_download_override(nid);
            self.follow_or_download_link(&href, dl_override);
            return ShellAction::Redraw;
        }
        let activated = self.tabs[self.active_tab].doc.activate_control(nid);
        if activated {
            let _ = self.dispatch_js_event_and_sync(nid, "input");
            let _ = self.dispatch_js_event_and_sync(nid, "change");
        }
        let _ = self.try_submit_form_for_node_with_js(nid);
        ShellAction::Redraw
    }

    pub(super) fn handle_space_activate(&mut self) -> ShellAction {
        if self.address_focused
            || (self.find_bar_open && self.find_focused)
            || self.devtools_console_is_focused()
            || self.active().doc.focused_is_text_input()
        {
            return self.handle_text_input(" ");
        }
        let Some(hit) = self.active().doc.focused_node_info() else {
            return self.handle_key_action(KeyAction::PageDown);
        };
        let nid = hit.node_id;
        let act = self.tabs[self.active_tab].doc.activate_control(nid);
        let click_res = self.dispatch_js_event_and_sync(nid, "click");
        if click_res.prevent_default {
            return ShellAction::Redraw;
        }
        if act {
            let _ = self.dispatch_js_event_and_sync(nid, "input");
            let _ = self.dispatch_js_event_and_sync(nid, "change");
        }
        if self.try_submit_form_for_node_with_js(nid) || act || click_res.handled {
            ShellAction::Redraw
        } else {
            self.handle_key_action(KeyAction::PageDown)
        }
    }

    pub(super) fn follow_or_download_link(
        &mut self,
        raw_href: &str,
        download_override: Option<Option<String>>,
    ) {
        let page_url = self.active().url.clone();
        let base_url = self.active().effective_base_url().to_string();
        let resolved = net::resolve_url(&base_url, raw_href);
        if !net::is_link_navigation_allowed(&page_url, &resolved) {
            return;
        }
        if let Some(override_name) = download_override {
            self.start_download(&resolved, override_name);
        } else {
            self.navigate_or_async(&resolved);
        }
    }
}
