use encoding_rs::{Encoding, UTF_8};

const HTML_SNIFF_BYTES: usize = 4096;
const CSS_SNIFF_BYTES: usize = 256;

/// Decode raw HTML bytes to UTF-8 `String` using BOM -> HTTP `Content-Type` -> `<meta>` -> UTF-8.
pub fn decode_html_bytes(bytes: &[u8], content_type: &str) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some((enc, _bom_len)) = Encoding::for_bom(bytes) {
        return decode_with_encoding(bytes, enc);
    }
    if let Some(enc) = extract_header_charset(content_type) {
        return decode_with_encoding(bytes, enc);
    }
    if let Some(enc) = sniff_html_meta_charset(bytes) {
        return decode_with_encoding(bytes, enc);
    }
    decode_with_encoding(bytes, UTF_8)
}

/// Decode raw CSS stylesheet bytes using BOM -> HTTP `Content-Type` -> `@charset` -> UTF-8.
pub fn decode_css_bytes(bytes: &[u8], content_type: &str) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some((enc, _bom_len)) = Encoding::for_bom(bytes) {
        return decode_with_encoding(bytes, enc);
    }
    if let Some(enc) = extract_header_charset(content_type) {
        return decode_with_encoding(bytes, enc);
    }
    if let Some(enc) = sniff_css_charset(bytes) {
        return decode_with_encoding(bytes, enc);
    }
    decode_with_encoding(bytes, UTF_8)
}

/// Decode plain text bytes using BOM -> HTTP `Content-Type` -> UTF-8 (without HTML meta sniffing).
pub fn decode_plain_bytes(bytes: &[u8], content_type: &str) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some((enc, _bom_len)) = Encoding::for_bom(bytes) {
        return decode_with_encoding(bytes, enc);
    }
    if let Some(enc) = extract_header_charset(content_type) {
        return decode_with_encoding(bytes, enc);
    }
    decode_with_encoding(bytes, UTF_8)
}

fn decode_with_encoding(bytes: &[u8], enc: &'static Encoding) -> String {
    if enc == UTF_8 {
        if let Ok(s) = std::str::from_utf8(bytes) {
            return s.to_owned();
        }
    }
    let (cow, _) = enc.decode_with_bom_removal(bytes);
    cow.into_owned()
}

fn extract_header_charset(content_type: &str) -> Option<&'static Encoding> {
    for param in content_type.split(';').skip(1) {
        let trimmed = param.trim();
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("charset") {
            let label = v.trim().trim_matches(|c| c == '"' || c == '\'');
            if let Some(enc) = Encoding::for_label(label.as_bytes()) {
                return Some(enc);
            }
        }
    }
    None
}

fn sniff_html_meta_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let ascii = ascii_lower_prefix(&bytes[..bytes.len().min(HTML_SNIFF_BYTES)]);
    let mut pos = 0usize;
    while let Some(rel_lt) = ascii[pos..].find('<') {
        let tag_start = pos + rel_lt;
        if ascii[tag_start..].starts_with("<!--") {
            if let Some(end_c) = ascii[tag_start + 4..].find("-->") {
                pos = tag_start + 4 + end_c + 3;
                continue;
            }
            break;
        }
        let Some(rel_gt) = ascii[tag_start..].find('>') else {
            break;
        };
        let tag = &ascii[tag_start..tag_start + rel_gt + 1];
        pos = tag_start + rel_gt + 1;

        let is_meta = tag.starts_with("<meta")
            && tag
                .as_bytes()
                .get(5)
                .is_some_and(|b| b.is_ascii_whitespace());
        if !is_meta {
            continue;
        }
        if let Some(label) = extract_charset_from_meta_tag(tag) {
            if let Some(enc) = resolve_ascii_declared_encoding(&label) {
                return Some(enc);
            }
        }
    }
    None
}

fn extract_charset_from_meta_tag(tag: &str) -> Option<String> {
    let mut search_from = 5usize;
    while let Some(rel) = tag[search_from..].find("charset") {
        let idx = search_from + rel;
        let prev = tag.as_bytes().get(idx.saturating_sub(1)).copied();
        let is_delim = matches!(
            prev,
            Some(b' ' | b'\t' | b'\r' | b'\n' | b';' | b'"' | b'\'')
        );
        if !is_delim {
            search_from = idx + 7;
            continue;
        }
        let after = tag[idx + 7..].trim_start();
        let Some(after_eq) = after.strip_prefix('=') else {
            search_from = idx + 7;
            continue;
        };
        let val_start = after_eq.trim_start();
        let raw_token = if let Some(rest) = val_start.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else if let Some(rest) = val_start.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or("")
        } else {
            val_start
                .split(|c: char| {
                    c.is_ascii_whitespace() || c == ';' || c == '>' || c == '"' || c == '\''
                })
                .next()
                .unwrap_or("")
        };
        let cleaned = raw_token.trim().trim_end_matches(';').trim();
        if !cleaned.is_empty() {
            return Some(cleaned.to_string());
        }
        search_from = idx + 7;
    }
    None
}

fn sniff_css_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let ascii = ascii_lower_prefix(&bytes[..bytes.len().min(CSS_SNIFF_BYTES)]);
    let trimmed = ascii.trim_start();
    let rest = trimmed.strip_prefix("@charset")?.trim_start();
    let label = if let Some(q) = rest.strip_prefix('"') {
        q.split('"').next()?
    } else {
        let q = rest.strip_prefix('\'')?;
        q.split('\'').next()?
    };
    resolve_ascii_declared_encoding(label.trim())
}

fn resolve_ascii_declared_encoding(label: &str) -> Option<&'static Encoding> {
    let enc = Encoding::for_label(label.as_bytes())?;
    // WHATWG: an 8-bit ASCII-compatible stream whose <meta> says UTF-16 is decoded as UTF-8.
    if enc == encoding_rs::UTF_16LE || enc == encoding_rs::UTF_16BE {
        return Some(UTF_8);
    }
    Some(enc)
}

fn ascii_lower_prefix(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| {
            if b.is_ascii() {
                (b as char).to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect()
}
