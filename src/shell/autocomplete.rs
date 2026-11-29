use std::collections::HashSet;

use crate::engine::{Color, DisplayCommand, InputKey, Rect};

use super::{BrowserShell, ShellAction};

const MAX_SUGGESTIONS: usize = 6;
const DROPDOWN_ROW_H: f32 = 28.0;
const DROPDOWN_PAD_Y: f32 = 4.0;

const BUILTIN_SUGGESTIONS: &[(&str, &str)] = &[
    ("uranium://welcome", "Welcome — Uranium-238 Portal"),
    ("uranium://motion-lab", "Motion Lab — CSS Animation & Compositor"),
    ("uranium://async-lab", "Async JS Lab — Promise, fetch(), Timers"),
    ("uranium://js-lab", "JS Engine Lab — DOM, Events, REPL"),
    ("uranium://lab", "Modern CSS Lab — Grid, SVG, Forms"),
    ("uranium://bench", "Performance Benchmark Suite"),
    ("uranium://arch", "Engine Pipeline Architecture"),
    ("uranium://bookmarks", "Saved Bookmarks"),
    ("uranium://history", "Browsing History"),
    ("uranium://downloads", "Downloads Manager"),
    ("uranium://storage", "Web Storage Inspector"),
];

/// Origin category for an address bar autocomplete suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionSource {
    Bookmark,
    History,
    Builtin,
}

/// Single omnibox dropdown suggestion item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmniboxSuggestion {
    pub url: String,
    pub title: String,
    pub source: SuggestionSource,
}

/// UI state for the omnibox autocomplete popup below the address bar.
#[derive(Debug, Clone, Default)]
pub struct AutocompleteState {
    pub items: Vec<OmniboxSuggestion>,
    pub selected_idx: Option<usize>,
    pub visible: bool,
}

impl BrowserShell {
    /// Recomputes up to 6 matching omnibox suggestions from bookmarks, history, and built-in pages.
    pub fn refresh_autocomplete(&mut self) {
        if !self.address_focused {
            self.dismiss_autocomplete();
            return;
        }
        let query = self.address_input.trim().to_ascii_lowercase();
        let mut seen = HashSet::new();
        let mut scored: Vec<(u8, OmniboxSuggestion)> = Vec::new();

        for b in self.storage.bookmarks() {
            if let Some(rank) = score_suggestion(&query, &b.url, &b.title, 0) {
                if seen.insert(b.url.clone()) {
                    scored.push((
                        rank,
                        OmniboxSuggestion {
                            url: b.url.clone(),
                            title: b.title.clone(),
                            source: SuggestionSource::Bookmark,
                        },
                    ));
                }
            }
        }
        for h in self.storage.history().iter().rev() {
            if let Some(rank) = score_suggestion(&query, &h.url, &h.title, 1) {
                if seen.insert(h.url.clone()) {
                    scored.push((
                        rank,
                        OmniboxSuggestion {
                            url: h.url.clone(),
                            title: h.title.clone(),
                            source: SuggestionSource::History,
                        },
                    ));
                }
            }
        }
        for &(url, title) in BUILTIN_SUGGESTIONS {
            if let Some(rank) = score_suggestion(&query, url, title, 2) {
                if seen.insert(url.to_string()) {
                    scored.push((
                        rank,
                        OmniboxSuggestion {
                            url: url.to_string(),
                            title: title.to_string(),
                            source: SuggestionSource::Builtin,
                        },
                    ));
                }
            }
        }

        scored.sort_by_key(|(rank, _)| *rank);
        scored.truncate(MAX_SUGGESTIONS);
        let items: Vec<OmniboxSuggestion> = scored.into_iter().map(|(_, item)| item).collect();
        self.autocomplete.visible = !items.is_empty();
        self.autocomplete.items = items;
        self.autocomplete.selected_idx = None;
    }

    /// Hides the omnibox suggestion popup and clears its selection.
    pub fn dismiss_autocomplete(&mut self) {
        self.autocomplete.visible = false;
        self.autocomplete.items.clear();
        self.autocomplete.selected_idx = None;
    }

    /// Cycles through omnibox suggestions using `Up`/`Down` and updates the address bar preview.
    pub fn move_autocomplete_selection(&mut self, delta: isize) -> ShellAction {
        if !self.autocomplete.visible {
            self.refresh_autocomplete();
        }
        let len = self.autocomplete.items.len();
        if len == 0 {
            return ShellAction::None;
        }
        let next = match self.autocomplete.selected_idx {
            None => {
                if delta >= 0 {
                    0
                } else {
                    len - 1
                }
            }
            Some(cur) => (cur as isize + delta).rem_euclid(len as isize) as usize,
        };
        self.autocomplete.selected_idx = Some(next);
        self.address_input = self.autocomplete.items[next].url.clone();
        self.address_selected_all = false;
        self.cursor_byte_idx = self.address_input.len();
        ShellAction::Redraw
    }

    /// Returns the screen bounding box of the omnibox dropdown when open.
    pub fn autocomplete_dropdown_rect(&self) -> Option<Rect> {
        if !self.address_focused || !self.autocomplete.visible || self.autocomplete.items.is_empty() {
            return None;
        }
        let layout = self.compute_chrome_layout();
        let addr = layout.address_rect;
        let h = DROPDOWN_PAD_Y * 2.0 + self.autocomplete.items.len() as f32 * DROPDOWN_ROW_H;
        Some(Rect::new(addr.x, addr.y + addr.height + 2.0, addr.width.max(240.0), h))
    }

