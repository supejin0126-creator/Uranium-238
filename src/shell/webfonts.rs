use std::collections::{HashSet, VecDeque};

use crate::engine::css::normalize_font_family_key;
use crate::font::FontAtlas;
use crate::net::{self, NetworkLogEntry};

use super::BrowserShell;

const MAX_FONTS_PER_PAGE: usize = 32;
const MAX_FAILED_WEB_FONTS: usize = 512;

/// Decoded or fetched `@font-face` payload waiting to be registered on `FontAtlas`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWebFont {
    pub family: String,
    pub bold: bool,
    pub resolved_url: String,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
pub(super) struct WebFontShellState {
    pending: Vec<PendingWebFont>,
    queued_keys: HashSet<(String, bool, String)>,
    pending_keys: HashSet<(u64, u64, String, bool, String)>,
    failed_urls: HashSet<String>,
    failed_order: VecDeque<String>,
}

impl WebFontShellState {
    fn record_failed(&mut self, resolved_url: &str) {
        if self.failed_urls.contains(resolved_url) {
            return;
        }
        while self.failed_urls.len() >= MAX_FAILED_WEB_FONTS {
            if let Some(old) = self.failed_order.pop_front() {
                self.failed_urls.remove(&old);
            } else {
                break;
            }
        }
        self.failed_urls.insert(resolved_url.to_string());
        self.failed_order.push_back(resolved_url.to_string());
    }
}

impl BrowserShell {
    /// Drain pending web font payloads queued by sync or async `@font-face` loads.
    pub fn take_pending_web_fonts(&mut self) -> Vec<PendingWebFont> {
        std::mem::take(&mut self.web_fonts.pending)
    }

    /// Register any pending web fonts onto `atlas` and relayout active/dirty tabs if anything changed.
    pub fn apply_pending_web_fonts(&mut self, atlas: &mut FontAtlas) -> bool {
        let pending = self.take_pending_web_fonts();
        if pending.is_empty() {
            return false;
        }
        let mut registered_any = false;
        for wf in pending {
            match atlas.register_web_font(&wf.family, wf.bold, &wf.bytes) {
                Ok(true) => registered_any = true,
                Ok(false) => {}
                Err(_) => self.web_fonts.record_failed(&wf.resolved_url),
            }
        }
        if registered_any {
            let zoom = self.tabs[self.active_tab].zoom;
            let (lw, lh) = self.layout_dimensions_for(zoom);
            for (i, tab) in self.tabs.iter_mut().enumerate() {
                if i == self.active_tab {
                    tab.doc.invalidate_font_layout(lw, lh);
                    tab.layout_dirty = false;
                    let max_scroll = (tab.doc.content_height() - lh).max(0.0);
                    tab.scroll_y = tab.scroll_y.clamp(0.0, max_scroll);
                } else {
                    tab.layout_dirty = true;
                }
            }
            if self.find_bar_open {
                self.refresh_find_matches();
            }
            self.sync_active_viewport_scroll();
        }
        registered_any
    }

