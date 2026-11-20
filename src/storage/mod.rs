mod cookies;
mod html;
#[cfg(test)]
mod tests;

pub use cookies::{Cookie, CookieJar, MAX_COOKIES};

use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) const MAX_STORAGE_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_HISTORY_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub url: String,
    pub title: String,
    pub added_epoch_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visited_epoch_s: u64,
}

/// Persistent storage for browser bookmarks, browsing history, and cookies.
#[derive(Debug, Clone)]
pub struct BrowserStorage {
    dir: Option<PathBuf>,
    pub(super) bookmarks: Vec<BookmarkEntry>,
    pub(super) history: Vec<HistoryEntry>,
    cookies: Arc<Mutex<CookieJar>>,
}

impl BrowserStorage {
    /// Default persistent directory (`%LOCALAPPDATA%\tWFWB` on Windows).
    pub fn default_dir() -> PathBuf {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("tWFWB");
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(".local").join("share").join("twfwb");
        }
        env::temp_dir().join("tWFWB")
    }

    /// Open persistent storage in the default application data directory.
    pub fn open_default() -> Self {
        Self::open_in(Self::default_dir())
    }

    /// Open persistent storage backed by a specific directory (useful for tests).
    pub fn open_in(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&dir);
        let bookmarks = load_records(&dir.join("bookmarks.tsv"))
            .into_iter()
            .map(|(ts, url, title)| BookmarkEntry {
                url,
                title,
                added_epoch_s: ts,
            })
            .collect();
        let mut history: Vec<HistoryEntry> = load_records(&dir.join("history.tsv"))
            .into_iter()
            .map(|(ts, url, title)| HistoryEntry {
                url,
                title,
                visited_epoch_s: ts,
            })
            .collect();
        if history.len() > MAX_HISTORY_ENTRIES {
            let drain = history.len() - MAX_HISTORY_ENTRIES;
            history.drain(0..drain);
        }
        let cookies = CookieJar::open_path(dir.join("cookies.tsv"));
        Self {
            dir: Some(dir),
            bookmarks,
            history,
            cookies: Arc::new(Mutex::new(cookies)),
        }
    }

    /// Ephemeral in-memory storage (used when tests construct shells without touching `%LOCALAPPDATA%`).
    pub fn in_memory() -> Self {
        Self {
            dir: None,
            bookmarks: Vec::new(),
            history: Vec::new(),
            cookies: Arc::new(Mutex::new(CookieJar::in_memory())),
        }
    }

    pub fn cookies(&self) -> Arc<Mutex<CookieJar>> {
        Arc::clone(&self.cookies)
    }

    pub fn cookie_snapshot(&self) -> Vec<Cookie> {
        self.cookies
            .lock()
            .map(|mut jar| jar.snapshot())
            .unwrap_or_default()
    }

    pub fn clear_cookies(&self) {
        if let Ok(mut jar) = self.cookies.lock() {
            jar.clear();
        }
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    pub fn bookmarks(&self) -> &[BookmarkEntry] {
        &self.bookmarks
    }

    pub fn history(&self) -> &[HistoryEntry] {
        &self.history
    }

    /// Toggle a bookmark for `url`. Returns `true` if now bookmarked, `false` if removed.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(pos) = self.bookmarks.iter().position(|b| b.url == trimmed) {
            self.bookmarks.remove(pos);
            self.save_bookmarks();
            false
        } else {
            self.add_bookmark(trimmed, title);
            true
        }
    }

    pub fn add_bookmark(&mut self, url: &str, title: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        let clean_title = if title.trim().is_empty() {
            trimmed.to_string()
        } else {
            title.trim().to_string()
        };
        if let Some(existing) = self.bookmarks.iter_mut().find(|b| b.url == trimmed) {
            existing.title = clean_title;
        } else {
            self.bookmarks.push(BookmarkEntry {
                url: trimmed.to_string(),
                title: clean_title,
                added_epoch_s: now_epoch_secs(),
            });
        }
        self.save_bookmarks();
    }

    pub fn remove_bookmark(&mut self, url: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.url != url);
        if self.bookmarks.len() != before {
            self.save_bookmarks();
            true
        } else {
            false
        }
    }

    pub fn record_visit(&mut self, url: &str, title: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        let clean_title = if title.trim().is_empty() {
            trimmed.to_string()
        } else {
            title.trim().to_string()
        };
        if let Some(last) = self.history.last_mut() {
            if last.url == trimmed {
                last.title = clean_title;
                last.visited_epoch_s = now_epoch_secs();
                self.save_history();
                return;
            }
        }
        self.history.push(HistoryEntry {
            url: trimmed.to_string(),
            title: clean_title,
            visited_epoch_s: now_epoch_secs(),
        });
        if self.history.len() > MAX_HISTORY_ENTRIES {
            let drain = self.history.len() - MAX_HISTORY_ENTRIES;
            self.history.drain(0..drain);
        }
        self.save_history();
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.save_history();
    }

    fn save_bookmarks(&self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let rows = self
            .bookmarks
            .iter()
            .map(|b| (b.added_epoch_s, b.url.as_str(), b.title.as_str()));
        save_records(&dir.join("bookmarks.tsv"), rows);
    }

    fn save_history(&self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let rows = self
            .history
            .iter()
            .map(|h| (h.visited_epoch_s, h.url.as_str(), h.title.as_str()));
        save_records(&dir.join("history.tsv"), rows);
    }
}

impl Default for BrowserStorage {
    fn default() -> Self {
        Self::open_default()
    }
}

pub(super) fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_records(path: &Path) -> Vec<(u64, String, String)> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut raw = Vec::new();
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
        let mut parts = line.splitn(3, '\t');
        let Some(ts_str) = parts.next() else {
            continue;
        };
        let Some(url_esc) = parts.next() else {
            continue;
        };
        let Some(title_esc) = parts.next() else {
            continue;
        };
        let Ok(ts) = ts_str.parse::<u64>() else {
            continue;
        };
        let url = unescape_tsv(url_esc);
        let title = unescape_tsv(title_esc);
        if !url.is_empty() {
            out.push((ts, url, title));
        }
    }
    out
}

fn save_records<'a>(path: &Path, rows: impl Iterator<Item = (u64, &'a str, &'a str)>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut buf = String::new();
    for (ts, url, title) in rows {
        buf.push_str(&ts.to_string());
        buf.push('\t');
        buf.push_str(&escape_tsv(url));
        buf.push('\t');
        buf.push_str(&escape_tsv(title));
        buf.push('\n');
    }
    let tmp = path.with_extension("tsv.tmp");
    if fs::write(&tmp, buf.as_bytes()).is_ok() {
        let _ = fs::remove_file(path);
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::write(path, buf.as_bytes());
            let _ = fs::remove_file(&tmp);
        }
    }
}

pub(super) fn escape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn unescape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}
