use std::collections::HashMap;

use crate::engine::PageDocument;

use super::{BrowserShell, TabState};

/// Maximum number of snapshots kept per tab in the Back/Forward cache.
pub const BFCACHE_MAX_ENTRIES: usize = 6;
/// Skip caching pages whose DOM exceeds 50,000 nodes to bound memory usage.
pub const BFCACHE_MAX_DOM_NODES: usize = 50_000;

/// Snapshot of a loaded page retained per tab for instant Back/Forward restoration.
pub struct BfCacheEntry {
    pub history_idx: usize,
    pub url: String,
    pub base_url: Option<String>,
    pub title: String,
    pub raw_html: String,
    pub(super) extra_css: String,
    pub(super) external_scripts: HashMap<String, String>,
    pub reader_mode: bool,
    pub page: PageDocument,
    pub scroll_y: f32,
    pub zoom: f32,
    pub fetch_us: u64,
    pub status_code: u16,
    pub image_sizes: HashMap<String, (u32, u32)>,
    pub(super) layout_dims: (f32, f32),
    pub(super) layout_dirty: bool,
    last_used_seq: u64,
}

/// Diagnostic counters for per-tab Back/Forward cache behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BfCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub stores: u64,
    pub skips_large_dom: u64,
    pub entries: usize,
}

/// Per-tab bounded LRU Back/Forward cache (never shared across tabs).
#[derive(Default)]
pub struct TabBfCache {
    entries: Vec<BfCacheEntry>,
    seq: u64,
    hits: u64,
    misses: u64,
    stores: u64,
    skips_large_dom: u64,
}

impl TabBfCache {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn stats(&self) -> BfCacheStats {
        BfCacheStats {
            hits: self.hits,
            misses: self.misses,
            stores: self.stores,
            skips_large_dom: self.skips_large_dom,
            entries: self.entries.len(),
        }
    }

    pub fn has_entry(&self, history_idx: usize, url: &str) -> bool {
        self.entries
            .iter()
            .any(|e| e.history_idx == history_idx && e.url == url)
    }

    pub fn has_url(&self, url: &str) -> bool {
        self.entries.iter().any(|e| e.url == url)
    }

