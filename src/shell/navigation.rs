use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::engine::{FormSubmission, PageDocument};
use crate::net::{self, DecodedImage, FetchResponse, NetError, NetEvent, NetworkLogEntry};
use crate::storage::CookieJar;

use super::{BrowserShell, DevToolsTab, MAX_CACHED_IMAGE_DIMS, MAX_FAILED_IMAGES};

impl BrowserShell {
    /// Notify shell that `GpuRenderer` LRU-evicted image textures so they can be re-fetched if still visible.
    pub fn mark_gpu_evicted(&mut self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        for key in keys {
            self.gpu_uploaded_keys.remove(key);
        }
        let active_idx = self.active_tab;
        self.queue_tab_images(active_idx);
    }

    /// Drain non-blocking background network events. Returns `true` if redraw is needed.
    pub fn poll_network(&mut self) -> bool {
        let events = match &self.net_pool {
            Some(pool) => pool.poll_events(),
            None => return false,
        };
        self.apply_network_events(events)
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
                NetEvent::DownloadCompleted {
                    tab_id,
                    generation,
                    entry,
                } => {
                    if self.handle_download_completed(tab_id, generation, entry) {
                        changed = true;
                    }
                }
                NetEvent::PageLoaded {
                    tab_id,
                    generation,
                    final_url,
                    html,
                    extra_css,
                    fetch_us,
                    status,
                    push_history,
                    ..
                } => {
                    let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                        continue;
                    };
                    if self.tabs[idx].load_generation != generation {
                        continue;
                    }
                    let (cw, ch) = self.layout_dimensions_for(self.tabs[idx].zoom);
                    self.apply_loaded_html(
                        idx,
                        final_url,
                        html,
                        extra_css,
                        fetch_us,
                        status,
                        push_history,
                        cw,
                        ch,
                    );
                    self.queue_tab_images(idx);
                    if idx == self.active_tab {
                        self.sync_address_bar_to_active_tab();
                        self.clear_selection();
                        self.refresh_find_matches();
                    }
                    changed = true;
                }
                NetEvent::ImageLoaded {
                    tab_id,
                    generation,
                    src,
                    resolved_url,
                    result,
                } => {
                    let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                        continue;
                    };
                    // Drop stale image results BEFORE touching shared caches or GPU upload queue.
                    if self.tabs[idx].load_generation != generation {
                        continue;
                    }
                    let expected_resolved = net::resolve_url(&self.tabs[idx].url, &src);
                    if expected_resolved != resolved_url {
                        continue;
                    }
                    let (cw, ch) = self.layout_dimensions_for(self.tabs[idx].zoom);
                    match result {
                        Ok(decoded) => {
                            let dims = (decoded.width, decoded.height);
                            self.record_image_dims(&resolved_url, dims);
                            self.queue_gpu_upload(&resolved_url, decoded);
                            self.tabs[idx].image_sizes.insert(src, dims);
                            let sizes = self.tabs[idx].image_sizes.clone();
                            if self.tabs[idx].doc.update_image_sizes(&sizes, cw, ch)
                                || idx == self.active_tab
                            {
                                changed = true;
                            }
                        }
                        Err(_) => {
                            self.record_failed_image(&resolved_url);
                        }
                    }
                }
            }
        }
        changed
    }

    fn record_image_dims(&mut self, resolved_url: &str, dims: (u32, u32)) {
        if self.image_dims.contains_key(resolved_url) {
            self.image_dims.insert(resolved_url.to_string(), dims);
            return;
        }
        while self.image_dims.len() >= MAX_CACHED_IMAGE_DIMS {
            if let Some(old) = self.image_dims_order.pop_front() {
                self.image_dims.remove(&old);
            } else {
                break;
            }
        }
        self.image_dims.insert(resolved_url.to_string(), dims);
        self.image_dims_order.push_back(resolved_url.to_string());
    }

    fn record_failed_image(&mut self, resolved_url: &str) {
        if self.failed_images.contains(resolved_url) {
            return;
        }
        while self.failed_images.len() >= MAX_FAILED_IMAGES {
            if let Some(old) = self.failed_images_order.pop_front() {
                self.failed_images.remove(&old);
            } else {
                break;
            }
        }
        self.failed_images.insert(resolved_url.to_string());
        self.failed_images_order.push_back(resolved_url.to_string());
    }

    fn queue_gpu_upload(&mut self, resolved_url: &str, decoded: DecodedImage) {
        if self.gpu_uploaded_keys.contains(resolved_url)
            || self.pending_gpu_keys.contains(resolved_url)
        {
            return;
        }
        self.pending_gpu_keys.insert(resolved_url.to_string());
        self.gpu_uploaded_keys.insert(resolved_url.to_string());
        self.pending_gpu_uploads
            .push((resolved_url.to_string(), decoded));
    }

    /// Take decoded images waiting to be uploaded to `GpuRenderer`.
    pub fn take_pending_gpu_images(&mut self) -> Vec<(String, DecodedImage)> {
        self.pending_gpu_keys.clear();
        std::mem::take(&mut self.pending_gpu_uploads)
    }

    /// Synchronous navigation (kept backwards-compatible for headless tests and CLI).
    pub fn navigate(&mut self, raw_url: &str) {
        self.load_tab_sync(self.active_tab, raw_url, true);
        self.sync_address_bar_to_active_tab();
        self.clear_selection();
        self.refresh_find_matches();
        self.hover_href = None;
        self.pointer_cursor = false;
    }

    /// Navigate using background `NetWorkerPool` when enabled, else synchronous fallback.
    pub fn navigate_or_async(&mut self, raw_url: &str) {
        if self.net_pool.is_some() {
            self.start_async_load(self.active_tab, raw_url, true);
        } else {
            self.navigate(raw_url);
        }
    }

    pub fn reload(&mut self) {
        let url = self.active().url.clone();
        if self.net_pool.is_some() {
            self.start_async_load(self.active_tab, &url, false);
        } else {
            self.load_tab_sync(self.active_tab, &url, false);
            self.sync_address_bar_to_active_tab();
            self.clear_selection();
            self.refresh_find_matches();
        }
    }

    pub fn go_back(&mut self) -> bool {
        let tab = &mut self.tabs[self.active_tab];
        if tab.history_idx == 0 {
            return false;
        }
        tab.history_idx -= 1;
        let target = tab.history[tab.history_idx].clone();
        if self.net_pool.is_some() {
            self.start_async_load(self.active_tab, &target, false);
        } else {
            self.load_tab_sync(self.active_tab, &target, false);
            self.sync_address_bar_to_active_tab();
            self.clear_selection();
            self.refresh_find_matches();
        }
        true
    }

    pub fn go_forward(&mut self) -> bool {
        let tab = &mut self.tabs[self.active_tab];
        if tab.history_idx + 1 >= tab.history.len() {
            return false;
        }
        tab.history_idx += 1;
        let target = tab.history[tab.history_idx].clone();
        if self.net_pool.is_some() {
            self.start_async_load(self.active_tab, &target, false);
        } else {
            self.load_tab_sync(self.active_tab, &target, false);
            self.sync_address_bar_to_active_tab();
            self.clear_selection();
            self.refresh_find_matches();
        }
        true
    }

    pub(super) fn start_async_load(&mut self, tab_idx: usize, raw_url: &str, push_history: bool) {
        let normalized = net::normalize_url(raw_url);
        if is_storage_virtual_url(&normalized) || normalized.starts_with("view-source:") {
            self.load_tab_sync(tab_idx, &normalized, push_history);
            if tab_idx == self.active_tab {
                self.sync_address_bar_to_active_tab();
                self.clear_selection();
                self.refresh_find_matches();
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
            pool.submit_page_or_download(
                tab_id,
                generation,
                normalized,
                push_history,
                Some(dl_dir),
                dl_id,
            );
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
                    seq: 0,
                    tab_id,
                    method: "GET".to_string(),
                    url: normalized.clone(),
                    kind: "document".to_string(),
                    status: 200,
                    content_type: "text/html; charset=utf-8".to_string(),
                    bytes,
                    fetch_us: 0,
                    error: None,
                });
                (normalized, virtual_html, String::new(), 0, 200)
            } else {
                match net::fetch_navigation_with_cookies(&normalized, false, None, Some(&cookies)) {
                    Ok(net::FetchOutcome::Download(dl)) => {
                        self.finish_sync_download(tab_id, dl);
                        return;
                    }
                    Ok(net::FetchOutcome::Page(page)) => self.finish_sync_fetch(
                        tab_id,
                        "GET",
                        "document",
                        &normalized,
                        Ok(page),
                        &cookies,
                    ),
                    Err(err) => self.finish_sync_fetch(
                        tab_id,
                        "GET",
                        "document",
                        &normalized,
                        Err(err),
                        &cookies,
                    ),
                }
            };

        self.tabs[tab_idx].load_generation += 1;
        self.apply_loaded_html(
            tab_idx,
            final_url,
            html,
            extra_css,
            fetch_us,
            status_code,
            push_history,
            cw,
            ch,
        );
        self.load_local_images_sync(tab_idx, cw, ch);
    }

    pub(super) fn virtual_storage_html(&self, url: &str) -> Option<String> {
        let trimmed = url.trim_end_matches('/');
        if trimmed.eq_ignore_ascii_case("twfwb://bookmarks") {
            Some(self.storage.render_bookmarks_html())
        } else if trimmed.eq_ignore_ascii_case("twfwb://history") {
            Some(self.storage.render_history_html())
        } else if trimmed.eq_ignore_ascii_case("twfwb://downloads") {
            Some(self.storage.render_downloads_html())
        } else if trimmed.eq_ignore_ascii_case("twfwb://storage") {
            Some(self.storage.render_storage_html())
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_loaded_html(
        &mut self,
        tab_idx: usize,
        final_url: String,
        html: String,
        extra_css: String,
        fetch_us: u64,
        status_code: u16,
        push_history: bool,
        content_w: f32,
        content_h: f32,
    ) {
        let mut doc =
            self.render_doc_with_tab_storage(tab_idx, &final_url, &html, &extra_css, content_w, content_h);
        let doc_title = doc.title().trim().to_string();
        let title = if doc_title.is_empty() { final_url.clone() } else { doc_title };

        let mut cached_sizes = HashMap::new();
        for src in doc.extract_image_sources() {
            let resolved = net::resolve_url(&final_url, &src);
            if let Some(&dims) = self.image_dims.get(&resolved) {
                cached_sizes.insert(src, dims);
            }
        }
        if !cached_sizes.is_empty() {
            doc.update_image_sizes(&cached_sizes, content_w.max(100.0), content_h.max(100.0));
        }

        let tab = &mut self.tabs[tab_idx];
        tab.title = title.clone();
        tab.url = final_url.clone();
        tab.raw_html = html;
        tab.doc = doc;
        tab.fetch_us = fetch_us;
        tab.status_code = status_code;
        tab.scroll_y = 0.0;
        tab.layout_dirty = false;
        tab.is_loading = false;
        tab.pending_restore_url = None;
        tab.image_sizes = cached_sizes;

        if push_history {
            tab.history.truncate(tab.history_idx + 1);
            if tab.history.last().map(|s| s.as_str()) != Some(&final_url) {
                tab.history.push(final_url.clone());
                tab.history_idx = tab.history.len() - 1;
            }
        } else if let Some(slot) = tab.history.get_mut(tab.history_idx) {
            *slot = final_url.clone();
        }
        self.sync_tab_js_storage_if_dirty(tab_idx);

        if status_code < 400
            && !final_url.eq_ignore_ascii_case("twfwb://history")
            && !final_url.eq_ignore_ascii_case("twfwb://bookmarks")
        {
            self.storage.record_visit(&final_url, &title);
        }
    }

    fn load_local_images_sync(&mut self, tab_idx: usize, cw: f32, ch: f32) {
        let page_url = self.tabs[tab_idx].url.clone();
        let sources = self.tabs[tab_idx].doc.extract_image_sources();
        if sources.is_empty() {
            return;
        }
        let mut sizes = self.tabs[tab_idx].image_sizes.clone();
        let mut any_new = false;
        for src in sources {
            let resolved = net::resolve_url(&page_url, &src);
            if !net::is_subresource_allowed(&page_url, &resolved) {
                continue;
            }
            if self.gpu_uploaded_keys.contains(&resolved) {
                if let Some(&dims) = self.image_dims.get(&resolved) {
                    sizes.insert(src, dims);
                }
                continue;
            }
            if resolved.starts_with("twfwb://") || resolved.starts_with("file://") {
                if let Ok((_, img, _)) = net::fetch_image_for_page(&page_url, &src) {
                    let dims = (img.width, img.height);
                    sizes.insert(src, dims);
                    self.record_image_dims(&resolved, dims);
                    self.queue_gpu_upload(&resolved, img);
                    any_new = true;
                }
            }
        }
        if any_new {
            self.tabs[tab_idx].image_sizes = sizes.clone();
            self.tabs[tab_idx].doc.update_image_sizes(&sizes, cw, ch);
        }
    }

    pub(super) fn queue_tab_images(&mut self, tab_idx: usize) {
        let Some(pool) = &self.net_pool else {
            return;
        };
        let tab = &self.tabs[tab_idx];
        let tab_id = tab.id;
        let generation = tab.load_generation;
        let page_url = tab.url.clone();
        for src in tab.doc.extract_image_sources() {
            let resolved = net::resolve_url(&page_url, &src);
            if !net::is_subresource_allowed(&page_url, &resolved) {
                continue;
            }
            if self.gpu_uploaded_keys.contains(&resolved)
                || self.pending_gpu_keys.contains(&resolved)
                || self.failed_images.contains(&resolved)
            {
                continue;
            }
            pool.submit_image_load(tab_id, generation, page_url.clone(), src, resolved);
        }
    }

    pub(super) fn submit_form(&mut self, sub: FormSubmission) {
        let base = self.active().url.clone();
        let action_url = if sub.action.trim().is_empty() {
            base.split(['?', '#']).next().unwrap_or(&base).to_string()
        } else {
            net::resolve_url(&base, &sub.action)
        };

        if !net::is_link_navigation_allowed(&base, &action_url) {
            return;
        }

        if sub.method.eq_ignore_ascii_case("POST") {
            let is_http = action_url
                .as_bytes()
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
                || action_url
                    .as_bytes()
                    .get(..8)
                    .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"));
            if !is_http {
                // Never downgrade POST parameters into GET URLs, address bar, or history.
                let (cw, ch) = self.layout_dimensions_for(self.active().zoom);
                let err_html = net::render_error_page(
                    &action_url,
                    "Unsupported form POST target: HTTP POST is only supported for http:// and https:// URLs.",
                );
                self.tabs[self.active_tab].load_generation += 1;
                self.apply_loaded_html(
                    self.active_tab,
                    action_url,
                    err_html,
                    String::new(),
                    0,
                    405,
                    false,
                    cw,
                    ch,
                );
                self.sync_address_bar_to_active_tab();
                self.clear_selection();
                self.refresh_find_matches();
                return;
            }

            if self.net_pool.is_some() {
                let (tab_id, generation) = {
                    let tab = &mut self.tabs[self.active_tab];
                    tab.load_generation += 1;
                    tab.is_loading = true;
                    tab.url = action_url.clone();
                    (tab.id, tab.load_generation)
                };
                self.sync_address_bar_to_active_tab();
                if let Some(pool) = &self.net_pool {
                    pool.submit_form_post(tab_id, generation, action_url, sub.params, true);
                }
            } else {
                let tab_id = self.tabs[self.active_tab].id;
                let (cw, ch) = self.layout_dimensions_for(self.tabs[self.active_tab].zoom);
                let cookies = self.storage.cookies();
                self.tabs[self.active_tab].load_generation += 1;
                let res = net::post_form_url_with_cookies(&action_url, &sub.params, Some(&cookies));
                let ok = res.is_ok();
                let (final_url, html, css, fetch_us, status) =
                    self.finish_sync_fetch(tab_id, "POST", "form", &action_url, res, &cookies);
                self.apply_loaded_html(
                    self.active_tab,
                    final_url,
                    html,
                    css,
                    fetch_us,
                    status,
                    ok,
                    cw,
                    ch,
                );
                self.sync_address_bar_to_active_tab();
                self.clear_selection();
                self.refresh_find_matches();
            }
            return;
        }

        let target_url = net::build_form_get_url(&base, &sub.action, &sub.params);
        if net::is_link_navigation_allowed(&base, &target_url) {
            self.navigate_or_async(&target_url);
        }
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
            Ok(FetchResponse {
                url,
                html,
                status,
                content_type,
                fetch_us,
                bytes,
            }) => {
                self.push_network_log(NetworkLogEntry {
                    seq: 0,
                    tab_id,
                    method: method.to_string(),
                    url: url.clone(),
                    kind: kind.to_string(),
                    status,
                    content_type,
                    bytes,
                    fetch_us,
                    error: None,
                });
                let hrefs = PageDocument::extract_external_stylesheets(&html);
                let (css, css_logs) =
                    net::fetch_external_stylesheets_logged(tab_id, &url, &hrefs, Some(cookies));
                for log in css_logs {
                    self.push_network_log(log);
                }
                (url, html, css, fetch_us, status)
            }
            Err(err) => {
                let msg = err.to_string();
                self.push_network_log(NetworkLogEntry {
                    seq: 0,
                    tab_id,
                    method: method.to_string(),
                    url: target_url.to_string(),
                    kind: kind.to_string(),
                    status: 500,
                    content_type: String::new(),
                    bytes: 0,
                    fetch_us: 0,
                    error: Some(msg.clone()),
                });
                (
                    target_url.to_string(),
                    net::render_error_page(target_url, &msg),
                    String::new(),
                    0,
                    500,
                )
            }
        }
    }
}

pub(super) fn is_storage_virtual_url(url: &str) -> bool {
    let trimmed = url.trim_end_matches('/');
    trimmed.eq_ignore_ascii_case("twfwb://bookmarks")
        || trimmed.eq_ignore_ascii_case("twfwb://history")
        || trimmed.eq_ignore_ascii_case("twfwb://downloads")
        || trimmed.eq_ignore_ascii_case("twfwb://storage")
}
