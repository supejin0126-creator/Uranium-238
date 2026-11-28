use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::MAX_BODY_BYTES;

pub const DEFAULT_HTTP_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_HTTP_CACHE_MAX_ENTRIES: usize = 512;
pub const MAX_CACHEABLE_ENTRY_BYTES: usize = MAX_BODY_BYTES;

static SHARED_HTTP_CACHE: OnceLock<HttpCache> = OnceLock::new();

pub fn shared_http_cache() -> &'static HttpCache {
    SHARED_HTTP_CACHE.get_or_init(HttpCache::new)
}
pub fn http_cache_stats() -> CacheStats { shared_http_cache().stats() }
pub fn clear_http_cache() { shared_http_cache().clear(); }
pub fn invalidate_http_cache_for_reload(url: &str) { shared_http_cache().invalidate_for_reload(url); }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub from_cache: bool,
    pub revalidated: bool,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        let target = name.to_ascii_lowercase();
        self.headers.iter().find(|(k, _)| *k == target).map(|(_, v)| v.as_str())
    }

    pub(super) fn to_ureq_response(&self) -> Option<ureq::Response> {
        let body_str = std::str::from_utf8(&self.body).ok()?;
        let reason = if self.status_text.trim().is_empty() || has_ctrl(&self.status_text) {
            "OK"
        } else {
            self.status_text.trim()
        };
        let mut raw = format!("HTTP/1.1 {} {}\r\n", self.status, reason);
        for (name, val) in &self.headers {
            if !is_hop_or_framing_header(name) && !has_ctrl(name) && !has_ctrl(val) {
                raw.push_str(&format!("{name}: {val}\r\n"));
            }
        }
        raw.push_str("\r\n");
        raw.push_str(body_str);
        raw.parse::<ureq::Response>().ok()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub revalidations: u64,
    pub misses: u64,
    pub stores: u64,
    pub evictions: u64,
    pub entries: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheControl {
    pub no_store: bool,
    pub no_cache: bool,
    pub must_revalidate: bool,
    pub is_private: bool,
    pub is_public: bool,
    pub max_age: Option<u64>,
}

impl CacheControl {
    pub fn parse(values: &[&str]) -> Self {
        let mut cc = Self::default();
        for raw in values {
            for token in split_cache_control_tokens(raw) {
                let (name, val) = match token.split_once('=') {
                    Some((k, v)) => (k.trim(), Some(unquote(v.trim()))),
                    None => (token.trim(), None),
                };
                if name.eq_ignore_ascii_case("no-store") { cc.no_store = true; }
                else if name.eq_ignore_ascii_case("no-cache") { cc.no_cache = true; }
                else if name.eq_ignore_ascii_case("must-revalidate") { cc.must_revalidate = true; }
                else if name.eq_ignore_ascii_case("private") { cc.is_private = true; }
                else if name.eq_ignore_ascii_case("public") { cc.is_public = true; }
                else if name.eq_ignore_ascii_case("max-age") {
                    cc.max_age = Some(val.and_then(|v| v.parse::<i64>().ok()).map(|n| n.max(0) as u64).unwrap_or(0));
                }
            }
        }
        cc
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheLookup {
    Miss,
    Fresh(HttpResponse),
    Revalidate { etag: Option<String>, last_modified: Option<String>, has_utf8_body: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    url: String,
    cookie_fingerprint: u64,
}

#[derive(Debug, Clone)]
struct CachedEntry {
    url: String,
    status_text: String,
    content_type: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    cc: CacheControl,
    etag: Option<String>,
    last_modified: Option<String>,
    initial_age: Duration,
    effective_max_age_secs: Option<u64>,
    stored_at: Instant,
    force_revalidate: bool,
    last_used_seq: u64,
    byte_size: usize,
}

impl CachedEntry {
    fn from_headers_and_body(
        canon_url: String, status_text: String, content_type: String,
        headers: Vec<(String, String)>, body: Vec<u8>,
    ) -> Self {
        let cc = parse_response_cache_control(&headers);
        let (etag, last_modified, initial_age, effective_max_age_secs) = extract_cache_metadata(&headers, &cc);
        let byte_size = canon_url.len() + headers.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() + body.len();
        Self {
            url: canon_url, status_text, content_type, headers, body, cc, etag, last_modified,
            initial_age, effective_max_age_secs, stored_at: Instant::now(), force_revalidate: false,
            last_used_seq: 0, byte_size,
        }
    }

    fn is_fresh_now(&self) -> bool {
        !self.force_revalidate && !self.cc.no_cache && self.effective_max_age_secs.is_some_and(|ma| {
            self.initial_age.saturating_add(self.stored_at.elapsed()) < Duration::from_secs(ma)
        })
    }

    fn to_response(&self, from_cache: bool, revalidated: bool) -> HttpResponse {
        HttpResponse {
            url: self.url.clone(), status: 200, status_text: self.status_text.clone(),
            content_type: self.content_type.clone(), headers: self.headers.clone(),
            body: self.body.clone(), from_cache, revalidated,
        }
    }
}

#[derive(Debug)]
struct HttpCacheInner {
    entries: HashMap<CacheKey, CachedEntry>,
    total_bytes: usize,
    max_bytes: usize,
    max_entries: usize,
    seq: u64,
    stats: CacheStats,
}

/// Thread-safe in-memory HTTP LRU cache keyed by `(canonical_url, cookie_fingerprint)`.
#[derive(Debug)]
pub struct HttpCache {
    inner: Mutex<HttpCacheInner>,
}

impl Default for HttpCache {
    fn default() -> Self { Self::new() }
}

impl HttpCache {
    pub fn new() -> Self { Self::with_limits(DEFAULT_HTTP_CACHE_MAX_BYTES, DEFAULT_HTTP_CACHE_MAX_ENTRIES) }

    pub fn with_limits(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            inner: Mutex::new(HttpCacheInner {
                entries: HashMap::new(), total_bytes: 0, max_bytes, max_entries, seq: 0, stats: CacheStats::default(),
            }),
        }
    }

    pub fn stats(&self) -> CacheStats {
        let Ok(g) = self.inner.lock() else { return CacheStats::default(); };
        CacheStats { entries: g.entries.len(), bytes: g.total_bytes, ..g.stats }
    }

    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.entries.clear();
            g.total_bytes = 0;
            g.seq = 0;
            g.stats = CacheStats::default();
        }
    }

    pub fn invalidate_url(&self, url: &str) {
        if let Ok(mut g) = self.inner.lock() { remove_matching_url(&mut g, &canonical_url(url), false); }
    }

    pub fn invalidate_for_reload(&self, url: &str) {
        if let Ok(mut g) = self.inner.lock() { remove_matching_url(&mut g, &canonical_url(url), true); }
    }

    pub fn record_miss(&self) {
        if let Ok(mut g) = self.inner.lock() { g.stats.misses += 1; }
    }

    pub fn lookup(&self, url: &str, cookie_fp: u64) -> CacheLookup {
        let key = CacheKey { url: canonical_url(url), cookie_fingerprint: cookie_fp };
        let Ok(mut g) = self.inner.lock() else { return CacheLookup::Miss; };
        g.seq += 1;
        let seq = g.seq;
        let Some(entry) = g.entries.get_mut(&key) else {
            g.stats.misses += 1;
            return CacheLookup::Miss;
        };
        if entry.is_fresh_now() {
            entry.last_used_seq = seq;
            let resp = entry.to_response(true, false);
            g.stats.hits += 1;
            return CacheLookup::Fresh(resp);
        }
        if entry.etag.is_some() || entry.last_modified.is_some() {
            return CacheLookup::Revalidate {
                etag: entry.etag.clone(),
                last_modified: entry.last_modified.clone(),
                has_utf8_body: std::str::from_utf8(&entry.body).is_ok(),
            };
        }
        g.stats.misses += 1;
        CacheLookup::Miss
    }

    pub fn store_if_cacheable(&self, url: &str, cookie_fp: u64, resp: &HttpResponse, has_set_cookie: bool) {
        let canon = canonical_url(url);
        let key = CacheKey { url: canon.clone(), cookie_fingerprint: cookie_fp };
        let cc = parse_response_cache_control(&resp.headers);
        let vary_star = resp.headers.iter().any(|(k, v)| k == "vary" && v.split(',').any(|t| t.trim() == "*"));
        if resp.status != 200 || has_set_cookie || cc.no_store || vary_star {
            if let Ok(mut g) = self.inner.lock() { remove_entry_by_key(&mut g, &key); }
            return;
        }
        let headers: Vec<(String, String)> = resp.headers.iter().filter(|(k, _)| k != "set-cookie").cloned().collect();
        let entry = CachedEntry::from_headers_and_body(canon, resp.status_text.clone(), resp.content_type.clone(), headers, resp.body.clone());
        let has_validator = entry.etag.is_some() || entry.last_modified.is_some();
        let has_fresh_ttl = !entry.cc.no_cache && entry.effective_max_age_secs.is_some_and(|n| n > 0);
        if !has_fresh_ttl && !has_validator {
            return;
        }
        let Ok(mut g) = self.inner.lock() else { return; };
        remove_entry_by_key(&mut g, &key);
        if insert_with_lru(&mut g, key, entry) {
            g.stats.stores += 1;
        }
    }

    pub fn apply_not_modified(
        &self, url: &str, cookie_fp: u64, resp_304_headers: &[(String, String)], has_set_cookie: bool,
    ) -> Option<HttpResponse> {
        let key = CacheKey { url: canonical_url(url), cookie_fingerprint: cookie_fp };
        let Ok(mut g) = self.inner.lock() else { return None; };
        let old = g.entries.remove(&key)?;
        g.total_bytes = g.total_bytes.saturating_sub(old.byte_size);

        let mut headers = old.headers;
        merge_304_headers(&mut headers, resp_304_headers);
        let ct = find_header(&headers, "content-type").map(str::to_string).unwrap_or(old.content_type);
        let entry = CachedEntry::from_headers_and_body(old.url, old.status_text, ct, headers, old.body);
        let out = entry.to_response(true, true);
        g.stats.revalidations += 1;
        if !has_set_cookie && !entry.cc.no_store {
            let _ = insert_with_lru(&mut g, key, entry);
        }
        Some(out)
    }
}

pub fn canonical_url(url: &str) -> String {
    let no_frag = url.split('#').next().unwrap_or(url).trim();
    let Some((scheme, rest)) = no_frag.split_once("://") else { return no_frag.to_string(); };
    let split_at = rest.find(['/', '?']).unwrap_or(rest.len());
    let (auth, suffix) = rest.split_at(split_at);
    let norm_auth = match auth.rsplit_once('@') {
        Some((user, hp)) => format!("{user}@{}", hp.to_ascii_lowercase()),
        None => auth.to_ascii_lowercase(),
    };
    let path_q = if suffix.is_empty() || suffix.starts_with('?') { format!("/{suffix}") } else { suffix.to_string() };
    format!("{}://{}{}", scheme.to_ascii_lowercase(), norm_auth, path_q)
}

pub fn cookie_fingerprint(cookie_header: Option<&str>) -> u64 {
    let Some(hdr) = cookie_header else { return 0; };
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in hdr.as_bytes() { h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3); }
    h ^= (hdr.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    if h == 0 { 1 } else { h }
}

pub fn parse_http_date_secs(raw: &str) -> Option<u64> {
    let t: Vec<&str> = raw.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '-').filter(|s| !s.is_empty()).collect();
    if t.len() < 5 || t[2].contains(':') { return None; }
    let (day_s, mon_s, year_s, time_s) = if t[3].contains(':') { (t[2], t[1], t[4], t[3]) }
        else if t.len() >= 6 { (t[1], t[2], t[3], t[4]) } else { return None; };
    let day: u32 = day_s.parse().ok()?;
    let month: u32 = match mon_s.to_ascii_lowercase().as_str() {
        "jan" => 1, "feb" => 2, "mar" => 3, "apr" => 4, "may" => 5, "jun" => 6,
        "jul" => 7, "aug" => 8, "sep" => 9, "oct" => 10, "nov" => 11, "dec" => 12, _ => return None,
    };
    let mut year: i64 = year_s.parse().ok()?;
    if year < 100 { year += if year >= 70 { 1900 } else { 2000 }; }
    if year < 1970 || !(1..=31).contains(&day) { return None; }
    let mut tp = time_s.split(':');
    let (h, m, s): (u64, u64, u64) = (tp.next()?.parse().ok()?, tp.next()?.parse().ok()?, tp.next()?.parse().ok()?);
    if h > 23 || m > 59 || s > 60 { return None; }
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (i64::from(month) + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let days = era * 146_097 + (yoe * 365 + yoe / 4 - yoe / 100 + doy) - 719_468;
    (days >= 0).then(|| (days as u64) * 86_400 + h * 3600 + m * 60 + s)
}

fn insert_with_lru(g: &mut HttpCacheInner, key: CacheKey, mut entry: CachedEntry) -> bool {
    if g.max_entries == 0 || entry.byte_size > g.max_bytes || entry.byte_size > MAX_CACHEABLE_ENTRY_BYTES {
        return false;
    }
    while g.entries.len() >= g.max_entries || g.total_bytes.saturating_add(entry.byte_size) > g.max_bytes {
        let Some(oldest) = g.entries.iter().min_by_key(|(_, e)| e.last_used_seq).map(|(k, _)| k.clone()) else { break; };
        remove_entry_by_key(g, &oldest);
        g.stats.evictions += 1;
    }
    if g.entries.len() >= g.max_entries || g.total_bytes.saturating_add(entry.byte_size) > g.max_bytes { return false; }
    g.seq += 1;
    entry.last_used_seq = g.seq;
    g.total_bytes += entry.byte_size;
    g.entries.insert(key, entry);
    true
}

fn remove_entry_by_key(g: &mut HttpCacheInner, key: &CacheKey) {
    if let Some(old) = g.entries.remove(key) { g.total_bytes = g.total_bytes.saturating_sub(old.byte_size); }
}

fn remove_matching_url(g: &mut HttpCacheInner, canon: &str, keep_validatable: bool) {
    let keys: Vec<CacheKey> = g.entries.keys().filter(|k| k.url == canon).cloned().collect();
    for key in keys {
        if keep_validatable {
            if let Some(entry) = g.entries.get_mut(&key) {
                if entry.etag.is_some() || entry.last_modified.is_some() {
                    entry.force_revalidate = true;
                    continue;
                }
            }
        }
        remove_entry_by_key(g, &key);
    }
}

fn parse_response_cache_control(headers: &[(String, String)]) -> CacheControl {
    let vals: Vec<&str> = headers.iter().filter(|(k, _)| k == "cache-control").map(|(_, v)| v.as_str()).collect();
    let mut cc = CacheControl::parse(&vals);
    if vals.is_empty() && headers.iter().any(|(k, v)| k == "pragma" && v.to_ascii_lowercase().contains("no-cache")) {
        cc.no_cache = true;
    }
    cc
}

fn extract_cache_metadata(headers: &[(String, String)], cc: &CacheControl) -> (Option<String>, Option<String>, Duration, Option<u64>) {
    let etag = find_header(headers, "etag").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let lm = find_header(headers, "last-modified").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let age = find_header(headers, "age").and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_secs).unwrap_or(Duration::ZERO);
    let max_age = if cc.max_age.is_some() {
        cc.max_age
    } else if let Some(exp_raw) = find_header(headers, "expires") {
        let base_s = find_header(headers, "date").and_then(parse_http_date_secs).unwrap_or_else(now_epoch_secs);
        Some(parse_http_date_secs(exp_raw).map_or(0, |exp| exp.saturating_sub(base_s)))
    } else {
        None
    };
    (etag, lm, age, max_age)
}

