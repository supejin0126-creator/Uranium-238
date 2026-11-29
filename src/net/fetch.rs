use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use image::ImageReader;

use crate::storage::CookieJar;

use super::builtin::{builtin_page, embedded_logo_png_bytes};
use super::data_svg::decode_data_uri;
use super::encoding::{decode_css_bytes, decode_html_bytes, decode_plain_bytes};
use super::http_cache::{shared_http_cache, HttpCache};
use super::http_client::{
    execute_http_cached_with, fetch_stylesheets_recursive, ACCEPT_ANY, ACCEPT_CSS, ACCEPT_DOCUMENT,
    ACCEPT_IMAGE,
};
use super::svg_raster::{decode_svg_rgba, looks_like_svg};
use super::url::{
    decode_file_path, encode_form_urlencoded, escape_html, is_subresource_allowed, normalize_url,
    resolve_url,
};
use super::{
    DecodedImage, FetchBytesResponse, FetchResponse, NetError, NetworkLogEntry, MAX_BODY_BYTES,
    MAX_IMAGE_DIM,
};

pub(super) fn is_http_url(url: &str) -> bool {
    url.as_bytes()
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
        || url
            .as_bytes()
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
}

/// Submit an HTTP/HTTPS `POST` form with `application/x-www-form-urlencoded` body.
/// Refuses non-HTTP(S) schemes so form secrets are never downgraded to GET or local paths.
pub fn post_form_url(raw_url: &str, params: &[(String, String)]) -> Result<FetchResponse, NetError> {
    post_form_url_with_cookies(raw_url, params, None)
}

