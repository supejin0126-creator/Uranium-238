use crate::engine::{HitTestResult, InputKey};

use super::{
    BrowserShell, KeyAction, ShellAction, CHROME_TOP_HEIGHT, MAX_ZOOM, MIN_ZOOM, TAB_BAR_HEIGHT,
};

impl BrowserShell {
    /// Scroll at `last_mouse_pos` (DevTools panel, inner scrollable container, or outer page).
    pub fn handle_scroll(&mut self, delta_y_px: f32) -> ShellAction {
        let (mx, my) = self.last_mouse_pos;
        if self
            .devtools_panel_rect()
            .is_some_and(|panel| panel.contains(mx, my))
        {
            return self.handle_devtools_scroll(delta_y_px);
        }

        let z = self.active().zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if let Some((vp_x, vp_y)) = self.screen_to_page_coords(mx, my) {
            let tab = &mut self.tabs[self.active_tab];
            // PageDocument::scroll_element_at uses positive delta_y = scroll down.
            if tab
                .doc
                .scroll_element_at(vp_x, vp_y, tab.scroll_y, -delta_y_px / z)
            {
                return ShellAction::Redraw;
            }
        }

        let (_, lh) = self.layout_dimensions_for(z);
        let tab = &mut self.tabs[self.active_tab];
        let max_scroll = (tab.doc.content_height() - lh).max(0.0);
        let prev = tab.scroll_y;
        tab.clear_smooth_scroll();
        tab.scroll_y = (tab.scroll_y - delta_y_px / z).clamp(0.0, max_scroll);
        if (tab.scroll_y - prev).abs() > 0.01 {
            self.sync_active_viewport_scroll();
            ShellAction::Redraw
        } else {
            ShellAction::None
        }
    }

    /// Update pointer coordinates and scroll at `(x, y)` (inner scrollable container first).
    pub fn handle_scroll_at(&mut self, x: f32, y: f32, delta_y_px: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        self.handle_scroll(delta_y_px)
    }

    /// Hit-test document/fixed coordinates under screen `(x, y)` if inside the page viewport.
    pub fn hit_test_at_screen(&self, x: f32, y: f32) -> Option<HitTestResult> {
        let (vp_x, vp_y) = self.screen_to_page_coords(x, y)?;
        let tab = self.active();
        tab.doc.hit_test_viewport(vp_x, vp_y, tab.scroll_y)
    }

    pub fn handle_mouse_move(&mut self, x: f32, y: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        if self.dragging_selection {
            let dx = x - self.drag_start_screen.0;
            let dy = y - self.drag_start_screen.1;
            if dx * dx + dy * dy >= 16.0 {
                self.drag_moved = true;
                self.update_drag_selection(x, y);
                return ShellAction::Redraw;
            }
        }

        let over_menu = self
            .context_menu
            .as_ref()
            .is_some_and(|m| m.rect().contains(x, y));
        let over_find = self.find_bar_open && self.find_bar_rect().contains(x, y);
        let page_coords = self.screen_to_page_coords(x, y);

        let mut redraw = over_menu;
        if let Some((vp_x, vp_y)) = page_coords.filter(|_| !over_find && !over_menu) {
            let tab = &mut self.tabs[self.active_tab];
            let (visual_changed, next_pointer, next_href) =
                tab.doc.hover_state_at(vp_x, vp_y, tab.scroll_y);
            if visual_changed {
                redraw = true;
            }
            if next_pointer != self.pointer_cursor {
                self.pointer_cursor = next_pointer;
                redraw = true;
            }
            if next_href != self.hover_href {
                self.hover_href = next_href;
                redraw = true;
            }
        } else {
            let tab = &mut self.tabs[self.active_tab];
            let (visual_changed, _, _) = tab.doc.hover_state_at(-1.0, -1.0, 0.0);
            if visual_changed {
                redraw = true;
            }
            if self.pointer_cursor {
                self.pointer_cursor = false;
                redraw = true;
            }
            if self.hover_href.is_some() {
                self.hover_href = None;
                redraw = true;
            }
        }

        if redraw {
            ShellAction::Redraw
        } else {
            ShellAction::None
        }
    }

