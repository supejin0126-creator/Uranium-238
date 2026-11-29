use std::borrow::Cow;

use super::values::split_top_level;
use super::{
    AttrOp, AttrSelector, Combinator, CompoundSelector, PseudoClass, Selector, Specificity,
};

const MAX_SELECTOR_DEPTH: usize = 16;

#[inline]
pub(super) fn to_ascii_lower_cow(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(s.to_ascii_lowercase())
    } else {
        Cow::Borrowed(s)
    }
}

pub fn parse_selector_list(input: &str) -> Vec<Selector> {
    parse_selector_list_depth(input, 0)
}

fn parse_selector_list_depth(input: &str, depth: usize) -> Vec<Selector> {
    if depth > MAX_SELECTOR_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    for raw in split_top_level(input, ',') {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sel) = parse_selector(trimmed, depth) {
            if !selector_contains_never_match(&sel) {
                out.push(sel);
            }
        }
    }
    out
}

/// Strict selector list for `:not(...)`: every item must parse cleanly and contain no `NeverMatch`.
fn parse_not_selector_list(input: &str, depth: usize) -> Option<Vec<Selector>> {
    if depth > MAX_SELECTOR_DEPTH || input.trim().is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for raw in split_top_level(input, ',') {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let sel = parse_selector(trimmed, depth)?;
        if selector_contains_never_match(&sel) {
            return None;
        }
        out.push(sel);
    }
    (!out.is_empty()).then_some(out)
}

pub(super) fn selector_contains_never_match(sel: &Selector) -> bool {
    sel.segments.iter().any(|(_, comp)| {
        comp.pseudos.iter().any(|p| match p {
            PseudoClass::NeverMatch => true,
            PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
                sels.iter().any(selector_contains_never_match)
            }
            _ => false,
        })
    })
}

fn parse_selector(input: &str, depth: usize) -> Option<Selector> {
    let mut segments = Vec::new();
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut pending_comb: Option<Combinator> = None;

    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            if !segments.is_empty() && pending_comb.is_none() {
                pending_comb = Some(Combinator::Descendant);
            }
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        match bytes[pos] {
            b'>' | b'+' | b'~' => {
                if segments.is_empty()
                    || matches!(
                        pending_comb,
                        Some(
                            Combinator::Child
                                | Combinator::AdjacentSibling
                                | Combinator::GeneralSibling
                        )
                    )
                {
                    return None;
                }
                pending_comb = Some(match bytes[pos] {
                    b'>' => Combinator::Child,
                    b'+' => Combinator::AdjacentSibling,
                    _ => Combinator::GeneralSibling,
                });
                pos += 1;
                continue;
            }
            _ => {}
        }

        let (compound, next_pos) = parse_compound_selector(input, pos, depth)?;
        pos = next_pos;
        let comb = if segments.is_empty() {
            None
        } else {
            Some(pending_comb.unwrap_or(Combinator::Descendant))
        };
        pending_comb = None;
        segments.push((comb, compound));
    }

    if segments.is_empty()
        || matches!(
            pending_comb,
            Some(Combinator::Child | Combinator::AdjacentSibling | Combinator::GeneralSibling)
        )
    {
        return None;
    }

    let specificity = selector_specificity(&segments);
    Some(Selector {
        segments,
        specificity,
    })
}

