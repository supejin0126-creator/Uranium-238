use std::borrow::Cow;

use super::ext_parse::{
    compound_hover_focus, is_motion_or_sticky_decl, scan_paren_arg, selector_specificity,
    supports_condition_matches,
};
use super::font_face::{parse_font_face_rule, FontFaceRule};
use super::media::MediaQuery;
use super::motion::KeyframesRule;
use super::motion_parse::parse_keyframes_rule;
use super::properties::expand_property_resolved;
use super::values::{
    contains_ci, split_top_level, starts_with_ci, strip_quotes, strip_suffix_ci,
};
use super::{
    AttrOp, AttrSelector, Combinator, CompoundSelector, Declaration, Property, PseudoClass, Rule,
    Selector, Stylesheet,
};

const MAX_CSS_MEDIA_DEPTH: usize = 16;
const MAX_SELECTOR_DEPTH: usize = 16;

pub fn parse_stylesheet(input: &str) -> Stylesheet {
    let stripped = strip_comments(input);
    let mut media_queries = Vec::new();
    let mut keyframes = Vec::new();
    let mut font_faces = Vec::new();
    let mut parser = CssParser {
        src: &stripped,
        pos: 0,
        order: 0,
        media_depth: 0,
        media_chain: Vec::new(),
        media_queries: &mut media_queries,
        keyframes: &mut keyframes,
        font_faces: &mut font_faces,
    };
    let rules = parser.parse_rules();
    let mut has_hover = false;
    let mut has_focus = false;
    let mut has_motion_or_sticky = !keyframes.is_empty();
    let mut hover_segments = Vec::new();
    for (r_idx, r) in rules.iter().enumerate() {
        if !has_motion_or_sticky && r.declarations.iter().any(|d| is_motion_or_sticky_decl(&d.property)) {
            has_motion_or_sticky = true;
        }
        for (s_idx, sel) in r.selectors.iter().enumerate() {
            for (seg_idx, (_, comp)) in sel.segments.iter().enumerate() {
                let (uses_hover, uses_focus) = compound_hover_focus(comp);
                if uses_hover {
                    has_hover = true;
                    hover_segments.push((r_idx, s_idx, seg_idx));
                }
                if uses_focus {
                    has_focus = true;
                }
            }
        }
    }
    Stylesheet {
        rules, media_queries, keyframes, font_faces, has_hover, has_focus, has_motion_or_sticky, hover_segments,
    }
}

#[inline]
fn to_ascii_lower_cow(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(s.to_ascii_lowercase())
    } else {
        Cow::Borrowed(s)
    }
}

pub fn parse_inline_declarations(input: &str) -> Vec<Declaration> {
    let stripped = strip_comments(input);
    parse_declaration_block(&stripped)
}

fn strip_comments(input: &str) -> Cow<'_, str> {
    if !input.contains("/*") {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut chunk_start = 0usize;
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
            out.push_str(&input[chunk_start..i]);
            out.push(' ');
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() {
                i + 2
            } else {
                bytes.len()
            };
            chunk_start = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&input[chunk_start..]);
    Cow::Owned(out)
}

struct CssParser<'a, 'm> {
    src: &'a str,
    pos: usize,
    order: usize,
    media_depth: usize,
    media_chain: Vec<usize>,
    media_queries: &'m mut Vec<MediaQuery>,
    keyframes: &'m mut Vec<KeyframesRule>,
    font_faces: &'m mut Vec<FontFaceRule>,
}

impl<'a, 'm> CssParser<'a, 'm> {
    fn parse_rules(&mut self) -> Vec<Rule> {
        let mut rules = Vec::new();
        let bytes = self.src.as_bytes();
        loop {
            self.skip_ws();
            if self.pos >= bytes.len() {
                break;
            }
            if bytes[self.pos] == b'@' {
                self.parse_at_rule(&mut rules);
                continue;
            }
            let sel_start = self.pos;
            let mut quote: Option<u8> = None;
            while self.pos < bytes.len() {
                let b = bytes[self.pos];
                if let Some(q) = quote {
                    if b == b'\\' && self.pos + 1 < bytes.len() {
                        self.pos += if bytes[self.pos + 1] < 0x80 { 2 } else { 1 };
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                    self.pos += 1;
                    continue;
                }
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                    self.pos += 1;
                    continue;
                }
                if b == b'{' || b == b'}' {
                    break;
                }
                self.pos += 1;
            }
            if self.pos >= bytes.len() {
                break;
            }
            if bytes[self.pos] == b'}' {
                self.pos += 1;
                continue;
            }
            let sel_text = &self.src[sel_start..self.pos];
            self.pos += 1; // skip '{'
            let block_text = self.consume_block();
            let selectors = parse_selector_list(sel_text);
            if !selectors.is_empty() {
                let declarations = parse_declaration_block(block_text);
                if !declarations.is_empty() {
                    let source_order = self.order;
                    self.order += 1;
                    rules.push(Rule {
                        selectors,
                        declarations,
                        source_order,
                        media_chain: self.media_chain.clone(),
                    });
                }
            }
        }
        rules
    }

