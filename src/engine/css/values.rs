use std::collections::HashMap;

use super::colors::parse_color;
use super::selector_parse::is_ident_char;
use super::{Length, LengthOrAuto};
use crate::engine::Color;

const MAX_VAR_DEPTH: usize = 16;

#[derive(Clone, Copy)]
enum VarResult<'v> {
    Ok,
    Invalid,
    Cycle(&'v str),
}

/// Resolves `var(--name[, fallback])` references using `vars`, returning `None`
/// if an unprovided variable without fallback or a reference cycle is encountered.
pub fn resolve_css_vars(raw: &str, vars: &HashMap<String, String>) -> Option<String> {
    let mut visited = Vec::new();
    let mut out = String::new();
    match resolve_css_vars_into(raw, vars, 0, &mut visited, &mut out) {
        VarResult::Ok => Some(out),
        VarResult::Invalid | VarResult::Cycle(_) => None,
    }
}

/// Fast zero-copy/scratch-reusing `var(...)` resolver for style cascade hot paths.
pub fn resolve_css_vars_fast<'a>(
    raw: &'a str,
    vars: &'a HashMap<String, String>,
    scratch: &'a mut String,
) -> Option<&'a str> {
    let trimmed = raw.trim();
    if let Some(after) = strip_prefix_ci(trimmed, "var(") {
        if let Some(inside) = after.strip_suffix(')') {
            let name = inside.trim();
            if name.starts_with("--")
                && !inside.contains(',')
                && !inside.contains(')')
                && !inside.contains('(')
            {
                if let Some(val) = vars.get(name) {
                    if !contains_ci(val, "var(") && !val.trim().eq_ignore_ascii_case("initial") {
                        return Some(val.as_str());
                    }
                }
            }
        }
    }
    scratch.clear();
    let mut visited: Vec<&'a str> = Vec::new();
    match resolve_css_vars_into(raw, vars, 0, &mut visited, scratch) {
        VarResult::Ok => Some(scratch.as_str()),
        VarResult::Invalid | VarResult::Cycle(_) => None,
    }
}

