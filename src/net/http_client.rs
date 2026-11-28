use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use crate::engine::PageDocument;
use crate::storage::CookieJar;

use super::download::looks_like_download;
use super::fetch::{
    fetch_css_text_logged, is_http_url, outgoing_cookie_header, read_bounded_http_body_limit,
    store_response_cookies, HttpMethod,
};
use super::http_cache::{
    cookie_fingerprint, shared_http_cache, CacheControl, CacheLookup, HttpCache, HttpResponse,
    MAX_CACHEABLE_ENTRY_BYTES,
};
use super::url::{is_link_navigation_allowed, is_subresource_allowed, resolve_url};
use super::{NetError, NetworkLogEntry, MAX_BODY_BYTES};

const MAX_CSS_FETCHES: usize = 16;
const MAX_CSS_IMPORT_DEPTH: usize = 3;

pub(super) const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
pub(super) const ACCEPT_DOCUMENT: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8";
pub(super) const ACCEPT_CSS: &str = "text/css,*/*;q=0.1";
pub(super) const ACCEPT_IMAGE: &str =
    "image/avif,image/webp,image/png,image/svg+xml,image/*,*/*;q=0.8";
pub(super) const ACCEPT_ANY: &str = "*/*";
const ACCEPT_LANGUAGE: &str = "ko-KR,ko;q=0.9,en-US;q=0.8,en;q=0.7";
const CONNECT_TIMEOUT_SECS: u64 = 5;
const READ_TIMEOUT_SECS: u64 = 15;
const MAX_REDIRECTS: usize = 5;

static HTTP_AGENT_PROXY: OnceLock<ureq::Agent> = OnceLock::new();
static HTTP_AGENT_DIRECT: OnceLock<ureq::Agent> = OnceLock::new();

fn build_agent(use_env_proxy: bool) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout_read(Duration::from_secs(READ_TIMEOUT_SECS))
        .redirects(0)
        .try_proxy_from_env(use_env_proxy)
        .user_agent(BROWSER_USER_AGENT)
        .build()
}

pub(super) fn http_agent_for_url(url: &str) -> &'static ureq::Agent {
    if is_loopback_http_url(url) {
        HTTP_AGENT_DIRECT.get_or_init(|| build_agent(false))
    } else {
        HTTP_AGENT_PROXY.get_or_init(|| build_agent(true))
    }
}

pub(super) fn is_loopback_http_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false; };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || host == "::1" || host == "0.0.0.0" || host.starts_with("127.")
}

pub(super) fn apply_browser_headers(
    mut req: ureq::Request,
    target_url: &str,
    accept: &str,
    referer: Option<&str>,
) -> ureq::Request {
    req = req.set("Accept", accept).set("Accept-Language", ACCEPT_LANGUAGE);
    if is_http_url(target_url) {
        if let Some(ref_url) = referer.map(str::trim).filter(|r| is_http_url(r)) {
            req = req.set("Referer", ref_url.split('#').next().unwrap_or(ref_url));
        }
    }
    req
}

enum HttpOutcome {
    Buffered(HttpResponse),
    Stream(String, ureq::Response),
}

