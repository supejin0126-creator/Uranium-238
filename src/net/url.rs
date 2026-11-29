use std::path::{Path, PathBuf};

use super::NetError;

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// Normalize user-entered URLs or file paths into a canonical URL string.
pub fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "uranium://welcome".to_string();
    }
    if let Some(inner) = strip_prefix_ignore_ascii_case(trimmed, "view-source:") {
        return format!("view-source:{}", normalize_url(inner));
    }
    for scheme in ["uranium://", "http://", "https://", "file://"] {
        if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, scheme) {
            return format!("{scheme}{rest}");
        }
    }
    if looks_like_windows_path(trimmed) || trimmed.starts_with('/') || trimmed.starts_with("./") {
        let normalized = trimmed.replace('\\', "/");
        if normalized.starts_with('/') {
            return format!("file://{normalized}");
        }
        return format!("file:///{normalized}");
    }
    if looks_like_search_query(trimmed) {
        return format!("https://html.duckduckgo.com/html/?q={}", percent_encode(trimmed));
    }
    if is_local_or_private_target(trimmed) {
        return format!("http://{trimmed}");
    }
    format!("https://{trimmed}")
}

/// Resolve a potentially relative `href` against `base_url`.
pub fn resolve_url(base_url: &str, href: &str) -> String {
    let h = href.trim();
    if h.is_empty() {
        return base_url.to_string();
    }
    if strip_prefix_ignore_ascii_case(h, "data:").is_some() {
        return h.to_string();
    }
    for scheme in ["uranium://", "http://", "https://", "file://"] {
        if let Some(rest) = strip_prefix_ignore_ascii_case(h, scheme) {
            return format!("{scheme}{rest}");
        }
    }
    if h.starts_with('#') {
        let base_no_frag = base_url.split('#').next().unwrap_or(base_url);
        return format!("{base_no_frag}{h}");
    }
    if h.starts_with('?') {
        let base_no_frag = base_url.split('#').next().unwrap_or(base_url);
        let base_no_query = base_no_frag.split('?').next().unwrap_or(base_no_frag);
        return format!("{base_no_query}{h}");
    }
    if let Some(rest) = h.strip_prefix("//") {
        let scheme = base_url.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    if let Some((scheme_and_auth, path_part)) = split_scheme_authority(base_url) {
        let (rel_path, suffix) = split_path_suffix(h);
        let raw_path = if rel_path.starts_with('/') {
            rel_path.to_string()
        } else {
            let base_path_only = path_part.split(['?', '#']).next().unwrap_or(path_part);
            let dir = match base_path_only.rfind('/') {
                Some(idx) => &base_path_only[..=idx],
                None => "/",
            };
            format!("{dir}{rel_path}")
        };
        let norm_path = normalize_dot_segments(&raw_path);
        return format!("{scheme_and_auth}{norm_path}{suffix}");
    }
    normalize_url(h)
}

/// Build a GET submission URL with percent-encoded query parameters.
pub fn build_form_get_url(base_url: &str, action: &str, params: &[(String, String)]) -> String {
    let target = if action.trim().is_empty() {
        base_url.split(['?', '#']).next().unwrap_or(base_url).to_string()
    } else {
        resolve_url(base_url, action)
    };
    let (base_no_frag, _) = target.split_once('#').unwrap_or((&target, ""));
    let (base_no_query, existing_query) = base_no_frag.split_once('?').unwrap_or((base_no_frag, ""));

    let mut query_parts = Vec::new();
    if !existing_query.is_empty() && action.contains('?') {
        query_parts.push(existing_query.to_string());
    }
    for (k, v) in params {
        if !k.is_empty() {
            query_parts.push(format!("{}={}", percent_encode(k), percent_encode(v)));
        }
    }
    if query_parts.is_empty() {
        base_no_query.to_string()
    } else {
        format!("{base_no_query}?{}", query_parts.join("&"))
    }
}

/// Encode form parameters as `application/x-www-form-urlencoded` body.
pub fn encode_form_urlencoded(params: &[(String, String)]) -> String {
    let mut pairs = Vec::new();
    for (k, v) in params {
        if !k.is_empty() {
            pairs.push(format!("{}={}", percent_encode(k), percent_encode(v)));
        }
    }
    pairs.join("&")
}

/// Security policy: untrusted `http(s)://` pages may only follow links to `http(s)://` targets,
/// preventing cross-scheme navigation to local `file://` or internal `uranium://` pages.
pub fn is_link_navigation_allowed(from_url: &str, to_url: &str) -> bool {
    is_scheme_transition_allowed(from_url, to_url)
}

/// Security policy for subresources (`<link rel="stylesheet">`, `<img>`, `<script>`):
/// untrusted `http(s)://` pages cannot fetch local `file://` or internal `uranium://` resources;
/// safe `data:` URIs (allowlisted image/CSS/JS/plain MIME types) are allowed as subresources only.
pub fn is_subresource_allowed(page_url: &str, res_url: &str) -> bool {
    let trimmed = res_url.trim();
    if strip_prefix_ignore_ascii_case(trimmed, "data:").is_some() {
        return super::data_svg::is_safe_data_subresource_url(trimmed);
    }
    is_scheme_transition_allowed(page_url, trimmed)
}

fn is_scheme_transition_allowed(from_url: &str, to_url: &str) -> bool {
    let from_is_web = strip_prefix_ignore_ascii_case(from_url.trim(), "http://").is_some()
        || strip_prefix_ignore_ascii_case(from_url.trim(), "https://").is_some();
    if from_is_web {
        return strip_prefix_ignore_ascii_case(to_url.trim(), "http://").is_some()
            || strip_prefix_ignore_ascii_case(to_url.trim(), "https://").is_some();
    }
    strip_prefix_ignore_ascii_case(to_url.trim(), "uranium://").is_some()
        || strip_prefix_ignore_ascii_case(to_url.trim(), "file://").is_some()
        || strip_prefix_ignore_ascii_case(to_url.trim(), "http://").is_some()
        || strip_prefix_ignore_ascii_case(to_url.trim(), "https://").is_some()
}

pub(super) fn decode_file_path(file_part: &str) -> Result<PathBuf, NetError> {
    let path_only = file_part.split(['#', '?']).next().unwrap_or(file_part);
    let without_host = strip_prefix_ignore_ascii_case(path_only, "localhost/").unwrap_or(path_only);
    let trimmed = if without_host.starts_with('/')
        && without_host.as_bytes().get(2) == Some(&b':')
    {
        &without_host[1..]
    } else {
        without_host
    };
    let decoded = percent_decode(trimmed);
    if decoded.is_empty() {
        return Err(NetError::InvalidUrl("Empty file:// path".to_string()));
    }
    Ok(Path::new(&decoded).to_path_buf())
}

pub(super) fn percent_decode_form(input: &str) -> String {
    let plus_spaces = input.replace('+', " ");
    percent_decode(&plus_spaces)
}

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let bytes = s.as_bytes();
    let p_bytes = prefix.as_bytes();
    if bytes.len() >= p_bytes.len() && bytes[..p_bytes.len()].eq_ignore_ascii_case(p_bytes) {
        Some(&s[p_bytes.len()..])
    } else {
        None
    }
}

