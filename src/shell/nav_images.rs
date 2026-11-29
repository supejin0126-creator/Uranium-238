use crate::net::{self, DecodedImage};

use super::{BrowserShell, MAX_CACHED_IMAGE_DIMS, MAX_FAILED_IMAGES};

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

    /// Take decoded images waiting to be uploaded to `GpuRenderer`.
    pub fn take_pending_gpu_images(&mut self) -> Vec<(String, DecodedImage)> {
        self.pending_gpu_keys.clear();
        std::mem::take(&mut self.pending_gpu_uploads)
    }

    pub(super) fn handle_image_loaded_event(
        &mut self,
        tab_id: u64,
        generation: u64,
        src: String,
        resolved_url: String,
        result: Result<DecodedImage, String>,
    ) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        // Drop stale image results BEFORE touching shared caches or GPU upload queue.
        if self.tabs[idx].load_generation != generation {
            return false;
        }
        let expected_resolved = net::resolve_url(self.tabs[idx].effective_base_url(), &src);
        if expected_resolved != resolved_url {
            return false;
        }
        let (cw, ch) = self.layout_dimensions_for(self.tabs[idx].zoom);
        match result {
            Ok(decoded) => {
                let dims = (decoded.width, decoded.height);
                self.record_image_dims(&resolved_url, dims);
                self.queue_gpu_upload(&resolved_url, decoded);
                self.tabs[idx].image_sizes.insert(src, dims);
                let sizes = self.tabs[idx].image_sizes.clone();
                self.tabs[idx].doc.update_image_sizes(&sizes, cw, ch) || idx == self.active_tab
            }
            Err(_) => {
                self.record_failed_image(&resolved_url);
                false
            }
        }
    }

    pub(super) fn record_image_dims(&mut self, resolved_url: &str, dims: (u32, u32)) {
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

    pub(super) fn record_failed_image(&mut self, resolved_url: &str) {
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

    pub(super) fn queue_gpu_upload(&mut self, resolved_url: &str, decoded: DecodedImage) {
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

    pub(super) fn load_local_images_sync(&mut self, tab_idx: usize, cw: f32, ch: f32) {
        let page_url = self.tabs[tab_idx].url.clone();
        let base_url = self.tabs[tab_idx].effective_base_url().to_string();
        let sources = self.tabs[tab_idx].doc.extract_image_sources();
        if sources.is_empty() {
            return;
        }
        let mut sizes = self.tabs[tab_idx].image_sizes.clone();
        let mut any_new = false;
        for src in sources {
            let resolved = net::resolve_url(&base_url, &src);
            if !net::is_subresource_allowed(&page_url, &resolved) {
                continue;
            }
            if self.gpu_uploaded_keys.contains(&resolved) {
                if let Some(&dims) = self.image_dims.get(&resolved) {
                    sizes.insert(src, dims);
                }
                continue;
            }
            let resolved_b = resolved.as_bytes();
            let is_local_or_data = resolved_b
                .get(..10)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"uranium://"))
                || resolved_b
                    .get(..7)
                    .is_some_and(|p| p.eq_ignore_ascii_case(b"file://"))
                || resolved_b
                    .get(..5)
                    .is_some_and(|p| p.eq_ignore_ascii_case(b"data:"));
            if is_local_or_data {
                if let Ok((_, img, _)) = net::fetch_image_for_page(&page_url, &resolved) {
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
        let base_url = tab.effective_base_url().to_string();
        for src in tab.doc.extract_image_sources() {
            let resolved = net::resolve_url(&base_url, &src);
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
}