    pub fn handle_mouse_down(&mut self, x: f32, y: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        if self.context_menu.is_some() {
            let _ = self.handle_context_menu_click(x, y);
            return ShellAction::Redraw;
        }
        let in_page = self.screen_to_page_coords(x, y).is_some();
        if !in_page || (self.find_bar_open && self.find_bar_rect().contains(x, y)) {
            return self.handle_click(x, y);
        }
        self.clear_selection();
        self.dragging_selection = true;
        self.drag_start_screen = (x, y);
        self.drag_moved = false;
        ShellAction::Redraw
    }

    pub fn handle_mouse_up(&mut self, x: f32, y: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        if !self.dragging_selection {
            return ShellAction::None;
        }
        self.dragging_selection = false;
        if self.drag_moved {
            self.update_drag_selection(x, y);
            ShellAction::Redraw
        } else {
            self.handle_click(x, y)
        }
    }

    fn update_drag_selection(&mut self, x: f32, y: f32) {
        let pv = self.page_viewport_rect();
        let tab = self.active();
        let z = tab.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let scroll = tab.scroll_y;
        let start_doc_x = (self.drag_start_screen.0 - pv.x) / z;
        let start_doc_y = (self.drag_start_screen.1 - pv.y) / z + scroll;
        let end_doc_x = (x - pv.x) / z;
        let end_doc_y = (y - pv.y) / z + scroll;
        let (rects, text) =
            tab.doc
                .select_text_in_range(start_doc_x, start_doc_y, end_doc_x, end_doc_y);
        self.selection_rects = rects;
        self.selected_text = text;
    }

    pub(super) fn clear_selection(&mut self) {
        self.dragging_selection = false;
        self.drag_moved = false;
        self.selection_rects.clear();
        self.selected_text.clear();
    }

    pub fn handle_click(&mut self, x: f32, y: f32) -> ShellAction {
        self.last_mouse_pos = (x, y);
        if self.context_menu.is_some() {
            let _ = self.handle_context_menu_click(x, y);
            return ShellAction::Redraw;
        }
        // 1. Tab bar clicks
        if (0.0..TAB_BAR_HEIGHT).contains(&y) {
            self.address_focused = false;
            self.address_selected_all = false;
            self.find_focused = false;
            let layout = self.compute_chrome_layout();
            for (idx, tab_rect) in layout.tab_rects.iter().enumerate() {
                if tab_rect.contains(x, y) {
                    if let Some(close_rect) = layout.tab_close_rects.get(idx) {
                        if close_rect.contains(x, y) {
                            self.close_tab(idx);
                            return ShellAction::Redraw;
                        }
                    }
                    self.switch_tab(idx);
                    return ShellAction::Redraw;
                }
            }
            if layout.new_tab_rect.contains(x, y) {
                self.new_tab("twfwb://welcome");
                return ShellAction::Redraw;
            }
            return ShellAction::None;
        }

        // 2. Nav / Address bar clicks
        if (TAB_BAR_HEIGHT..CHROME_TOP_HEIGHT).contains(&y) {
            self.find_focused = false;
            self.devtools.console_focused = false;
            let layout = self.compute_chrome_layout();
            if layout.back_rect.contains(x, y) {
                self.go_back();
                return ShellAction::Redraw;
            }
            if layout.fwd_rect.contains(x, y) {
                self.go_forward();
                return ShellAction::Redraw;
            }
            if layout.reload_rect.contains(x, y) {
                self.reload();
                return ShellAction::Redraw;
            }
            if layout.zoom_rect.contains(x, y) {
                return self.reset_zoom();
            }
            if layout.bookmarks_bar_btn_rect.contains(x, y) {
                return self.toggle_bookmarks_bar();
            }
            if layout.bookmark_rect.contains(x, y) {
                self.toggle_bookmark_active();
                return ShellAction::Redraw;
            }
            if layout.devtools_rect.contains(x, y) {
                return self.toggle_devtools();
            }
            if layout.go_rect.contains(x, y) {
                let target = self.address_input.clone();
                self.navigate_or_async(&target);
                return ShellAction::Redraw;
            }
            if layout.address_rect.contains(x, y) {
                self.tabs[self.active_tab].doc.focus_node(None);
                if !self.address_focused {
                    self.address_focused = true;
                    self.address_selected_all = true;
                    self.cursor_byte_idx = self.address_input.len();
                } else {
                    self.address_selected_all = false;
                    self.cursor_byte_idx = self.address_input.len();
                }
                return ShellAction::Redraw;
            }
            self.address_focused = false;
            self.address_selected_all = false;
            return ShellAction::Redraw;
        }

        // 2b. Optional Bookmarks Bar clicks (Ctrl+Shift+B)
        if self.bookmarks_bar_rect().is_some_and(|r| r.contains(x, y)) {
            self.address_focused = false;
            self.address_selected_all = false;
            self.find_focused = false;
            self.devtools.console_focused = false;
            return self.handle_bookmarks_bar_click(x, y);
        }

        // 3. Floating Find-in-page bar clicks
        if self.find_bar_open && self.find_bar_rect().contains(x, y) {
            self.address_focused = false;
            self.address_selected_all = false;
            self.devtools.console_focused = false;
            let fb = self.find_bar_layout();
            if fb.prev_rect.contains(x, y) {
                self.step_find_match(-1);
            } else if fb.next_rect.contains(x, y) {
                self.step_find_match(1);
            } else if fb.close_rect.contains(x, y) {
                self.close_find_bar();
            } else if fb.input_rect.contains(x, y) {
                self.find_focused = true;
                self.tabs[self.active_tab].doc.focus_node(None);
            }
            return ShellAction::Redraw;
        }

        // 4. Docked DevTools panel clicks
        if self
            .devtools_panel_rect()
            .is_some_and(|panel| panel.contains(x, y))
        {
            self.address_focused = false;
            self.address_selected_all = false;
            self.find_focused = false;
            return self.handle_devtools_click(x, y);
        }

        // 5. Page content clicks (JS click/change/submit events, links, form controls, focus)
        self.handle_page_click(x, y)
    }