fn resolve_css_vars_into<'v>(
    raw: &str,
    vars: &'v HashMap<String, String>,
    depth: usize,
    visited: &mut Vec<&'v str>,
    out: &mut String,
) -> VarResult<'v> {
    if depth > MAX_VAR_DEPTH {
        return VarResult::Invalid;
    }
    if !contains_ci(raw, "var(") {
        out.push_str(raw);
        return VarResult::Ok;
    }
    let bytes = raw.as_bytes();
    out.reserve(raw.len());
    let mut chunk_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 4 <= bytes.len()
            && bytes[i..i + 4].eq_ignore_ascii_case(b"var(")
            && (i == 0 || !is_ident_char(bytes[i - 1]))
        {
            out.push_str(&raw[chunk_start..i]);
            let inner_start = i + 4;
            let mut j = inner_start;
            let mut paren = 1usize;
            let mut quote: Option<u8> = None;
            while j < bytes.len() && paren > 0 {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == b'\\' && j + 1 < bytes.len() {
                        j += if bytes[j + 1] < 0x80 { 2 } else { 1 };
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                    j += 1;
                    continue;
                }
                match b {
                    b'"' | b'\'' => quote = Some(b),
                    b'(' => paren += 1,
                    b')' => {
                        paren -= 1;
                        if paren == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            if paren != 0 {
                return VarResult::Invalid;
            }
            let inside = &raw[inner_start..j];
            let (var_name, fallback) = split_var_args(inside);
            let var_name = var_name.trim();
            if !var_name.starts_with("--") {
                return VarResult::Invalid;
            }
            if let Some(&cycle_key) = visited.iter().find(|&&v| v == var_name) {
                return VarResult::Cycle(cycle_key);
            }
            let saved_len = out.len();
            let mut need_fallback = false;
            if let Some((k, val)) = vars.get_key_value(var_name) {
                if val.trim().eq_ignore_ascii_case("initial") {
                    need_fallback = true;
                } else if !contains_ci(val, "var(") {
                    out.push_str(val);
                } else {
                    visited.push(k.as_str());
                    let res = resolve_css_vars_into(val, vars, depth + 1, visited, out);
                    visited.pop();
                    match res {
                        VarResult::Ok => {}
                        VarResult::Invalid => {
                            out.truncate(saved_len);
                            need_fallback = true;
                        }
                        VarResult::Cycle(root) => {
                            out.truncate(saved_len);
                            if root == k.as_str() {
                                // All cycle members unwound; outer caller may use its fallback.
                                need_fallback = true;
                            } else {
                                return VarResult::Cycle(root);
                            }
                        }
                    }
                }
            } else {
                need_fallback = true;
            }
            if need_fallback {
                let Some(fb) = fallback else {
                    return VarResult::Invalid;
                };
                let fb = fb.trim();
                if !contains_ci(fb, "var(") {
                    out.push_str(fb);
                } else {
                    match resolve_css_vars_into(fb, vars, depth + 1, visited, out) {
                        VarResult::Ok => {}
                        err => {
                            out.truncate(saved_len);
                            return err;
                        }
                    }
                }
            }
            i = j + 1;
            chunk_start = i;
        } else {
            i += 1;
        }
    }
    if chunk_start < raw.len() {
        out.push_str(&raw[chunk_start..]);
    }
    VarResult::Ok
}

fn split_var_args(inside: &str) -> (&str, Option<&str>) {
    let bytes = inside.as_bytes();
    let mut paren = 0usize;
    let mut quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q && (i == 0 || bytes[i - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b',' if paren == 0 => return (&inside[..i], Some(&inside[i + 1..])),
            _ => {}
        }
    }
    (inside, None)
}

pub(super) fn parse_font_size(val: &str) -> Option<Length> {
    if let Some(len) = parse_length(val) {
        return Some(len);
    }
    if val.eq_ignore_ascii_case("xx-small") {
        Some(Length::Px(10.0))
    } else if val.eq_ignore_ascii_case("x-small") {
        Some(Length::Px(11.0))
    } else if val.eq_ignore_ascii_case("small") {
        Some(Length::Px(13.0))
    } else if val.eq_ignore_ascii_case("medium") {
        Some(Length::Px(16.0))
    } else if val.eq_ignore_ascii_case("large") {
        Some(Length::Px(18.0))
    } else if val.eq_ignore_ascii_case("x-large") {
        Some(Length::Px(24.0))
    } else if val.eq_ignore_ascii_case("xx-large") {
        Some(Length::Px(32.0))
    } else if val.eq_ignore_ascii_case("smaller") {
        Some(Length::Em(0.85))
    } else if val.eq_ignore_ascii_case("larger") {
        Some(Length::Em(1.2))
    } else {
        None
    }
}

pub(super) fn parse_border_shorthand(val: &str) -> (Option<Length>, Option<Color>) {
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed == "0" {
        return (Some(Length::Px(0.0)), None);
    }
    let mut width = None;
    let mut color = None;
    for tok in split_ws_respecting_parens(val) {
        if let Some(w) = parse_border_width_token(tok) {
            width = Some(w);
        } else if let Some(c) = parse_color(tok) {
            color = Some(c);
        }
    }
    (width, color)
}

fn parse_border_width_token(tok: &str) -> Option<Length> {
    if tok.eq_ignore_ascii_case("thin") {
        Some(Length::Px(1.0))
    } else if tok.eq_ignore_ascii_case("medium") {
        Some(Length::Px(3.0))
    } else if tok.eq_ignore_ascii_case("thick") {
        Some(Length::Px(5.0))
    } else {
        parse_length(tok)
    }
}

pub(super) fn parse_background_color_fallback(val: &str) -> Option<Color> {
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Some(Color::rgba(0, 0, 0, 0));
    }
    if let Some(c) = parse_color(trimmed) {
        return Some(c);
    }
    // Extract color inside linear-gradient(...) or radial-gradient(...) as a clean flat fallback
    if let Some(start) = trimmed.find('(') {
        if let Some(end) = trimmed.rfind(')') {
            if end > start {
                let inside = &trimmed[start + 1..end];
                for arg in split_top_level(inside, ',') {
                    for tok in split_ws_respecting_parens(arg.trim()) {
                        if let Some(c) = parse_color(tok) {
                            return Some(c);
                        }
                    }
                }
            }
        }
    }
    for tok in split_ws_respecting_parens(trimmed) {
        if let Some(c) = parse_color(tok) {
            return Some(c);
        }
    }
    None
}

pub fn parse_length_or_auto(val: &str) -> Option<LengthOrAuto> {
    let t = val.trim();
    if t.eq_ignore_ascii_case("auto") {
        Some(LengthOrAuto::Auto)
    } else {
        parse_length(t).map(LengthOrAuto::Length)
    }
}