fn parse_compound_selector(
    input: &str,
    mut pos: usize,
    depth: usize,
) -> Option<(CompoundSelector, usize)> {
    let bytes = input.as_bytes();
    let mut comp = CompoundSelector::default();
    let mut matched_any = false;

    if pos < bytes.len() && bytes[pos] == b'*' {
        matched_any = true;
        pos += 1;
    } else if pos < bytes.len() && is_ident_start(bytes[pos]) {
        let start = pos;
        while pos < bytes.len() && is_ident_char(bytes[pos]) {
            pos += 1;
        }
        comp.tag = Some(input[start..pos].to_ascii_lowercase());
        matched_any = true;
    }

    while pos < bytes.len() {
        match bytes[pos] {
            b'#' => {
                pos += 1;
                let start = pos;
                while pos < bytes.len() && is_ident_char(bytes[pos]) {
                    pos += 1;
                }
                if pos == start {
                    return None;
                }
                comp.id = Some(input[start..pos].to_owned());
                matched_any = true;
            }
            b'.' => {
                pos += 1;
                let start = pos;
                while pos < bytes.len() && is_ident_char(bytes[pos]) {
                    pos += 1;
                }
                if pos == start {
                    return None;
                }
                comp.classes.push(input[start..pos].to_owned());
                matched_any = true;
            }
            b'[' => {
                pos += 1;
                let start = pos;
                let mut quote: Option<u8> = None;
                while pos < bytes.len() {
                    let b = bytes[pos];
                    if let Some(q) = quote {
                        if b == b'\\' && pos + 1 < bytes.len() {
                            pos += if bytes[pos + 1] < 0x80 { 2 } else { 1 };
                            continue;
                        }
                        if b == q {
                            quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        quote = Some(b);
                    } else if b == b']' {
                        break;
                    }
                    pos += 1;
                }
                if pos >= bytes.len() || quote.is_some() {
                    return None;
                }
                let inner = &input[start..pos];
                pos += 1;
                let attr_sel = parse_attr_selector(inner)?;
                comp.attrs.push(attr_sel);
                matched_any = true;
            }
            b':' => {
                pos += 1;
                let is_pseudo_elem = pos < bytes.len() && bytes[pos] == b':';
                if is_pseudo_elem {
                    pos += 1;
                }
                let start = pos;
                while pos < bytes.len() && is_ident_char(bytes[pos]) {
                    pos += 1;
                }
                let pname = to_ascii_lower_cow(&input[start..pos]);
                let mut has_paren = false;
                let mut arg = None;
                if pos < bytes.len() && bytes[pos] == b'(' {
                    has_paren = true;
                    let (a, next) = scan_paren_arg(input, pos + 1)?;
                    arg = Some(a);
                    pos = next;
                }
                let pseudo = if is_pseudo_elem || pname.is_empty() {
                    PseudoClass::NeverMatch
                } else {
                    match (pname.as_ref(), has_paren) {
                        ("root", false) => PseudoClass::Root,
                        ("first-child", false) => PseudoClass::FirstChild,
                        ("last-child", false) => PseudoClass::LastChild,
                        ("link", false) => PseudoClass::Link,
                        ("hover", false) => PseudoClass::Hover,
                        ("focus", false) => PseudoClass::Focus,
                        ("checked", false) => PseudoClass::Checked,
                        ("nth-child", true) => parse_nth_child(arg.unwrap_or("")),
                        ("is" | "where" | "not", true) if depth >= MAX_SELECTOR_DEPTH => {
                            PseudoClass::NeverMatch
                        }
                        ("is", true) => {
                            let list = parse_selector_list_depth(arg.unwrap_or(""), depth + 1);
                            if list.is_empty() {
                                PseudoClass::NeverMatch
                            } else {
                                PseudoClass::Is(list)
                            }
                        }
                        ("where", true) => {
                            let list = parse_selector_list_depth(arg.unwrap_or(""), depth + 1);
                            if list.is_empty() {
                                PseudoClass::NeverMatch
                            } else {
                                PseudoClass::Where(list)
                            }
                        }
                        ("not", true) => parse_not_selector_list(arg.unwrap_or(""), depth + 1)
                            .map(PseudoClass::Not)
                            .unwrap_or(PseudoClass::NeverMatch),
                        _ => PseudoClass::NeverMatch,
                    }
                };
                comp.pseudos.push(pseudo);
                matched_any = true;
            }
            _ => break,
        }
    }

    if matched_any {
        Some((comp, pos))
    } else {
        None
    }
}

fn parse_attr_selector(inner: &str) -> Option<AttrSelector> {
    let s = inner.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !matches!(bytes[i], b'=' | b'~' | b'|' | b'^' | b'$' | b'*')
    {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    let name = s[..i].to_ascii_lowercase();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return Some(AttrSelector {
            name,
            op: AttrOp::Exists,
            value: String::new(),
            case_insensitive: false,
        });
    }
    let (op, op_len) = match bytes[i] {
        b'=' => (AttrOp::Equals, 1),
        b'~' if bytes.get(i + 1) == Some(&b'=') => (AttrOp::WordMatch, 2),
        b'|' if bytes.get(i + 1) == Some(&b'=') => (AttrOp::DashMatch, 2),
        b'^' if bytes.get(i + 1) == Some(&b'=') => (AttrOp::Prefix, 2),
        b'$' if bytes.get(i + 1) == Some(&b'=') => (AttrOp::Suffix, 2),
        b'*' if bytes.get(i + 1) == Some(&b'=') => (AttrOp::Contains, 2),
        _ => return None,
    };
    i += op_len;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let value = if bytes[i] == b'"' || bytes[i] == b'\'' {
        let q = bytes[i];
        i += 1;
        let mut val = String::new();
        let mut closed = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                let next = s[i + 1..].chars().next()?;
                val.push(next);
                i += 1 + next.len_utf8();
                continue;
            }
            if bytes[i] == q {
                i += 1;
                closed = true;
                break;
            }
            let ch = s[i..].chars().next()?;
            val.push(ch);
            i += ch.len_utf8();
        }
        if !closed {
            return None;
        }
        val
    } else {
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        s[start..i].to_owned()
    };
    let rest = s[i..].trim();
    let case_insensitive = if rest.is_empty() || rest.eq_ignore_ascii_case("s") {
        false
    } else if rest.eq_ignore_ascii_case("i") {
        true
    } else {
        return None;
    };
    Some(AttrSelector {
        name,
        op,
        value,
        case_insensitive,
    })
}

