use std::sync::{Arc, Mutex};

use crate::engine::FormSubmission;
use crate::net::{self, FetchResponse, NetError, NetEvent, NetworkLogEntry};
use crate::storage::CookieJar;

use super::{BrowserShell, DevToolsTab};

impl BrowserShell {
    /// Drain non-blocking background network events. Returns `true` if redraw is needed.
    pub fn poll_network(&mut self) -> bool {
        let Some(pool) = &self.net_pool else {
            return false;
        };
        self.apply_network_events(pool.poll_events())
    }

    pub(super) fn apply_network_events(&mut self, events: Vec<NetEvent>) -> bool {
        if events.is_empty() {
            return false;
        }
        let mut changed = false;
        for ev in events {
            match ev {
                NetEvent::NetworkLog(entry) => {
                    self.push_network_log(entry);
                    if self.devtools.open && self.devtools.active_tab == DevToolsTab::Network {
                        changed = true;
                    }
                }
                NetEvent::DownloadCompleted { tab_id, generation, entry } => {
                    if self.handle_download_completed(tab_id, generation, entry) {
                        changed = true;
                    }
                }
                NetEvent::JsFetchCompleted { tab_id, generation, request_id, response } => {
                    if self.handle_js_fetch_completed(tab_id, generation, request_id, response) {
                        changed = true;
                    }
                }
                NetEvent::PageLoaded {
                    tab_id, generation, final_url, html, extra_css,
                    external_scripts, fetch_us, status, push_history, ..
                } => {
                    if self.handle_page_loaded_event(
                        tab_id, generation, final_url, html, extra_css,
                        &external_scripts, fetch_us, status, push_history,
                    ) {
                        self.queue_tab_web_fonts_by_id(tab_id);
                        changed = true;
                    }
                }
                NetEvent::FontLoaded { tab_id, generation, family, bold, resolved_url, result } => {
                    if self.handle_font_loaded_event(tab_id, generation, family, bold, resolved_url, result) {
                        changed = true;
                    }
                }
                NetEvent::ImageLoaded { tab_id, generation, src, resolved_url, result } => {
                    if self.handle_image_loaded_event(tab_id, generation, src, resolved_url, result) {
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Synchronous navigation (kept backwards-compatible for headless tests and CLI).
    pub fn navigate(&mut self, raw_url: &str) {
        let tab_idx = self.active_tab;
        self.tabs[tab_idx].pending_bfcache_slot = None;
        self.tabs[tab_idx].skip_next_bfcache_save = false;
        self.load_tab_sync(tab_idx, raw_url, true);
        self.finish_sync_navigation_ui();
    }

    /// Navigate using background `NetWorkerPool` when enabled, else synchronous fallback.
    pub fn navigate_or_async(&mut self, raw_url: &str) {
        if self.net_pool.is_some() {
            let tab_idx = self.active_tab;
            self.tabs[tab_idx].pending_bfcache_slot = None;
            self.tabs[tab_idx].skip_next_bfcache_save = false;
            self.start_async_load(tab_idx, raw_url, true);
        } else {
            self.navigate(raw_url);
        }
    }

    /// Reloads the active tab, bypassing and invalidating both BFCache and HTTP cache.
    pub fn reload(&mut self) {
        let tab_idx = self.active_tab;
        let url = self.tabs[tab_idx].url.clone();
        let hist_idx = self.tabs[tab_idx].history_idx;
        self.tabs[tab_idx].bfcache.invalidate_idx(hist_idx);
        self.tabs[tab_idx].bfcache.invalidate_url(&url);
        self.tabs[tab_idx].pending_bfcache_slot = None;
        self.tabs[tab_idx].skip_next_bfcache_save = true;
        net::invalidate_http_cache_for_reload(&url);
        if self.net_pool.is_some() {
            self.start_async_load(tab_idx, &url, false);
        } else {
            self.load_tab_sync(tab_idx, &url, false);
            self.finish_sync_navigation_ui();
        }
    }

    pub fn go_back(&mut self) -> bool {
        self.navigate_history(-1)
    }

    pub fn go_forward(&mut self) -> bool {
        self.navigate_history(1)
    }

    fn navigate_history(&mut self, delta: isize) -> bool {
        let tab_idx = self.active_tab;
        let old_idx = self.tabs[tab_idx].history_idx;
        let Some(target_idx) = old_idx
            .checked_add_signed(delta)
            .filter(|&i| i < self.tabs[tab_idx].history.len())
        else {
            return false;
        };
        let target = self.tabs[tab_idx].history[target_idx].clone();
        let was_loading = self.tabs[tab_idx].is_loading;
        if was_loading {
            self.tabs[tab_idx].load_generation += 1;
            self.tabs[tab_idx].is_loading = false;
            if let Some((_, stable)) = self.tabs[tab_idx].pending_restore_url.take() {
                self.tabs[tab_idx].url = stable;
            }
        }
        let old_url = self.tabs[tab_idx].url.clone();

        if self.try_restore_bfcache_for_history(tab_idx, old_idx, old_url.clone(), was_loading, target_idx, &target) {
            return true;
        }

        let tab = &mut self.tabs[tab_idx];
        tab.history_idx = target_idx;
        tab.skip_next_bfcache_save = false;
        tab.pending_bfcache_slot = if !was_loading && tab.has_loaded_page && tab.status_code < 500 {
            Some((old_idx, old_url))
        } else {
            None
        };

        if self.net_pool.is_some() {
            self.start_async_load(tab_idx, &target, false);
        } else {
            self.load_tab_sync(tab_idx, &target, false);
            self.finish_sync_navigation_ui();
        }
        true
    }

    fn finish_sync_navigation_ui(&mut self) {
        self.sync_address_bar_to_active_tab();
        self.clear_selection();
        self.refresh_find_matches();
        self.hover_href = None;
        self.pointer_cursor = false;
    }

    pub(super) fn start_async_load(&mut self, tab_idx: usize, raw_url: &str, push_history: bool) {
        let normalized = net::normalize_url(raw_url);
        if is_storage_virtual_url(&normalized) || normalized.starts_with("view-source:") {
            self.load_tab_sync(tab_idx, &normalized, push_history);
            if tab_idx == self.active_tab {
                self.finish_sync_navigation_ui();
            }
            return;
        }
        let (tab_id, generation) = self.begin_async_page_url(tab_idx, &normalized);
        if tab_idx == self.active_tab {
            self.address_input = normalized.clone();
            self.cursor_byte_idx = self.address_input.len();
            self.address_focused = false;
            self.address_selected_all = false;
        }
        if let Some(pool) = &self.net_pool {
            let dl_dir = self.effective_downloads_dir();
            let dl_id = self.storage.next_download_id();
            pool.submit_page_or_download(tab_id, generation, normalized, push_history, Some(dl_dir), dl_id);
        }
    }

    pub(super) fn load_tab_sync(&mut self, tab_idx: usize, raw_url: &str, push_history: bool) {
        self.context_menu = None;
        let zoom = self.tabs[tab_idx].zoom;
        let (cw, ch) = self.layout_dimensions_for(zoom);
        let tab_id = self.tabs[tab_idx].id;
        let normalized = net::normalize_url(raw_url);
        let cookies = self.storage.cookies();

        let (final_url, html, extra_css, fetch_us, status_code) =
            if let Some(vs) = self.try_load_view_source_sync(tab_idx, &normalized) {
                vs
            } else if let Some(virtual_html) = self.virtual_storage_html(&normalized) {
                let bytes = virtual_html.len();
                self.push_network_log(NetworkLogEntry {
                    seq: 0, tab_id, method: "GET".to_string(), url: normalized.clone(),
                    kind: "document".to_string(), status: 200,
                    content_type: "text/html; charset=utf-8".to_string(), bytes, fetch_us: 0, error: None,
                });
                (normalized, virtual_html, String::new(), 0, 200)
            } else {
                match net::fetch_navigation_with_cookies(&normalized, false, None, Some(&cookies)) {
                    Ok(net::FetchOutcome::Download(dl)) => {
                        self.finish_sync_download(tab_id, dl);
                        return;
                    }
                    Ok(net::FetchOutcome::Page(page)) => {
                        self.finish_sync_fetch(tab_id, "GET", "document", &normalized, Ok(page), &cookies)
                    }
                    Err(err) => {
                        self.finish_sync_fetch(tab_id, "GET", "document", &normalized, Err(err), &cookies)
                    }
                }
            };

        self.tabs[tab_idx].load_generation += 1;
        let scripts = self.fetch_sync_external_scripts(tab_id, &final_url, &html, &cookies);
        self.apply_loaded_with_scripts(
            tab_idx, final_url, html, extra_css, &scripts, fetch_us, status_code, push_history, cw, ch,
        );
        self.load_local_images_sync(tab_idx, cw, ch);
        self.queue_tab_web_fonts(tab_idx);
    }

    pub(super) fn virtual_storage_html(&self, url: &str) -> Option<String> {
        let trimmed = url.trim_end_matches('/');
        if trimmed.eq_ignore_ascii_case("uranium://bookmarks") {
            Some(self.storage.render_bookmarks_html())
        } else if trimmed.eq_ignore_ascii_case("uranium://history") {
            Some(self.storage.render_history_html())
        } else if trimmed.eq_ignore_ascii_case("uranium://downloads") {
            Some(self.storage.render_downloads_html())
        } else if trimmed.eq_ignore_ascii_case("uranium://storage") {
            Some(self.storage.render_storage_html())
        } else {
            None
        }
    }

    pub(crate) fn submit_form(&mut self, sub: FormSubmission) {
        let page_url = self.active().url.clone();
        let eff_base = self.active().effective_base_url().to_string();
        let action_base = if sub.action.trim().is_empty() { page_url.as_str() } else { eff_base.as_str() };
        let action_url = if sub.action.trim().is_empty() {
            page_url.split(['?', '#']).next().unwrap_or(&page_url).to_string()
        } else {
            net::resolve_url(action_base, &sub.action)
        };
        if !net::is_link_navigation_allowed(&page_url, &action_url) {
            return;
        }
        if sub.method.eq_ignore_ascii_case("POST") {
            self.submit_form_post(&action_url, sub.params);
            return;
        }
        let target_url = net::build_form_get_url(action_base, &sub.action, &sub.params);
        if net::is_link_navigation_allowed(&page_url, &target_url) {
            self.navigate_or_async(&target_url);
        }
    }

    fn submit_form_post(&mut self, action_url: &str, params: Vec<(String, String)>) {
        let b = action_url.as_bytes();
        let is_http = b.get(..7).is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
            || b.get(..8).is_some_and(|p| p.eq_ignore_ascii_case(b"https://"));
        if !is_http {
            let (cw, ch) = self.layout_dimensions_for(self.active().zoom);
            let err_html = net::render_error_page(
                action_url,
                "Unsupported form POST target: HTTP POST is only supported for http:// and https:// URLs.",
            );
            self.tabs[self.active_tab].load_generation += 1;
            self.apply_loaded_html(self.active_tab, action_url.to_string(), err_html, String::new(), 0, 405, false, cw, ch);
            self.finish_sync_navigation_ui();
            return;
        }
        let tab_idx = self.active_tab;
        self.tabs[tab_idx].pending_bfcache_slot = None;
        self.tabs[tab_idx].skip_next_bfcache_save = false;
        if self.net_pool.is_some() {
            let (tab_id, generation) = {
                let tab = &mut self.tabs[tab_idx];
                tab.load_generation += 1;
                tab.is_loading = true;
                tab.url = action_url.to_string();
                (tab.id, tab.load_generation)
            };
            self.sync_address_bar_to_active_tab();
            if let Some(pool) = &self.net_pool {
                pool.submit_form_post(tab_id, generation, action_url.to_string(), params, true);
            }
            return;
        }
        let tab_id = self.tabs[tab_idx].id;
        let (cw, ch) = self.layout_dimensions_for(self.tabs[tab_idx].zoom);
        let cookies = self.storage.cookies();
        self.tabs[tab_idx].load_generation += 1;
        let res = net::post_form_url_with_cookies(action_url, &params, Some(&cookies));
        let ok = res.is_ok();
        let (final_url, html, css, fetch_us, status) =
            self.finish_sync_fetch(tab_id, "POST", "form", action_url, res, &cookies);
        let scripts = self.fetch_sync_external_scripts(tab_id, &final_url, &html, &cookies);
        self.apply_loaded_with_scripts(tab_idx, final_url, html, css, &scripts, fetch_us, status, ok, cw, ch);
        self.queue_tab_web_fonts(tab_idx);
        self.finish_sync_navigation_ui();
    }

    pub(super) fn finish_sync_fetch(
        &mut self,
        tab_id: u64,
        method: &str,
        kind: &str,
        target_url: &str,
        result: Result<FetchResponse, NetError>,
        cookies: &Arc<Mutex<CookieJar>>,
    ) -> (String, String, String, u64, u16) {
        match result {
            Ok(FetchResponse { url, html, status, content_type, fetch_us, bytes }) => {
                self.push_network_log(NetworkLogEntry {
                    seq: 0, tab_id, method: method.to_string(), url: url.clone(),
                    kind: kind.to_string(), status, content_type, bytes, fetch_us, error: None,
                });
                let base_href = net::validated_base_href(&url, &html);
                let base_ref = base_href.as_deref().unwrap_or(&url);
                let (css, css_logs) = net::fetch_page_stylesheets_logged(tab_id, &url, base_ref, &html, Some(cookies));
                for log in css_logs {
                    self.push_network_log(log);
                }
                (url, html, css, fetch_us, status)
            }
            Err(err) => {
                let msg = err.to_string();
                self.push_network_log(NetworkLogEntry {
                    seq: 0, tab_id, method: method.to_string(), url: target_url.to_string(),
                    kind: kind.to_string(), status: 500, content_type: String::new(),
                    bytes: 0, fetch_us: 0, error: Some(msg.clone()),
                });
                (target_url.to_string(), net::render_error_page(target_url, &msg), String::new(), 0, 500)
            }
        }
    }
}

pub(super) fn is_storage_virtual_url(url: &str) -> bool {
    let trimmed = url.trim_end_matches('/');
    trimmed.eq_ignore_ascii_case("uranium://bookmarks")
        || trimmed.eq_ignore_ascii_case("uranium://history")
        || trimmed.eq_ignore_ascii_case("uranium://downloads")
        || trimmed.eq_ignore_ascii_case("uranium://storage")
}