#[inline]
pub(crate) fn starts_with_ci(s: &str, prefix: &str) -> bool {
    let pb = prefix.as_bytes();
    s.as_bytes()
        .get(..pb.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(pb))
}

#[inline]
pub(super) fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let pb = prefix.as_bytes();
    if s.len() >= pb.len()
        && s.as_bytes()[..pb.len()].eq_ignore_ascii_case(pb)
        && s.is_char_boundary(pb.len())
    {
        Some(&s[pb.len()..])
    } else {
        None
    }
}

#[inline]
pub(crate) fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let sb = suffix.as_bytes();
    if s.len() >= sb.len() {
        let idx = s.len() - sb.len();
        if s.as_bytes()[idx..].eq_ignore_ascii_case(sb) && s.is_char_boundary(idx) {
            return Some(&s[..idx]);
        }
    }
    None
}

#[inline]
pub(crate) fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

pub fn parse_length(val: &str) -> Option<Length> {
    let t = val.trim();
    if t.is_empty() {
        return None;
    }
    if t == "0" {
        return Some(Length::Px(0.0));
    }
    if starts_with_ci(t, "calc(") {
        if let Some(c) = super::calc::parse_calc(t) {
            return Some(Length::calc(c));
        }
    }
    if starts_with_ci(t, "min(") || starts_with_ci(t, "max(") || starts_with_ci(t, "clamp(") {
        if let Some(len) = super::ext_parse::eval_math_length_standalone(t) {
            return Some(len);
        }
    }
    if let Some(num) = strip_suffix_ci(t, "px") {
        return num.trim().parse::<f32>().ok().map(Length::Px);
    }
    if let Some(num) = t.strip_suffix('%') {
        return num.trim().parse::<f32>().ok().map(Length::Percent);
    }
    if let Some(num) = strip_suffix_ci(t, "rem") {
        return num.trim().parse::<f32>().ok().map(Length::Rem);
    }
    if let Some(num) = strip_suffix_ci(t, "em") {
        return num.trim().parse::<f32>().ok().map(Length::Em);
    }
    if let Some(num) = strip_suffix_ci(t, "vw") {
        return num.trim().parse::<f32>().ok().map(Length::Vw);
    }
    if let Some(num) = strip_suffix_ci(t, "vh") {
        return num.trim().parse::<f32>().ok().map(Length::Vh);
    }
    if let Some(num) = strip_suffix_ci(t, "pt") {
        return num.trim().parse::<f32>().ok().map(|v| Length::Px(v * 4.0 / 3.0));
    }
    if let Ok(n) = t.parse::<f32>() {
        if n == 0.0 {
            return Some(Length::Px(0.0));
        }
    }
    None
}

pub(super) fn parse_four_lengths(val: &str) -> Option<[Length; 4]> {
    let parts: Vec<Length> = split_ws_respecting_parens(val)
        .into_iter()
        .filter_map(parse_length)
        .collect();
    expand_four(&parts)
}

pub(super) fn parse_four_lengths_or_auto(val: &str) -> Option<[LengthOrAuto; 4]> {
    let parts: Vec<LengthOrAuto> = split_ws_respecting_parens(val)
        .into_iter()
        .filter_map(parse_length_or_auto)
        .collect();
    expand_four(&parts)
}

fn expand_four<T: Copy>(parts: &[T]) -> Option<[T; 4]> {
    match parts.len() {
        1 => Some([parts[0], parts[0], parts[0], parts[0]]),
        2 => Some([parts[0], parts[1], parts[0], parts[1]]),
        3 => Some([parts[0], parts[1], parts[2], parts[1]]),
        4 => Some([parts[0], parts[1], parts[2], parts[3]]),
        _ => None,
    }
}

pub(super) fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

pub(super) fn split_top_level(input: &str, delim: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut quote: Option<u8> = None;
    let bytes = input.as_bytes();
    let d_byte = delim as u8;

    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q && (i == 0 || bytes[i - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            _ if b == d_byte && paren == 0 && bracket == 0 => {
                parts.push(&input[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

pub(super) fn split_ws_respecting_parens(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let mut paren = 0usize;
    let bytes = input.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'(' {
            if start.is_none() {
                start = Some(i);
            }
            paren += 1;
        } else if b == b')' {
            paren = paren.saturating_sub(1);
        } else if b.is_ascii_whitespace() && paren == 0 {
            if let Some(s) = start.take() {
                parts.push(&input[s..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        parts.push(&input[s..]);
    }
    parts
}