    pub fn store(&mut self, mut entry: BfCacheEntry) -> bool {
        if entry.page.dom_node_count() > BFCACHE_MAX_DOM_NODES {
            self.skips_large_dom += 1;
            return false;
        }
        self.entries.retain(|e| e.history_idx != entry.history_idx);
        while self.entries.len() >= BFCACHE_MAX_ENTRIES {
            let Some(oldest_pos) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_used_seq)
                .map(|(i, _)| i)
            else {
                break;
            };
            self.entries.swap_remove(oldest_pos);
        }
        self.seq += 1;
        entry.last_used_seq = self.seq;
        self.entries.push(entry);
        self.stores += 1;
        true
    }

    pub fn take(&mut self, history_idx: usize, url: &str) -> Option<BfCacheEntry> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.history_idx == history_idx && e.url == url);
        match pos {
            Some(idx) => {
                self.hits += 1;
                Some(self.entries.swap_remove(idx))
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    pub fn invalidate_url(&mut self, url: &str) {
        self.entries.retain(|e| e.url != url);
    }

    pub fn invalidate_idx(&mut self, history_idx: usize) {
        self.entries.retain(|e| e.history_idx != history_idx);
    }

    pub fn prune_from(&mut self, min_idx: usize) {
        self.entries.retain(|e| e.history_idx < min_idx);
    }

    pub fn mark_all_layout_dirty(&mut self) {
        for e in &mut self.entries {
            e.layout_dirty = true;
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl TabState {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn snapshot_for_bfcache(
        &mut self,
        history_idx: usize,
        url: String,
        prev_doc: PageDocument,
        layout_dims: (f32, f32),
    ) -> BfCacheEntry {
        BfCacheEntry {
            history_idx,
            url,
            base_url: self.base_url.take(),
            title: std::mem::take(&mut self.title),
            raw_html: std::mem::take(&mut self.raw_html),
            extra_css: std::mem::take(&mut self.extra_css),
            external_scripts: std::mem::take(&mut self.external_scripts),
            reader_mode: self.reader_mode,
            page: prev_doc,
            scroll_y: self.scroll_y,
            zoom: self.zoom,
            fetch_us: self.fetch_us,
            status_code: self.status_code,
            image_sizes: std::mem::take(&mut self.image_sizes),
            layout_dims,
            layout_dirty: self.layout_dirty,
            last_used_seq: 0,
        }
    }
}

impl BrowserShell {
    /// Saves the replaced page into `tab.bfcache` when leaving it (skipping >50k DOM or 5xx).
    pub(super) fn save_prev_doc_to_bfcache(
        &mut self,
        tab_idx: usize,
        history_idx: usize,
        url: String,
        prev_doc: PageDocument,
        layout_dims: (f32, f32),
    ) {
        if prev_doc.dom_node_count() > BFCACHE_MAX_DOM_NODES {
            self.tabs[tab_idx].bfcache.skips_large_dom += 1;
            return;
        }
        let entry = self.tabs[tab_idx].snapshot_for_bfcache(history_idx, url, prev_doc, layout_dims);
        self.tabs[tab_idx].bfcache.store(entry);
    }

    /// Restores `(target_idx, target_url)` from the tab's BFCache without re-fetching or re-parsing.
    pub(super) fn try_restore_bfcache_for_history(
        &mut self,
        tab_idx: usize,
        old_idx: usize,
        old_url: String,
        was_loading: bool,
        target_idx: usize,
        target_url: &str,
    ) -> bool {
        let Some(entry) = self.tabs[tab_idx].bfcache.take(target_idx, target_url) else {
            return false;
        };

        let old_dims = self.layout_dimensions_for(self.tabs[tab_idx].zoom);
        let can_save_old =
            !was_loading && self.tabs[tab_idx].has_loaded_page && self.tabs[tab_idx].status_code < 500;
        let prev_doc = std::mem::replace(&mut self.tabs[tab_idx].doc, entry.page);
        if can_save_old {
            self.save_prev_doc_to_bfcache(tab_idx, old_idx, old_url, prev_doc, old_dims);
        }

        let tab_id = {
            let tab = &mut self.tabs[tab_idx];
            tab.history_idx = target_idx;
            tab.load_generation += 1;
            tab.is_loading = false;
            tab.has_loaded_page = true;
            tab.skip_next_bfcache_save = false;
            tab.pending_bfcache_slot = None;
            tab.pending_restore_url = None;
            tab.pending_restore_scroll_y = None;
            tab.clear_smooth_scroll();
            tab.url = entry.url;
            tab.base_url = entry.base_url;
            tab.title = entry.title;
            tab.raw_html = entry.raw_html;
            tab.extra_css = entry.extra_css;
            tab.external_scripts = entry.external_scripts;
            tab.reader_mode = entry.reader_mode;
            tab.zoom = entry.zoom;
            tab.scroll_y = entry.scroll_y;
            tab.fetch_us = entry.fetch_us;
            tab.status_code = entry.status_code;
            tab.image_sizes = entry.image_sizes;
            tab.layout_dirty = false;
            tab.id
        };

        let (lw, lh) = self.layout_dimensions_for(self.tabs[tab_idx].zoom);
        if entry.layout_dirty {
            self.tabs[tab_idx]
                .doc
                .set_text_measurer(self.text_measurer.clone());
        }
        if entry.layout_dirty
            || (entry.layout_dims.0 - lw).abs() > 0.5
            || (entry.layout_dims.1 - lh).abs() > 0.5
        {
            self.tabs[tab_idx].doc.relayout(lw, lh);
        }

        let max_scroll = (self.tabs[tab_idx].doc.content_height() - lh).max(0.0);
        let restored_scroll = self.tabs[tab_idx].scroll_y.clamp(0.0, max_scroll);
        self.tabs[tab_idx].scroll_y = restored_scroll;
        self.tabs[tab_idx]
            .doc
            .sync_viewport_scroll(restored_scroll, lw, lh);

        self.resync_after_bfcache_restore(tab_idx, tab_id, lw, lh);
        true
    }

    fn resync_after_bfcache_restore(&mut self, tab_idx: usize, tab_id: u64, lw: f32, lh: f32) {
        self.sync_pending_js_fetches
            .retain(|(tid, _, _, _)| *tid != tab_id);
        if tab_idx == self.active_tab {
            self.devtools.console_results.clear();
            self.devtools.console_scroll_rows = 0;
        }
        let _ = self.after_js_mutation(tab_idx);
        if tab_idx == self.active_tab {
            self.sync_address_bar_to_active_tab();
            self.clear_selection();
            self.refresh_find_matches();
            self.hover_href = None;
            self.pointer_cursor = false;
        }
        if self.net_pool.is_some() {
            self.queue_tab_images(tab_idx);
        } else {
            self.load_local_images_sync(tab_idx, lw, lh);
        }
        self.queue_tab_web_fonts(tab_idx);
    }
}