fn parse_nth_child(arg: &str) -> PseudoClass {
    let s_cow = to_ascii_lower_cow(arg.trim());
    let s = s_cow.as_ref();
    if s == "odd" {
        return PseudoClass::NthChild(2, 1);
    }
    if s == "even" {
        return PseudoClass::NthChild(2, 0);
    }
    if let Ok(n) = s.parse::<i32>() {
        return PseudoClass::NthChild(0, n);
    }
    if let Some(n_pos) = s.find('n') {
        let a_str = s[..n_pos].trim();
        let a = match a_str {
            "" | "+" => 1,
            "-" => -1,
            _ => match a_str.parse::<i32>() {
                Ok(v) => v,
                Err(_) => return PseudoClass::NeverMatch,
            },
        };
        let b_str = s[n_pos + 1..].trim().replace(' ', "");
        let b = if b_str.is_empty() {
            0
        } else {
            match b_str.parse::<i32>() {
                Ok(v) => v,
                Err(_) => return PseudoClass::NeverMatch,
            }
        };
        return PseudoClass::NthChild(a, b);
    }
    PseudoClass::NeverMatch
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'-'
}

#[inline]
pub(super) fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn max_selector_specificity(sels: &[Selector]) -> Specificity {
    sels.iter().map(|s| s.specificity).max().unwrap_or_default()
}

fn selector_specificity(segments: &[(Option<Combinator>, CompoundSelector)]) -> Specificity {
    let mut sp = Specificity::default();
    for (_, comp) in segments {
        if comp.id.is_some() {
            sp.ids = sp.ids.saturating_add(1);
        }
        sp.classes = sp
            .classes
            .saturating_add((comp.classes.len() + comp.attrs.len()) as u16);
        for p in &comp.pseudos {
            match p {
                PseudoClass::Where(_) => {}
                PseudoClass::Is(sels) | PseudoClass::Not(sels) => {
                    let sub = max_selector_specificity(sels);
                    sp.ids = sp.ids.saturating_add(sub.ids);
                    sp.classes = sp.classes.saturating_add(sub.classes);
                    sp.tags = sp.tags.saturating_add(sub.tags);
                }
                _ => sp.classes = sp.classes.saturating_add(1),
            }
        }
        if comp.tag.is_some() {
            sp.tags = sp.tags.saturating_add(1);
        }
    }
    sp
}

fn scan_paren_arg(input: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    let mut pos = start;
    let mut depth = 1usize;
    let mut quote: Option<u8> = None;
    while pos < bytes.len() && depth > 0 {
        let b = bytes[pos];
        if let Some(q) = quote {
            if b == b'\\' && pos + 1 < bytes.len() {
                pos += if bytes[pos + 1] < 0x80 { 2 } else { 1 };
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some((input[start..pos].trim(), pos + 1));
            }
        }
        pos += 1;
    }
    None
}

pub(super) fn compound_hover_focus(comp: &CompoundSelector) -> (bool, bool) {
    let (mut h, mut f) = (false, false);
    for p in &comp.pseudos {
        match p {
            PseudoClass::Hover => h = true,
            PseudoClass::Focus => f = true,
            PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
                for s in sels {
                    for (_, c) in &s.segments {
                        let (ch, cf) = compound_hover_focus(c);
                        h |= ch;
                        f |= cf;
                    }
                }
            }
            _ => {}
        }
    }
    (h, f)
}