fn merge_304_headers(dst: &mut Vec<(String, String)>, updates: &[(String, String)]) {
    let filtered: Vec<(String, String)> = updates.iter().filter(|(k, _)| !is_hop_or_framing_header(k)).cloned().collect();
    dst.retain(|(k, _)| !filtered.iter().any(|(uk, _)| uk == k));
    dst.extend(filtered);
}

fn is_hop_or_framing_header(name: &str) -> bool {
    matches!(name, "transfer-encoding" | "content-encoding" | "content-length" | "set-cookie" | "connection")
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn split_cache_control_tokens(raw: &str) -> Vec<&str> {
    let (mut tokens, mut start, mut in_q, mut esc) = (Vec::new(), 0usize, false, false);
    for (idx, ch) in raw.char_indices() {
        if in_q {
            if esc { esc = false; } else if ch == '\\' { esc = true; } else if ch == '"' { in_q = false; }
        } else if ch == '"' { in_q = true; }
        else if ch == ',' {
            let tok = raw[start..idx].trim();
            if !tok.is_empty() { tokens.push(tok); }
            start = idx + 1;
        }
    }
    let tail = raw[start..].trim();
    if !tail.is_empty() { tokens.push(tail); }
    tokens
}

fn unquote(s: &str) -> &str { s.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(s) }
fn has_ctrl(s: &str) -> bool { s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) }
fn now_epoch_secs() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
