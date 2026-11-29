use std::fs;
use std::path::{Path, PathBuf};

use crate::net::escape_html;

use super::{
    escape_tsv, now_epoch_secs, unescape_tsv, write_atomic_tsv, BrowserStorage,
    MAX_STORAGE_FILE_BYTES,
};

/// Maximum downloaded file size accepted into disk/memory (32 MiB).
pub const MAX_DOWNLOAD_BYTES: usize = 32 * 1024 * 1024;
const MAX_DOWNLOAD_RECORDS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    Completed,
    Failed,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "Completed",
            Self::Failed => "Failed",
        }
    }

    fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("Failed") {
            Self::Failed
        } else {
            Self::Completed
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadEntry {
    pub id: u64,
    pub url: String,
    pub filename: String,
    pub saved_path: String,
    pub bytes: usize,
    pub mime: String,
    pub status: DownloadStatus,
    pub epoch_s: u64,
    pub error: Option<String>,
}

/// Extracts and sanitizes a safe local filename from `Content-Disposition` or `raw_url`.
pub fn sanitize_download_filename(
    raw_url: &str,
    content_disposition: Option<&str>,
    override_name: Option<&str>,
) -> String {
    let raw_candidate = override_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| content_disposition.and_then(parse_cd_filename))
        .unwrap_or_else(|| extract_url_filename(raw_url));

    let clean_leaf = raw_candidate
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&raw_candidate);
    let mut sanitized = String::with_capacity(clean_leaf.len());
    for ch in clean_leaf.chars() {
        let forbidden = ch.is_control()
            || matches!(
                ch,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            );
        sanitized.push(if forbidden { '_' } else { ch });
    }
    let trimmed = sanitized.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let safe: String = if trimmed.is_empty() || trimmed == ".." || trimmed == "." {
        "download.bin".to_string()
    } else {
        trimmed.chars().take(120).collect()
    };
    if is_windows_reserved_device_name(&safe) {
        format!("_{safe}")
    } else {
        safe
    }
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim();
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Chooses a non-colliding file path inside `dir` (appending ` (1)`, ` (2)`, etc. when needed).
pub fn unique_download_path(dir: &Path, filename: &str) -> PathBuf {
    let _ = fs::create_dir_all(dir);
    let base_path = dir.join(filename);
    if !base_path.exists() {
        return base_path;
    }
    let path_obj = Path::new(filename);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    let ext = path_obj.extension().and_then(|s| s.to_str());

    for n in 1..10_000 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let cand = dir.join(candidate_name);
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem}_{}", now_epoch_secs()))
}

fn parse_cd_filename(header: &str) -> Option<String> {
    for part in header.split(';').skip(1) {
        let trimmed = part.trim();
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("filename*") {
            let after_charset = val.split("''").nth(1).unwrap_or(val);
            let unquoted = after_charset.trim_matches(|c| c == '"' || c == '\'');
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        } else if key.eq_ignore_ascii_case("filename") {
            let unquoted = val.trim_matches(|c| c == '"' || c == '\'');
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        }
    }
    None
}

fn extract_url_filename(url: &str) -> String {
    let no_frag = url.split(['?', '#']).next().unwrap_or(url);
    let trimmed = no_frag.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && !s.ends_with(':'))
        .unwrap_or("download.bin")
        .to_string()
}

pub(super) fn load_downloads(path: &Path) -> Vec<DownloadEntry> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    use std::io::Read as _;
    if file
        .take(MAX_STORAGE_FILE_BYTES)
        .read_to_end(&mut raw)
        .is_err()
    {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&raw);
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cols = line.splitn(8, '\t');
        let (
            Some(id_s),
            Some(ts_s),
            Some(bytes_s),
            Some(status_s),
            Some(fname),
            Some(url),
            Some(saved),
            Some(err_s),
        ) = (
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
        )
        else {
            continue;
        };
        let (Ok(id), Ok(epoch_s), Ok(bytes)) =
            (id_s.parse::<u64>(), ts_s.parse::<u64>(), bytes_s.parse::<usize>())
        else {
            continue;
        };
        let err = unescape_tsv(err_s);
        out.push(DownloadEntry {
            id,
            url: unescape_tsv(url),
            filename: unescape_tsv(fname),
            saved_path: unescape_tsv(saved),
            bytes,
            mime: "application/octet-stream".to_string(),
            status: DownloadStatus::from_str(status_s),
            epoch_s,
            error: (!err.is_empty()).then_some(err),
        });
    }
    out
}

pub(super) fn save_downloads(path: &Path, entries: &[DownloadEntry]) {
    let mut buf = String::new();
    for d in entries.iter().take(MAX_DOWNLOAD_RECORDS) {
        buf.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            d.id,
            d.epoch_s,
            d.bytes,
            d.status.as_str(),
            escape_tsv(&d.filename),
            escape_tsv(&d.url),
            escape_tsv(&d.saved_path),
            escape_tsv(d.error.as_deref().unwrap_or("")),
        ));
    }
    write_atomic_tsv(path, &buf);
}

impl BrowserStorage {
    pub fn render_downloads_html(&self) -> String {
        let mut rows = String::new();
        if self.downloads.is_empty() {
            rows.push_str(
                r#"<tr><td colspan="5">다운로드 기록이 없습니다 (No downloads yet).</td></tr>"#,
            );
        } else {
            for d in self.downloads.iter().rev() {
                let status_txt = if let Some(err) = &d.error {
                    format!("Failed ({})", escape_html(err))
                } else {
                    d.status.as_str().to_string()
                };
                rows.push_str(&format!(
                    "<tr><td>{}</td><td>{} B</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
                    escape_html(&d.filename),
                    d.bytes,
                    status_txt,
                    escape_html(&d.saved_path),
                    escape_html(&d.url),
                ));
            }
        }
        format!(
            r#"<!DOCTYPE html><html><head><title>Uranium-238 Downloads</title>
<style>:root {{ --bg: #0b1120; --surface: #111c33; --border: #334155; --accent: #38bdf8; }}
body {{ background: var(--bg); color: #e2e8f0; margin: 0; padding: 28px; font-size: 13px; }}
.header {{ background: var(--surface); border: 1px solid var(--accent); border-radius: 10px; padding: 18px; margin-bottom: 16px; }}
h1 {{ color: var(--accent); font-size: 22px; margin: 0 0 8px 0; }}
.nav {{ display: flex; gap: 10px; margin-top: 10px; }}
.nav a {{ color: #fff; background: #1e293b; border: 1px solid var(--border); padding: 6px 12px; border-radius: 6px; font-weight: bold; }}
table {{ width: 100%; background: var(--surface); border: 1px solid var(--border); border-radius: 8px; }}
th {{ background: #1e293b; color: #f8fafc; padding: 9px 10px; }}
td {{ padding: 8px 10px; border-top: 1px solid #1e293b; color: #cbd5e1; }}</style></head>
<body><div class="header"><h1>다운로드 관리자 (Downloads — {})</h1>
<p>Ctrl+J 로 언제든 다운로드 목록을 열 수 있습니다.</p>
<div class="nav"><a href="uranium://welcome">Home</a><a href="uranium://bookmarks">Bookmarks</a><a href="uranium://history">History</a></div></div>
<table><thead><tr><th>파일명 (File)</th><th>크기 (Size)</th><th>상태 (Status)</th><th>저장 경로 (Saved Path)</th><th>원본 URL</th></tr></thead>
<tbody>{rows}</tbody></table></body></html>"#,
            self.downloads.len()
        )
    }
}
