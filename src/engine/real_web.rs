use crate::engine::arena::NodeId;
use crate::engine::css::Overflow;
use crate::engine::dom::{DomTree, ElementData};
use crate::engine::html::decode_entities;
use crate::engine::layout::{InlineFragment, LayoutBox};
use crate::engine::style::ComputedStyle;

/// Extracts the first non-empty `<base href="...">` URL from raw HTML, ignoring
/// HTML comments, `<script>`, `<style>`, and `<template>` subtrees.
pub fn extract_base_href(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let mut pos = 0usize;
    let mut template_depth = 0usize;

    while pos < bytes.len() {
        let Some(rel) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        pos += rel;
        if bytes[pos..].starts_with(b"<!--") {
            pos = find_bytes(&bytes[pos + 4..], b"-->")
                .map(|p| pos + 4 + p + 3)
                .unwrap_or(bytes.len());
            continue;
        }
        if pos + 1 >= bytes.len() {
            break;
        }
        if bytes[pos + 1] == b'/' {
            let tag_end = find_tag_end(bytes, pos + 2);
            let name = html[pos + 2..tag_end].trim();
            let tag = name.split_whitespace().next().unwrap_or("");
            if tag.eq_ignore_ascii_case("template") {
                template_depth = template_depth.saturating_sub(1);
            }
            pos = (tag_end + 1).min(bytes.len());
            continue;
        }
        if !bytes[pos + 1].is_ascii_alphabetic() {
            pos += 1;
            continue;
        }
        let tag_start = pos + 1;
        let mut p = tag_start;
        while p < bytes.len() && (bytes[p].is_ascii_alphanumeric() || bytes[p] == b'-' || bytes[p] == b'_') {
            p += 1;
        }
        let tag = &html[tag_start..p];
        let tag_end = find_tag_end(bytes, p);
        let attr_slice = &html[p..tag_end];
        let after = (tag_end + 1).min(bytes.len());

        if tag.eq_ignore_ascii_case("script") || tag.eq_ignore_ascii_case("style") {
            let close = if tag.eq_ignore_ascii_case("script") {
                b"</script" as &[u8]
            } else {
                b"</style" as &[u8]
            };
            pos = find_ci_bytes(bytes, after, close)
                .map(|c| (find_tag_end(bytes, c + close.len()) + 1).min(bytes.len()))
                .unwrap_or(bytes.len());
            continue;
        }
        if tag.eq_ignore_ascii_case("template") {
            if !attr_slice.trim_end().ends_with('/') {
                template_depth += 1;
            }
            pos = after;
            continue;
        }
        if template_depth == 0 && tag.eq_ignore_ascii_case("base") {
            if let Some(href) = extract_attr_value(attr_slice, "href") {
                let decoded = decode_entities(href.trim());
                let clean = decoded.trim();
                if !clean.is_empty() {
                    return Some(clean.to_owned());
                }
            }
        }
        pos = after;
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_ci_bytes(haystack: &[u8], from: usize, needle_lower: &[u8]) -> Option<usize> {
    if from + needle_lower.len() > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle_lower.len())
        .position(|w| w.eq_ignore_ascii_case(needle_lower))
        .map(|rel| from + rel)
}

fn find_tag_end(bytes: &[u8], mut pos: usize) -> usize {
    let mut quote: Option<u8> = None;
    while pos < bytes.len() {
        let b = bytes[pos];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return pos;
        }
        pos += 1;
    }
    bytes.len()
}

fn extract_attr_value<'a>(mut s: &'a str, target: &str) -> Option<&'a str> {
    loop {
        s = s.trim_start();
        if s.is_empty() || s == "/" {
            return None;
        }
        let name_end = s
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(s.len());
        if name_end == 0 {
            s = &s[1..];
            continue;
        }
        let name = &s[..name_end];
        s = s[name_end..].trim_start();
        if !s.starts_with('=') {
            continue;
        }
        s = s[1..].trim_start();
        let (val, rest) = if let Some(after) = s.strip_prefix('"') {
            if let Some(end) = after.find('"') {
                (&after[..end], &after[end + 1..])
            } else {
                (after, "")
            }
        } else if let Some(after) = s.strip_prefix('\'') {
            if let Some(end) = after.find('\'') {
                (&after[..end], &after[end + 1..])
            } else {
                (after, "")
            }
        } else {
            let end = s.find(|c: char| c.is_ascii_whitespace()).unwrap_or(s.len());
            (&s[..end], &s[end..])
        };
        if name.eq_ignore_ascii_case(target) {
            return Some(val);
        }
        s = rest;
    }
}

