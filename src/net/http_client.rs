use std::collections::HashSet;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use crate::engine::PageDocument;
use crate::storage::CookieJar;

use super::fetch::{
    apply_cookie_header, fetch_css_text_logged, is_http_url, store_response_cookies, HttpMethod,
};
use super::url::{is_link_navigation_allowed, is_subresource_allowed, resolve_url};
use super::{NetError, NetworkLogEntry};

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

/// Returns the browser HTTP agent for `url` (automatically bypassing env proxies for local loopback hosts).
pub(super) fn http_agent_for_url(url: &str) -> &'static ureq::Agent {
    if is_loopback_http_url(url) {
        HTTP_AGENT_DIRECT.get_or_init(|| build_agent(false))
    } else {
        HTTP_AGENT_PROXY.get_or_init(|| build_agent(true))
    }
}

pub(super) fn is_loopback_http_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host == "0.0.0.0"
        || host.starts_with("127.")
}

/// Attaches standard browser `Accept`, `Accept-Language`, and safe HTTP(S)-only `Referer` headers.
pub(super) fn apply_browser_headers(
    mut req: ureq::Request,
    target_url: &str,
    accept: &str,
    referer: Option<&str>,
) -> ureq::Request {
    req = req
        .set("Accept", accept)
        .set("Accept-Language", ACCEPT_LANGUAGE);
    if is_http_url(target_url) {
        if let Some(ref_url) = referer.map(str::trim).filter(|r| is_http_url(r)) {
            let safe_ref = ref_url.split('#').next().unwrap_or(ref_url);
            req = req.set("Referer", safe_ref);
        }
    }
    req
}

/// Executes an HTTP(S) request following validated same/allowed redirects.
/// When `allow_http_errors` is true (document navigation), 4xx/5xx server responses return cleanly with their body.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_http_request(
    mut method: HttpMethod,
    initial_url: &str,
    mut post_body: Option<&str>,
    cookies: Option<&Arc<std::sync::Mutex<CookieJar>>>,
    is_subresource: bool,
    accept: &str,
    referer: Option<&str>,
    allow_http_errors: bool,
) -> Result<(String, ureq::Response), NetError> {
    let mut current_url = initial_url.to_string();
    for hop in 0..=MAX_REDIRECTS {
        let agent = http_agent_for_url(&current_url);
        let base_req = match method {
            HttpMethod::Get => agent.get(&current_url),
            HttpMethod::Post => agent
                .post(&current_url)
                .set("Content-Type", "application/x-www-form-urlencoded"),
        };
        let req = apply_cookie_header(
            apply_browser_headers(base_req, &current_url, accept, referer),
            &current_url,
            cookies,
        );
        let call_res = match (method, post_body) {
            (HttpMethod::Post, Some(body)) => req.send_string(body),
            _ => req.call(),
        };
        let response = match call_res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) if allow_http_errors => r,
            Err(ureq::Error::Status(code, _)) => {
                return Err(NetError::Http(format!("{current_url}: HTTP {code}")));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(NetError::Http(format!("{current_url}: {t}")));
            }
        };
        store_response_cookies(&current_url, &response, cookies);

        let status = response.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(location) = response.header("Location") {
                if hop == MAX_REDIRECTS {
                    return Err(NetError::Http(format!(
                        "Too many redirects (>{MAX_REDIRECTS}) at {current_url}"
                    )));
                }
                let next_url = resolve_url(&current_url, location);
                let policy_ok = if is_subresource {
                    is_subresource_allowed(&current_url, &next_url)
                } else {
                    is_link_navigation_allowed(&current_url, &next_url)
                };
                if !is_http_url(&next_url) || !policy_ok {
                    return Err(NetError::Blocked(format!(
                        "Blocked redirect from {current_url} to {next_url}"
                    )));
                }
                if matches!(status, 301..=303) && method == HttpMethod::Post {
                    method = HttpMethod::Get;
                    post_body = None;
                }
                current_url = next_url;
                continue;
            }
        }
        return Ok((current_url, response));
    }
    Err(NetError::Http(format!(
        "Too many redirects (>{MAX_REDIRECTS}) at {current_url}"
    )))
}

/// Resolves and security-validates `<base href>` for a document; disallows cross-scheme escalation to local/internal URLs.
pub fn validated_base_href(page_url: &str, html: &str) -> Option<String> {
    let raw = PageDocument::extract_base_href(html)?;
    let resolved = resolve_url(page_url, &raw);
    is_link_navigation_allowed(page_url, &resolved).then_some(resolved)
}

