use std::env;
use std::path::PathBuf;

use crate::engine::html::parse_html;
use crate::net;
use crate::storage::DownloadEntry;

use super::BrowserShell;

impl BrowserShell {
    /// Initiates a safe file download to `storage.downloads_dir()` (or async pool when enabled).
    pub fn start_download(&mut self, raw_url: &str, override_filename: Option<String>) {
        let base_url = self.active().url.clone();
        let normalized = net::normalize_url(raw_url);
        if !net::is_link_navigation_allowed(&base_url, &normalized) {
            return;
        }
        let dest_dir = self.effective_downloads_dir();
        let download_id = self.storage.next_download_id();
        let tab_id = self.active().id;

        if let Some(pool) = &self.net_pool {
            pool.submit_download(download_id, tab_id, normalized, override_filename, dest_dir);
        } else {
            let cookies = self.storage.cookies();
            let entry = net::download_url_to_dir(
                &normalized,
                &dest_dir,
                download_id,
                override_filename.as_deref(),
                Some(&cookies),
            );
            self.handle_download_completed(tab_id, None, entry);
        }
    }

    pub(super) fn effective_downloads_dir(&self) -> PathBuf {
        self.storage
            .downloads_dir()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| env::temp_dir().join("twfwb_downloads"))
    }

    pub(super) fn begin_async_page_url(&mut self, tab_idx: usize, normalized: &str) -> (u64, u64) {
        let tab = &mut self.tabs[tab_idx];
        let stable_url = match tab.pending_restore_url.take() {
            Some((_, prev)) => prev,
            None => tab.url.clone(),
        };
        tab.load_generation += 1;
        let generation = tab.load_generation;
        tab.is_loading = true;
        tab.url = normalized.to_string();
        tab.pending_restore_url = Some((generation, stable_url));
        (tab.id, generation)
    }

    pub(super) fn finish_sync_download(
        &mut self,
        tab_id: u64,
        dl: net::DownloadFetchResult,
    ) {
        let dest_dir = self.effective_downloads_dir();
        let dl_id = self.storage.next_download_id();
        let entry = net::save_download_to_dir(&dl, &dest_dir, dl_id);
        self.push_network_log(net::NetworkLogEntry {
            seq: 0,
            tab_id,
            method: "GET".to_string(),
            url: dl.url.clone(),
            kind: "download".to_string(),
            status: 200,
            content_type: dl.content_type,
            bytes: dl.bytes.len(),
            fetch_us: dl.fetch_us,
            error: entry.error.clone(),
        });
        let _ = self.handle_download_completed(tab_id, None, entry);
    }

    pub(super) fn handle_download_completed(
        &mut self,
        tab_id: u64,
        generation: Option<u64>,
        entry: DownloadEntry,
    ) -> bool {
        if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) {
            match generation {
                Some(gen) if self.tabs[tab_idx].load_generation == gen => {
                    let tab = &mut self.tabs[tab_idx];
                    tab.is_loading = false;
                    if let Some((stored_gen, prev_url)) = tab.pending_restore_url.take() {
                        if stored_gen == gen {
                            tab.url = prev_url;
                        }
                    }
                    if tab_idx == self.active_tab {
                        self.sync_address_bar_to_active_tab();
                    }
                }
                None => {
                    if self.tabs[tab_idx].pending_restore_url.is_none() {
                        self.tabs[tab_idx].is_loading = false;
                    }
                }
                Some(_) => {}
            }
        }
        let status_label = format!("{} ({} B)", entry.filename, entry.bytes);
        self.last_download_banner = Some(if entry.error.is_some() {
            format!("Download failed: {}", entry.filename)
        } else {
            format!("Downloaded: {status_label}")
        });
        self.storage.record_download(entry);
        if self.active().url.eq_ignore_ascii_case("twfwb://downloads") {
            self.reload();
        }
        true
    }

    /// Checks whether clicking `href` targets an `<a href="..." download>` element in `raw_html`.
    pub(super) fn link_download_override(
        raw_html: &str,
        href: &str,
    ) -> Option<Option<String>> {
        if !contains_ascii_ci(raw_html, "download") {
            return None;
        }
        let dom = parse_html(raw_html);
        let mut stack = vec![dom.root];
        while let Some(id) = stack.pop() {
            if let Some(el) = dom.node(id).as_element() {
                if el.tag == "a" && el.attr("href").is_some_and(|h| h.trim() == href.trim()) {
                    if let Some(dl_val) = el.attr("download") {
                        let name = dl_val.trim();
                        return Some((!name.is_empty()).then(|| name.to_string()));
                    }
                }
            }
            let mut c = dom.node(id).last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = dom.node(cid).prev_sibling;
            }
        }
        None
    }
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}
