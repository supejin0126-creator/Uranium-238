use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use crate::engine::{JsFetchRequest, JsFetchResponse};
use crate::storage::CookieJar;

use super::builtin::builtin_resource;
use super::encoding::decode_plain_bytes;
use super::fetch::{
    apply_cookie_header, execute_http_with_redirects, http_agent, is_http_url,
    read_bounded_file, read_bounded_http_body_limit, store_response_cookies, HttpMethod,
};
use super::url::{decode_file_path, is_subresource_allowed, resolve_url};
use super::{NetError, NetworkLogEntry, MAX_BODY_BYTES};

const MAX_SCRIPTS: usize = 16;
const MAX_SCRIPT_BYTES: usize = 1_048_576;
const MAX_JS_FETCH_REDIRECTS: usize = 5;
const MAX_JS_FETCH_HEADERS: usize = 32;

/// Fetch external `<script src="...">` resources in parallel while enforcing `is_subresource_allowed`.
pub fn fetch_external_scripts_logged(
    tab_id: u64,
    page_url: &str,
    srcs: &[String],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (HashMap<String, String>, Vec<NetworkLogEntry>) {
    let mut allowed: Vec<(String, String)> = Vec::new();
    let mut blocked_logs: Vec<NetworkLogEntry> = Vec::new();

    for raw_src in srcs.iter().take(MAX_SCRIPTS) {
        let resolved = resolve_url(page_url, raw_src);
        if is_subresource_allowed(page_url, &resolved) {
            allowed.push((raw_src.clone(), resolved));
        } else {
            blocked_logs.push(NetworkLogEntry {
                seq: 0,
                tab_id,
                method: "GET".to_string(),
                url: resolved,
                kind: "script".to_string(),
                status: 0,
                content_type: String::new(),
                bytes: 0,
                fetch_us: 0,
                error: Some(format!("Blocked script subresource from {page_url}")),
            });
        }
    }

    if allowed.is_empty() {
        return (HashMap::new(), blocked_logs);
    }

    if allowed.len() == 1 {
        let (raw_src, resolved) = &allowed[0];
        let (body_opt, log) = fetch_script_text_logged(tab_id, resolved, cookies);
        let mut map = HashMap::new();
        if let Some(code) = body_opt {
            map.insert(raw_src.clone(), code);
        }
        blocked_logs.push(log);
        return (map, blocked_logs);
    }

    let fetched: Vec<(String, Option<String>, NetworkLogEntry)> = thread::scope(|scope| {
        let handles: Vec<_> = allowed
            .iter()
            .map(|(raw_src, resolved)| {
                scope.spawn(move || {
                    let (body_opt, log) = fetch_script_text_logged(tab_id, resolved, cookies);
                    (raw_src.clone(), body_opt, log)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect()
    });

    let mut map = HashMap::with_capacity(fetched.len());
    for (raw_src, body_opt, log) in fetched {
        if let Some(code) = body_opt {
            map.insert(raw_src, code);
        }
        blocked_logs.push(log);
    }
    (map, blocked_logs)
}

fn fetch_script_text_logged(
    tab_id: u64,
    url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (Option<String>, NetworkLogEntry) {
    let start = Instant::now();
    if let Some(page) = url.strip_prefix("twfwb://") {
        let key = page.split(['#', '?']).next().unwrap_or(page).trim_end_matches('/');
        if let Some((text, mime)) = builtin_resource(key) {
            let truncated_err = (text.len() > MAX_SCRIPT_BYTES)
                .then(|| format!("Script {url} exceeded {MAX_SCRIPT_BYTES} bytes"));
            if let Some(err) = truncated_err {
                return (
                    None,
                    script_err_log(tab_id, url, 500, err, start.elapsed().as_micros() as u64),
                );
            }
            let bytes = text.len();
            return (
                Some(text),
                NetworkLogEntry {
                    seq: 0,
                    tab_id,
                    method: "GET".to_string(),
                    url: url.to_string(),
                    kind: "script".to_string(),
                    status: 200,
                    content_type: mime.to_string(),
                    bytes,
                    fetch_us: start.elapsed().as_micros() as u64,
                    error: None,
                },
            );
        }
        return (
            None,
            script_err_log(
                tab_id,
                url,
                404,
                format!("Script not found: {url}"),
                start.elapsed().as_micros() as u64,
            ),
        );
    }

    if let Some(file_part) = url.strip_prefix("file://") {
        match decode_file_path(file_part).and_then(|p| read_bounded_file(&p)) {
            Ok(bytes) if bytes.len() <= MAX_SCRIPT_BYTES => {
                let text = decode_plain_bytes(&bytes, "");
                return (
                    Some(text),
                    NetworkLogEntry {
                        seq: 0,
                        tab_id,
                        method: "GET".to_string(),
                        url: url.to_string(),
                        kind: "script".to_string(),
                        status: 200,
                        content_type: "application/javascript; charset=utf-8".to_string(),
                        bytes: bytes.len(),
                        fetch_us: start.elapsed().as_micros() as u64,
                        error: None,
                    },
                );
            }
            Ok(_) => {
                return (
                    None,
                    script_err_log(
                        tab_id,
                        url,
                        500,
                        format!("Script {url} exceeded {MAX_SCRIPT_BYTES} bytes"),
                        start.elapsed().as_micros() as u64,
                    ),
                );
            }
            Err(e) => {
                return (
                    None,
                    script_err_log(
                        tab_id,
                        url,
                        404,
                        e.to_string(),
                        start.elapsed().as_micros() as u64,
                    ),
                );
            }
        }
    }

    if is_http_url(url) {
        match execute_http_with_redirects(HttpMethod::Get, url, None, cookies, true) {
            Ok((final_url, resp)) => {
                let status = resp.status();
                let ct = resp
                    .header("Content-Type")
                    .unwrap_or("application/javascript; charset=utf-8")
                    .to_string();
                match read_bounded_http_body_limit(&final_url, resp, "Script", MAX_SCRIPT_BYTES) {
                    Ok(bytes) => {
                        let text = decode_plain_bytes(&bytes, &ct);
                        return (
                            Some(text),
                            NetworkLogEntry {
                                seq: 0,
                                tab_id,
                                method: "GET".to_string(),
                                url: final_url,
                                kind: "script".to_string(),
                                status,
                                content_type: ct,
                                bytes: bytes.len(),
                                fetch_us: start.elapsed().as_micros() as u64,
                                error: None,
                            },
                        );
                    }
                    Err(e) => {
                        return (
                            None,
                            script_err_log(
                                tab_id,
                                &final_url,
                                status,
                                e.to_string(),
                                start.elapsed().as_micros() as u64,
                            ),
                        );
                    }
                }
            }
            Err(e) => {
                return (
                    None,
                    script_err_log(
                        tab_id,
                        url,
                        500,
                        e.to_string(),
                        start.elapsed().as_micros() as u64,
                    ),
                );
            }
        }
    }

    (
        None,
        script_err_log(tab_id, url, 400, format!("Unsupported script URL: {url}"), 0),
    )
}

fn script_err_log(
    tab_id: u64,
    url: &str,
    status: u16,
    err: String,
    fetch_us: u64,
) -> NetworkLogEntry {
    NetworkLogEntry {
        seq: 0,
        tab_id,
        method: "GET".to_string(),
        url: url.to_string(),
        kind: "script".to_string(),
        status,
        content_type: String::new(),
        bytes: 0,
        fetch_us,
        error: Some(err),
    }
}

/// Executes a JS `fetch()` request against `twfwb://`, `file://`, or `http(s)://`,
/// enforcing `is_subresource_allowed` on the initial URL and all redirect hops.
pub fn execute_js_fetch(
    tab_id: u64,
    page_url: &str,
    req: &JsFetchRequest,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (JsFetchResponse, NetworkLogEntry) {
    let start = Instant::now();
    let method = req.method.trim().to_ascii_uppercase();
    let method_str = if method.is_empty() { "GET" } else { method.as_str() };
    if !matches!(
        method_str,
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
    ) {
        return fetch_failure(
            tab_id,
            method_str,
            &req.url,
            0,
            "Invalid Method",
            format!("Unsupported HTTP method for fetch: {method_str}"),
            start,
        );
    }

    let resolved = resolve_url(page_url, &req.url);
    if !is_subresource_allowed(page_url, &resolved) {
        return fetch_failure(
            tab_id,
            method_str,
            &resolved,
            0,
            "Blocked",
            format!("Blocked fetch from {page_url} to {resolved}"),
            start,
        );
    }

    if let Some(page) = resolved.strip_prefix("twfwb://") {
        let key = page.split(['#', '?']).next().unwrap_or(page).trim_end_matches('/');
        if method_str != "GET" && method_str != "HEAD" {
            return fetch_status_ok(
                tab_id,
                method_str,
                &resolved,
                405,
                "Method Not Allowed",
                vec![("content-type".to_string(), "text/plain; charset=utf-8".to_string())],
                String::new(),
                start,
            );
        }
        if let Some((body, mime)) = builtin_resource(key) {
            let text = if method_str == "HEAD" {
                String::new()
            } else {
                body
            };
            return fetch_status_ok(
                tab_id,
                method_str,
                &resolved,
                200,
                "OK",
                vec![("content-type".to_string(), mime.to_string())],
                text,
                start,
            );
        }
        return fetch_status_ok(
            tab_id,
            method_str,
            &resolved,
            404,
            "Not Found",
            vec![("content-type".to_string(), "text/plain; charset=utf-8".to_string())],
            String::new(),
            start,
        );
    }

    if let Some(file_part) = resolved.strip_prefix("file://") {
        match decode_file_path(file_part).and_then(|p| read_bounded_file(&p)) {
            Ok(bytes) => {
                let text = if method_str == "HEAD" {
                    String::new()
                } else {
                    decode_plain_bytes(&bytes, "")
                };
                return fetch_status_ok(
                    tab_id,
                    method_str,
                    &resolved,
                    200,
                    "OK",
                    vec![("content-type".to_string(), "text/plain; charset=utf-8".to_string())],
                    text,
                    start,
                );
            }
            Err(NetError::NotFound(_)) => {
                return fetch_status_ok(
                    tab_id,
                    method_str,
                    &resolved,
                    404,
                    "Not Found",
                    vec![],
                    String::new(),
                    start,
                );
            }
            Err(e) => {
                return fetch_failure(tab_id, method_str, &resolved, 0, "Error", e.to_string(), start);
            }
        }
    }

    if is_http_url(&resolved) {
        return execute_js_http(tab_id, method_str, &resolved, req, cookies, start);
    }

    fetch_failure(
        tab_id,
        method_str,
        &resolved,
        0,
        "Invalid URL",
        format!("Unsupported fetch URL: {resolved}"),
        start,
    )
}

fn execute_js_http(
    tab_id: u64,
    initial_method: &str,
    initial_url: &str,
    req_spec: &JsFetchRequest,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
    start: Instant,
) -> (JsFetchResponse, NetworkLogEntry) {
    let mut method = initial_method.to_string();
    let mut current_url = initial_url.to_string();
    let mut body_opt = req_spec.body.clone();

    for hop in 0..=MAX_JS_FETCH_REDIRECTS {
        let mut req = http_agent().request(&method, &current_url);
        for (k, v) in req_spec.headers.iter().take(MAX_JS_FETCH_HEADERS) {
            if has_ctrl(k) || has_ctrl(v) {
                continue;
            }
            let lower = k.trim().to_ascii_lowercase();
            if lower.is_empty()
                || matches!(
                    lower.as_str(),
                    "host" | "content-length" | "transfer-encoding" | "connection" | "cookie"
                )
            {
                continue;
            }
            req = req.set(k.trim(), v);
        }
        req = apply_cookie_header(req, &current_url, cookies);

        let call_res = match (method.as_str(), body_opt.as_deref()) {
            ("POST" | "PUT" | "PATCH", Some(b)) => req.send_string(b),
            _ => req.call(),
        };

        let response = match call_res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(t)) => {
                return fetch_failure(
                    tab_id,
                    &method,
                    &current_url,
                    0,
                    "NetworkError",
                    format!("{current_url}: {t}"),
                    start,
                );
            }
        };

        store_response_cookies(&current_url, &response, cookies);
        let status = response.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(location) = response.header("Location") {
                if hop == MAX_JS_FETCH_REDIRECTS {
                    return fetch_failure(
                        tab_id,
                        &method,
                        &current_url,
                        0,
                        "Too Many Redirects",
                        format!("Too many redirects at {current_url}"),
                        start,
                    );
                }
                let next_url = resolve_url(&current_url, location);
                if !is_http_url(&next_url) || !is_subresource_allowed(&current_url, &next_url) {
                    return fetch_failure(
                        tab_id,
                        &method,
                        &next_url,
                        0,
                        "Blocked",
                        format!("Blocked redirect from {current_url} to {next_url}"),
                        start,
                    );
                }
                if (status == 303 && method != "GET" && method != "HEAD")
                    || (matches!(status, 301 | 302) && method == "POST")
                {
                    method = "GET".to_string();
                    body_opt = None;
                }
                current_url = next_url;
                continue;
            }
        }

        let status_text = response.status_text().to_string();
        let ct = response.header("Content-Type").unwrap_or("").to_string();
        let mut resp_headers = Vec::new();
        for name in response.headers_names() {
            let lower = name.to_ascii_lowercase();
            for val in response.all(&name) {
                resp_headers.push((lower.clone(), val.to_string()));
            }
        }

        let body_text = if method == "HEAD" {
            String::new()
        } else {
            match read_bounded_http_body_limit(&current_url, response, "Fetch", MAX_BODY_BYTES) {
                Ok(bytes) => decode_plain_bytes(&bytes, &ct),
                Err(e) => {
                    return fetch_failure(
                        tab_id,
                        &method,
                        &current_url,
                        status,
                        &status_text,
                        e.to_string(),
                        start,
                    );
                }
            }
        };

        return fetch_status_ok(
            tab_id,
            &method,
            &current_url,
            status,
            &status_text,
            resp_headers,
            body_text,
            start,
        );
    }

    fetch_failure(
        tab_id,
        &method,
        &current_url,
        0,
        "Too Many Redirects",
        format!("Too many redirects at {current_url}"),
        start,
    )
}

#[allow(clippy::too_many_arguments)]
fn fetch_status_ok(
    tab_id: u64,
    method: &str,
    url: &str,
    status: u16,
    status_text: &str,
    headers: Vec<(String, String)>,
    body: String,
    start: Instant,
) -> (JsFetchResponse, NetworkLogEntry) {
    let ct = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let bytes = body.len();
    let fetch_us = start.elapsed().as_micros() as u64;
    let resp = JsFetchResponse {
        ok: (200..300).contains(&status),
        status,
        status_text: status_text.to_string(),
        url: url.to_string(),
        headers,
        body: Ok(body),
    };
    let log = NetworkLogEntry {
        seq: 0,
        tab_id,
        method: method.to_string(),
        url: url.to_string(),
        kind: "fetch".to_string(),
        status,
        content_type: ct,
        bytes,
        fetch_us,
        error: None,
    };
    (resp, log)
}

fn fetch_failure(
    tab_id: u64,
    method: &str,
    url: &str,
    status: u16,
    status_text: &str,
    err: String,
    start: Instant,
) -> (JsFetchResponse, NetworkLogEntry) {
    let fetch_us = start.elapsed().as_micros() as u64;
    let resp = JsFetchResponse {
        ok: false,
        status,
        status_text: status_text.to_string(),
        url: url.to_string(),
        headers: Vec::new(),
        body: Err(err.clone()),
    };
    let log = NetworkLogEntry {
        seq: 0,
        tab_id,
        method: method.to_string(),
        url: url.to_string(),
        kind: "fetch".to_string(),
        status,
        content_type: String::new(),
        bytes: 0,
        fetch_us,
        error: Some(err),
    };
    (resp, log)
}

fn has_ctrl(s: &str) -> bool {
    s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}
