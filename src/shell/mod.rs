mod autocomplete;
mod bfcache;
mod bookmarks_bar;
mod chrome;
mod context_menu;
mod convenience;
mod devtools;
mod devtools_console;
mod devtools_storage;
mod downloads;
mod focus;
mod frame;
mod input;
mod js_async;
mod motion;
mod nav_images;
mod navigation;
#[cfg(test)]
mod tests;
mod view_source;
mod webfonts;

pub use autocomplete::{AutocompleteState, OmniboxSuggestion, SuggestionSource};
pub use bfcache::{
    BfCacheEntry, BfCacheStats, TabBfCache, BFCACHE_MAX_DOM_NODES, BFCACHE_MAX_ENTRIES,
};
pub use context_menu::{ContextMenuAction, ContextMenuItem, ContextMenuState};
pub use convenience::ClosedTabEntry;
pub use devtools::{DevToolsState, DevToolsTab};
pub use webfonts::PendingWebFont;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use crate::engine::{JsFetchRequest, PageDocument, PipelineMetrics, Rect, TextMatch, TextMeasurer};
use crate::net::{self, DecodedImage, NetWorkerPool, NetworkLogEntry};
use crate::storage::{origin_for_url, BrowserStorage, MAX_WEB_STORAGE_KEYS_PER_ORIGIN};

pub const TAB_BAR_HEIGHT: f32 = 34.0;
pub const NAV_BAR_HEIGHT: f32 = 42.0;
pub const CHROME_TOP_HEIGHT: f32 = TAB_BAR_HEIGHT + NAV_BAR_HEIGHT;
pub const BOOKMARK_BAR_HEIGHT: f32 = 28.0;
pub const STATUS_BAR_HEIGHT: f32 = 26.0;
const MAX_CACHED_IMAGE_DIMS: usize = 512;
const MAX_FAILED_IMAGES: usize = 512;
const MAX_NETWORK_LOG: usize = 256;
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 2.5;
const ZOOM_STEP: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction {
    None,
    Redraw,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    Enter,
    ShiftEnter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    TabSwitch,
    FocusAddress,
    NewTab,
    CloseTab,
    Reload,
    Back,
    Forward,
    SelectAll,
    FindInPage,
    ToggleBookmark,
    ToggleBookmarksBar,
    ToggleDevTools,
    FocusNext,
    FocusPrev,
    ActivateFocused,
    ViewSource,
    OpenDownloads,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Copy,
    Paste(String),
    ReopenClosedTab,
    DuplicateTab,
    PrevTab,
    JumpToTab(usize),
    OpenHistory,
    OpenBookmarks,
    GoHome,
    FindNext,
    FindPrev,
    ToggleReaderMode,
}

/// State for a single browser tab.
pub struct TabState {
    pub id: u64,
    pub load_generation: u64,
    pub is_loading: bool,
    pub title: String,
    pub url: String,
    pub base_url: Option<String>,
    pub raw_html: String,
    pub(super) extra_css: String,
    pub(super) external_scripts: HashMap<String, String>,
    pub reader_mode: bool,
    pub history: Vec<String>,
    pub history_idx: usize,
    pub scroll_y: f32,
    pub zoom: f32,
    pub doc: PageDocument,
    pub fetch_us: u64,
    pub status_code: u16,
    pub layout_dirty: bool,
    pub image_sizes: HashMap<String, (u32, u32)>,
    pub session_storage: BTreeMap<String, BTreeMap<String, String>>,
    pub bfcache: bfcache::TabBfCache,
    pub(super) has_loaded_page: bool,
    pub(super) skip_next_bfcache_save: bool,
    pub(super) pending_bfcache_slot: Option<(usize, String)>,
    pub(super) pending_restore_url: Option<(u64, String)>,
    pub(super) pending_restore_scroll_y: Option<f32>,
    pub(super) smooth_scroll_target_y: Option<f32>,
    pub(super) last_smooth_scroll_at: Option<Instant>,
}

