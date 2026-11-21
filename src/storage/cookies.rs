use std::cmp::Reverse;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use super::{escape_tsv, now_epoch_secs, unescape_tsv, MAX_STORAGE_FILE_BYTES};

/// Maximum number of cookies retained in memory/disk per browser profile.
pub const MAX_COOKIES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub host_only: bool,
    pub secure: bool,
    pub http_only: bool,
    pub expires_epoch_s: Option<u64>,
}

/// Thread-safe-compatible RFC 6265 cookie jar with optional TSV persistence.
#[derive(Debug, Default)]
pub struct CookieJar {
    path: Option<PathBuf>,
    cookies: Vec<Cookie>,
}

impl CookieJar {
    /// Creates an in-memory cookie jar that does not touch the filesystem.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Loads persisted non-session cookies from `path` (ignoring expired entries).
    pub fn open_path(path: PathBuf) -> Self {
        let now = now_epoch_secs();
        let cookies = load_cookies(&path, now);
        Self {
            path: Some(path),
            cookies,
        }
    }

    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    /// Prunes expired cookies and returns a snapshot for inspection UIs.
    pub fn snapshot(&mut self) -> Vec<Cookie> {
        self.prune_expired(now_epoch_secs());
        self.cookies.clone()
    }

    /// Removes all cookies (both session and persistent) and updates disk storage.
    pub fn clear(&mut self) {
        self.cookies.clear();
        self.save_persistent(now_epoch_secs());
    }

    /// Parses a `Set-Cookie` header from `request_url` using the current wall-clock time.
    pub fn store_set_cookie(&mut self, request_url: &str, set_cookie_header: &str) {
        self.store_set_cookie_at(request_url, set_cookie_header, now_epoch_secs());
    }

    /// Parses and stores (or deletes if expired/`Max-Age<=0`) a `Set-Cookie` header at `now_s`.
    pub fn store_set_cookie_at(&mut self, request_url: &str, set_cookie_header: &str, now_s: u64) {
        let Some((_is_https, req_host, req_path)) = parse_http_url(request_url) else {
            return;
        };
        if has_control_chars(set_cookie_header) {
            return;
        }
        let mut parts = set_cookie_header.split(';');
        let Some(name_value) = parts.next() else {
            return;
        };
        let Some((raw_name, raw_value)) = name_value.split_once('=') else {
            return;
        };
        let name = raw_name.trim();
        let value = raw_value.trim();
        if name.is_empty()
            || has_control_chars(name)
            || has_control_chars(value)
            || name.contains(';')
        {
            return;
        }

        let mut domain = req_host.clone();
        let mut host_only = true;
        let mut path = default_cookie_path(&req_path);
        let mut secure = false;
        let mut http_only = false;
        let mut max_age_expires: Option<u64> = None;
        let mut expires_attr: Option<u64> = None;

        for attr in parts {
            let trimmed = attr.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if key.eq_ignore_ascii_case("Domain") {
                    let clean = val.trim_start_matches('.').to_ascii_lowercase();
                    if clean.is_empty() || has_control_chars(&clean) {
                        return;
                    }
                    if !domain_matches(&req_host, &clean) {
                        return;
                    }
                    domain = clean;
                    host_only = false;
                } else if key.eq_ignore_ascii_case("Path") {
                    if val.starts_with('/') && !has_control_chars(val) {
                        path = val.to_string();
                    }
                } else if key.eq_ignore_ascii_case("Max-Age") {
                    if let Ok(secs) = val.parse::<i64>() {
                        max_age_expires = Some(if secs <= 0 {
                            0
                        } else {
                            now_s.saturating_add(secs as u64)
                        });
                    }
                } else if key.eq_ignore_ascii_case("Expires") {
                    if let Some(ts) = parse_http_date_epoch(val) {
                        expires_attr = Some(ts);
                    }
                }
            } else if trimmed.eq_ignore_ascii_case("Secure") {
                secure = true;
            } else if trimmed.eq_ignore_ascii_case("HttpOnly") {
                http_only = true;
            }
        }

