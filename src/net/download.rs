use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::storage::{
    sanitize_download_filename, unique_download_path, CookieJar, DownloadEntry, DownloadStatus,
    MAX_DOWNLOAD_BYTES,
};

use super::fetch::{
    fetch_bytes_with_cookies, fetch_url_with_cookies, is_http_url, read_bounded_http_body_limit,
    read_http_html_response, HttpMethod,
};
use super::http_client::{execute_http_request, ACCEPT_DOCUMENT};
use super::url::normalize_url;
use super::{FetchResponse, NetError};

/// Raw file bytes downloaded for storage onto disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFetchResult {
    pub url: String,
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub fetch_us: u64,
}

/// Outcome of navigating to a URL: either a renderable page or a file download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchOutcome {
    Page(FetchResponse),
    Download(DownloadFetchResult),
}

/// Returns true when response headers advertise an attachment or binary download MIME type.
pub fn looks_like_download(content_type: &str, content_disposition: Option<&str>) -> bool {
    if let Some(cd) = content_disposition {
        if cd.to_ascii_lowercase().contains("attachment") {
            return true;
        }
    }
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "application/octet-stream"
            | "application/zip"
            | "application/x-zip-compressed"
            | "application/pdf"
            | "application/gzip"
            | "application/x-gzip"
            | "application/x-tar"
            | "application/x-7z-compressed"
            | "application/x-rar-compressed"
    ) || mime.starts_with("application/vnd.")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
}

/// Fetches a URL for navigation, automatically branching into a download when headers or `force_download` indicate one.
pub fn fetch_navigation_with_cookies(
    raw_url: &str,
    force_download: bool,
    override_filename: Option<&str>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> Result<FetchOutcome, NetError> {
    let start = Instant::now();
    let url = normalize_url(raw_url);

    if is_http_url(&url) {
        let (final_url, response) = execute_http_request(
            HttpMethod::Get,
            &url,
            None,
            cookies,
            false,
            ACCEPT_DOCUMENT,
            None,
            !force_download,
        )?;
        let status = response.status();
        let content_type = response
            .header("Content-Type")
            .unwrap_or("text/html; charset=utf-8")
            .to_string();
        let content_disp = response.header("Content-Disposition").map(str::to_string);
        if force_download || (status < 400 && looks_like_download(&content_type, content_disp.as_deref())) {
            let buf = read_bounded_http_body_limit(
                &final_url,
                response,
                "Download",
                MAX_DOWNLOAD_BYTES,
            )?;
            let filename = sanitize_download_filename(
                &final_url,
                content_disp.as_deref(),
                override_filename,
            );
            return Ok(FetchOutcome::Download(DownloadFetchResult {
                url: final_url,
                filename,
                content_type,
                bytes: buf,
                fetch_us: start.elapsed().as_micros() as u64,
            }));
        }
        let page = read_http_html_response(&final_url, response, start)?;
        return Ok(FetchOutcome::Page(page));
    }

    if force_download {
        let res = fetch_bytes_with_cookies(&url, cookies)?;
        let filename = sanitize_download_filename(&res.url, None, override_filename);
        return Ok(FetchOutcome::Download(DownloadFetchResult {
            url: res.url,
            filename,
            content_type: res.content_type,
            bytes: res.bytes,
            fetch_us: res.fetch_us,
        }));
    }

    Ok(FetchOutcome::Page(fetch_url_with_cookies(&url, cookies)?))
}

/// Writes an already-fetched `DownloadFetchResult` safely into `dest_dir`.
pub fn save_download_to_dir(
    dl: &DownloadFetchResult,
    dest_dir: &Path,
    download_id: u64,
) -> DownloadEntry {
    let epoch_s = now_epoch_secs();
    let target = unique_download_path(dest_dir, &dl.filename);
    match fs::write(&target, &dl.bytes) {
        Ok(()) => DownloadEntry {
            id: download_id,
            url: dl.url.clone(),
            filename: dl.filename.clone(),
            saved_path: target.display().to_string(),
            bytes: dl.bytes.len(),
            mime: dl.content_type.clone(),
            status: DownloadStatus::Completed,
            epoch_s,
            error: None,
        },
        Err(e) => DownloadEntry {
            id: download_id,
            url: dl.url.clone(),
            filename: dl.filename.clone(),
            saved_path: String::new(),
            bytes: 0,
            mime: dl.content_type.clone(),
            status: DownloadStatus::Failed,
            epoch_s,
            error: Some(format!("Disk write error: {e}")),
        },
    }
}

/// Synchronous end-to-end download helper into `dest_dir` (for CLI/tests or sync fallback).
pub fn download_url_to_dir(
    raw_url: &str,
    dest_dir: &Path,
    download_id: u64,
    override_filename: Option<&str>,
    cookies: Option<&Arc<Mutex<CookieJar>>>,
) -> DownloadEntry {
    match fetch_navigation_with_cookies(raw_url, true, override_filename, cookies) {
        Ok(FetchOutcome::Download(dl)) => save_download_to_dir(&dl, dest_dir, download_id),
        Ok(FetchOutcome::Page(p)) => {
            let dl = DownloadFetchResult {
                url: p.url.clone(),
                filename: sanitize_download_filename(&p.url, None, override_filename),
                content_type: p.content_type,
                bytes: p.html.into_bytes(),
                fetch_us: p.fetch_us,
            };
            save_download_to_dir(&dl, dest_dir, download_id)
        }
        Err(err) => DownloadEntry {
            id: download_id,
            url: normalize_url(raw_url),
            filename: sanitize_download_filename(raw_url, None, override_filename),
            saved_path: String::new(),
            bytes: 0,
            mime: String::new(),
            status: DownloadStatus::Failed,
            epoch_s: now_epoch_secs(),
            error: Some(err.to_string()),
        },
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