impl TabState {
    fn new_empty(id: u64, url: &str, content_w: f32, content_h: f32) -> Self {
        Self {
            id,
            load_generation: 0,
            is_loading: false,
            title: "Loading...".to_string(),
            url: url.to_string(),
            base_url: None,
            raw_html: String::new(),
            extra_css: String::new(),
            external_scripts: HashMap::new(),
            reader_mode: false,
            history: vec![url.to_string()],
            history_idx: 0,
            scroll_y: 0.0,
            zoom: 1.0,
            doc: PageDocument::render_page("<html><body></body></html>", "", content_w, content_h),
            fetch_us: 0,
            status_code: 200,
            layout_dirty: false,
            image_sizes: HashMap::new(),
            session_storage: BTreeMap::new(),
            bfcache: bfcache::TabBfCache::default(),
            has_loaded_page: false,
            skip_next_bfcache_save: false,
            pending_bfcache_slot: None,
            pending_restore_url: None,
            pending_restore_scroll_y: None,
            smooth_scroll_target_y: None,
            last_smooth_scroll_at: None,
        }
    }

    /// Returns `<base href>` URL when validated, otherwise falls back to the document URL.
    pub fn effective_base_url(&self) -> &str {
        self.base_url.as_deref().unwrap_or(&self.url)
    }

    pub fn can_go_back(&self) -> bool {
        self.history_idx > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_idx + 1 < self.history.len()
    }
}

/// Multi-tab browser shell UI controller decoupled from `winit` for headless testing.
pub struct BrowserShell {
    pub tabs: Vec<TabState>,
    pub active_tab: usize,
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub address_input: String,
    pub address_focused: bool,
    pub address_selected_all: bool,
    pub cursor_byte_idx: usize,
    pub hover_href: Option<String>,
    pub pointer_cursor: bool,
    pub gpu_last_frame_us: u64,
    pub storage: BrowserStorage,
    pub find_bar_open: bool,
    pub find_focused: bool,
    pub find_query: String,
    pub find_matches: Vec<TextMatch>,
    pub find_active_idx: usize,
    pub selection_rects: Vec<Rect>,
    pub selected_text: String,
    pub devtools: DevToolsState,
    pub context_menu: Option<ContextMenuState>,
    pub network_log: VecDeque<NetworkLogEntry>,
    pub show_bookmarks_bar: bool,
    pub last_download_banner: Option<String>,
    pub closed_tabs: Vec<ClosedTabEntry>,
    pub autocomplete: AutocompleteState,
    pub toast_banner: Option<(String, Instant)>,
    pub(crate) pending_clipboard_text: Option<String>,
    dragging_selection: bool,
    drag_start_screen: (f32, f32),
    drag_moved: bool,
    last_mouse_pos: (f32, f32),
    next_tab_id: u64,
    next_log_seq: u64,
    net_pool: Option<NetWorkerPool>,
    image_dims: HashMap<String, (u32, u32)>,
    image_dims_order: VecDeque<String>,
    gpu_uploaded_keys: HashSet<String>,
    pending_gpu_uploads: Vec<(String, DecodedImage)>,
    pending_gpu_keys: HashSet<String>,
    failed_images: HashSet<String>,
    failed_images_order: VecDeque<String>,
    pub(super) text_measurer: Option<Arc<dyn TextMeasurer>>,
    pub(super) sync_pending_js_fetches: Vec<(u64, u64, String, JsFetchRequest)>,
    web_fonts: webfonts::WebFontShellState,
}

impl BrowserShell {
    /// Construct a shell with ephemeral in-memory storage (safe for parallel headless tests).
    pub fn new(initial_url: &str, viewport_w: f32, viewport_h: f32) -> Self {
        Self::with_storage(initial_url, viewport_w, viewport_h, BrowserStorage::in_memory())
    }

    /// Construct a shell with persistent `BrowserStorage` and synchronously load `initial_url`.
    pub fn with_storage(
        initial_url: &str,
        viewport_w: f32,
        viewport_h: f32,
        storage: BrowserStorage,
    ) -> Self {
        let mut shell = Self::with_storage_deferred(viewport_w, viewport_h, storage);
        shell.tabs[0].url = initial_url.to_string();
        shell.tabs[0].history = vec![initial_url.to_string()];
        shell.load_tab_sync(0, initial_url, false);
        shell.sync_address_bar_to_active_tab();
        shell
    }

