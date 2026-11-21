use crate::net;

use super::{BrowserShell, KeyAction, ShellAction};

impl BrowserShell {
    /// Moves DOM focus cleanly via `Tab` / `Shift+Tab` and keeps the focused node scrolled into view.
    pub(super) fn handle_tab_focus(&mut self, backwards: bool) -> ShellAction {
        self.address_focused = false;
        self.address_selected_all = false;
        self.find_focused = false;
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
            tab.scroll_y = (hit.rect.y - pad).clamp(0.0, max_scroll);
        } else if hit.rect.y + hit.rect.height > tab.scroll_y + lh - pad {
            tab.scroll_y = (hit.rect.y + hit.rect.height + pad - lh).clamp(0.0, max_scroll);
        }
    }

    pub(super) fn handle_enter_focused(&mut self) -> ShellAction {
        let Some(hit) = self.active().doc.focused_node_info() else {
            return ShellAction::None;
        };
        if let Some(href) = hit.href {
            let dl_override = Self::link_download_override(&self.active().raw_html, &href);
            self.follow_or_download_link(&href, dl_override);
            return ShellAction::Redraw;
        }
        let nid = hit.node_id;
        let sub = {
            let tab = &mut self.tabs[self.active_tab];
            let _ = tab.doc.activate_control(nid);
            tab.doc.submit_form_for_node(nid)
        };
        if let Some(form_sub) = sub {
            self.submit_form(form_sub);
        }
        ShellAction::Redraw
    }

    pub(super) fn handle_space_activate(&mut self) -> ShellAction {
        if self.address_focused
            || (self.find_bar_open && self.find_focused)
            || self.active().doc.focused_is_text_input()
        {
            return self.handle_text_input(" ");
        }
        let Some(hit) = self.active().doc.focused_node_info() else {
            return self.handle_key_action(KeyAction::PageDown);
        };
        let nid = hit.node_id;
        let (activated, sub) = {
            let tab = &mut self.tabs[self.active_tab];
            let act = tab.doc.activate_control(nid);
            let sub = tab.doc.submit_form_for_node(nid);
            (act, sub)
        };
        if let Some(form_sub) = sub {
            self.submit_form(form_sub);
            return ShellAction::Redraw;
        }
        if activated {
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
        let base_url = self.active().url.clone();
        let resolved = net::resolve_url(&base_url, raw_href);
        if !net::is_link_navigation_allowed(&base_url, &resolved) {
            return;
        }
        if let Some(override_name) = download_override {
            self.start_download(&resolved, override_name);
        } else {
            self.navigate_or_async(&resolved);
        }
    }
}