#[allow(clippy::too_many_arguments)]
fn send_http_hop(
    method: HttpMethod,
    current_url: &str,
    post_body: Option<&str>,
    cookie_hdr: Option<&str>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    accept: &str,
    referer: Option<&str>,
    allow_http_errors: bool,
    inm: Option<&str>,
    ims: Option<&str>,
) -> Result<ureq::Response, NetError> {
    let agent = http_agent_for_url(current_url);
    let base_req = match method {
        HttpMethod::Get => agent.get(current_url),
        HttpMethod::Post => agent.post(current_url).set("Content-Type", "application/x-www-form-urlencoded"),
    };
    let mut req = apply_browser_headers(base_req, current_url, accept, referer);
    if let Some(hdr) = cookie_hdr { req = req.set("Cookie", hdr); }
    if let Some(etag) = inm { req = req.set("If-None-Match", etag); }
    if let Some(lm) = ims { req = req.set("If-Modified-Since", lm); }
    let call_res = match (method, post_body) {
        (HttpMethod::Post, Some(body)) => req.send_string(body),
        _ => req.call(),
    };
    let response = match call_res {
        Ok(r) => r,
        Err(ureq::Error::Status(304, r)) => r,
        Err(ureq::Error::Status(_, r)) if allow_http_errors => r,
        Err(ureq::Error::Status(code, _)) => return Err(NetError::Http(format!("{current_url}: HTTP {code}"))),
        Err(ureq::Error::Transport(t)) => return Err(NetError::Http(format!("{current_url}: {t}"))),
    };
    store_response_cookies(current_url, &response, cookies);
    Ok(response)
}

fn validate_redirect_hop(
    status: u16,
    response: &ureq::Response,
    hop: usize,
    current_url: &mut String,
    method: &mut HttpMethod,
    post_body: &mut Option<&str>,
    is_subresource: bool,
) -> Result<bool, NetError> {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Ok(false);
    }
    let Some(location) = response.header("Location") else { return Ok(false); };
    if hop == MAX_REDIRECTS {
        return Err(NetError::Http(format!("Too many redirects (>{MAX_REDIRECTS}) at {current_url}")));
    }
    let next_url = resolve_url(current_url, location);
    let policy_ok = if is_subresource {
        is_subresource_allowed(current_url, &next_url)
    } else {
        is_link_navigation_allowed(current_url, &next_url)
    };
    if !is_http_url(&next_url) || !policy_ok {
        return Err(NetError::Blocked(format!("Blocked redirect from {current_url} to {next_url}")));
    }
    if matches!(status, 301..=303) && *method == HttpMethod::Post {
        *method = HttpMethod::Get;
        *post_body = None;
    }
    *current_url = next_url;
    Ok(true)
}

fn collect_headers(response: &ureq::Response) -> (Vec<(String, String)>, bool) {
    let has_set_cookie = !response.all("Set-Cookie").is_empty();
    let mut headers = Vec::new();
    for name in response.headers_names() {
        let lower = name.to_ascii_lowercase();
        for val in response.all(&name) {
            headers.push((lower.clone(), val.to_string()));
        }
    }
    (headers, has_set_cookie)
}