    fn parse_at_rule(&mut self, rules: &mut Vec<Rule>) {
        let start = self.pos;
        let bytes = self.src.as_bytes();
        let mut quote: Option<u8> = None;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if let Some(q) = quote {
                if b == b'\\' && self.pos + 1 < bytes.len() {
                    self.pos += if bytes[self.pos + 1] < 0x80 { 2 } else { 1 };
                    continue;
                }
                if b == q {
                    quote = None;
                }
                self.pos += 1;
                continue;
            }
            if b == b'"' || b == b'\'' {
                quote = Some(b);
                self.pos += 1;
                continue;
            }
            if b == b';' {
                self.pos += 1;
                return;
            }
            if b == b'{' {
                let header = self.src[start..self.pos].trim();
                self.pos += 1; // skip '{'
                let inner = self.consume_block();
                if self.media_depth < MAX_CSS_MEDIA_DEPTH && starts_with_ci(header, "@media") {
                    let mq = MediaQuery::parse(header);
                    let mq_idx = self.media_queries.len();
                    self.media_queries.push(mq);
                    let mut child_chain = self.media_chain.clone();
                    child_chain.push(mq_idx);
                    self.parse_nested(inner, child_chain, rules);
                } else if self.media_depth < MAX_CSS_MEDIA_DEPTH && starts_with_ci(header, "@layer") {
                    let chain = self.media_chain.clone();
                    self.parse_nested(inner, chain, rules);
                } else if self.media_depth < MAX_CSS_MEDIA_DEPTH
                    && starts_with_ci(header, "@supports")
                {
                    if supports_condition_matches(header) {
                        let chain = self.media_chain.clone();
                        self.parse_nested(inner, chain, rules);
                    }
                } else if starts_with_ci(header, "@font-face")
                    && header
                        .as_bytes()
                        .get(10)
                        .is_none_or(|b| b.is_ascii_whitespace())
                {
                    if let Some(ff) = parse_font_face_rule(inner) {
                        self.font_faces.push(ff);
                    }
                } else if let Some(kf) =
                    parse_keyframes_rule(header, inner, parse_declaration_block)
                {
                    if let Some(pos) = self.keyframes.iter().position(|k| k.name == kf.name) {
                        self.keyframes[pos] = kf;
                    } else {
                        self.keyframes.push(kf);
                    }
                }
                return;
            }
            self.pos += 1;
        }
    }

    fn parse_nested(&mut self, inner: &'a str, media_chain: Vec<usize>, rules: &mut Vec<Rule>) {
        let mut nested = CssParser {
            src: inner,
            pos: 0,
            order: self.order,
            media_depth: self.media_depth + 1,
            media_chain,
            media_queries: self.media_queries,
            keyframes: self.keyframes,
            font_faces: self.font_faces,
        };
        let mut inner_rules = nested.parse_rules();
        self.order = nested.order;
        rules.append(&mut inner_rules);
    }

    fn consume_block(&mut self) -> &'a str {
        let start = self.pos;
        let mut depth = 1usize;
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            match bytes[self.pos] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        let end = self.pos;
                        self.pos += 1;
                        return &self.src[start..end];
                    }
                }
                b'"' | b'\'' => {
                    let q = bytes[self.pos];
                    self.pos += 1;
                    while self.pos < bytes.len() && bytes[self.pos] != q {
                        if bytes[self.pos] == b'\\' && self.pos + 1 < bytes.len() {
                            self.pos += if bytes[self.pos + 1] < 0x80 { 2 } else { 1 };
                            continue;
                        }
                        self.pos += 1;
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        &self.src[start..]
    }

    #[inline]
    fn skip_ws(&mut self) {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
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
            out.push(sel);
        }
    }
    out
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
            b'>' => {
                pending_comb = Some(Combinator::Child);
                pos += 1;
                continue;
            }
            b'+' => {
                pending_comb = Some(Combinator::AdjacentSibling);
                pos += 1;
                continue;
            }
            b'~' => {
                pending_comb = Some(Combinator::GeneralSibling);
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

    if segments.is_empty() {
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
                while pos < bytes.len() && bytes[pos] != b']' {
                    pos += 1;
                }
                if pos >= bytes.len() {
                    return None;
                }
                let inner = &input[start..pos];
                pos += 1;
                if let Some(attr_sel) = parse_attr_selector(inner) {
                    comp.attrs.push(attr_sel);
                }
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
                let mut arg = None;
                if pos < bytes.len() && bytes[pos] == b'(' {
                    let (a, next) = scan_paren_arg(input, pos + 1);
                    arg = Some(a);
                    pos = next;
                }
                let pseudo = if is_pseudo_elem {
                    PseudoClass::NeverMatch
                } else {
                    match pname.as_ref() {
                        "root" => PseudoClass::Root,
                        "first-child" => PseudoClass::FirstChild,
                        "last-child" => PseudoClass::LastChild,
                        "link" => PseudoClass::Link,
                        "hover" => PseudoClass::Hover,
                        "focus" => PseudoClass::Focus,
                        "checked" => PseudoClass::Checked,
                        "nth-child" => parse_nth_child(arg.unwrap_or("")),
                        "is" | "where" | "not" if depth >= MAX_SELECTOR_DEPTH => {
                            PseudoClass::NeverMatch
                        }
                        "is" => PseudoClass::Is(parse_selector_list_depth(arg.unwrap_or(""), depth + 1)),
                        "where" => {
                            PseudoClass::Where(parse_selector_list_depth(arg.unwrap_or(""), depth + 1))
                        }
                        "not" => PseudoClass::Not(parse_selector_list_depth(arg.unwrap_or(""), depth + 1)),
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
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return None;
    }
    for (sym, op) in [
        ("^=", AttrOp::Prefix),
        ("$=", AttrOp::Suffix),
        ("*=", AttrOp::Contains),
        ("=", AttrOp::Equals),
    ] {
        if let Some(idx) = trimmed.find(sym) {
            let name = trimmed[..idx].trim().to_ascii_lowercase();
            let val = strip_quotes(trimmed[idx + sym.len()..].trim()).to_owned();
            return Some(AttrSelector {
                name,
                op,
                value: val,
            });
        }
    }
    Some(AttrSelector {
        name: trimmed.to_ascii_lowercase(),
        op: AttrOp::Exists,
        value: String::new(),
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
            _ => a_str.parse::<i32>().unwrap_or(0),
        };
        let b_str = s[n_pos + 1..].trim().replace(' ', "");
        let b = if b_str.is_empty() {
            0
        } else {
            b_str.parse::<i32>().unwrap_or(0)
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

fn parse_declaration_block(block: &str) -> Vec<Declaration> {
    let mut decls = Vec::new();
    for item in split_top_level(block, ';') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(colon) = trimmed.find(':') else {
            continue;
        };
        let raw_name = trimmed[..colon].trim();
        let mut val_raw = trimmed[colon + 1..].trim();
        let mut important = false;
        if let Some(stripped) = strip_suffix_ci(val_raw, "!important") {
            important = true;
            val_raw = stripped.trim();
        }
        if raw_name.starts_with("--") {
            decls.push(Declaration {
                property: Property::CustomVar {
                    name: raw_name.to_owned(),
                    value: val_raw.to_owned(),
                },
                important,
            });
            continue;
        }
        let prop = to_ascii_lower_cow(raw_name);
        if contains_ci(val_raw, "var(") {
            decls.push(Declaration {
                property: Property::DeferredVar {
                    prop: prop.into_owned(),
                    raw_val: val_raw.to_owned(),
                },
                important,
            });
            continue;
        }
        expand_property_resolved(prop.as_ref(), val_raw, important, &mut decls);
    }
    decls
}
