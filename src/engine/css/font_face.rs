use std::sync::Arc;

use super::values::{split_top_level, starts_with_ci, strip_prefix_ci, strip_quotes};
use super::{Declaration, Property};

const GENERIC_FAMILIES: &[&str] = &[
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "ui-serif",
    "ui-sans-serif",
    "ui-monospace",
    "ui-rounded",
    "emoji",
    "math",
    "fangsong",
    "-apple-system",
    "blinkmacsystemfont",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontSource {
    pub url: String,
    pub format: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFaceRule {
    pub family: String,
    pub family_key: String,
    pub sources: Vec<FontSource>,
    pub bold: bool,
    pub italic: bool,
}

impl FontFaceRule {
    /// Selects the highest-priority font URL directly decodable by `fontdue`.
    pub fn preferred_url(&self) -> Option<&str> {
        // shortcut: WOFF/WOFF2 decompression skipped (no new crates); selects TTF/OTF/TTC candidates from @font-face src
        for src in &self.sources {
            if is_explicit_sfnt_source(src) {
                return Some(src.url.as_str());
            }
        }
        for src in &self.sources {
            if src.format.is_none() && !is_disallowed_font_url(&src.url) {
                return Some(src.url.as_str());
            }
        }
        None
    }
}

/// Normalizes a CSS font family name into a case-insensitive lookup key.
pub fn normalize_font_family_key(raw: &str) -> String {
    let unquoted = strip_quotes(raw.trim()).trim();
    let mut out = String::with_capacity(unquoted.len());
    let mut prev_ws = false;
    for ch in unquoted.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !prev_ws {
                out.push(' ');
            }
            prev_ws = true;
        } else {
            prev_ws = false;
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Expands a resolved CSS `font-family` declaration into `Property::FontFamily`.
pub fn expand_font_family_property(val: &str, important: bool, out: &mut Vec<Declaration>) {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("inherit") {
        return;
    }
    if trimmed.eq_ignore_ascii_case("initial") || trimmed.eq_ignore_ascii_case("unset") {
        out.push(Declaration {
            property: Property::FontFamily(None),
            important,
        });
        return;
    }
    let mut keys: Vec<String> = Vec::new();
    for part in split_top_level(trimmed, ',') {
        let key = normalize_font_family_key(part);
        if key.is_empty() || GENERIC_FAMILIES.contains(&key.as_str()) {
            continue;
        }
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let prop = if keys.is_empty() {
        Property::FontFamily(None)
    } else {
        Property::FontFamily(Some(Arc::from(keys.join(","))))
    };
    out.push(Declaration {
        property: prop,
        important,
    });
}

/// Parses an `@font-face { ... }` declaration block into a `FontFaceRule`.
pub(super) fn parse_font_face_rule(block: &str) -> Option<FontFaceRule> {
    let mut family = String::new();
    let mut family_key = String::new();
    let mut sources = Vec::new();
    let mut bold = false;
    let mut italic = false;

    for item in split_top_level(block, ';') {
        let trimmed = item.trim();
        let Some(colon) = trimmed.find(':') else {
            continue;
        };
        let prop = trimmed[..colon].trim();
        let val = trimmed[colon + 1..].trim();
        if prop.eq_ignore_ascii_case("font-family") {
            let first = split_top_level(val, ',').into_iter().next().unwrap_or(val);
            let unquoted = strip_quotes(first.trim()).trim();
            if !unquoted.is_empty() {
                family = unquoted.to_owned();
                family_key = normalize_font_family_key(unquoted);
            }
        } else if prop.eq_ignore_ascii_case("font-weight") {
            bold = parse_font_face_bold(val);
        } else if prop.eq_ignore_ascii_case("font-style") {
            italic = contains_word_ci(val, "italic") || contains_word_ci(val, "oblique");
        } else if prop.eq_ignore_ascii_case("src") {
            for candidate in split_top_level(val, ',') {
                if let Some(src) = parse_font_src_item(candidate) {
                    sources.push(src);
                }
            }
        }
    }

    if family_key.is_empty() || sources.is_empty() {
        return None;
    }
    Some(FontFaceRule {
        family,
        family_key,
        sources,
        bold,
        italic,
    })
}

fn parse_font_face_bold(val: &str) -> bool {
    let tokens: Vec<&str> = val.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    if tokens.len() == 1 {
        let t = tokens[0];
        return t.eq_ignore_ascii_case("bold")
            || t.parse::<u32>().is_ok_and(|w| w >= 600);
    }
    tokens[0].parse::<u32>().is_ok_and(|w| w >= 600)
}

fn contains_word_ci(haystack: &str, word: &str) -> bool {
    haystack
        .split_whitespace()
        .any(|t| t.eq_ignore_ascii_case(word))
}

fn parse_font_src_item(item: &str) -> Option<FontSource> {
    let trimmed = item.trim();
    if trimmed.is_empty() || starts_with_ci(trimmed, "local(") {
        return None;
    }
    let url = extract_css_func_arg(trimmed, "url(")?;
    if url.is_empty() {
        return None;
    }
    let format = extract_css_func_arg(trimmed, "format(")
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    Some(FontSource { url, format })
}

fn extract_css_func_arg(input: &str, fn_prefix: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let pb = fn_prefix.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i + pb.len() <= bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if bytes[i..i + pb.len()].eq_ignore_ascii_case(pb)
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let start = i + pb.len();
            let mut j = start;
            let mut inner_q: Option<u8> = None;
            let mut depth = 1usize;
            while j < bytes.len() && depth > 0 {
                let c = bytes[j];
                if let Some(q) = inner_q {
                    if c == b'\\' && j + 1 < bytes.len() {
                        j += 2;
                        continue;
                    }
                    if c == q {
                        inner_q = None;
                    }
                } else if c == b'"' || c == b'\'' {
                    inner_q = Some(c);
                } else if c == b'(' {
                    depth += 1;
                } else if c == b')' {
                    depth -= 1;
                    if depth == 0 {
                        let inner = strip_quotes(input[start..j].trim()).trim();
                        return Some(inner.to_owned());
                    }
                }
                j += 1;
            }
            return None;
        }
        i += 1;
    }
    None
}

fn is_explicit_sfnt_source(src: &FontSource) -> bool {
    if let Some(ref fmt) = src.format {
        let f = fmt.trim();
        return matches!(
            f,
            "truetype" | "opentype" | "ttf" | "otf" | "ttc" | "sfnt"
        ) && !is_disallowed_font_url(&src.url);
    }
    if let Some(mime) = data_url_mime(&src.url) {
        return matches!(
            mime.as_str(),
            "font/ttf"
                | "font/otf"
                | "font/sfnt"
                | "application/font-sfnt"
                | "application/x-font-ttf"
                | "application/x-font-truetype"
                | "application/vnd.ms-opentype"
        );
    }
    let clean = url_path_no_query(&src.url);
    ends_with_ext_ci(clean, ".ttf")
        || ends_with_ext_ci(clean, ".otf")
        || ends_with_ext_ci(clean, ".ttc")
}

fn is_disallowed_font_url(url: &str) -> bool {
    if let Some(mime) = data_url_mime(url) {
        return !matches!(
            mime.as_str(),
            "font/ttf"
                | "font/otf"
                | "font/sfnt"
                | "application/font-sfnt"
                | "application/x-font-ttf"
                | "application/x-font-truetype"
                | "application/vnd.ms-opentype"
        );
    }
    let clean = url_path_no_query(url);
    ends_with_ext_ci(clean, ".woff2")
        || ends_with_ext_ci(clean, ".woff")
        || ends_with_ext_ci(clean, ".eot")
        || ends_with_ext_ci(clean, ".svg")
        || ends_with_ext_ci(clean, ".svgz")
}

fn data_url_mime(url: &str) -> Option<String> {
    let rest = strip_prefix_ci(url.trim(), "data:")?;
    let (meta, _) = rest.split_once(',')?;
    let mime = meta.split(';').next()?.trim();
    if mime.is_empty() {
        None
    } else {
        Some(mime.to_ascii_lowercase())
    }
}

fn url_path_no_query(url: &str) -> &str {
    url.trim().split(['?', '#']).next().unwrap_or("")
}

fn ends_with_ext_ci(s: &str, ext: &str) -> bool {
    s.len() >= ext.len() && s[s.len() - ext.len()..].eq_ignore_ascii_case(ext)
}