#[allow(clippy::too_many_arguments)]
fn execute_http_core(
    cache: &HttpCache,
    mut method: HttpMethod,
    initial_url: &str,
    mut post_body: Option<&str>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    is_subresource: bool,
    accept: &str,
    referer: Option<&str>,
    allow_http_errors: bool,
    want_stream: bool,
) -> Result<HttpOutcome, NetError> {
    let bypass_cache = method != HttpMethod::Get || (want_stream && !allow_http_errors && !is_subresource);
    let mut current_url = initial_url.to_string();

    for hop in 0..=MAX_REDIRECTS {
        let cookie_hdr = outgoing_cookie_header(&current_url, cookies);
        let fp = cookie_fingerprint(cookie_hdr.as_deref());
        let (inm, ims, revalidating) = if !bypass_cache {
            match cache.lookup(&current_url, fp) {
                CacheLookup::Fresh(resp) if !want_stream => return Ok(HttpOutcome::Buffered(resp)),
                CacheLookup::Fresh(resp) => {
                    if let Some(ur) = resp.to_ureq_response() {
                        return Ok(HttpOutcome::Stream(resp.url, ur));
                    }
                    (None, None, false)
                }
                CacheLookup::Revalidate { etag, last_modified, has_utf8_body } if !want_stream || has_utf8_body => {
                    (etag, last_modified, true)
                }
                _ => (None, None, false),
            }
        } else {
            (None, None, false)
        };

        let mut response = send_http_hop(
            method, &current_url, post_body, cookie_hdr.as_deref(), cookies, accept, referer,
            allow_http_errors, inm.as_deref(), ims.as_deref(),
        )?;
        let status = response.status();
        if status == 304 && !bypass_cache {
            let (hdrs, has_sc) = collect_headers(&response);
            drop(response);
            if let Some(refreshed) = cache.apply_not_modified(&current_url, fp, &hdrs, has_sc) {
                if !want_stream {
                    return Ok(HttpOutcome::Buffered(refreshed));
                }
                if let Some(ur) = refreshed.to_ureq_response() {
                    return Ok(HttpOutcome::Stream(refreshed.url, ur));
                }
            }
            cache.record_miss();
            response = send_http_hop(
                method, &current_url, post_body, cookie_hdr.as_deref(), cookies, accept, referer,
                allow_http_errors, None, None,
            )?;
        } else if revalidating && !matches!(status, 301 | 302 | 303 | 307 | 308) {
            cache.record_miss();
        }

        if validate_redirect_hop(response.status(), &response, hop, &mut current_url, &mut method, &mut post_body, is_subresource)? {
            continue;
        }
        if method == HttpMethod::Post {
            cache.invalidate_url(&current_url);
        }
        let should_buffer = !want_stream
            || (!bypass_cache && response.status() == 200 && can_buffer_utf8_for_cache(&response, is_subresource));
        if !should_buffer {
            return Ok(HttpOutcome::Stream(current_url, response));
        }
        let resp = read_and_cache_response(cache, method, &current_url, fp, response)?;
        if !want_stream {
            return Ok(HttpOutcome::Buffered(resp));
        }
        let ur = resp.to_ureq_response().ok_or_else(|| {
            NetError::Decode(format!("Non-UTF8 body without declared charset at {current_url}"))
        })?;
        return Ok(HttpOutcome::Stream(current_url, ur));
    }
    Err(NetError::Http(format!("Too many redirects (>{MAX_REDIRECTS}) at {current_url}")))
}