/// Extracts `@import "..."` and `@import url(...)` URLs from a CSS string outside comments.
pub fn extract_css_imports(css: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = css.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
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
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'@'
            && bytes.get(i..i + 7).is_some_and(|h| h.eq_ignore_ascii_case(b"@import"))
            && bytes.get(i + 7).is_some_and(|c| c.is_ascii_whitespace() || *c == b'"' || *c == b'\'' || *c == b'u' || *c == b'U')
        {
            let stmt_start = i + 7;
            let mut j = stmt_start;
            let mut inner_q: Option<u8> = None;
            while j < bytes.len() {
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
                } else if c == b';' || c == b'{' {
                    break;
                }
                j += 1;
            }
            let body = css[stmt_start..j].trim();
            if let Some(url) = parse_css_import_target(body) {
                if !url.is_empty() && !out.iter().any(|u| u == &url) {
                    out.push(url);
                }
            }
            i = (j + 1).min(bytes.len());
            continue;
        }
        i += 1;
    }
    out
}

fn parse_css_import_target(raw: &str) -> Option<String> {
    let s = raw.trim();
    if let Some(first_q) = s.chars().next().filter(|&c| c == '"' || c == '\'') {
        let rest = &s[1..];
        let end = rest.find(first_q)?;
        return Some(rest[..end].trim().to_owned());
    }
    if s.len() >= 4 && s[..4].eq_ignore_ascii_case("url(") {
        let after = &s[4..];
        let mut q: Option<char> = None;
        let mut end = after.len();
        for (idx, ch) in after.char_indices() {
            if let Some(qc) = q {
                if ch == qc {
                    q = None;
                }
            } else if ch == '"' || ch == '\'' {
                q = Some(ch);
            } else if ch == ')' {
                end = idx;
                break;
            }
        }
        let inner = after[..end].trim();
        let unquoted = inner
            .strip_prefix('"')
            .and_then(|u| u.strip_suffix('"'))
            .or_else(|| inner.strip_prefix('\'').and_then(|u| u.strip_suffix('\'')))
            .unwrap_or(inner)
            .trim();
        if !unquoted.is_empty() {
            return Some(unquoted.to_owned());
        }
    }
    None
}

/// Extended named HTML character entity fallback beyond core punctuation/symbols.
pub fn decode_extra_entity(entity: &str) -> Option<char> {
    Some(match entity {
        "laquo" => '«',
        "raquo" => '»',
        "lsaquo" => '‹',
        "rsaquo" => '›',
        "deg" => '°',
        "euro" => '€',
        "yen" => '¥',
        "won" => '₩',
        "cent" => '¢',
        "pound" => '£',
        "curren" => '¤',
        "sect" => '§',
        "para" => '¶',
        "micro" => 'µ',
        "sup1" => '¹',
        "sup2" => '²',
        "sup3" => '³',
        "frac14" => '¼',
        "frac12" => '½',
        "frac34" => '¾',
        "iexcl" => '¡',
        "iquest" => '¿',
        "brvbar" => '¦',
        "uml" => '¨',
        "macr" => '¯',
        "acute" => '´',
        "cedil" => '¸',
        "ordf" => 'ª',
        "ordm" => 'º',
        "not" => '¬',
        "shy" => '\u{00AD}',
        "sbquo" => '‚',
        "bdquo" => '„',
        "dagger" => '†',
        "Dagger" => '‡',
        "permil" => '‰',
        "prime" => '′',
        "Prime" => '″',
        "oline" => '‾',
        "frasl" => '⁄',
        "minus" => '−',
        "lowast" => '∗',
        "radic" => '√',
        "infin" => '∞',
        "asymp" => '≈',
        "ne" => '≠',
        "equiv" => '≡',
        "le" => '≤',
        "ge" => '≥',
        "check" => '✓',
        "cross" => '✗',
        "starf" => '★',
        "star" => '☆',
        "hearts" => '♥',
        "spades" => '♠',
        "clubs" => '♣',
        "diams" => '♦',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwnj" => '\u{200C}',
        "zwj" => '\u{200D}',
        _ => return None,
    })
}

