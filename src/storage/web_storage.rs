use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::{escape_tsv, unescape_tsv, write_atomic_tsv, MAX_STORAGE_FILE_BYTES};

/// Maximum keys stored per origin in Web Storage (`localStorage` / `sessionStorage`).
pub const MAX_WEB_STORAGE_KEYS_PER_ORIGIN: usize = 512;

/// Computes the canonical origin string (`scheme://host[:port]`, `uranium://...`, or `file://local`).
pub fn origin_for_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return "uranium://welcome".to_string();
    }
    if let Some((scheme, rest)) = split_ascii_scheme(trimmed, &["http://", "https://"]) {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        if !host_port.is_empty() && !has_ctrl(host_port) {
            return format!("{scheme}{}", host_port.to_ascii_lowercase());
        }
    }
    if let Some((_, rest)) = split_ascii_scheme(trimmed, &["uranium://"]) {
        let page = rest.split(['/', '?', '#']).next().unwrap_or("welcome");
        let clean = page.trim().to_ascii_lowercase();
        return if clean.is_empty() || has_ctrl(&clean) {
            "uranium://welcome".to_string()
        } else {
            format!("uranium://{clean}")
        };
    }
    if split_ascii_scheme(trimmed, &["file://"]).is_some() {
        return "file://local".to_string();
    }
    "opaque://null".to_string()
}

/// Origin-scoped key-value store backing persistent `localStorage` and session maps.
#[derive(Debug, Clone, Default)]
pub struct WebStorageStore {
    path: Option<PathBuf>,
    origins: BTreeMap<String, BTreeMap<String, String>>,
}

impl WebStorageStore {
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn open_path(path: PathBuf) -> Self {
        let origins = load_web_storage(&path);
        Self {
            path: Some(path),
            origins,
        }
    }

    pub fn get(&self, origin_or_url: &str, key: &str) -> Option<&str> {
        let origin = normalize_origin_arg(origin_or_url);
        self.origins
            .get(&origin)
            .and_then(|map| map.get(key))
            .map(String::as_str)
    }

    pub fn set(&mut self, origin_or_url: &str, key: &str, value: &str) -> bool {
        if key.is_empty() || has_ctrl(key) || value.bytes().any(|b| b == 0) {
            return false;
        }
        let origin = normalize_origin_arg(origin_or_url);
        if origin.is_empty() || has_ctrl(&origin) {
            return false;
        }
        let map = self.origins.entry(origin).or_default();
        if !map.contains_key(key) && map.len() >= MAX_WEB_STORAGE_KEYS_PER_ORIGIN {
            return false;
        }
        map.insert(key.to_string(), value.to_string());
        self.save();
        true
    }

    pub fn remove(&mut self, origin_or_url: &str, key: &str) -> bool {
        let origin = normalize_origin_arg(origin_or_url);
        let removed = if let Some(map) = self.origins.get_mut(&origin) {
            let ex = map.remove(key).is_some();
            if map.is_empty() {
                self.origins.remove(&origin);
            }
            ex
        } else {
            false
        };
        if removed {
            self.save();
        }
        removed
    }

    pub fn clear_origin(&mut self, origin_or_url: &str) {
        let origin = normalize_origin_arg(origin_or_url);
        if self.origins.remove(&origin).is_some() {
            self.save();
        }
    }

    /// Replaces all keys for `origin_or_url` in memory and performs at most one atomic disk save.
    pub fn replace_origin(
        &mut self,
        origin_or_url: &str,
        entries: impl IntoIterator<Item = (String, String)>,
    ) {
        let origin = normalize_origin_arg(origin_or_url);
        if origin.is_empty() || has_ctrl(&origin) {
            return;
        }
        let mut next = BTreeMap::new();
        for (k, v) in entries {
            if k.is_empty() || has_ctrl(&k) || v.bytes().any(|b| b == 0) {
                continue;
            }
            if !next.contains_key(&k) && next.len() >= MAX_WEB_STORAGE_KEYS_PER_ORIGIN {
                break;
            }
            next.insert(k, v);
        }
        let changed = if next.is_empty() {
            self.origins.remove(&origin).is_some()
        } else {
            let differs = self.origins.get(&origin) != Some(&next);
            if differs {
                self.origins.insert(origin, next);
            }
            differs
        };
        if changed {
            self.save();
        }
    }

    pub fn clear_all(&mut self) {
        if !self.origins.is_empty() {
            self.origins.clear();
            self.save();
        }
    }

    pub fn entries_for_origin(&self, origin_or_url: &str) -> Vec<(String, String)> {
        let origin = normalize_origin_arg(origin_or_url);
        self.origins
            .get(&origin)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default()
    }

    pub fn all_entries(&self) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for (origin, map) in &self.origins {
            for (k, v) in map {
                out.push((origin.clone(), k.clone(), v.clone()));
            }
        }
        out
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let mut buf = String::new();
        for (origin, map) in &self.origins {
            for (key, val) in map {
                buf.push_str(&escape_tsv(origin));
                buf.push('\t');
                buf.push_str(&escape_tsv(key));
                buf.push('\t');
                buf.push_str(&escape_tsv(val));
                buf.push('\n');
            }
        }
        write_atomic_tsv(path, &buf);
    }
}

fn load_web_storage(path: &Path) -> BTreeMap<String, BTreeMap<String, String>> {
    let Ok(file) = File::open(path) else {
        return BTreeMap::new();
    };
    let mut raw = Vec::new();
    if file
        .take(MAX_STORAGE_FILE_BYTES)
        .read_to_end(&mut raw)
        .is_err()
    {
        return BTreeMap::new();
    }
    let text = String::from_utf8_lossy(&raw);
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for line in text.lines() {
        let mut cols = line.splitn(3, '\t');
        let (Some(o_esc), Some(k_esc), Some(v_esc)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let origin = unescape_tsv(o_esc);
        let key = unescape_tsv(k_esc);
        let val = unescape_tsv(v_esc);
        if origin.is_empty()
            || key.is_empty()
            || has_ctrl(&origin)
            || has_ctrl(&key)
            || val.bytes().any(|b| b == 0)
        {
            continue;
        }
        let map = out.entry(origin).or_default();
        if map.len() < MAX_WEB_STORAGE_KEYS_PER_ORIGIN || map.contains_key(&key) {
            map.insert(key, val);
        }
    }
    out
}

fn normalize_origin_arg(origin_or_url: &str) -> String {
    let trimmed = origin_or_url.trim();
    if trimmed.contains("://") {
        origin_for_url(trimmed)
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn split_ascii_scheme<'a>(s: &'a str, schemes: &[&'static str]) -> Option<(&'static str, &'a str)> {
    let bytes = s.as_bytes();
    for &sch in schemes {
        let plen = sch.len();
        if bytes.len() >= plen && bytes[..plen].eq_ignore_ascii_case(sch.as_bytes()) {
            return Some((sch, &s[plen..]));
        }
    }
    None
}

fn has_ctrl(s: &str) -> bool {
    s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}