        let expires_epoch_s = max_age_expires.or(expires_attr);

        self.cookies.retain(|c| {
            !(c.name == name && c.domain.eq_ignore_ascii_case(&domain) && c.path == path)
        });

        let expired = expires_epoch_s.is_some_and(|exp| exp <= now_s);
        if !expired {
            if self.cookies.len() >= MAX_COOKIES {
                self.prune_expired(now_s);
            }
            if self.cookies.len() >= MAX_COOKIES {
                self.cookies.remove(0);
            }
            self.cookies.push(Cookie {
                name: name.to_string(),
                value: value.to_string(),
                domain,
                path,
                host_only,
                secure,
                http_only,
                expires_epoch_s,
            });
        }
        self.save_persistent(now_s);
    }

    /// Builds an outbound `Cookie` header value for `url` using the current wall-clock time.
    pub fn cookie_header_for_url(&mut self, url: &str) -> Option<String> {
        self.cookie_header_for_url_at(url, now_epoch_secs())
    }

    /// Builds an outbound `Cookie` header value for `url` at `now_s`, pruning expired entries.
    pub fn cookie_header_for_url_at(&mut self, url: &str, now_s: u64) -> Option<String> {
        let changed = self.prune_expired(now_s);
        if changed {
            self.save_persistent(now_s);
        }
        let (is_https, host, path) = parse_http_url(url)?;
        let mut matched: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| {
                if c.secure && !is_https {
                    return false;
                }
                let host_ok = if c.host_only {
                    host.eq_ignore_ascii_case(&c.domain)
                } else {
                    domain_matches(&host, &c.domain)
                };
                host_ok && path_matches(&path, &c.path)
            })
            .collect();
        if matched.is_empty() {
            return None;
        }
        matched.sort_by_key(|c| Reverse(c.path.len()));
        let mut header = String::new();
        for (idx, cookie) in matched.iter().enumerate() {
            if idx > 0 {
                header.push_str("; ");
            }
            header.push_str(&cookie.name);
            header.push('=');
            header.push_str(&cookie.value);
        }
        Some(header)
    }

    fn prune_expired(&mut self, now_s: u64) -> bool {
        let before = self.cookies.len();
        self.cookies
            .retain(|c| c.expires_epoch_s.is_none_or(|exp| exp > now_s));
        self.cookies.len() != before
    }

    fn save_persistent(&self, now_s: u64) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut buf = String::new();
        for c in &self.cookies {
            let Some(exp) = c.expires_epoch_s else {
                continue;
            };
            if exp <= now_s {
                continue;
            }
            buf.push_str(&escape_tsv(&c.domain));
            buf.push('\t');
            buf.push_str(&escape_tsv(&c.path));
            buf.push('\t');
            buf.push_str(if c.host_only { "1" } else { "0" });
            buf.push('\t');
            buf.push_str(if c.secure { "1" } else { "0" });
            buf.push('\t');
            buf.push_str(if c.http_only { "1" } else { "0" });
            buf.push('\t');
            buf.push_str(&exp.to_string());
            buf.push('\t');
            buf.push_str(&escape_tsv(&c.name));
            buf.push('\t');
            buf.push_str(&escape_tsv(&c.value));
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
}

