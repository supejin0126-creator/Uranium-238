mod builtin;
mod fetch;
mod lab;
#[cfg(test)]
mod tests;
mod url;
mod worker;

use std::fmt;

pub use builtin::render_error_page;
pub use fetch::{
    decode_image_rgba, fetch_bytes, fetch_external_stylesheets, fetch_image_for_page, fetch_url,
    post_form_url,
};
pub use url::{
    build_form_get_url, encode_form_urlencoded, escape_html, is_link_navigation_allowed,
    is_subresource_allowed, normalize_url, resolve_url,
};
pub use worker::{NetEvent, NetWorkerPool};

/// Maximum response/file/image size read (8 MiB).
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum decoded image width or height (pixels).
pub const MAX_IMAGE_DIM: u32 = 4096;

/// Result of fetching an HTML/text URL via `twfwb://`, `file://`, `http://`, or `https://`.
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
