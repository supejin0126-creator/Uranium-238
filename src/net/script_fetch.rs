use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use crate::storage::CookieJar;

use super::builtin::builtin_resource;
use super::data_svg::decode_data_uri;
use super::encoding::decode_plain_bytes;
use super::fetch::{is_http_url, read_bounded_file, read_bounded_http_body_limit, HttpMethod};
use super::http_client::{execute_http_request, ACCEPT_ANY};
use super::url::{decode_file_path, is_subresource_allowed, resolve_url};
use super::NetworkLogEntry;

const MAX_SCRIPTS: usize = 16;
const MAX_SCRIPT_BYTES: usize = 1_048_576;

/// Fetch external `<script src="...">` resources in parallel while enforcing `is_subresource_allowed`.
pub fn fetch_external_scripts_logged(
    tab_id: u64,
    page_url: &str,
    srcs: &[String],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (HashMap<String, String>, Vec<NetworkLogEntry>) {
    fetch_external_scripts_with_base_logged(tab_id, page_url, page_url, srcs, cookies)
}

/// Cookie-aware external script fetch resolving relative `<script src>` URLs against `base_url`.
pub fn fetch_external_scripts_with_base_logged(
    tab_id: u64,
    page_url: &str,
    base_url: &str,
    srcs: &[String],
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (HashMap<String, String>, Vec<NetworkLogEntry>) {
    let mut allowed: Vec<(String, String)> = Vec::new();
    let mut blocked_logs: Vec<NetworkLogEntry> = Vec::new();

    for raw_src in srcs.iter().take(MAX_SCRIPTS) {
        let resolved = resolve_url(base_url, raw_src);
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
        let (body_opt, log) = fetch_script_text_logged(tab_id, page_url, resolved, cookies);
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
                    let (body_opt, log) =
                        fetch_script_text_logged(tab_id, page_url, resolved, cookies);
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
    page_url: &str,
    url: &str,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> (Option<String>, NetworkLogEntry) {
    let start = Instant::now();
    if url
        .as_bytes()
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"data:"))
    {
        return match decode_data_uri(url) {
            Ok((ct, bytes)) if bytes.len() <= MAX_SCRIPT_BYTES => {
                let text = decode_plain_bytes(&bytes, &ct);
                (
                    Some(text),
                    NetworkLogEntry {
                        seq: 0,
                        tab_id,
                        method: "GET".to_string(),
                        url: url.to_string(),
                        kind: "script".to_string(),
                        status: 200,
                        content_type: ct,
                        bytes: bytes.len(),
                        fetch_us: start.elapsed().as_micros() as u64,
                        error: None,
                    },
                )
            }
            Ok(_) => (
                None,
                script_err_log(
                    tab_id,
                    url,
                    500,
                    format!("Script {url} exceeded {MAX_SCRIPT_BYTES} bytes"),
                    start.elapsed().as_micros() as u64,
                ),
            ),
            Err(e) => (
                None,
                script_err_log(
                    tab_id,
                    url,
                    400,
                    e.to_string(),
                    start.elapsed().as_micros() as u64,
                ),
            ),
        };
    }
    if let Some(page) = url.strip_prefix("uranium://") {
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
        match execute_http_request(
            HttpMethod::Get,
            url,
            None,
            cookies,
            true,
            ACCEPT_ANY,
            Some(page_url),
            false,
        ) {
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