fn read_and_cache_response(
    cache: &HttpCache,
    method: HttpMethod,
    current_url: &str,
    fp: u64,
    response: ureq::Response,
) -> Result<HttpResponse, NetError> {
    let status = response.status();
    let status_text = response.status_text().to_string();
    let content_type = response.header("Content-Type").unwrap_or("application/octet-stream").to_string();
    let (headers, has_set_cookie) = collect_headers(&response);
    let body = read_bounded_http_body_limit(current_url, response, "Response", MAX_BODY_BYTES)?;
    let http_resp = HttpResponse {
        url: current_url.to_string(),
        status,
        status_text,
        content_type,
        headers,
        body,
        from_cache: false,
        revalidated: false,
    };
    if method == HttpMethod::Get {
        cache.store_if_cacheable(current_url, fp, &http_resp, has_set_cookie);
    }
    Ok(http_resp)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_http_cached_with(
    cache: &HttpCache,
    method: HttpMethod,
    initial_url: &str,
    post_body: Option<&str>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    is_subresource: bool,
    accept: &str,
    referer: Option<&str>,
    allow_http_errors: bool,
) -> Result<HttpResponse, NetError> {
    match execute_http_core(cache, method, initial_url, post_body, cookies, is_subresource, accept, referer, allow_http_errors, false)? {
        HttpOutcome::Buffered(r) => Ok(r),
        HttpOutcome::Stream(_, _) => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_http_request(
    method: HttpMethod,
    initial_url: &str,
    post_body: Option<&str>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    is_subresource: bool,
    accept: &str,
    referer: Option<&str>,
    allow_http_errors: bool,
) -> Result<(String, ureq::Response), NetError> {
    match execute_http_core(shared_http_cache(), method, initial_url, post_body, cookies, is_subresource, accept, referer, allow_http_errors, true)? {
        HttpOutcome::Stream(u, r) => Ok((u, r)),
        HttpOutcome::Buffered(_) => unreachable!(),
    }
}

fn can_buffer_utf8_for_cache(response: &ureq::Response, is_subresource: bool) -> bool {
    if !response.all("Set-Cookie").is_empty() {
        return false;
    }
    let ct = response.header("Content-Type").unwrap_or("");
    if !is_subresource && looks_like_download(ct, response.header("Content-Disposition")) {
        return false;
    }
    if response.header("Content-Length").and_then(|s| s.trim().parse::<usize>().ok()).is_some_and(|n| n > MAX_CACHEABLE_ENTRY_BYTES) {
        return false;
    }
    let cc = CacheControl::parse(&response.all("Cache-Control"));
    if cc.no_store {
        return false;
    }
    let has_ttl_or_val = (!cc.no_cache && (cc.max_age.is_some_and(|n| n > 0) || response.has("Expires")))
        || response.has("ETag")
        || response.has("Last-Modified");
    if !has_ttl_or_val {
        return false;
    }
    let ct_low = ct.to_ascii_lowercase();
    if let Some((_, rest)) = ct_low.split_once("charset=") {
        let cs = rest.split([';', ' ']).next().unwrap_or("").trim_matches('"');
        if !cs.is_empty() && !matches!(cs, "utf-8" | "utf8" | "us-ascii" | "ascii") {
            return false;
        }
    }
    ct_low.is_empty() || ct_low.starts_with("text/") || ct_low.contains("javascript") || ct_low.contains("json") || ct_low.contains("xml") || ct_low.contains("svg")
}

pub fn validated_base_href(page_url: &str, html: &str) -> Option<String> {
    let raw = PageDocument::extract_base_href(html)?;
    let resolved = resolve_url(page_url, &raw);
    is_link_navigation_allowed(page_url, &resolved).then_some(resolved)
}

pub fn fetch_page_stylesheets_logged(
    tab_id: u64,
    page_url: &str,
    base_url: &str,
    html: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (String, Vec<NetworkLogEntry>) {
    let mut hrefs = PageDocument::extract_external_stylesheets(html);
    hrefs.extend(extract_inline_style_imports(html));
    fetch_stylesheets_recursive(tab_id, page_url, base_url, &hrefs, cookies)
}

pub(super) fn fetch_stylesheets_recursive(
    tab_id: u64,
    page_url: &str,
    base_url: &str,
    hrefs: &[String],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (String, Vec<NetworkLogEntry>) {
    let mut seen = HashSet::new();
    let mut budget = MAX_CSS_FETCHES;
    let (mut out_css, mut logs) = (String::new(), Vec::new());
    fetch_css_batch_recursive(tab_id, page_url, base_url, hrefs, 0, &mut budget, &mut seen, cookies, &mut out_css, &mut logs);
    (out_css, logs)
}

#[allow(clippy::too_many_arguments)]
fn fetch_css_batch_recursive(
    tab_id: u64,
    page_url: &str,
    base_url: &str,
    raw_hrefs: &[String],
    depth: usize,
    budget: &mut usize,
    seen: &mut HashSet<String>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    out_css: &mut String,
    logs: &mut Vec<NetworkLogEntry>,
) {
    if depth > MAX_CSS_IMPORT_DEPTH || *budget == 0 || raw_hrefs.is_empty() {
        return;
    }
    let mut targets = Vec::new();
    for raw in raw_hrefs {
        if *budget == 0 { break; }
        let resolved = resolve_url(base_url, raw);
        if is_subresource_allowed(page_url, &resolved) && seen.insert(resolved.clone()) {
            *budget -= 1;
            targets.push(resolved);
        }
    }
    if targets.is_empty() {
        return;
    }
    let fetched: Vec<(String, NetworkLogEntry)> = if targets.len() == 1 {
        vec![fetch_css_text_logged(tab_id, page_url, &targets[0], cookies)]
    } else {
        thread::scope(|scope| {
            let handles: Vec<_> = targets.iter().map(|url| scope.spawn(move || fetch_css_text_logged(tab_id, page_url, url, cookies))).collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        })
    };
    for (css, log) in fetched {
        let importer_url = log.url.clone();
        logs.push(log);
        if css.is_empty() { continue; }
        if depth < MAX_CSS_IMPORT_DEPTH && *budget > 0 {
            let imports = PageDocument::extract_css_imports(&css);
            if !imports.is_empty() {
                fetch_css_batch_recursive(tab_id, page_url, &importer_url, &imports, depth + 1, budget, seen, cookies, out_css, logs);
            }
        }
        out_css.push_str(&css);
        out_css.push('\n');
    }
}

fn contains_at_import_ci(html: &str) -> bool {
    let bytes = html.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find('@') {
        let idx = pos + rel;
        if bytes.get(idx..idx + 7).is_some_and(|s| s.eq_ignore_ascii_case(b"@import")) {
            return true;
        }
        pos = idx + 1;
    }
    false
}

fn find_tag_ci(html: &str, mut pos: usize, needle: &[u8]) -> Option<usize> {
    let bytes = html.as_bytes();
    while let Some(rel) = html[pos..].find('<') {
        let idx = pos + rel;
        if bytes.get(idx..idx + needle.len()).is_some_and(|s| s.eq_ignore_ascii_case(needle))
            && bytes.get(idx + needle.len()).copied().is_some_and(|b| b.is_ascii_whitespace() || b == b'>' || b == b'/')
        {
            return Some(idx);
        }
        pos = idx + 1;
    }
    None
}

fn is_tag_open_ci(bytes: &[u8], idx: usize, name_with_lt: &[u8]) -> bool {
    bytes.get(idx..idx + name_with_lt.len()).is_some_and(|s| s.eq_ignore_ascii_case(name_with_lt))
        && bytes.get(idx + name_with_lt.len()).is_some_and(|&b| b.is_ascii_whitespace() || b == b'>' || b == b'/')
}

pub(super) fn extract_inline_style_imports(html: &str) -> Vec<String> {
    if !contains_at_import_ci(html) {
        return Vec::new();
    }
    let bytes = html.as_bytes();
    let (mut out, mut pos, mut template_depth) = (Vec::new(), 0usize, 0usize);
    while let Some(rel) = html[pos..].find('<') {
        let idx = pos + rel;
        if bytes.get(idx..idx + 4) == Some(b"<!--") {
            pos = html[idx + 4..].find("-->").map_or(html.len(), |end| idx + 4 + end + 3);
        } else if is_tag_open_ci(bytes, idx, b"<template") {
            template_depth += 1;
            pos = html[idx..].find('>').map_or(html.len(), |g| idx + g + 1);
        } else if is_tag_open_ci(bytes, idx, b"</template") {
            template_depth = template_depth.saturating_sub(1);
            pos = html[idx..].find('>').map_or(html.len(), |g| idx + g + 1);
        } else if is_tag_open_ci(bytes, idx, b"<script") {
            let Some(gt_rel) = html[idx..].find('>') else { break; };
            pos = find_tag_ci(html, idx + gt_rel + 1, b"</script").and_then(|c| html[c..].find('>').map(|g| c + g + 1)).unwrap_or(html.len());
        } else if is_tag_open_ci(bytes, idx, b"<style") {
            let Some(gt_rel) = html[idx..].find('>') else { break; };
            let body_start = idx + gt_rel + 1;
            let Some(close_idx) = find_tag_ci(html, body_start, b"</style") else { break; };
            if template_depth == 0 && contains_at_import_ci(&html[body_start..close_idx]) {
                out.extend(PageDocument::extract_css_imports(&html[body_start..close_idx]));
            }
            pos = html[close_idx..].find('>').map_or(html.len(), |g| close_idx + g + 1);
        } else {
            pos = idx + 1;
        }
    }
    out
}
