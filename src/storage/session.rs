use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use super::{escape_tsv, unescape_tsv, BrowserStorage, MAX_STORAGE_FILE_BYTES};

const SESSION_FILE: &str = "session.tsv";
const MAX_SESSION_TABS: usize = 32;

/// Serialized state for one open browser tab saved across restarts.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionTabEntry {
    pub url: String,
    pub scroll_y: f32,
}

/// Snapshot of the browser window's open tabs and active tab index.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSnapshot {
    pub active_tab: usize,
    pub tabs: Vec<SessionTabEntry>,
}

impl BrowserStorage {
    /// Persists open tabs, scroll offsets, and active tab index to `session.tsv` (and memory cache).
    pub fn save_session(&mut self, active_tab: usize, tabs: &[SessionTabEntry]) {
        let mut clean = Vec::new();
        for t in tabs.iter().take(MAX_SESSION_TABS) {
            let trimmed = t.url.trim();
            if trimmed.is_empty()
                || trimmed.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
                || !is_restorable_scheme(trimmed)
            {
                continue;
            }
            let scroll = if t.scroll_y.is_finite() && t.scroll_y > 0.0 {
                t.scroll_y
            } else {
                0.0
            };
            clean.push(SessionTabEntry {
                url: trimmed.to_string(),
                scroll_y: scroll,
            });
        }
        if clean.is_empty() {
            return;
        }
        let clamped_active = active_tab.min(clean.len() - 1);
        let snap = SessionSnapshot {
            active_tab: clamped_active,
            tabs: clean,
        };
        self.last_session = Some(snap.clone());
        if let Some(dir) = &self.dir {
            save_session_file(&dir.join(SESSION_FILE), &snap);
        }
    }

    /// Loads the last saved browser session from `session.tsv` (or in-memory cache).
    pub fn load_session(&self) -> Option<SessionSnapshot> {
        if let Some(dir) = &self.dir {
            if let Some(disk) = load_session_file(&dir.join(SESSION_FILE)) {
                return Some(disk);
            }
        }
        self.last_session.clone()
    }

    /// Removes any saved browser session snapshot from memory and disk.
    pub fn clear_session(&mut self) {
        self.last_session = None;
        if let Some(dir) = &self.dir {
            let _ = fs::remove_file(dir.join(SESSION_FILE));
        }
    }
}

pub(super) fn load_session_file(path: &Path) -> Option<SessionSnapshot> {
    let file = File::open(path).ok()?;
    let mut raw = Vec::new();
    if file
        .take(MAX_STORAGE_FILE_BYTES)
        .read_to_end(&mut raw)
        .is_err()
    {
        return None;
    }
    let text = String::from_utf8_lossy(&raw);
    let mut active_tab = 0usize;
    let mut tabs = Vec::new();
    for line in text.lines() {
        if let Some(idx_str) = line.strip_prefix("active\t") {
            if let Ok(idx) = idx_str.trim().parse::<usize>() {
                active_tab = idx;
            }
        } else if let Some(rest) = line.strip_prefix("tab\t") {
            let Some((scroll_str, url_esc)) = rest.split_once('\t') else {
                continue;
            };
            let url = unescape_tsv(url_esc.trim());
            if url.is_empty() || !is_restorable_scheme(&url) {
                continue;
            }
            let scroll_y = scroll_str
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0);
            if tabs.len() < MAX_SESSION_TABS {
                tabs.push(SessionTabEntry { url, scroll_y });
            }
        }
    }
    if tabs.is_empty() {
        return None;
    }
    Some(SessionSnapshot {
        active_tab: active_tab.min(tabs.len() - 1),
        tabs,
    })
}

fn save_session_file(path: &Path, snap: &SessionSnapshot) {
    let mut buf = format!("active\t{}\n", snap.active_tab);
    for tab in &snap.tabs {
        buf.push_str(&format!("tab\t{:.2}\t{}\n", tab.scroll_y, escape_tsv(&tab.url)));
    }
    super::write_atomic_tsv(path, &buf);
}

fn is_restorable_scheme(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("uranium://")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
}