    /// Construct an unloaded shell so GUI callers can attach `TextMeasurer` and `NetWorkerPool`
    /// before triggering initial navigation or async session restore.
    pub fn with_storage_deferred(viewport_w: f32, viewport_h: f32, storage: BrowserStorage) -> Self {
        let vw = viewport_w.max(320.0);
        let vh = viewport_h.max(240.0);
        let (cw, ch) = Self::content_dimensions(vw, vh);
        let first_tab = TabState::new_empty(1, "uranium://welcome", cw, ch);

        Self {
            tabs: vec![first_tab],
            active_tab: 0,
            viewport_w: vw,
            viewport_h: vh,
            address_input: "uranium://welcome".to_string(),
            address_focused: false,
            address_selected_all: false,
            cursor_byte_idx: 0,
            hover_href: None,
            pointer_cursor: false,
            gpu_last_frame_us: 0,
            storage,
            find_bar_open: false,
            find_focused: false,
            find_query: String::new(),
            find_matches: Vec::new(),
            find_active_idx: 0,
            selection_rects: Vec::new(),
            selected_text: String::new(),
            devtools: DevToolsState::default(),
            context_menu: None,
            network_log: VecDeque::new(),
            show_bookmarks_bar: false,
            last_download_banner: None,
            closed_tabs: Vec::new(),
            autocomplete: AutocompleteState::default(),
            toast_banner: None,
            pending_clipboard_text: None,
            dragging_selection: false,
            drag_start_screen: (0.0, 0.0),
            drag_moved: false,
            last_mouse_pos: (0.0, 0.0),
            next_tab_id: 2,
            next_log_seq: 100_000,
            net_pool: None,
            image_dims: HashMap::new(),
            image_dims_order: VecDeque::new(),
            gpu_uploaded_keys: HashSet::new(),
            pending_gpu_uploads: Vec::new(),
            pending_gpu_keys: HashSet::new(),
            failed_images: HashSet::new(),
            failed_images_order: VecDeque::new(),
            text_measurer: None,
            sync_pending_js_fetches: Vec::new(),
            web_fonts: webfonts::WebFontShellState::default(),
        }
    }