/// Cookie-aware HTTP/HTTPS `POST` form submission.
pub fn post_form_url_with_cookies(
    raw_url: &str,
    params: &[(String, String)],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<FetchResponse, NetError> {
    let start = Instant::now();
    let url = normalize_url(raw_url);
    if !is_http_url(&url) {
        return Err(NetError::Blocked(format!(
            "HTTP POST is only supported for http:// and https:// targets (got {url})"
        )));
    }
    let body = encode_form_urlencoded(params);
    let resp = execute_http_cached_with(
        shared_http_cache(), HttpMethod::Post, &url, Some(&body), cookies, false, ACCEPT_DOCUMENT, Some(&url), true,
    )?;
    Ok(http_response_to_fetch_response(resp, start))
}

/// Fetch a URL and return its HTML document along with microsecond fetch timing.
pub fn fetch_url(raw_url: &str) -> Result<FetchResponse, NetError> {
    fetch_url_with_cookies(raw_url, None)
}

/// Cookie-aware HTML document fetch.
pub fn fetch_url_with_cookies(
    raw_url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<FetchResponse, NetError> {
    fetch_url_inner(raw_url, cookies, None)
}

/// Cookie- and explicit-`HttpCache`-aware HTML document fetch (used for isolated cache tests).
pub fn fetch_url_with_cache(
    raw_url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    cache: &HttpCache,
) -> Result<FetchResponse, NetError> {
    fetch_url_inner(raw_url, cookies, Some(cache))
}

fn fetch_url_inner(
    raw_url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    cache: Option<&HttpCache>,
) -> Result<FetchResponse, NetError> {
    let start = Instant::now();
    let url = normalize_url(raw_url);

    if let Some(page) = url.strip_prefix("uranium://") {
        let html = builtin_page(page)
            .ok_or_else(|| NetError::NotFound(format!("Unknown built-in page: uranium://{page}")))?;
        let elapsed = start.elapsed().as_micros() as u64;
        return Ok(FetchResponse {
            url,
            bytes: html.len(),
            html,
            status: 200,
            content_type: "text/html; charset=utf-8".to_string(),
            fetch_us: elapsed,
        });
    }

    if let Some(file_part) = url.strip_prefix("file://") {
        return fetch_file(&url, file_part, start);
    }

    if is_http_url(&url) {
        return fetch_http(&url, cookies, cache, start);
    }

    Err(NetError::InvalidUrl(url))
}

/// Fetch raw bytes (CSS, PNG/JPEG/GIF/WEBP images, etc.) with bounded read size.
pub fn fetch_bytes(raw_url: &str) -> Result<FetchBytesResponse, NetError> {
    fetch_bytes_with_cookies(raw_url, None)
}

/// Cookie-aware raw resource byte fetch.
pub fn fetch_bytes_with_cookies(
    raw_url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<FetchBytesResponse, NetError> {
    fetch_bytes_with_options(raw_url, cookies, ACCEPT_ANY, None, None)
}

/// Cookie- and explicit-`HttpCache`-aware raw resource byte fetch.
pub fn fetch_bytes_with_cache(
    raw_url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    cache: &HttpCache,
) -> Result<FetchBytesResponse, NetError> {
    fetch_bytes_with_options(raw_url, cookies, ACCEPT_ANY, None, Some(cache))
}

fn fetch_bytes_with_options(
    raw_url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    accept: &str,
    referer: Option<&str>,
    cache: Option<&HttpCache>,
) -> Result<FetchBytesResponse, NetError> {
    let start = Instant::now();
    let trimmed = raw_url.trim();
    if trimmed
        .as_bytes()
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"data:"))
    {
        let (content_type, bytes) = decode_data_uri(trimmed)?;
        return Ok(FetchBytesResponse {
            url: trimmed.to_string(),
            bytes,
            status: 200,
            content_type,
            fetch_us: start.elapsed().as_micros() as u64,
        });
    }
    let url = normalize_url(trimmed);

    if let Some(page) = url.strip_prefix("uranium://") {
        let key = page.split(['#', '?']).next().unwrap_or(page).trim_end_matches('/');
        if key.eq_ignore_ascii_case("logo.png") {
            let bytes = embedded_logo_png_bytes().to_vec();
            return Ok(FetchBytesResponse {
                url,
                bytes,
                status: 200,
                content_type: "image/png".to_string(),
                fetch_us: start.elapsed().as_micros() as u64,
            });
        }
        let (bytes, content_type) = if let Some((body, mime)) = super::builtin::builtin_resource(key) {
            (body.into_bytes(), mime.to_string())
        } else {
            let html = builtin_page(page).ok_or_else(|| {
                NetError::NotFound(format!("Unknown built-in resource: uranium://{page}"))
            })?;
            (html.into_bytes(), "text/html; charset=utf-8".to_string())
        };
        return Ok(FetchBytesResponse {
            url,
            bytes,
            status: 200,
            content_type,
            fetch_us: start.elapsed().as_micros() as u64,
        });
    }

    if let Some(file_part) = url.strip_prefix("file://") {
        let path = decode_file_path(file_part)?;
        let bytes = read_bounded_file(&path)?;
        return Ok(FetchBytesResponse {
            url,
            bytes,
            status: 200,
            content_type: "application/octet-stream".to_string(),
            fetch_us: start.elapsed().as_micros() as u64,
        });
    }

    if is_http_url(&url) {
        let resp = execute_http_cached_with(
            cache.unwrap_or_else(|| shared_http_cache()),
            HttpMethod::Get, &url, None, cookies, true, accept, referer, false,
        )?;
        return Ok(FetchBytesResponse {
            url: resp.url, bytes: resp.body, status: resp.status,
            content_type: resp.content_type, fetch_us: start.elapsed().as_micros() as u64,
        });
    }

    Err(NetError::InvalidUrl(url))
}

/// Decode compressed PNG/JPEG/GIF/WEBP bytes into RGBA8, checking dimensions BEFORE full pixel decode.
pub fn decode_image_rgba(bytes: &[u8]) -> Result<DecodedImage, NetError> {
    if bytes.is_empty() {
        return Err(NetError::Decode("Empty image payload".to_string()));
    }
    if bytes.len() > MAX_BODY_BYTES {
        return Err(NetError::Decode(format!(
            "Image payload exceeded {MAX_BODY_BYTES} bytes"
        )));
    }
    if looks_like_svg(bytes) {
        return decode_svg_rgba(bytes);
    }

    let dim_reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| NetError::Decode(format!("Failed guessing image format: {e}")))?;
    let (w, h) = dim_reader
        .into_dimensions()
        .map_err(|e| NetError::Decode(format!("Failed reading image header: {e}")))?;

    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return Err(NetError::Decode(format!(
            "Image dimensions {w}x{h} outside allowed 1..={MAX_IMAGE_DIM}"
        )));
    }

    let img = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| NetError::Decode(format!("Failed guessing image format: {e}")))?
        .decode()
        .map_err(|e| NetError::Decode(format!("Failed decoding image pixels: {e}")))?;
    let rgba = img.to_rgba8();
    Ok(DecodedImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

/// Fetch and decode an image resource while enforcing `is_subresource_allowed`.
pub fn fetch_image_for_page(
    page_url: &str,
    src: &str,
) -> Result<(String, DecodedImage, u64), NetError> {
    fetch_image_for_page_with_cookies(page_url, src, None)
}

/// Cookie-aware image fetch and decode for a page.
pub fn fetch_image_for_page_with_cookies(
    page_url: &str,
    src: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<(String, DecodedImage, u64), NetError> {
    let (resolved, decoded, entry) = fetch_image_for_page_logged(0, page_url, src, cookies)?;
    Ok((resolved, decoded, entry.fetch_us))
}

pub(super) fn fetch_image_for_page_logged(
    tab_id: u64,
    page_url: &str,
    src: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<(String, DecodedImage, NetworkLogEntry), NetError> {
    let resolved = resolve_url(page_url, src);
    if !is_subresource_allowed(page_url, &resolved) {
        return Err(NetError::Blocked(format!(
            "Blocked subresource {resolved} from {page_url}"
        )));
    }
    let start = Instant::now();
    let res = fetch_bytes_with_options(&resolved, cookies, ACCEPT_IMAGE, Some(page_url), None)?;
    let bytes_len = res.bytes.len();
    let decoded = decode_image_rgba(&res.bytes)?;
    let elapsed = start.elapsed().as_micros() as u64;
    let entry = NetworkLogEntry {
        seq: 0,
        tab_id,
        method: "GET".to_string(),
        url: res.url,
        kind: "image".to_string(),
        status: res.status,
        content_type: res.content_type,
        bytes: bytes_len,
        fetch_us: elapsed,
        error: None,
    };
    Ok((resolved, decoded, entry))
}

/// Fetch raw web font bytes (`TTF`/`OTF`/`TTC`) while enforcing `is_subresource_allowed` and `MAX_BODY_BYTES`.
pub fn fetch_font_for_page(page_url: &str, src: &str) -> Result<(String, Vec<u8>, u64), NetError> {
    let (resolved, bytes, entry) = fetch_font_for_page_logged(0, page_url, src, None)?;
    Ok((resolved, bytes, entry.fetch_us))
}

/// Cookie-aware web font fetch returning resolved URL, raw bytes, and a `"font"` telemetry log entry.
pub fn fetch_font_for_page_logged(
    tab_id: u64,
    page_url: &str,
    src: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<(String, Vec<u8>, NetworkLogEntry), NetError> {
    let resolved = resolve_url(page_url, src);
    if !is_subresource_allowed(page_url, &resolved) {
        return Err(NetError::Blocked(format!(
            "Blocked font subresource {resolved} from {page_url}"
        )));
    }
    let start = Instant::now();
    let res = fetch_bytes_with_options(&resolved, cookies, ACCEPT_ANY, Some(page_url), None)?;
    if res.bytes.is_empty() || res.bytes.len() > MAX_BODY_BYTES {
        return Err(NetError::Decode(format!(
            "Font payload size {} outside 1..={MAX_BODY_BYTES}",
            res.bytes.len()
        )));
    }
    let elapsed = start.elapsed().as_micros() as u64;
    let entry = NetworkLogEntry {
        seq: 0,
        tab_id,
        method: "GET".to_string(),
        url: res.url,
        kind: "font".to_string(),
        status: res.status,
        content_type: res.content_type,
        bytes: res.bytes.len(),
        fetch_us: elapsed,
        error: None,
    };
    Ok((resolved, res.bytes, entry))
}

/// Fetch external `<link rel="stylesheet">` stylesheets in parallel, enforcing `is_subresource_allowed`.
pub fn fetch_external_stylesheets(page_url: &str, hrefs: &[String]) -> String {
    fetch_external_stylesheets_logged(0, page_url, hrefs, None).0
}

/// Cookie-aware external stylesheet fetch returning combined CSS plus per-stylesheet telemetry logs.
pub fn fetch_external_stylesheets_logged(
    tab_id: u64,
    page_url: &str,
    hrefs: &[String],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (String, Vec<NetworkLogEntry>) {
    fetch_external_stylesheets_with_base_logged(tab_id, page_url, page_url, hrefs, cookies)
}

/// Cookie-aware external stylesheet fetch resolving relative stylesheet URLs against `base_url`
/// and recursively expanding CSS `@import` rules.
pub fn fetch_external_stylesheets_with_base_logged(
    tab_id: u64,
    page_url: &str,
    base_url: &str,
    hrefs: &[String],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (String, Vec<NetworkLogEntry>) {
    fetch_stylesheets_recursive(tab_id, page_url, base_url, hrefs, cookies)
}

pub(super) fn fetch_css_text_logged(
    tab_id: u64,
    referer_url: &str,
    url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (String, NetworkLogEntry) {
    match fetch_bytes_with_options(url, cookies, ACCEPT_CSS, Some(referer_url), None) {
        Ok(res) => {
            let bytes = res.bytes.len();
            let css = decode_css_bytes(&res.bytes, &res.content_type);
            let log = NetworkLogEntry {
                seq: 0,
                tab_id,
                method: "GET".to_string(),
                url: res.url,
                kind: "stylesheet".to_string(),
                status: res.status,
                content_type: res.content_type,
                bytes,
                fetch_us: res.fetch_us,
                error: None,
            };
            (css, log)
        }
        Err(err) => {
            let log = NetworkLogEntry {
                seq: 0,
                tab_id,
                method: "GET".to_string(),
                url: url.to_string(),
                kind: "stylesheet".to_string(),
                status: 500,
                content_type: String::new(),
                bytes: 0,
                fetch_us: 0,
                error: Some(err.to_string()),
            };
            (String::new(), log)
        }
    }
}

pub(super) fn read_bounded_file(path: &Path) -> Result<Vec<u8>, NetError> {
    let file = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            NetError::NotFound(format!("File not found: {}", path.display()))
        } else {
            NetError::Io(format!("Failed to open {}: {e}", path.display()))
        }
    })?;
    if let Ok(meta) = file.metadata() {
        if meta.len() > MAX_BODY_BYTES as u64 {
            return Err(NetError::Io(format!(
                "File {} exceeded {} bytes limit",
                path.display(),
                MAX_BODY_BYTES
            )));
        }
    }
    let mut raw_bytes = Vec::new();
    file.take((MAX_BODY_BYTES + 1) as u64)
        .read_to_end(&mut raw_bytes)
        .map_err(|e| NetError::Io(format!("Failed to read {}: {e}", path.display())))?;
    if raw_bytes.len() > MAX_BODY_BYTES {
        return Err(NetError::Io(format!(
            "File {} exceeded {} bytes limit",
            path.display(),
            MAX_BODY_BYTES
        )));
    }
    Ok(raw_bytes)
}

fn fetch_file(full_url: &str, file_part: &str, start: Instant) -> Result<FetchResponse, NetError> {
    let path = decode_file_path(file_part)?;
    let raw_bytes = read_bounded_file(&path)?;

    let is_html = matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("html" | "htm" | "xhtml")
    );
    let html = if is_html {
        decode_html_bytes(&raw_bytes, "")
    } else {
        let text = decode_plain_bytes(&raw_bytes, "");
        let safe_title = escape_html(&path.display().to_string());
        let safe_body = escape_html(&text);
        format!(
            "<!DOCTYPE html><html><head><title>{safe_title}</title>\
             <style>body {{ background-color: #0f172a; color: #e2e8f0; padding: 24px; font-size: 14px; }}\
             .box {{ background-color: #1e293b; border: 1px solid #334155; border-radius: 8px; padding: 16px; }}</style>\
             </head><body><div class=\"box\"><h2>{safe_title}</h2><p>{safe_body}</p></div></body></html>"
        )
    };

    let elapsed = start.elapsed().as_micros() as u64;
    Ok(FetchResponse {
        url: full_url.to_string(),
        bytes: raw_bytes.len(),
        html,
        status: 200,
        content_type: if is_html {
            "text/html; charset=utf-8".to_string()
        } else {
            "text/plain; charset=utf-8".to_string()
        },
        fetch_us: elapsed,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HttpMethod {
    Get,
    Post,
}

fn fetch_http(
    url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    cache: Option<&HttpCache>,
    start: Instant,
) -> Result<FetchResponse, NetError> {
    let resp = execute_http_cached_with(
        cache.unwrap_or_else(|| shared_http_cache()),
        HttpMethod::Get, url, None, cookies, false, ACCEPT_DOCUMENT, None, true,
    )?;
    Ok(http_response_to_fetch_response(resp, start))
}

pub(super) fn outgoing_cookie_header(url: &str, cookies: Option<&Arc<Mutex<CookieJar>>>) -> Option<String> {
    let mut jar = cookies?.lock().ok()?;
    jar.cookie_header_for_url(url)
}

pub(super) fn apply_cookie_header(
    mut req: ureq::Request,
    url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> ureq::Request {
    if let Some(hdr) = outgoing_cookie_header(url, cookies) {
        req = req.set("Cookie", &hdr);
    }
    req
}

pub(super) fn store_response_cookies(
    url: &str,
    response: &ureq::Response,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) {
    let Some(jar_lock) = cookies else { return; };
    if let Ok(mut jar) = jar_lock.lock() {
        for set_cookie in response.all("Set-Cookie") {
            jar.store_set_cookie(url, set_cookie);
        }
    }
}

pub(super) fn read_bounded_http_body_limit(
    final_url: &str,
    response: ureq::Response,
    label: &str,
    limit_bytes: usize,
) -> Result<Vec<u8>, NetError> {
    let mut reader = response.into_reader().take((limit_bytes + 1) as u64);
    let mut buf = Vec::with_capacity(16 * 1024);
    reader.read_to_end(&mut buf).map_err(|e| NetError::Io(format!("Failed reading {final_url}: {e}")))?;
    if buf.len() > limit_bytes {
        return Err(NetError::Http(format!("{label} from {final_url} exceeded {limit_bytes} bytes")));
    }
    Ok(buf)
}

pub(super) fn read_http_html_response(
    final_url: &str,
    response: ureq::Response,
    start: Instant,
) -> Result<FetchResponse, NetError> {
    let status = response.status();
    let content_type = response.header("Content-Type").unwrap_or("text/html; charset=utf-8").to_string();
    let buf = read_bounded_http_body_limit(final_url, response, "Response", MAX_BODY_BYTES)?;
    Ok(bytes_to_html_fetch_response(final_url.to_string(), status, content_type, &buf, start))
}

fn http_response_to_fetch_response(resp: super::http_cache::HttpResponse, start: Instant) -> FetchResponse {
    let ct = if resp.content_type == "application/octet-stream" && resp.header("content-type").is_none() {
        "text/html; charset=utf-8".to_string()
    } else {
        resp.content_type
    };
    bytes_to_html_fetch_response(resp.url, resp.status, ct, &resp.body, start)
}

fn bytes_to_html_fetch_response(
    final_url: String,
    status: u16,
    content_type: String,
    buf: &[u8],
    start: Instant,
) -> FetchResponse {
    let bytes = buf.len();
    let html = if content_type.to_ascii_lowercase().contains("text/plain") {
        let body = decode_plain_bytes(buf, &content_type);
        let safe_url = escape_html(&final_url);
        let safe_body = escape_html(&body);
        format!(
            "<!DOCTYPE html><html><head><title>{safe_url}</title></head>\
             <body style=\"background-color:#0f172a;color:#e2e8f0;padding:24px;\"><p>{safe_body}</p></body></html>"
        )
    } else {
        decode_html_bytes(buf, &content_type)
    };
    FetchResponse {
        url: final_url, html, status, content_type,
        fetch_us: start.elapsed().as_micros() as u64, bytes,
    }
}