fn load_cookies(path: &Path, now_s: u64) -> Vec<Cookie> {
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
        let mut cols = line.splitn(8, '\t');
        let (
            Some(dom),
            Some(p),
            Some(ho),
            Some(sec),
            Some(http),
            Some(exp_s),
            Some(name),
            Some(val),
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
        let Ok(exp) = exp_s.parse::<u64>() else {
            continue;
        };
        if exp <= now_s {
            continue;
        }
        let name = unescape_tsv(name);
        let value = unescape_tsv(val);
        let domain = unescape_tsv(dom).to_ascii_lowercase();
        let path_val = unescape_tsv(p);
        let path = if path_val.is_empty() {
            "/".to_string()
        } else {
            path_val
        };
        if name.is_empty()
            || domain.is_empty()
            || has_control_chars(&name)
            || has_control_chars(&value)
            || has_control_chars(&domain)
            || has_control_chars(&path)
            || !path.starts_with('/')
        {
            continue;
        }
        out.push(Cookie {
            name,
            value,
            domain,
            path,
            host_only: ho == "1",
            secure: sec == "1",
            http_only: http == "1",
            expires_epoch_s: Some(exp),
        });
        if out.len() >= MAX_COOKIES {
            break;
        }
    }
    out
}

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}

fn parse_http_url(url: &str) -> Option<(bool, String, String)> {
    let trimmed = url.trim();
    let (is_https, rest) = if trimmed
        .as_bytes()
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
    {
        (true, &trimmed[8..])
    } else if trimmed
        .as_bytes()
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
    {
        (false, &trimmed[7..])
    } else {
        return None;
    };
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let (authority, path) = match no_query.find('/') {
        Some(idx) => (&no_query[..idx], &no_query[idx..]),
        None => (no_query, "/"),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(stripped) = host_port.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some((
        is_https,
        host,
        if path.is_empty() { "/" } else { path }.to_string(),
    ))
}

fn default_cookie_path(req_path: &str) -> String {
    if !req_path.starts_with('/') {
        return "/".to_string();
    }
    if let Some(last_slash) = req_path.rfind('/') {
        if last_slash == 0 {
            "/".to_string()
        } else {
            req_path[..last_slash].to_string()
        }
    } else {
        "/".to_string()
    }
}

fn domain_matches(host: &str, cookie_domain: &str) -> bool {
    if host.eq_ignore_ascii_case(cookie_domain) {
        return true;
    }
    if host.len() <= cookie_domain.len() || host.contains(':') || is_ipv4(host) {
        return false;
    }
    let offset = host.len() - cookie_domain.len();
    host.as_bytes().get(offset - 1) == Some(&b'.')
        && host[offset..].eq_ignore_ascii_case(cookie_domain)
}

fn is_ipv4(host: &str) -> bool {
    let mut parts = 0usize;
    for seg in host.split('.') {
        if seg.parse::<u8>().is_err() {
            return false;
        }
        parts += 1;
    }
    parts == 4
}

fn path_matches(req_path: &str, cookie_path: &str) -> bool {
    if req_path == cookie_path {
        return true;
    }
    if !req_path.starts_with(cookie_path) {
        return false;
    }
    cookie_path.ends_with('/') || req_path.as_bytes().get(cookie_path.len()) == Some(&b'/')
}

/// Parses RFC 1123 (`Wed, 21 Oct 2015 07:28:00 GMT`) / RFC 850 HTTP dates to Unix seconds.
fn parse_http_date_epoch(raw: &str) -> Option<u64> {
    let tokens: Vec<&str> = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '-')
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.len() < 6 {
        return None;
    }
    let (day_s, mon_s, year_s, time_s) = (tokens[1], tokens[2], tokens[3], tokens[4]);
    let day: u32 = day_s.parse().ok()?;
    let month: u32 = match mon_s.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let mut year: i64 = year_s.parse().ok()?;
    if year < 100 {
        year += if year >= 70 { 1900 } else { 2000 };
    }
    if year < 1970 || !(1..=31).contains(&day) {
        return None;
    }
    let mut tparts = time_s.split(':');
    let hour: u64 = tparts.next()?.parse().ok()?;
    let min: u64 = tparts.next()?.parse().ok()?;
    let sec: u64 = tparts.next()?.parse().ok()?;
    if hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    Some((days as u64) * 86_400 + hour * 3600 + min * 60 + sec)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