fn split_path_suffix(s: &str) -> (&str, &str) {
    match s.find(['?', '#']) {
        Some(idx) => (&s[..idx], &s[idx..]),
        None => (s, ""),
    }
}

fn normalize_dot_segments(path: &str) -> String {
    let trailing_slash = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            s => stack.push(s),
        }
    }
    let mut out = String::from("/");
    out.push_str(&stack.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn looks_like_windows_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn split_scheme_authority(url: &str) -> Option<(&str, &str)> {
    let scheme_end = url.find("://")?;
    let after_scheme = &url[scheme_end + 3..];
    match after_scheme.find('/') {
        Some(slash) => {
            let auth_end = scheme_end + 3 + slash;
            Some((&url[..auth_end], &url[auth_end..]))
        }
        None => Some((url, "/")),
    }
}

fn looks_like_search_query(trimmed: &str) -> bool {
    if trimmed.chars().any(|c| c.is_whitespace() || !c.is_ascii()) {
        return true;
    }
    if is_local_or_private_target(trimmed) {
        return false;
    }
    let auth = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    !auth.contains('.')
}

fn is_local_or_private_target(trimmed: &str) -> bool {
    let auth = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    if auth.starts_with('[') {
        return auth.contains(']');
    }
    let (host, has_numeric_port) = match auth.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            (h, true)
        }
        _ => (auth, false),
    };
    if has_numeric_port && !host.is_empty() && !host.contains(':') {
        return true;
    }
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower == "0.0.0.0"
        || lower == "::1"
    {
        return true;
    }
    if lower.starts_with("127.") || lower.starts_with("10.") || lower.starts_with("192.168.") {
        return true;
    }
    if let Some(rest) = lower.strip_prefix("172.") {
        if let Some((second, _)) = rest.split_once('.') {
            if let Ok(octet) = second.parse::<u8>() {
                return (16..=31).contains(&octet);
            }
        }
    }
    false
}

pub(super) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(HEX_UPPER[(b >> 4) as usize] as char);
                out.push(HEX_UPPER[(b & 0xF) as usize] as char);
            }
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
