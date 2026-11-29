use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::engine::{JsFetchResponse, PageDocument};
use crate::net;
use crate::storage::{origin_for_url, CookieJar};

use super::{BrowserShell, ShellAction};

const MAX_SYNC_PENDING_JS_FETCHES: usize = 256;

impl BrowserShell {
    pub(super) fn render_doc_with_resources_and_storage(
        &mut self,
        tab_idx: usize,
        final_url: &str,
        html: &str,
        extra_css: &str,
        external_scripts: &HashMap<String, String>,
        viewport: (f32, f32),
    ) -> PageDocument {
        if tab_idx == self.active_tab {
            self.devtools.console_results.clear();
            self.devtools.console_scroll_rows = 0;
        }
        let (content_w, content_h) = viewport;
        let cw = content_w.max(100.0);
        let ch = content_h.max(100.0);
        let origin = origin_for_url(final_url);
        let local_map: HashMap<String, String> = self
            .storage
            .list_local(Some(&origin))
            .into_iter()
            .map(|(_, k, v)| (k, v))
            .collect();
        let session_map: HashMap<String, String> = self
            .tabs
            .get(tab_idx)
            .and_then(|t| t.session_storage.get(&origin))
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();

        PageDocument::render_page_with_resources_for_url(
            html,
            extra_css,
            final_url,
            external_scripts,
            cw,
            ch,
            local_map,
            session_map,
            self.text_measurer.clone(),
        )
    }