/// Fetches all external `<link rel="stylesheet">` and inline `<style>@import` CSS for an HTML page.
pub fn fetch_page_stylesheets_logged(
    tab_id: u64,
    page_url: &str,
    base_url: &str,
    html: &str,
    cookies: Option<&Arc<std::sync::Mutex<CookieJar>>>,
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
    cookies: Option<&Arc<std::sync::Mutex<CookieJar>>>,
) -> (String, Vec<NetworkLogEntry>) {
    let mut seen = HashSet::new();
    let mut budget = MAX_CSS_FETCHES;
    let mut out_css = String::new();
    let mut logs = Vec::new();
    fetch_css_batch_recursive(
        tab_id,
        page_url,
        base_url,
        hrefs,
        0,
        &mut budget,
        &mut seen,
        cookies,
        &mut out_css,
        &mut logs,
    );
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
    cookies: Option<&Arc<std::sync::Mutex<CookieJar>>>,
    out_css: &mut String,
    logs: &mut Vec<NetworkLogEntry>,
) {
    if depth > MAX_CSS_IMPORT_DEPTH || *budget == 0 || raw_hrefs.is_empty() {
        return;
    }
    let mut targets = Vec::new();
    for raw in raw_hrefs {
        if *budget == 0 {
            break;
        }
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
            let handles: Vec<_> = targets
                .iter()
                .map(|url| scope.spawn(move || fetch_css_text_logged(tab_id, page_url, url, cookies)))
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        })
    };

    for (css, log) in fetched {
        let importer_url = log.url.clone();
        logs.push(log);
        if css.is_empty() {
            continue;
        }
        if depth < MAX_CSS_IMPORT_DEPTH && *budget > 0 {
            let imports = PageDocument::extract_css_imports(&css);
            if !imports.is_empty() {
                fetch_css_batch_recursive(
                    tab_id,
                    page_url,
                    &importer_url,
                    &imports,
                    depth + 1,
                    budget,
                    seen,
                    cookies,
                    out_css,
                    logs,
                );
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
        if bytes
            .get(idx..idx + 7)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"@import"))
        {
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
        if bytes
            .get(idx..idx + needle.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(needle))
        {
            let next = bytes.get(idx + needle.len()).copied();
            if next.is_some_and(|b| b.is_ascii_whitespace() || b == b'>' || b == b'/') {
                return Some(idx);
            }
        }
        pos = idx + 1;
    }
    None
}

fn is_tag_open_ci(bytes: &[u8], idx: usize, name_with_lt: &[u8]) -> bool {
    bytes
        .get(idx..idx + name_with_lt.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(name_with_lt))
        && bytes
            .get(idx + name_with_lt.len())
            .is_some_and(|&b| b.is_ascii_whitespace() || b == b'>' || b == b'/')
}

pub(super) fn extract_inline_style_imports(html: &str) -> Vec<String> {
    if !contains_at_import_ci(html) {
        return Vec::new();
    }
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut template_depth = 0usize;

    while let Some(rel) = html[pos..].find('<') {
        let idx = pos + rel;
        if bytes.get(idx..idx + 4) == Some(b"<!--") {
            pos = html[idx + 4..].find("-->").map_or(html.len(), |end| idx + 4 + end + 3);
            continue;
        }
        if is_tag_open_ci(bytes, idx, b"<template") {
            template_depth += 1;
            pos = html[idx..].find('>').map_or(html.len(), |g| idx + g + 1);
            continue;
        }
        if is_tag_open_ci(bytes, idx, b"</template") {
            template_depth = template_depth.saturating_sub(1);
            pos = html[idx..].find('>').map_or(html.len(), |g| idx + g + 1);
            continue;
        }
        if is_tag_open_ci(bytes, idx, b"<script") {
            let Some(gt_rel) = html[idx..].find('>') else {
                break;
            };
            pos = find_tag_ci(html, idx + gt_rel + 1, b"</script")
                .and_then(|c| html[c..].find('>').map(|g| c + g + 1))
                .unwrap_or(html.len());
            continue;
        }
        if is_tag_open_ci(bytes, idx, b"<style") {
            let Some(gt_rel) = html[idx..].find('>') else {
                break;
            };
            let body_start = idx + gt_rel + 1;
            let Some(close_idx) = find_tag_ci(html, body_start, b"</style") else {
                break;
            };
            if template_depth == 0 {
                let css_slice = &html[body_start..close_idx];
                if contains_at_import_ci(css_slice) {
                    out.extend(PageDocument::extract_css_imports(css_slice));
                }
            }
            pos = html[close_idx..]
                .find('>')
                .map_or(html.len(), |g| close_idx + g + 1);
            continue;
        }
        pos = idx + 1;
    }
    out
}