    /// Attach a real `TextMeasurer` (e.g. from `FontAtlas::text_measurer()`) for layout text metrics.
    pub fn set_text_measurer(&mut self, measurer: Option<Arc<dyn TextMeasurer>>) {
        self.text_measurer = measurer.clone();
        let active_zoom = self.tabs[self.active_tab].zoom;
        let (lw, lh) = self.layout_dimensions_for(active_zoom);
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            tab.doc.set_text_measurer(measurer.clone());
            tab.bfcache.mark_all_layout_dirty();
            if i == self.active_tab {
                tab.doc.relayout(lw, lh);
                tab.layout_dirty = false;
            } else {
                tab.layout_dirty = true;
            }
        }
    }

    /// Enable non-blocking multi-threaded background fetching for GUI mode.
    pub fn enable_async_network(&mut self, wake_cb: Option<Arc<dyn Fn() + Send + Sync>>) {
        if self.net_pool.is_none() {
            let cookies = Some(self.storage.cookies());
            self.net_pool = Some(NetWorkerPool::with_cookies(4, wake_cb, cookies));
        }
        let active_idx = self.active_tab;
        self.queue_tab_images(active_idx);
        self.queue_tab_web_fonts(active_idx);
    }

    pub fn content_dimensions(viewport_w: f32, viewport_h: f32) -> (f32, f32) {
        let w = viewport_w.max(100.0);
        let h = (viewport_h - CHROME_TOP_HEIGHT - STATUS_BAR_HEIGHT).max(80.0);
        (w, h)
    }

    pub fn chrome_top_height(&self) -> f32 {
        CHROME_TOP_HEIGHT + if self.show_bookmarks_bar { BOOKMARK_BAR_HEIGHT } else { 0.0 }
    }

    /// Screen rectangle occupied by the rendered page viewport (excludes right-docked DevTools when open).
    pub fn page_viewport_rect(&self) -> Rect {
        let top = self.chrome_top_height();
        let h = (self.viewport_h - top - STATUS_BAR_HEIGHT).max(80.0);
        let panel_w = if self.devtools.open {
            (self.viewport_w * 0.34).clamp(280.0, 440.0)
        } else {
            0.0
        };
        let w = (self.viewport_w - panel_w).max(160.0);
        Rect::new(0.0, top, w, h)
    }

    pub fn set_session_storage(&mut self, origin_or_url: &str, key: &str, value: &str) -> bool {
        if key.is_empty() || key.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return false;
        }
        let origin = origin_for_url(origin_or_url);
        let map = self.tabs[self.active_tab]
            .session_storage
            .entry(origin)
            .or_default();
        if !map.contains_key(key) && map.len() >= MAX_WEB_STORAGE_KEYS_PER_ORIGIN {
            return false;
        }
        map.insert(key.to_string(), value.to_string());
        true
    }

    pub fn get_session_storage(&self, origin_or_url: &str, key: &str) -> Option<&str> {
        let origin = origin_for_url(origin_or_url);
        self.active()
            .session_storage
            .get(&origin)
            .and_then(|m| m.get(key))
            .map(String::as_str)
    }

    pub fn clear_session_storage(&mut self, origin_or_url: &str) {
        let origin = origin_for_url(origin_or_url);
        self.tabs[self.active_tab].session_storage.remove(&origin);
    }

    pub fn session_storage_entries(&self, origin_or_url: &str) -> Vec<(String, String)> {
        let origin = origin_for_url(origin_or_url);
        self.active()
            .session_storage
            .get(&origin)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default()
    }

    pub(super) fn layout_dimensions_for(&self, zoom: f32) -> (f32, f32) {
        let pv = self.page_viewport_rect();
        let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        ((pv.width / z).max(100.0), (pv.height / z).max(80.0))
    }

    pub fn screen_to_page_coords(&self, sx: f32, sy: f32) -> Option<(f32, f32)> {
        let pv = self.page_viewport_rect();
        if !pv.contains(sx, sy) {
            return None;
        }
        let z = self.active().zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        Some(((sx - pv.x) / z, (sy - pv.y) / z))
    }

    pub fn inspect_node_id_at_screen(&self, sx: f32, sy: f32) -> Option<usize> {
        let (vp_x, vp_y) = self.screen_to_page_coords(sx, sy)?;
        let tab = self.active();
        tab.doc.inspect_node_id_at(vp_x, vp_y, tab.scroll_y)
    }

    pub fn zoom_in(&mut self) -> ShellAction {
        let next = ((self.active().zoom + ZOOM_STEP) * 10.0).round() / 10.0;
        self.set_zoom(next)
    }

    pub fn zoom_out(&mut self) -> ShellAction {
        let next = ((self.active().zoom - ZOOM_STEP) * 10.0).round() / 10.0;
        self.set_zoom(next)
    }

    pub fn reset_zoom(&mut self) -> ShellAction {
        self.set_zoom(1.0)
    }

    pub fn set_zoom(&mut self, zoom: f32) -> ShellAction {
        let clamped = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (clamped - self.active().zoom).abs() < 0.005 {
            return ShellAction::None;
        }
        self.tabs[self.active_tab].zoom = clamped;
        let (lw, lh) = self.layout_dimensions_for(clamped);
        let tab = &mut self.tabs[self.active_tab];
        tab.doc.relayout(lw, lh);
        let max_scroll = (tab.doc.content_height() - lh).max(0.0);
        tab.scroll_y = tab.scroll_y.clamp(0.0, max_scroll);
        if self.find_bar_open {
            self.refresh_find_matches();
        }
        self.sync_active_viewport_scroll();
        ShellAction::Redraw
    }

    pub fn take_pending_clipboard_text(&mut self) -> Option<String> {
        self.pending_clipboard_text.take()
    }

    pub(super) fn push_network_log(&mut self, mut entry: NetworkLogEntry) {
        if entry.seq == 0 {
            entry.seq = self.next_log_seq;
            self.next_log_seq += 1;
        }
        while self.network_log.len() >= MAX_NETWORK_LOG {
            self.network_log.pop_front();
        }
        self.network_log.push_back(entry);
    }

    pub fn active(&self) -> &TabState {
        &self.tabs[self.active_tab]
    }

    pub fn active_mut(&mut self) -> &mut TabState {
        &mut self.tabs[self.active_tab]
    }

    pub fn active_metrics(&self) -> &PipelineMetrics {
        self.active().doc.metrics()
    }

    pub fn new_tab(&mut self, url: &str) {
        let (cw, ch) = self.layout_dimensions_for(1.0);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = TabState::new_empty(id, url, cw, ch);
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.context_menu = None;
        if self.net_pool.is_some() && !navigation::is_storage_virtual_url(&net::normalize_url(url)) {
            self.start_async_load(self.active_tab, url, false);
        } else {
            self.load_tab_sync(self.active_tab, url, false);
            self.sync_address_bar_to_active_tab();
        }
        self.clear_selection();
        self.refresh_find_matches();
        self.hover_href = None;
        self.pointer_cursor = false;
    }

    pub fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            if !self.tabs[0].url.eq_ignore_ascii_case("uranium://welcome") {
                let snap = self.tabs[0].clone_snapshot();
                self.push_closed_tab_snapshot_raw(snap);
            }
            self.navigate_or_async("uranium://welcome");
            return;
        }
        let closing = &self.tabs[idx];
        let snap = closing.clone_snapshot();
        self.push_closed_tab_snapshot_raw(snap);
        self.tabs.remove(idx);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        } else if idx < self.active_tab {
            self.active_tab -= 1;
        }
        self.context_menu = None;
        self.ensure_active_layout_fresh();
        self.sync_address_bar_to_active_tab();
        self.clear_selection();
        self.refresh_find_matches();
        self.hover_href = None;
        self.pointer_cursor = false;
        self.queue_tab_images(self.active_tab);
        self.queue_tab_web_fonts(self.active_tab);
        self.sync_active_viewport_scroll();
    }

    pub fn switch_tab(&mut self, idx: usize) {
        if idx < self.tabs.len() && idx != self.active_tab {
            self.active_tab = idx;
            self.context_menu = None;
            self.ensure_active_layout_fresh();
            self.sync_address_bar_to_active_tab();
            self.clear_selection();
            self.refresh_find_matches();
            self.hover_href = None;
            self.pointer_cursor = false;
            self.queue_tab_images(idx);
            self.queue_tab_web_fonts(idx);
            self.sync_active_viewport_scroll();
        }
    }

    pub fn toggle_bookmark_active(&mut self) -> bool {
        let url = self.active().url.clone();
        let title = self.active().title.clone();
        let added = self.storage.toggle_bookmark(&url, &title);
        self.show_toast(if added {
            "★ Bookmarked"
        } else {
            "Bookmark removed"
        });
        added
    }

    pub fn handle_resize(&mut self, width: f32, height: f32) {
        let vw = width.max(320.0);
        let vh = height.max(240.0);
        if (vw - self.viewport_w).abs() < 0.5 && (vh - self.viewport_h).abs() < 0.5 {
            return;
        }
        self.viewport_w = vw;
        self.viewport_h = vh;
        self.context_menu = None;
        self.relayout_active_for_viewport_change();
    }

    pub(super) fn relayout_active_for_viewport_change(&mut self) {
        let zoom = self.tabs[self.active_tab].zoom;
        let (lw, lh) = self.layout_dimensions_for(zoom);
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i == self.active_tab {
                tab.doc.relayout(lw, lh);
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

    fn ensure_active_layout_fresh(&mut self) {
        let zoom = self.tabs[self.active_tab].zoom;
        let (lw, lh) = self.layout_dimensions_for(zoom);
        let tab = &mut self.tabs[self.active_tab];
        if tab.layout_dirty {
            tab.doc.relayout(lw, lh);
            tab.layout_dirty = false;
            let max_scroll = (tab.doc.content_height() - lh).max(0.0);
            tab.scroll_y = tab.scroll_y.clamp(0.0, max_scroll);
            tab.doc.sync_viewport_scroll(tab.scroll_y, lw, lh);
        }
    }

    pub(super) fn sync_address_bar_to_active_tab(&mut self) {
        self.address_input = self.tabs[self.active_tab].url.clone();
        self.cursor_byte_idx = self.address_input.len();
        self.address_focused = false;
        self.address_selected_all = false;
        self.dismiss_autocomplete();
    }
}