    pub(super) fn fetch_sync_external_scripts(
        &mut self,
        tab_id: u64,
        final_url: &str,
        html: &str,
        cookies: &Arc<Mutex<CookieJar>>,
    ) -> HashMap<String, String> {
        let srcs = PageDocument::extract_external_scripts(html);
        if srcs.is_empty() {
            return HashMap::new();
        }
        let base_href = net::validated_base_href(final_url, html);
        let base_ref = base_href.as_deref().unwrap_or(final_url);
        let (scripts, logs) = net::fetch_external_scripts_with_base_logged(
            tab_id,
            final_url,
            base_ref,
            &srcs,
            Some(cookies),
        );
        for log in logs {
            self.push_network_log(log);
        }
        scripts
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_page_loaded_event(
        &mut self,
        tab_id: u64,
        generation: u64,
        final_url: String,
        html: String,
        extra_css: String,
        external_scripts: &HashMap<String, String>,
        fetch_us: u64,
        status: u16,
        push_history: bool,
    ) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        if self.tabs[idx].load_generation != generation {
            return false;
        }
        let (cw, ch) = self.layout_dimensions_for(self.tabs[idx].zoom);
        self.apply_loaded_with_scripts(
            idx,
            final_url,
            html,
            extra_css,
            external_scripts,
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
        true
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
        let empty = HashMap::new();
        self.apply_loaded_with_scripts(
            tab_idx,
            final_url,
            html,
            extra_css,
            &empty,
            fetch_us,
            status_code,
            push_history,
            content_w,
            content_h,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_loaded_with_scripts(
        &mut self,
        tab_idx: usize,
        final_url: String,
        html: String,
        extra_css: String,
        external_scripts: &HashMap<String, String>,
        fetch_us: u64,
        status_code: u16,
        push_history: bool,
        content_w: f32,
        content_h: f32,
    ) {
        let mut doc = self.render_doc_with_resources_and_storage(
            tab_idx,
            &final_url,
            &html,
            &extra_css,
            external_scripts,
            (content_w, content_h),
        );
        let doc_title = doc.title().trim().to_string();
        let title = if doc_title.is_empty() {
            final_url.clone()
        } else {
            doc_title
        };

        let computed_base = net::validated_base_href(&final_url, &html);
        let base_ref = computed_base.as_deref().unwrap_or(&final_url);
        let mut cached_sizes = HashMap::new();
        for src in doc.extract_image_sources() {
            let resolved = net::resolve_url(base_ref, &src);
            if let Some(&dims) = self.image_dims.get(&resolved) {
                cached_sizes.insert(src, dims);
            }
        }
        if !cached_sizes.is_empty() {
            doc.update_image_sizes(&cached_sizes, content_w.max(100.0), content_h.max(100.0));
        }

        let cw = content_w.max(100.0);
        let ch = content_h.max(100.0);
        let restore_sy = self.tabs[tab_idx].pending_restore_scroll_y.take();
        let initial_scroll = restore_sy
            .map(|sy| sy.clamp(0.0, (doc.content_height() - ch).max(0.0)))
            .unwrap_or(0.0);
        doc.sync_viewport_scroll(initial_scroll, cw, ch);

        let old_dims = self.layout_dimensions_for(self.tabs[tab_idx].zoom);
        let tab_id = self.tabs[tab_idx].id;
        self.sync_pending_js_fetches
            .retain(|(tid, _, _, _)| *tid != tab_id);

        let skip_save = std::mem::take(&mut self.tabs[tab_idx].skip_next_bfcache_save);
        let explicit_slot = self.tabs[tab_idx].pending_bfcache_slot.take();
        let was_loaded = self.tabs[tab_idx].has_loaded_page;
        let prev_status = self.tabs[tab_idx].status_code;
        let save_slot = if !skip_save && was_loaded && prev_status < 500 {
            if let Some(slot) = explicit_slot {
                Some(slot)
            } else if push_history {
                let prev_url = self.tabs[tab_idx]
                    .pending_restore_url
                    .as_ref()
                    .map(|(_, u)| u.clone())
                    .or_else(|| {
                        self.tabs[tab_idx]
                            .history
                            .get(self.tabs[tab_idx].history_idx)
                            .cloned()
                    })
                    .unwrap_or_else(|| self.tabs[tab_idx].url.clone());
                Some((self.tabs[tab_idx].history_idx, prev_url))
            } else {
                None
            }
        } else {
            None
        };

        let prev_doc = std::mem::replace(&mut self.tabs[tab_idx].doc, doc);
        if let Some((save_idx, save_url)) = save_slot {
            self.save_prev_doc_to_bfcache(tab_idx, save_idx, save_url, prev_doc, old_dims);
        }

        let tab = &mut self.tabs[tab_idx];
        tab.title = title.clone();
        tab.url = final_url.clone();
        tab.base_url = computed_base;
        tab.raw_html = html;
        tab.extra_css = extra_css;
        tab.external_scripts = external_scripts.clone();
        tab.reader_mode = false;
        tab.fetch_us = fetch_us;
        tab.status_code = status_code;
        tab.scroll_y = initial_scroll;
        tab.clear_smooth_scroll();
        tab.layout_dirty = false;
        tab.is_loading = false;
        tab.has_loaded_page = true;
        tab.pending_restore_url = None;
        tab.image_sizes = cached_sizes;

        if push_history {
            tab.history.truncate(tab.history_idx + 1);
            if tab.history.last().map(|s| s.as_str()) != Some(&final_url) {
                tab.history.push(final_url.clone());
                tab.history_idx = tab.history.len() - 1;
            }
            tab.bfcache.prune_from(tab.history_idx);
        } else if let Some(slot) = tab.history.get_mut(tab.history_idx) {
            *slot = final_url.clone();
        }

        self.after_js_mutation(tab_idx);

        if status_code < 400
            && !final_url.eq_ignore_ascii_case("uranium://history")
            && !final_url.eq_ignore_ascii_case("uranium://bookmarks")
        {
            self.storage.record_visit(&final_url, &title);
        }
    }

    /// Synchronizes DOM title, find highlights, WebStorage, scrollTo(), images, and pending `fetch()` requests after JS execution.
    pub(super) fn after_js_mutation(&mut self, tab_idx: usize) -> bool {
        if tab_idx >= self.tabs.len() {
            return false;
        }
        let mut any_changed = false;
        let doc_title = self.tabs[tab_idx].doc.title().trim().to_string();
        if !doc_title.is_empty() && doc_title != self.tabs[tab_idx].title {
            self.tabs[tab_idx].title = doc_title;
            any_changed = true;
        }
        if let Some(target_scroll_y) = self.tabs[tab_idx].doc.take_pending_scroll_y() {
            let (lw, lh) = self.layout_dimensions_for(self.tabs[tab_idx].zoom);
            let tab = &mut self.tabs[tab_idx];
            let max_scroll = (tab.doc.content_height() - lh).max(0.0);
            let next_y = target_scroll_y.clamp(0.0, max_scroll);
            if (next_y - tab.scroll_y).abs() > 0.01 {
                tab.scroll_y = next_y;
                tab.clear_smooth_scroll();
                any_changed = true;
            }
            tab.doc.sync_viewport_scroll(tab.scroll_y, lw, lh);
        }
        if self.find_bar_open && tab_idx == self.active_tab {
            self.refresh_find_matches();
        }
        self.sync_tab_js_storage_if_dirty(tab_idx);
        self.submit_pending_js_fetches_for_tab(tab_idx);
        any_changed
    }

    pub(super) fn submit_pending_js_fetches_for_tab(&mut self, tab_idx: usize) {
        let reqs = self.tabs[tab_idx].doc.take_pending_js_fetches();
        if reqs.is_empty() {
            return;
        }
        let tab_id = self.tabs[tab_idx].id;
        let generation = self.tabs[tab_idx].load_generation;
        let page_url = self.tabs[tab_idx].url.clone();

        if let Some(pool) = &self.net_pool {
            for req in reqs {
                pool.submit_js_fetch(tab_id, generation, page_url.clone(), req);
            }
        } else {
            for req in reqs {
                if self.sync_pending_js_fetches.len() < MAX_SYNC_PENDING_JS_FETCHES {
                    self.sync_pending_js_fetches
                        .push((tab_id, generation, page_url.clone(), req));
                }
            }
        }
    }

    pub(super) fn handle_js_fetch_completed(
        &mut self,
        tab_id: u64,
        generation: u64,
        request_id: u64,
        response: JsFetchResponse,
    ) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        if self.tabs[idx].load_generation != generation {
            return false;
        }
        let changed = self.tabs[idx].doc.complete_js_fetch(request_id, response);
        let extra = self.after_js_mutation(idx);
        if changed || extra {
            self.queue_tab_images(idx);
        }
        true
    }

    pub(super) fn sync_active_viewport_scroll(&mut self) {
        let idx = self.active_tab;
        if idx >= self.tabs.len() {
            return;
        }
        let (lw, lh) = self.layout_dimensions_for(self.tabs[idx].zoom);
        let y = self.tabs[idx].scroll_y;
        self.tabs[idx].doc.sync_viewport_scroll(y, lw, lh);
    }

    /// Runs expired real-time JS timers / `requestAnimationFrame` callbacks and syncs resulting mutations.
    pub fn poll_js_timers(&mut self) -> ShellAction {
        self.poll_tabs_with_mode(false)
    }

    pub(super) fn poll_tabs_with_mode(&mut self, include_css_motion: bool) -> ShellAction {
        let mut redraw = false;
        let len = self.tabs.len();
        for idx in 0..len {
            let active = if include_css_motion {
                self.tabs[idx].doc.has_active_animations() || self.tabs[idx].doc.has_pending_js_work()
            } else {
                self.tabs[idx].doc.has_pending_js_work()
            };
            if !active {
                continue;
            }
            let (lw, lh) = self.layout_dimensions_for(self.tabs[idx].zoom);
            let y = self.tabs[idx].scroll_y;
            self.tabs[idx].doc.sync_viewport_scroll(y, lw, lh);
            let tick_changed = if include_css_motion {
                self.tabs[idx].doc.tick_frame()
            } else {
                self.tabs[idx].doc.tick_js()
            };
            let extra_changed = self.after_js_mutation(idx);
            if tick_changed || extra_changed {
                if idx == self.active_tab {
                    redraw = true;
                }
                self.queue_tab_images(idx);
            }
        }
        if redraw {
            ShellAction::Redraw
        } else {
            ShellAction::None
        }
    }

    /// Returns milliseconds until the earliest pending JS timer / rAF / microtask across all tabs.
    pub fn next_js_wakeup_ms(&self) -> Option<u64> {
        if !self.sync_pending_js_fetches.is_empty() {
            return Some(0);
        }
        self.tabs
            .iter()
            .filter_map(|t| t.doc.next_js_wakeup_ms())
            .min()
    }

    /// Deterministically advances virtual JS clocks by `advance_ms` and drains queued network/fetch events
    /// for headless tests without sleeping.
    pub fn pump_js_and_network(&mut self, advance_ms: u64) -> bool {
        self.pump_loop_with_mode(advance_ms, false)
    }

    pub(super) fn pump_loop_with_mode(&mut self, advance_ms: u64, include_css_motion: bool) -> bool {
        let mut any_changed = false;
        for round in 0..16 {
            let mut round_changed = false;
            if self.poll_network() {
                round_changed = true;
            }
            if self.drain_sync_pending_js_fetches() {
                round_changed = true;
            }
            let delta = if round == 0 { advance_ms } else { 0 };
            let len = self.tabs.len();
            for idx in 0..len {
                let active = if include_css_motion {
                    self.tabs[idx].doc.has_active_animations()
                        || self.tabs[idx].doc.has_pending_js_work()
                } else {
                    self.tabs[idx].doc.has_pending_js_work()
                };
                if !active && delta == 0 {
                    continue;
                }
                let (lw, lh) = self.layout_dimensions_for(self.tabs[idx].zoom);
                let y = self.tabs[idx].scroll_y;
                self.tabs[idx].doc.sync_viewport_scroll(y, lw, lh);
                let tick_changed = if include_css_motion {
                    self.tabs[idx].doc.tick_frame_advance(delta)
                } else {
                    self.tabs[idx].doc.tick_js_advance(delta)
                };
                let extra = self.after_js_mutation(idx);
                if tick_changed || extra {
                    self.queue_tab_images(idx);
                    round_changed = true;
                }
            }
            if self.drain_sync_pending_js_fetches() {
                round_changed = true;
            }
            if round_changed {
                any_changed = true;
            } else {
                break;
            }
        }
        any_changed
    }

    pub(super) fn drain_sync_pending_js_fetches(&mut self) -> bool {
        if self.sync_pending_js_fetches.is_empty() {
            return false;
        }
        let pending = std::mem::take(&mut self.sync_pending_js_fetches);
        let cookies = self.storage.cookies();
        let mut handled_any = false;
        for (tab_id, generation, page_url, req) in pending {
            let req_id = req.request_id;
            let (resp, log) = net::execute_js_fetch(tab_id, &page_url, &req, Some(&cookies));
            self.push_network_log(log);
            if self.handle_js_fetch_completed(tab_id, generation, req_id, resp) {
                handled_any = true;
            }
        }
        handled_any
    }
}
