mod async_lab;
mod bench100k;
mod bench1m;
mod builtin;
mod data_svg;
mod download;
pub mod encoding;
mod fetch;
mod http_cache;
mod http_client;
mod js_fetch;
mod js_lab;
mod lab;
mod motion_lab;
mod portal;
mod script_fetch;
mod svg_path;
mod svg_raster;
#[cfg(test)]
mod tests;
mod url;
mod worker;

use std::fmt;

pub use builtin::render_error_page;
pub use download::{
    download_url_to_dir, fetch_navigation_with_cookies, looks_like_download, save_download_to_dir,
    DownloadFetchResult, FetchOutcome,
};
pub use encoding::{decode_css_bytes, decode_html_bytes, decode_plain_bytes};
pub use fetch::{
    decode_image_rgba, fetch_bytes, fetch_bytes_with_cache, fetch_bytes_with_cookies,
    fetch_external_stylesheets, fetch_external_stylesheets_logged,
    fetch_external_stylesheets_with_base_logged, fetch_font_for_page, fetch_font_for_page_logged,
    fetch_image_for_page, fetch_image_for_page_with_cookies, fetch_url, fetch_url_with_cache,
    fetch_url_with_cookies, post_form_url, post_form_url_with_cookies,
};
pub use http_cache::{
    canonical_url, clear_http_cache, cookie_fingerprint, http_cache_stats,
    invalidate_http_cache_for_reload, shared_http_cache, CacheControl, CacheLookup, CacheStats,
    HttpCache, HttpResponse,
};
pub use http_client::{fetch_page_stylesheets_logged, validated_base_href};
pub use js_fetch::execute_js_fetch;
pub use script_fetch::{fetch_external_scripts_logged, fetch_external_scripts_with_base_logged};
pub use url::{
    build_form_get_url, encode_form_urlencoded, escape_html, is_link_navigation_allowed,
    is_subresource_allowed, normalize_url, resolve_url,
};
pub use worker::{NetEvent, NetWorkerPool};

/// Telemetry record for a single network or built-in fetch visible in DevTools Network tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkLogEntry {
    pub seq: u64,
    pub tab_id: u64,
    pub method: String,
    pub url: String,
    pub kind: String,
    pub status: u16,
    pub content_type: String,
    pub bytes: usize,
    pub fetch_us: u64,
    pub error: Option<String>,
}

/// Maximum response/file/image size read (8 MiB).
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum decoded image width or height (pixels).
pub const MAX_IMAGE_DIM: u32 = 4096;

/// Result of fetching an HTML/text URL via `uranium://`, `file://`, `http://`, or `https://`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResponse {
    pub url: String,
    pub html: String,
    pub status: u16,
    pub content_type: String,
    pub fetch_us: u64,
    pub bytes: usize,
}

/// Result of fetching raw bytes (stylesheets, images, binary assets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchBytesResponse {
    pub url: String,
    pub bytes: Vec<u8>,
    pub status: u16,
    pub content_type: String,
    pub fetch_us: u64,
}

/// Decoded RGBA8 image ready for GPU texture upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Errors returned when fetching or decoding a resource fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    InvalidUrl(String),
    NotFound(String),
    Io(String),
    Http(String),
    Decode(String),
    Blocked(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(msg) => write!(f, "Invalid URL: {msg}"),
            Self::NotFound(msg) => write!(f, "Not found: {msg}"),
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::Http(msg) => write!(f, "HTTP error: {msg}"),
            Self::Decode(msg) => write!(f, "Decode error: {msg}"),
            Self::Blocked(msg) => write!(f, "Blocked by security policy: {msg}"),
        }
    }
}

impl std::error::Error for NetError {}