/// Extracts the first candidate URL from a `srcset` attribute (handling `data:` URIs with commas).
pub fn parse_srcset_first(srcset: &str) -> Option<&str> {
    let trimmed = srcset.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data:") {
        let end = trimmed
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(trimmed.len());
        let url = &trimmed[..end];
        return (!url.is_empty()).then_some(url);
    }
    for cand in trimmed.split(',') {
        let cand_t = cand.trim_start();
        if cand_t.is_empty() {
            continue;
        }
        let end = cand_t
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(cand_t.len());
        let url = &cand_t[..end];
        if !url.is_empty() {
            return Some(url);
        }
    }
    None
}

/// Resolves image source URL for an `<img>` element, checking `src`, lazy-loading attributes,
/// `srcset`, and enclosing `<picture><source srcset>` fallbacks.
pub fn resolve_image_src_attr(dom: &DomTree, img_node: NodeId, el: &ElementData) -> Option<String> {
    if let Some(src) = el.attr("src").map(str::trim).filter(|s| !s.is_empty()) {
        return Some(src.to_owned());
    }
    for attr in ["data-src", "data-lazy-src", "data-original"] {
        if let Some(v) = el.attr(attr).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(v.to_owned());
        }
    }
    for attr in ["srcset", "data-srcset"] {
        if let Some(raw) = el.attr(attr) {
            if let Some(first) = parse_srcset_first(raw) {
                return Some(first.to_owned());
            }
        }
    }
    if let Some(parent_id) = dom.node(img_node).parent {
        if dom
            .node(parent_id)
            .as_element()
            .is_some_and(|pe| pe.tag == "picture")
        {
            for child_id in dom.children(parent_id) {
                if let Some(ce) = dom.node(child_id).as_element() {
                    if ce.tag == "source" {
                        if let Some(first) = ce.attr("srcset").and_then(parse_srcset_first) {
                            return Some(first.to_owned());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Returns `true` if `id` is inside a `<template>` element subtree.
pub fn has_template_ancestor(dom: &DomTree, mut id: NodeId) -> bool {
    while let Some(pid) = dom.node(id).parent {
        if dom.node(pid).as_element().is_some_and(|el| el.tag == "template") {
            return true;
        }
        id = pid;
    }
    false
}

/// Collects unique image source URLs in document order, skipping `<template>` subtrees.
pub fn collect_all_image_sources(dom: &DomTree) -> Vec<String> {
    let mut srcs = Vec::new();
    let mut stack = vec![dom.root];
    while let Some(id) = stack.pop() {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "template" {
                continue;
            }
            if el.tag == "img" {
                if let Some(src) = resolve_image_src_attr(dom, id, el) {
                    if !srcs.contains(&src) {
                        srcs.push(src);
                    }
                }
            }
        }
        let mut c = dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = dom.node(cid).prev_sibling;
        }
    }
    srcs
}

/// Computes the maximum document-bottom Y coordinate of non-fixed, non-overflow-clipped flow
/// descendants so `html, body { height: 100%; }` documents remain scrollable when content overflows.
pub fn max_flow_content_bottom(lb: &LayoutBox, styles: &[ComputedStyle]) -> f32 {
    if lb.is_fixed {
        return 0.0;
    }
    let mut max_bottom = (lb.rect.y + lb.rect.height + lb.margin.bottom).max(0.0);
    let clips_descendants = lb
        .node_id
        .is_some_and(|nid| styles[nid.0].overflow != Overflow::Visible);
    if clips_descendants {
        return max_bottom;
    }
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::InlineBox(ib) => {
                max_bottom = max_bottom.max(max_flow_content_bottom(ib, styles));
            }
            InlineFragment::Text { rect, .. } | InlineFragment::BoxBg { rect, .. } => {
                max_bottom = max_bottom.max(rect.y + rect.height);
            }
            InlineFragment::Vector(_) => {}
        }
    }
    for child in &lb.children {
        max_bottom = max_bottom.max(max_flow_content_bottom(child, styles));
    }
    max_bottom
}
