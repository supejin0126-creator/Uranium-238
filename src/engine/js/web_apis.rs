use std::cell::RefCell;
use std::rc::Rc;

use super::value::{HostContext, JsEventObj, JsValue, ListenerTarget};

#[derive(Debug, Clone, Default)]
pub struct UrlParts {
    pub href: String,
    pub origin: String,
    pub protocol: String,
    pub host: String,
    pub hostname: String,
    pub port: String,
    pub pathname: String,
    pub search: String,
    pub hash: String,
}

#[derive(Debug, Clone, Default)]
pub struct JsUrlObj {
    pub parts: UrlParts,
    pub params: Rc<RefCell<Vec<(String, String)>>>,
}

pub fn parse_url_parts(raw: &str, base: Option<&str>) -> UrlParts {
    let trimmed = raw.trim();
    let full = if has_scheme(trimmed) || trimmed.is_empty() {
        trimmed.to_owned()
    } else if let Some(b) = base.filter(|s| !s.trim().is_empty()) {
        resolve_relative_url(b.trim(), trimmed)
    } else {
        trimmed.to_owned()
    };

    if full.is_empty() {
        return UrlParts {
            href: "about:blank".to_owned(),
            origin: "null".to_owned(),
            protocol: "about:".to_owned(),
            pathname: "blank".to_owned(),
            ..Default::default()
        };
    }

    let (without_hash, hash) = match full.find('#') {
        Some(idx) => (&full[..idx], full[idx..].to_owned()),
        None => (full.as_str(), String::new()),
    };
    let (before_q, search) = match without_hash.find('?') {
        Some(idx) => (&without_hash[..idx], without_hash[idx..].to_owned()),
        None => (without_hash, String::new()),
    };

    if let Some(colon) = before_q.find(':') {
        let proto = format!("{}:", before_q[..colon].to_ascii_lowercase());
        let after = &before_q[colon + 1..];
        if let Some(auth_and_path) = after.strip_prefix("//") {
            let slash = auth_and_path.find('/').unwrap_or(auth_and_path.len());
            let authority = &auth_and_path[..slash];
            let path = if slash < auth_and_path.len() {
                auth_and_path[slash..].to_owned()
            } else {
                "/".to_owned()
            };
            let (hostname, port) = split_host_port(authority);
            let host = authority.to_ascii_lowercase();
            let origin = if proto == "http:" || proto == "https:" {
                format!("{proto}//{host}")
            } else if proto == "uranium:" {
                format!("uranium://{host}")
            } else {
                "null".to_owned()
            };
            let href = format!("{proto}//{host}{path}{search}{hash}");
            return UrlParts {
                href,
                origin,
                protocol: proto,
                host,
                hostname: hostname.to_ascii_lowercase(),
                port: port.to_owned(),
                pathname: path,
                search,
                hash,
            };
        }
        return UrlParts {
            href: full.clone(),
            origin: "null".to_owned(),
            protocol: proto,
            pathname: after.to_owned(),
            search,
            hash,
            ..Default::default()
        };
    }

    let pathname = before_q.to_owned();
    UrlParts {
        href: full,
        origin: "null".to_owned(),
        pathname,
        search,
        hash,
        ..Default::default()
    }
}

fn has_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    colon > 0
        && s[..colon]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn split_host_port(auth: &str) -> (&str, &str) {
    let host_part = auth.rsplit('@').next().unwrap_or(auth);
    if host_part.starts_with('[') {
        if let Some(end) = host_part.find(']') {
            let port = host_part[end + 1..].strip_prefix(':').unwrap_or("");
            return (&host_part[..=end], port);
        }
        return (host_part, "");
    }
    match host_part.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p),
        _ => (host_part, ""),
    }
}

fn resolve_relative_url(base: &str, rel: &str) -> String {
    let bp = parse_url_parts(base, None);
    if let Some(after) = rel.strip_prefix("//") {
        return format!("{}//{}", bp.protocol, after);
    }
    let origin = if !bp.host.is_empty() {
        format!("{}//{}", bp.protocol, bp.host)
    } else {
        bp.protocol.clone()
    };
    if rel.starts_with('/') {
        return format!("{origin}{rel}");
    }
    if rel.starts_with('?') {
        return format!("{origin}{}{rel}", bp.pathname);
    }
    if rel.starts_with('#') {
        return format!("{origin}{}{}{rel}", bp.pathname, bp.search);
    }
    let dir = match bp.pathname.rfind('/') {
        Some(idx) => &bp.pathname[..=idx],
        None => "/",
    };
    let joined = format!("{dir}{rel}");
    let mut segs: Vec<&str> = Vec::new();
    for s in joined.split('/') {
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." {
            segs.pop();
        } else {
            segs.push(s);
        }
    }
    format!("{origin}/{}", segs.join("/"))
}