    pub fn handle_text_input(&mut self, text: &str) -> ShellAction {
        if text.is_empty() {
            return ShellAction::None;
        }
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return ShellAction::None;
        }

        if self.address_focused {
            if self.address_selected_all {
                self.address_input.clear();
                self.cursor_byte_idx = 0;
                self.address_selected_all = false;
            }
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            self.address_input.insert_str(idx, &clean);
            self.cursor_byte_idx = idx + clean.len();
            return ShellAction::Redraw;
        }

        if self.find_bar_open && self.find_focused {
            self.find_query.push_str(&clean);
            self.refresh_find_matches();
            return ShellAction::Redraw;
        }

        if self.devtools_console_is_focused() {
            self.devtools.console_input.push_str(&clean);
            return ShellAction::Redraw;
        }

        if self.active().doc.focused_is_text_input() {
            let mut changed = false;
            for ch in clean.chars() {
                if self.tabs[self.active_tab].doc.handle_focused_text_input(ch) {
                    changed = true;
                }
            }
            if changed {
                self.notify_focused_text_input_changed();
                return ShellAction::Redraw;
            }
        }

        ShellAction::None
    }

    /// Return the text that `Ctrl+C` should copy right now, if any.
    pub fn copy_text_for_shortcut(&self) -> Option<String> {
        if self.address_focused {
            return (!self.address_input.is_empty()).then(|| self.address_input.clone());
        }
        if self.find_bar_open && self.find_focused {
            return (!self.find_query.is_empty()).then(|| self.find_query.clone());
        }
        (!self.selected_text.is_empty()).then(|| self.selected_text.clone())
    }

    pub fn handle_key_action(&mut self, action: KeyAction) -> ShellAction {
        match action {
            KeyAction::FocusAddress => {
                self.find_focused = false;
                self.devtools.console_focused = false;
                self.tabs[self.active_tab].doc.focus_node(None);
                self.address_focused = true;
                self.address_selected_all = true;
                self.cursor_byte_idx = self.address_input.len();
                ShellAction::Redraw
            }
            KeyAction::FindInPage => {
                self.address_focused = false;
                self.address_selected_all = false;
                self.devtools.console_focused = false;
                self.tabs[self.active_tab].doc.focus_node(None);
                self.find_bar_open = true;
                self.find_focused = true;
                self.refresh_find_matches();
                ShellAction::Redraw
            }
            KeyAction::ToggleBookmark => {
                self.toggle_bookmark_active();
                if self.active().url.eq_ignore_ascii_case("twfwb://bookmarks") {
                    self.reload();
                }
                ShellAction::Redraw
            }
            KeyAction::ToggleDevTools => self.toggle_devtools(),
            KeyAction::ToggleBookmarksBar => self.toggle_bookmarks_bar(),
            KeyAction::FocusNext => self.handle_tab_focus(false),
            KeyAction::FocusPrev => self.handle_tab_focus(true),
            KeyAction::ActivateFocused => self.handle_space_activate(),
            KeyAction::ViewSource => {
                self.open_view_source_tab();
                ShellAction::Redraw
            }
            KeyAction::OpenDownloads => {
                self.navigate_or_async("twfwb://downloads");
                ShellAction::Redraw
            }
            KeyAction::ZoomIn => self.zoom_in(),
            KeyAction::ZoomOut => self.zoom_out(),
            KeyAction::ZoomReset => self.reset_zoom(),
            KeyAction::Copy => ShellAction::None,
            KeyAction::Paste(pasted) => self.handle_text_input(&pasted),
            KeyAction::NewTab => {
                self.new_tab("twfwb://welcome");
                ShellAction::Redraw
            }
            KeyAction::CloseTab => {
                self.close_tab(self.active_tab);
                ShellAction::Redraw
            }
            KeyAction::TabSwitch => {
                if self.tabs.len() > 1 {
                    let next = (self.active_tab + 1) % self.tabs.len();
                    self.switch_tab(next);
                    ShellAction::Redraw
                } else {
                    ShellAction::None
                }
            }
            KeyAction::Reload => {
                self.reload();
                ShellAction::Redraw
            }
            KeyAction::Back => {
                if self.go_back() {
                    ShellAction::Redraw
                } else {
                    ShellAction::None
                }
            }
            KeyAction::Forward => {
                if self.go_forward() {
                    ShellAction::Redraw
                } else {
                    ShellAction::None
                }
            }
            KeyAction::Enter => {
                if self.address_focused {
                    let target = self.address_input.clone();
                    self.navigate_or_async(&target);
                    return ShellAction::Redraw;
                }
                if self.find_bar_open && self.find_focused {
                    self.step_find_match(1);
                    return ShellAction::Redraw;
                }
                if self.devtools_console_is_focused() {
                    return self.eval_devtools_console_input();
                }
                if self.active().doc.focused_is_text_input() {
                    let nid = self.active().doc.focused_node_info().map(|h| h.node_id);
                    if let Some(sub) = self.tabs[self.active_tab]
                        .doc
                        .handle_focused_key(InputKey::Enter)
                    {
                        if let Some(id) = nid {
                            self.submit_form_with_js_event(id, sub);
                        } else {
                            self.submit_form(sub);
                        }
                    }
                    return ShellAction::Redraw;
                }
                self.handle_enter_focused()
            }
            KeyAction::ShiftEnter => {
                if self.find_bar_open {
                    self.step_find_match(-1);
                    ShellAction::Redraw
                } else {
                    ShellAction::None
                }
            }
            KeyAction::Escape => {
                if self.context_menu.take().is_some() {
                    return ShellAction::Redraw;
                }
                if self.address_focused {
                    self.sync_address_bar_to_active_tab();
                    return ShellAction::Redraw;
                }
                if self.find_bar_open {
                    self.close_find_bar();
                    return ShellAction::Redraw;
                }
                if !self.selection_rects.is_empty() {
                    self.clear_selection();
                    return ShellAction::Redraw;
                }
                ShellAction::None
            }
            KeyAction::SelectAll => {
                if self.address_focused {
                    self.address_selected_all = true;
                    self.cursor_byte_idx = self.address_input.len();
                    ShellAction::Redraw
                } else {
                    ShellAction::None
                }
            }
            KeyAction::Backspace => self.handle_backspace(),
            KeyAction::Delete => self.handle_delete(),
            KeyAction::Left => self.handle_left(),
            KeyAction::Right => self.handle_right(),
            KeyAction::Home => self.handle_home(),
            KeyAction::End => self.handle_end(),
            KeyAction::Up => self.handle_scroll(48.0),
            KeyAction::Down => self.handle_scroll(-48.0),
            KeyAction::PageUp => {
                let (_, ch) = self.layout_dimensions_for(self.active().zoom);
                self.handle_scroll((ch * 0.85 * self.active().zoom).max(120.0))
            }
            KeyAction::PageDown => {
                let (_, ch) = self.layout_dimensions_for(self.active().zoom);
                self.handle_scroll(-(ch * 0.85 * self.active().zoom).max(120.0))
            }
        }
    }

    fn forward_focused_input_key(&mut self, key: InputKey) -> ShellAction {
        if self.active().doc.focused_is_text_input() {
            let _ = self.tabs[self.active_tab].doc.handle_focused_key(key);
            if matches!(key, InputKey::Backspace | InputKey::Delete) {
                self.notify_focused_text_input_changed();
            }
            ShellAction::Redraw
        } else {
            ShellAction::None
        }
    }

    fn handle_backspace(&mut self) -> ShellAction {
        if self.address_focused {
            if self.address_selected_all {
                self.address_input.clear();
                self.cursor_byte_idx = 0;
                self.address_selected_all = false;
                return ShellAction::Redraw;
            }
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            if idx > 0 {
                if let Some((prev_idx, _)) = self.address_input[..idx].char_indices().last() {
                    self.address_input.remove(prev_idx);
                    self.cursor_byte_idx = prev_idx;
                    return ShellAction::Redraw;
                }
            }
            return ShellAction::None;
        }
        if self.find_bar_open && self.find_focused {
            if self.find_query.pop().is_some() {
                self.refresh_find_matches();
                return ShellAction::Redraw;
            }
            return ShellAction::None;
        }
        if self.devtools_console_is_focused() {
            self.devtools.console_input.pop();
            return ShellAction::Redraw;
        }
        self.forward_focused_input_key(InputKey::Backspace)
    }

    fn handle_delete(&mut self) -> ShellAction {
        if self.address_focused {
            if self.address_selected_all {
                self.address_input.clear();
                self.cursor_byte_idx = 0;
                self.address_selected_all = false;
                return ShellAction::Redraw;
            }
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            if idx < self.address_input.len() {
                self.address_input.remove(idx);
                return ShellAction::Redraw;
            }
            return ShellAction::None;
        }
        if self.devtools_console_is_focused() {
            self.devtools.console_input.clear();
            return ShellAction::Redraw;
        }
        self.forward_focused_input_key(InputKey::Delete)
    }

    fn handle_left(&mut self) -> ShellAction {
        if self.address_focused {
            self.address_selected_all = false;
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            if let Some((prev_idx, _)) = self.address_input[..idx].char_indices().last() {
                self.cursor_byte_idx = prev_idx;
            }
            return ShellAction::Redraw;
        }
        self.forward_focused_input_key(InputKey::Left)
    }

    fn handle_right(&mut self) -> ShellAction {
        if self.address_focused {
            self.address_selected_all = false;
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            if let Some(ch) = self.address_input[idx..].chars().next() {
                self.cursor_byte_idx = idx + ch.len_utf8();
            }
            return ShellAction::Redraw;
        }
        self.forward_focused_input_key(InputKey::Right)
    }

    fn handle_home(&mut self) -> ShellAction {
        if self.address_focused {
            self.address_selected_all = false;
            self.cursor_byte_idx = 0;
            return ShellAction::Redraw;
        }
        if self.active().doc.focused_is_text_input() {
            return self.forward_focused_input_key(InputKey::Home);
        }
        self.tabs[self.active_tab].clear_smooth_scroll();
        self.tabs[self.active_tab].scroll_y = 0.0;
        self.sync_active_viewport_scroll();
        ShellAction::Redraw
    }

    fn handle_end(&mut self) -> ShellAction {
        if self.address_focused {
            self.address_selected_all = false;
            self.cursor_byte_idx = self.address_input.len();
            return ShellAction::Redraw;
        }
        if self.active().doc.focused_is_text_input() {
            return self.forward_focused_input_key(InputKey::End);
        }
        let (_, ch) = self.layout_dimensions_for(self.active().zoom);
        let tab = &mut self.tabs[self.active_tab];
        tab.clear_smooth_scroll();
        tab.scroll_y = (tab.doc.content_height() - ch).max(0.0);
        self.sync_active_viewport_scroll();
        ShellAction::Redraw
    }

    pub(super) fn clamp_char_boundary(&self, idx: usize) -> usize {
        let mut clamped = idx.min(self.address_input.len());
        while clamped > 0 && !self.address_input.is_char_boundary(clamped) {
            clamped -= 1;
        }
        clamped
    }
}