    /// Navigates immediately if screen `(x, y)` hits an omnibox dropdown suggestion row.
    pub fn handle_autocomplete_click(&mut self, x: f32, y: f32) -> Option<ShellAction> {
        let rect = self.autocomplete_dropdown_rect()?;
        if !rect.contains(x, y) {
            return None;
        }
        let rel_y = y - rect.y - DROPDOWN_PAD_Y;
        if rel_y < 0.0 {
            return Some(ShellAction::Redraw);
        }
        let idx = (rel_y / DROPDOWN_ROW_H).floor() as usize;
        let target_url = self.autocomplete.items.get(idx)?.url.clone();
        self.dismiss_autocomplete();
        self.navigate_or_async(&target_url);
        Some(ShellAction::Redraw)
    }

    pub(super) fn append_autocomplete_commands(&self, cmds: &mut Vec<DisplayCommand>) {
        let Some(rect) = self.autocomplete_dropdown_rect() else {
            return;
        };
        cmds.push(DisplayCommand::SolidRect {
            rect,
            color: Color::rgb(15, 23, 42),
            border_radius: 7.0,
        });
        cmds.push(DisplayCommand::Border {
            rect,
            width: 1.0,
            color: Color::rgb(56, 189, 248),
        });
        cmds.push(DisplayCommand::PushClip { rect });

        let (mx, my) = self.last_mouse_pos;
        for (i, item) in self.autocomplete.items.iter().enumerate() {
            let row = Rect::new(
                rect.x + 4.0,
                rect.y + DROPDOWN_PAD_Y + i as f32 * DROPDOWN_ROW_H,
                rect.width - 8.0,
                DROPDOWN_ROW_H - 2.0,
            );
            let selected = self.autocomplete.selected_idx == Some(i) || row.contains(mx, my);
            if selected {
                cmds.push(DisplayCommand::SolidRect {
                    rect: row,
                    color: Color::rgb(30, 58, 138),
                    border_radius: 5.0,
                });
            }
            let (badge, badge_col) = match item.source {
                SuggestionSource::Bookmark => ("★", Color::rgb(251, 191, 36)),
                SuggestionSource::History => ("H", Color::rgb(148, 163, 184)),
                SuggestionSource::Builtin => ("B", Color::rgb(56, 189, 248)),
            };
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(row.x + 6.0, row.y + 5.0, 18.0, 18.0),
                text: badge.to_string(),
                color: badge_col,
                font_size: 12.0,
                bold: true,
            });
            let line = if item.title.is_empty() || item.title == item.url {
                item.url.clone()
            } else {
                format!("{} — {}", item.url, item.title)
            };
            cmds.push(DisplayCommand::Text {
                rect: Rect::new(row.x + 26.0, row.y + 5.0, (row.width - 34.0).max(20.0), 18.0),
                text: line,
                color: Color::rgb(241, 245, 249),
                font_size: 12.0,
                bold: false,
            });
        }
        cmds.push(DisplayCommand::PopClip);
    }

    pub(super) fn handle_backspace(&mut self) -> ShellAction {
        if self.address_focused {
            if self.address_selected_all {
                self.address_input.clear();
                self.cursor_byte_idx = 0;
                self.address_selected_all = false;
                self.refresh_autocomplete();
                return ShellAction::Redraw;
            }
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            if idx > 0 {
                if let Some((prev_idx, _)) = self.address_input[..idx].char_indices().last() {
                    self.address_input.remove(prev_idx);
                    self.cursor_byte_idx = prev_idx;
                    self.refresh_autocomplete();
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

    pub(super) fn handle_delete(&mut self) -> ShellAction {
        if self.address_focused {
            if self.address_selected_all {
                self.address_input.clear();
                self.cursor_byte_idx = 0;
                self.address_selected_all = false;
                self.refresh_autocomplete();
                return ShellAction::Redraw;
            }
            let idx = self.clamp_char_boundary(self.cursor_byte_idx);
            if idx < self.address_input.len() {
                self.address_input.remove(idx);
                self.refresh_autocomplete();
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

    pub(super) fn handle_left(&mut self) -> ShellAction {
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

    pub(super) fn handle_right(&mut self) -> ShellAction {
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

    pub(super) fn handle_home(&mut self) -> ShellAction {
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

    pub(super) fn handle_end(&mut self) -> ShellAction {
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

fn score_suggestion(query: &str, url: &str, title: &str, source_bias: u8) -> Option<u8> {
    if query.is_empty() {
        return Some(source_bias);
    }
    let url_l = url.to_ascii_lowercase();
    let title_l = title.to_ascii_lowercase();
    let short = url_l.strip_prefix("uranium://").unwrap_or(&url_l);
    if url_l.starts_with(query) || short.starts_with(query) {
        Some(source_bias)
    } else if url_l.contains(query) {
        Some(10 + source_bias)
    } else if title_l.contains(query) {
        Some(20 + source_bias)
    } else {
        None
    }
}