    pub(super) fn queue_tab_web_fonts_by_id(&mut self, tab_id: u64) {
        if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
            self.queue_tab_web_fonts(idx);
        }
    }

    pub(super) fn queue_tab_web_fonts(&mut self, tab_idx: usize) {
        if tab_idx >= self.tabs.len() {
            return;
        }
        let rules = self.tabs[tab_idx].doc.extract_font_faces();
        if rules.is_empty() {
            return;
        }
        let non_italic_slots: HashSet<(String, bool)> = rules
            .iter()
            .filter(|r| !r.italic && r.preferred_url().is_some())
            .map(|r| (r.family_key.clone(), r.bold))
            .collect();

        let tab_id = self.tabs[tab_idx].id;
        let generation = self.tabs[tab_idx].load_generation;
        let page_url = self.tabs[tab_idx].url.clone();
        let base_url = self.tabs[tab_idx].effective_base_url().to_string();
        let cookies = self.storage.cookies();
        let mut count = 0usize;

        for rule in rules {
            if count >= MAX_FONTS_PER_PAGE {
                break;
            }
            if rule.italic && non_italic_slots.contains(&(rule.family_key.clone(), rule.bold)) {
                continue;
            }
            let Some(raw_url) = rule.preferred_url() else {
                continue;
            };
            let resolved = net::resolve_url(&base_url, raw_url);
            if !net::is_subresource_allowed(&page_url, &resolved) {
                self.push_network_log(NetworkLogEntry {
                    seq: 0,
                    tab_id,
                    method: "GET".to_string(),
                    url: resolved,
                    kind: "font".to_string(),
                    status: 0,
                    content_type: String::new(),
                    bytes: 0,
                    fetch_us: 0,
                    error: Some(format!("Blocked font subresource from {page_url}")),
                });
                continue;
            }
            let qkey = (rule.family_key.clone(), rule.bold, resolved.clone());
            let pkey = (
                tab_id,
                generation,
                rule.family_key.clone(),
                rule.bold,
                resolved.clone(),
            );
            if self.web_fonts.queued_keys.contains(&qkey)
                || self.web_fonts.pending_keys.contains(&pkey)
                || self.web_fonts.failed_urls.contains(&resolved)
            {
                continue;
            }

            if is_local_or_data_url(&resolved) {
                count += 1;
                match net::fetch_font_for_page_logged(tab_id, &page_url, &resolved, Some(&cookies)) {
                    Ok((_, bytes, log)) => {
                        self.push_network_log(log);
                        self.web_fonts.queued_keys.insert(qkey);
                        self.web_fonts.pending.push(PendingWebFont {
                            family: rule.family,
                            bold: rule.bold,
                            resolved_url: resolved,
                            bytes,
                        });
                    }
                    Err(err) => {
                        self.push_network_log(NetworkLogEntry {
                            seq: 0,
                            tab_id,
                            method: "GET".to_string(),
                            url: resolved.clone(),
                            kind: "font".to_string(),
                            status: 500,
                            content_type: String::new(),
                            bytes: 0,
                            fetch_us: 0,
                            error: Some(err.to_string()),
                        });
                        self.web_fonts.record_failed(&resolved);
                    }
                }
            } else if let Some(pool) = &self.net_pool {
                count += 1;
                self.web_fonts.pending_keys.insert(pkey);
                pool.submit_font_load(
                    tab_id,
                    generation,
                    page_url.clone(),
                    rule.family,
                    rule.bold,
                    resolved,
                );
            }
        }
    }

    pub(super) fn handle_font_loaded_event(
        &mut self,
        tab_id: u64,
        generation: u64,
        family: String,
        bold: bool,
        resolved_url: String,
        result: Result<Vec<u8>, String>,
    ) -> bool {
        let family_key = normalize_font_family_key(&family);
        let pkey = (
            tab_id,
            generation,
            family_key.clone(),
            bold,
            resolved_url.clone(),
        );
        self.web_fonts.pending_keys.remove(&pkey);

        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        if self.tabs[idx].load_generation != generation {
            return false;
        }
        match result {
            Ok(bytes) => {
                self.web_fonts
                    .queued_keys
                    .insert((family_key, bold, resolved_url.clone()));
                self.web_fonts.pending.push(PendingWebFont {
                    family,
                    bold,
                    resolved_url,
                    bytes,
                });
                true
            }
            Err(_) => {
                self.web_fonts.record_failed(&resolved_url);
                false
            }
        }
    }
}

fn is_local_or_data_url(url: &str) -> bool {
    let b = url.as_bytes();
    b.get(..10).is_some_and(|p| p.eq_ignore_ascii_case(b"uranium://"))
        || b.get(..7).is_some_and(|p| p.eq_ignore_ascii_case(b"file://"))
        || b.get(..5).is_some_and(|p| p.eq_ignore_ascii_case(b"data:"))
}