pub fn make_location_object(url: &str) -> JsValue {
    let p = parse_url_parts(url, None);
    let pairs = vec![
        ("href".to_owned(), JsValue::Str(p.href)),
        ("origin".to_owned(), JsValue::Str(p.origin)),
        ("protocol".to_owned(), JsValue::Str(p.protocol)),
        ("host".to_owned(), JsValue::Str(p.host)),
        ("hostname".to_owned(), JsValue::Str(p.hostname)),
        ("port".to_owned(), JsValue::Str(p.port)),
        ("pathname".to_owned(), JsValue::Str(p.pathname)),
        ("search".to_owned(), JsValue::Str(p.search)),
        ("hash".to_owned(), JsValue::Str(p.hash)),
        ("assign".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("replace".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("reload".to_owned(), JsValue::GlobalFn("__uranium_noop")),
    ];
    JsValue::Object(Rc::new(RefCell::new(pairs)))
}

pub fn make_navigator_object() -> JsValue {
    let langs = JsValue::Array(Rc::new(RefCell::new(vec![
        JsValue::Str("ko-KR".to_owned()),
        JsValue::Str("en-US".to_owned()),
    ])));
    let pairs = vec![
        (
            "userAgent".to_owned(),
            JsValue::Str("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Uranium-238/1.0".to_owned()),
        ),
        ("language".to_owned(), JsValue::Str("ko-KR".to_owned())),
        ("languages".to_owned(), langs),
        ("platform".to_owned(), JsValue::Str("Win32".to_owned())),
        ("vendor".to_owned(), JsValue::Str("Google Inc.".to_owned())),
        ("cookieEnabled".to_owned(), JsValue::Bool(true)),
        ("onLine".to_owned(), JsValue::Bool(true)),
    ];
    JsValue::Object(Rc::new(RefCell::new(pairs)))
}

pub fn make_history_object() -> JsValue {
    let pairs = vec![
        ("length".to_owned(), JsValue::Number(1.0)),
        ("state".to_owned(), JsValue::Null),
        ("pushState".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("replaceState".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("back".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("forward".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("go".to_owned(), JsValue::GlobalFn("__uranium_noop")),
    ];
    JsValue::Object(Rc::new(RefCell::new(pairs)))
}

pub fn make_match_media(query: &str, vw: f32, vh: f32) -> JsValue {
    let matches = eval_match_media(query, vw, vh);
    let pairs = vec![
        ("matches".to_owned(), JsValue::Bool(matches)),
        ("media".to_owned(), JsValue::Str(query.to_owned())),
        ("onchange".to_owned(), JsValue::Null),
        ("addEventListener".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("removeEventListener".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("addListener".to_owned(), JsValue::GlobalFn("__uranium_noop")),
        ("removeListener".to_owned(), JsValue::GlobalFn("__uranium_noop")),
    ];
    JsValue::Object(Rc::new(RefCell::new(pairs)))
}

fn eval_match_media(query: &str, vw: f32, vh: f32) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || q == "all" || q == "screen" {
        return true;
    }
    let _ = vh;
    for part in q.split("and") {
        let p = part.trim().trim_start_matches('(').trim_end_matches(')').trim();
        if let Some((k, v)) = p.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key == "min-width" {
                if let Some(px) = parse_px_val(val) {
                    if vw < px {
                        return false;
                    }
                }
            } else if key == "max-width" {
                if let Some(px) = parse_px_val(val) {
                    if vw > px {
                        return false;
                    }
                }
            } else if key == "prefers-color-scheme" {
                return val == "light" || val == "dark";
            } else if key == "prefers-reduced-motion" {
                return val == "no-preference";
            }
        }
    }
    true
}

fn parse_px_val(v: &str) -> Option<f32> {
    if let Some(px) = v.strip_suffix("px") {
        px.trim().parse().ok()
    } else if let Some(em) = v.strip_suffix("em").or_else(|| v.strip_suffix("rem")) {
        em.trim().parse::<f32>().ok().map(|n| n * 16.0)
    } else {
        None
    }
}

pub fn eval_url_new(args: &[JsValue], doc_url: &str) -> Result<JsValue, String> {
    let raw = args.first().map(JsValue::to_js_string).unwrap_or_default();
    let base = args.get(1).map(JsValue::to_js_string);
    let effective_base = base.as_deref().or((!doc_url.is_empty()).then_some(doc_url));
    let parts = parse_url_parts(&raw, effective_base);
    if parts.protocol.is_empty() && effective_base.is_none() {
        return Err(format!("TypeError: Invalid URL: {raw}"));
    }
    let pairs = parse_search_params_str(&parts.search);
    Ok(JsValue::Url(Rc::new(RefCell::new(JsUrlObj {
        parts,
        params: Rc::new(RefCell::new(pairs)),
    }))))
}

pub fn eval_search_params_new(args: &[JsValue]) -> JsValue {
    let mut pairs = Vec::new();
    match args.first() {
        Some(JsValue::Str(s)) => pairs = parse_search_params_str(s),
        Some(JsValue::Object(obj)) => {
            for (k, v) in obj.borrow().iter() {
                pairs.push((k.clone(), v.to_js_string()));
            }
        }
        Some(JsValue::Array(arr)) => {
            for item in arr.borrow().iter() {
                if let JsValue::Array(pair) = item {
                    let p = pair.borrow();
                    if p.len() >= 2 {
                        pairs.push((p[0].to_js_string(), p[1].to_js_string()));
                    }
                }
            }
        }
        Some(v) if !v.is_nullish() => pairs = parse_search_params_str(&v.to_js_string()),
        _ => {}
    }
    JsValue::UrlSearchParams(Rc::new(RefCell::new(pairs)))
}

pub fn eval_event_new(args: &[JsValue], is_custom: bool) -> JsValue {
    let ev_type = args.first().map(JsValue::to_js_string).unwrap_or_default();
    if is_custom {
        let detail = match args.get(1) {
            Some(JsValue::Object(obj)) => obj
                .borrow()
                .iter()
                .find(|(k, _)| k == "detail")
                .map(|(_, v)| v.clone())
                .unwrap_or(JsValue::Null),
            _ => JsValue::Null,
        };
        return JsValue::Object(Rc::new(RefCell::new(vec![
            ("type".to_owned(), JsValue::Str(ev_type)),
            ("detail".to_owned(), detail),
            ("defaultPrevented".to_owned(), JsValue::Bool(false)),
        ])));
    }
    JsValue::Event(Rc::new(RefCell::new(JsEventObj {
        event_type: ev_type,
        target: None,
        current_target: ListenerTarget::Document,
        default_prevented: false,
        propagation_stopped: false,
    })))
}

pub fn eval_web_api_member(target: &JsValue, prop: &str, host: &HostContext<'_>) -> Option<JsValue> {
    match target {
        JsValue::Url(u) => {
            let obj = u.borrow();
            match prop {
                "href" => Some(JsValue::Str(format_url_with_params(&obj))),
                "origin" => Some(JsValue::Str(obj.parts.origin.clone())),
                "protocol" => Some(JsValue::Str(obj.parts.protocol.clone())),
                "host" => Some(JsValue::Str(obj.parts.host.clone())),
                "hostname" => Some(JsValue::Str(obj.parts.hostname.clone())),
                "port" => Some(JsValue::Str(obj.parts.port.clone())),
                "pathname" => Some(JsValue::Str(obj.parts.pathname.clone())),
                "search" => {
                    let s = format_search_params(&obj.params.borrow());
                    Some(JsValue::Str(if s.is_empty() { String::new() } else { format!("?{s}") }))
                }
                "hash" => Some(JsValue::Str(obj.parts.hash.clone())),
                "searchParams" => Some(JsValue::UrlSearchParams(Rc::clone(&obj.params))),
                _ => None,
            }
        }
        JsValue::UrlSearchParams(p) => match prop {
            "size" => Some(JsValue::Number(p.borrow().len() as f64)),
            _ => None,
        },
        JsValue::Document => match prop {
            "head" => Some(
                host.dom
                    .find_first_tag(host.dom.root, "head")
                    .map(JsValue::Element)
                    .unwrap_or(JsValue::Null),
            ),
            "readyState" => Some(JsValue::Str("complete".to_owned())),
            "currentScript" => Some(JsValue::Null),
            "URL" | "documentURI" => {
                Some(JsValue::Str(parse_url_parts(host.document_url, None).href))
            }
            "location" => Some(make_location_object(host.document_url)),
            _ => None,
        },
        _ => None,
    }
}

pub fn call_web_api_method(receiver: &JsValue, method: &str, args: &[JsValue]) -> Option<JsValue> {
    match receiver {
        JsValue::Url(u) if method == "toString" || method == "toJSON" => {
            Some(JsValue::Str(format_url_with_params(&u.borrow())))
        }
        JsValue::UrlSearchParams(p) => call_search_params_method(p, method, args),
        _ => None,
    }
}

fn call_search_params_method(
    p: &Rc<RefCell<Vec<(String, String)>>>,
    method: &str,
    args: &[JsValue],
) -> Option<JsValue> {
    let key = args.first().map(JsValue::to_js_string).unwrap_or_default();
    match method {
        "get" => Some(
            p.borrow()
                .iter()
                .find(|(k, _)| k == &key)
                .map(|(_, v)| JsValue::Str(v.clone()))
                .unwrap_or(JsValue::Null),
        ),
        "getAll" => {
            let list = p
                .borrow()
                .iter()
                .filter(|(k, _)| k == &key)
                .map(|(_, v)| JsValue::Str(v.clone()))
                .collect();
            Some(JsValue::Array(Rc::new(RefCell::new(list))))
        }
        "has" => Some(JsValue::Bool(p.borrow().iter().any(|(k, _)| k == &key))),
        "set" => {
            let val = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            let mut list = p.borrow_mut();
            let mut replaced = false;
            list.retain_mut(|(k, v)| {
                if k == &key {
                    if !replaced {
                        *v = val.clone();
                        replaced = true;
                        true
                    } else {
                        false
                    }
                } else {
                    true
                }
            });
            if !replaced {
                list.push((key, val));
            }
            Some(JsValue::Undefined)
        }
        "append" => {
            let val = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            p.borrow_mut().push((key, val));
            Some(JsValue::Undefined)
        }
        "delete" => {
            p.borrow_mut().retain(|(k, _)| k != &key);
            Some(JsValue::Undefined)
        }
        "toString" => Some(JsValue::Str(format_search_params(&p.borrow()))),
        "keys" => Some(JsValue::Array(Rc::new(RefCell::new(
            p.borrow().iter().map(|(k, _)| JsValue::Str(k.clone())).collect(),
        )))),
        "values" => Some(JsValue::Array(Rc::new(RefCell::new(
            p.borrow().iter().map(|(_, v)| JsValue::Str(v.clone())).collect(),
        )))),
        "entries" => Some(JsValue::Array(Rc::new(RefCell::new(
            p.borrow()
                .iter()
                .map(|(k, v)| {
                    JsValue::Array(Rc::new(RefCell::new(vec![
                        JsValue::Str(k.clone()),
                        JsValue::Str(v.clone()),
                    ])))
                })
                .collect(),
        )))),
        _ => None,
    }
}

fn format_url_with_params(obj: &JsUrlObj) -> String {
    let qs = format_search_params(&obj.params.borrow());
    let search = if qs.is_empty() {
        String::new()
    } else {
        format!("?{qs}")
    };
    if !obj.parts.host.is_empty() {
        format!(
            "{}//{}{}{}{}",
            obj.parts.protocol, obj.parts.host, obj.parts.pathname, search, obj.parts.hash
        )
    } else {
        format!("{}{}{}{}", obj.parts.protocol, obj.parts.pathname, search, obj.parts.hash)
    }
}

fn parse_search_params_str(raw: &str) -> Vec<(String, String)> {
    let s = raw.trim().strip_prefix('?').unwrap_or(raw.trim());
    if s.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for pair in s.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((a, b)) => (percent_decode(a, true), percent_decode(b, true)),
            None => (percent_decode(pair, true), String::new()),
        };
        out.push((k, v));
    }
    out
}

fn format_search_params(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k, true), percent_encode(v, true)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn percent_encode(s: &str, component: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
            || (!component && matches!(b, b';' | b',' | b'/' | b'?' | b':' | b'@' | b'&' | b'=' | b'+' | b'$' | b'#'));
        if keep {
            out.push(*b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0xf));
        }
    }
    out
}

pub fn percent_decode(s: &str, plus_as_space: bool) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i] == b'+' && plus_as_space {
            bytes.push(b' ');
            i += 1;
        } else if raw[i] == b'%'
            && i + 2 < raw.len()
            && raw[i + 1].is_ascii_hexdigit()
            && raw[i + 2].is_ascii_hexdigit()
        {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                bytes.push(v);
                i += 3;
                continue;
            }
            bytes.push(raw[i]);
            i += 1;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[inline]
fn hex_upper(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}
