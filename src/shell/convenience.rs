use std::time::Instant;

use crate::engine::{Color, DisplayCommand, Rect};
use crate::storage::{BrowserStorage, SessionTabEntry};

use super::{BrowserShell, KeyAction, ShellAction, TabState, STATUS_BAR_HEIGHT};

const MAX_CLOSED_TABS: usize = 16;
const TOAST_DURATION_MS: u64 = 2500;

pub(super) const READER_MODE_CSS: &str = "\
body { max-width: 740px !important; margin: 24px auto !important; padding: 28px 34px !important; \
line-height: 1.7 !important; font-size: 17px !important; background-color: #0f172a !important; \
color: #e2e8f0 !important; } \
h1, h2, h3 { color: #f8fafc !important; line-height: 1.35 !important; } \
p, li { color: #e2e8f0 !important; } \
img { max-width: 100% !important; height: auto !important; } \
a { color: #38bdf8 !important; } \
pre, code { max-width: 100% !important; }";

/// Snapshot of a recently closed tab saved for `Ctrl+Shift+T` recovery.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTabEntry {
    pub url: String,
    pub title: String,
    pub scroll_y: f32,
    pub history: Vec<String>,
    pub history_idx: usize,
}

impl TabState {
    pub(super) fn clone_snapshot(&self) -> ClosedTabEntry {
        ClosedTabEntry {
            url: self.url.trim().to_string(),
            title: self.title.clone(),
            scroll_y: self.scroll_y,
            history: self.history.clone(),
            history_idx: self.history_idx,
        }
    }
}

impl BrowserShell {
    /// Displays an ephemeral HUD toast notification for 2.5 seconds.
    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_banner = Some((msg.into(), Instant::now()));
    }

    pub(super) fn remaining_toast_ms(&self) -> Option<u64> {
        let (_, at) = self.toast_banner.as_ref()?;
        let elapsed = at.elapsed().as_millis() as u64;
        if elapsed < TOAST_DURATION_MS {
            Some(TOAST_DURATION_MS - elapsed)
        } else {
            Some(0)
        }
    }

    pub(super) fn expire_toast_if_elapsed(&mut self) -> bool {
        if let Some((_, at)) = &self.toast_banner {
            if at.elapsed().as_millis() as u64 >= TOAST_DURATION_MS {
                self.toast_banner = None;
                return true;
            }
        }
        false
    }

    pub(super) fn push_closed_tab_snapshot_raw(&mut self, entry: ClosedTabEntry) {
        if entry.url.is_empty() {
            return;
        }
        if self.closed_tabs.len() >= MAX_CLOSED_TABS {
            self.closed_tabs.remove(0);
        }
        self.closed_tabs.push(entry);
    }

    /// Reopens the most recently closed tab (`Ctrl+Shift+T`) along with its history and scroll offset.
    pub fn reopen_closed_tab(&mut self) -> ShellAction {
        let Some(entry) = self.closed_tabs.pop() else {
            return ShellAction::None;
        };
        self.new_tab(&entry.url);
        let idx = self.active_tab;
        let tab_zoom = self.tabs[idx].zoom;
        let is_loading = self.tabs[idx].is_loading;
        let (_, lh) = self.layout_dimensions_for(tab_zoom);
        if let Some(tab) = self.tabs.get_mut(idx) {
            if !entry.history.is_empty() {
                tab.history = entry.history;
                tab.history_idx = entry.history_idx.min(tab.history.len() - 1);
            }
            if is_loading {
                tab.pending_restore_scroll_y = Some(entry.scroll_y);
            } else {
                let max_scroll = (tab.doc.content_height() - lh).max(0.0);
                tab.scroll_y = entry.scroll_y.clamp(0.0, max_scroll);
            }
        }
        if !is_loading {
            self.sync_active_viewport_scroll();
        }
        let label = if entry.title.trim().is_empty() {
            entry.url
        } else {
            entry.title
        };
        self.show_toast(format!("Reopened tab: {label}"));
        ShellAction::Redraw
    }

    /// Duplicates the currently active tab (`Ctrl+Shift+D`) including its history, zoom, and reader mode.
    pub fn duplicate_current_tab(&mut self) -> ShellAction {
        let src = self.active();
        let url = src.url.clone();
        let history = src.history.clone();
        let history_idx = src.history_idx;
        let scroll_y = src.scroll_y;
        let zoom = src.zoom;
        let reader_mode = src.reader_mode;

        self.new_tab(&url);
        let idx = self.active_tab;
        if let Some(tab) = self.tabs.get_mut(idx) {
            if !history.is_empty() {
                tab.history = history;
                tab.history_idx = history_idx.min(tab.history.len() - 1);
            }
            tab.zoom = zoom;
            tab.reader_mode = reader_mode;
            if tab.is_loading {
                tab.pending_restore_scroll_y = Some(scroll_y);
            }
        }
        if !self.tabs[idx].is_loading {
            if reader_mode {
                let target_url = self.tabs[idx].url.clone();
                let html = self.tabs[idx].raw_html.clone();
                let extra_css = self.tabs[idx].extra_css.clone();
                let scripts = self.tabs[idx].external_scripts.clone();
                let (cw, ch) = self.layout_dimensions_for(zoom);
                let mut doc = self.render_doc_with_resources_and_storage(
                    idx,
                    &target_url,
                    &html,
                    &format!("{extra_css}\n{READER_MODE_CSS}"),
                    &scripts,
                    (cw, ch),
                );
                let max_scroll = (doc.content_height() - ch).max(0.0);
                let sy = scroll_y.clamp(0.0, max_scroll);
                doc.sync_viewport_scroll(sy, cw, ch);
                self.tabs[idx].doc = doc;
                self.tabs[idx].scroll_y = sy;
            } else {
                let (_, lh) = self.layout_dimensions_for(zoom);
                let max_scroll = (self.tabs[idx].doc.content_height() - lh).max(0.0);
                self.tabs[idx].scroll_y = scroll_y.clamp(0.0, max_scroll);
                self.sync_active_viewport_scroll();
            }
        }
        self.show_toast("Duplicated tab");
        ShellAction::Redraw
    }

    /// Switches to the previous tab wrapping around (`Ctrl+Shift+Tab` / `Ctrl+PageUp`).
    pub fn switch_prev_tab(&mut self) -> ShellAction {
        if self.tabs.len() <= 1 {
            return ShellAction::None;
        }
        let prev = if self.active_tab == 0 {
            self.tabs.len() - 1
        } else {
            self.active_tab - 1
        };
        self.switch_tab(prev);
        ShellAction::Redraw
    }

    /// Jumps to tab ordinal (`0..=7` => exact tab, `8` (`Ctrl+9`) => last tab).
    pub fn jump_to_tab_ordinal(&mut self, zero_based: usize) -> ShellAction {
        if self.tabs.is_empty() {
            return ShellAction::None;
        }
        let target = if zero_based >= 8 {
            self.tabs.len() - 1
        } else if zero_based < self.tabs.len() {
            zero_based
        } else {
            return ShellAction::None;
        };
        if target == self.active_tab {
            return ShellAction::None;
        }
        self.switch_tab(target);
        ShellAction::Redraw
    }

    /// Toggles clean Reader Mode styling on the active tab (`Alt+R`).
    pub fn toggle_reader_mode(&mut self) -> ShellAction {
        let idx = self.active_tab;
        let next_state = !self.tabs[idx].reader_mode;
        self.tabs[idx].reader_mode = next_state;
        let url = self.tabs[idx].url.clone();
        let html = self.tabs[idx].raw_html.clone();
        let base_css = self.tabs[idx].extra_css.clone();
        let scripts = self.tabs[idx].external_scripts.clone();
        let combined_css = if next_state {
            format!("{base_css}\n{READER_MODE_CSS}")
        } else {
            base_css
        };
        let (cw, ch) = self.layout_dimensions_for(self.tabs[idx].zoom);
        let mut doc = self.render_doc_with_resources_and_storage(
            idx,
            &url,
            &html,
            &combined_css,
            &scripts,
            (cw, ch),
        );
        let sizes = self.tabs[idx].image_sizes.clone();
        if !sizes.is_empty() {
            doc.update_image_sizes(&sizes, cw, ch);
        }
        let max_scroll = (doc.content_height() - ch).max(0.0);
        let next_scroll = self.tabs[idx].scroll_y.clamp(0.0, max_scroll);
        doc.sync_viewport_scroll(next_scroll, cw, ch);
        self.tabs[idx].doc = doc;
        self.tabs[idx].scroll_y = next_scroll;
        self.tabs[idx].layout_dirty = false;
        self.clear_selection();
        if self.find_bar_open {
            self.refresh_find_matches();
        }
        self.show_toast(if next_state {
            "Reader Mode ON"
        } else {
            "Reader Mode OFF"
        });
        ShellAction::Redraw
    }

    /// Queues the current page URL for OS clipboard copy and shows a HUD confirmation toast.
    pub fn copy_page_url(&mut self) -> ShellAction {
        let url = self.active().url.clone();
        if url.is_empty() {
            return ShellAction::None;
        }
        self.pending_clipboard_text = Some(url);
        self.show_toast("Copied page URL");
        ShellAction::Redraw
    }

    /// Smoothly jumps back to top of the current page (`Scroll to Top`).
    pub fn scroll_to_top(&mut self) -> ShellAction {
        let tab = &mut self.tabs[self.active_tab];
        if tab.scroll_y <= 0.01 {
            return ShellAction::None;
        }
        tab.clear_smooth_scroll();
        tab.scroll_y = 0.0;
        self.sync_active_viewport_scroll();
        ShellAction::Redraw
    }

    /// Saves open tab URLs, scroll positions, and active index into `self.storage`.
    pub fn save_session_to_storage(&mut self) {
        let entries: Vec<SessionTabEntry> = self
            .tabs
            .iter()
            .map(|t| SessionTabEntry {
                url: t.url.clone(),
                scroll_y: t.scroll_y,
            })
            .collect();
        self.storage.save_session(self.active_tab, &entries);
    }

    /// Constructs a shell restoring previously persisted open tabs when present, else `uranium://welcome`.
    pub fn with_session_restore(viewport_w: f32, viewport_h: f32, storage: BrowserStorage) -> Self {
        let mut shell = Self::with_storage_deferred(viewport_w, viewport_h, storage);
        shell.start_gui_session(None);
        shell
    }

    /// Starts the initial URL or restores the saved session after `TextMeasurer` and `NetWorkerPool`
    /// have been attached, avoiding blocking network I/O on the GUI thread when async mode is enabled.
    pub fn start_gui_session(&mut self, initial_url: Option<&str>) {
        if let Some(url) = initial_url {
            if self.net_pool.is_some() {
                self.start_async_load(0, url, false);
            } else {
                self.load_tab_sync(0, url, false);
                self.sync_address_bar_to_active_tab();
            }
            return;
        }
        let Some(snap) = self.storage.load_session() else {
            if self.net_pool.is_some() {
                self.start_async_load(0, "uranium://welcome", false);
            } else {
                self.load_tab_sync(0, "uranium://welcome", false);
                self.sync_address_bar_to_active_tab();
            }
            return;
        };

        self.tabs[0].pending_restore_scroll_y = Some(snap.tabs[0].scroll_y);
        if self.net_pool.is_some() {
            self.start_async_load(0, &snap.tabs[0].url, false);
        } else {
            self.load_tab_sync(0, &snap.tabs[0].url, false);
            self.sync_address_bar_to_active_tab();
        }
        for entry in snap.tabs.iter().skip(1) {
            self.new_tab(&entry.url);
            let last = self.tabs.len() - 1;
            if self.tabs[last].is_loading {
                self.tabs[last].pending_restore_scroll_y = Some(entry.scroll_y);
            } else {
                let (_, lh) = self.layout_dimensions_for(self.tabs[last].zoom);
                let max_s = (self.tabs[last].doc.content_height() - lh).max(0.0);
                self.tabs[last].scroll_y = entry.scroll_y.clamp(0.0, max_s);
                self.sync_active_viewport_scroll();
            }
        }
        let target = snap.active_tab.min(self.tabs.len() - 1);
        if target != self.active_tab {
            self.switch_tab(target);
        }
    }

    pub(super) fn handle_extra_key_action(&mut self, action: KeyAction) -> ShellAction {
        match action {
            KeyAction::ReopenClosedTab => self.reopen_closed_tab(),
            KeyAction::DuplicateTab => self.duplicate_current_tab(),
            KeyAction::PrevTab => self.switch_prev_tab(),
            KeyAction::JumpToTab(idx) => self.jump_to_tab_ordinal(idx),
            KeyAction::OpenHistory => {
                self.navigate_or_async("uranium://history");
                ShellAction::Redraw
            }
            KeyAction::OpenBookmarks => {
                self.navigate_or_async("uranium://bookmarks");
                ShellAction::Redraw
            }
            KeyAction::GoHome => {
                self.navigate_or_async("uranium://welcome");
                ShellAction::Redraw
            }
            KeyAction::FindNext => {
                if !self.find_bar_open {
                    self.find_bar_open = true;
                    self.find_focused = true;
                    self.refresh_find_matches();
                } else {
                    self.step_find_match(1);
                }
                ShellAction::Redraw
            }
            KeyAction::FindPrev => {
                if !self.find_bar_open {
                    self.find_bar_open = true;
                    self.find_focused = true;
                    self.refresh_find_matches();
                } else {
                    self.step_find_match(-1);
                }
                ShellAction::Redraw
            }
            KeyAction::ToggleReaderMode => self.toggle_reader_mode(),
            _ => ShellAction::None,
        }
    }

    pub(super) fn append_toast_commands(&self, cmds: &mut Vec<DisplayCommand>) {
        let Some((msg, at)) = &self.toast_banner else {
            return;
        };
        if at.elapsed().as_millis() as u64 >= TOAST_DURATION_MS {
            return;
        }
        let text = if msg.chars().count() > 48 {
            let cut: String = msg.chars().take(47).collect();
            format!("{cut}…")
        } else {
            msg.clone()
        };
        let w = (text.chars().count() as f32 * 7.8 + 28.0).clamp(140.0, 360.0);
        let h = 30.0;
        let x = (self.viewport_w - w - 16.0).max(8.0);
        let y = (self.viewport_h - STATUS_BAR_HEIGHT - h - 12.0).max(8.0);
        let rect = Rect::new(x, y, w, h);
        cmds.push(DisplayCommand::SolidRect {
            rect,
            color: Color::rgb(15, 23, 42),
            border_radius: 8.0,
        });
        cmds.push(DisplayCommand::Border {
            rect,
            width: 1.0,
            color: Color::rgb(56, 189, 248),
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(x + 12.0, y + 7.0, w - 24.0, 18.0),
            text,
            color: Color::rgb(241, 245, 249),
            font_size: 12.0,
            bold: true,
        });
    }
}
