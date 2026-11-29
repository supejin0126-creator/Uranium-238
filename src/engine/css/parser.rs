use std::borrow::Cow;

use super::ext_parse::{is_motion_or_sticky_decl, supports_condition_matches};
use super::font_face::{parse_font_face_rule, FontFaceRule};
use super::media::MediaQuery;
use super::motion::KeyframesRule;
use super::motion_parse::parse_keyframes_rule;
use super::properties::expand_property_resolved;
use super::selector_parse::{compound_hover_focus, parse_selector_list, to_ascii_lower_cow};
use super::values::{contains_ci, split_top_level, starts_with_ci, strip_suffix_ci};
use super::{Declaration, Property, Rule, Stylesheet};

const MAX_CSS_MEDIA_DEPTH: usize = 16;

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
        if !has_motion_or_sticky
            && r.declarations
                .iter()
                .any(|d| is_motion_or_sticky_decl(&d.property))
        {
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
        rules,
        media_queries,
        keyframes,
        font_faces,
        has_hover,
        has_focus,
        has_motion_or_sticky,
        hover_segments,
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

#[inline]
fn is_at_keyword(header: &str, kw: &str) -> bool {
    starts_with_ci(header, kw)
        && header
            .as_bytes()
            .get(kw.len())
            .is_none_or(|&b| b.is_ascii_whitespace() || b == b'(')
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
                if self.media_depth < MAX_CSS_MEDIA_DEPTH && is_at_keyword(header, "@media") {
                    let mq = MediaQuery::parse(header);
                    let mq_idx = self.media_queries.len();
                    self.media_queries.push(mq);
                    let mut child_chain = self.media_chain.clone();
                    child_chain.push(mq_idx);
                    self.parse_nested(inner, child_chain, rules);
                } else if self.media_depth < MAX_CSS_MEDIA_DEPTH && is_at_keyword(header, "@layer")
                {
                    let chain = self.media_chain.clone();
                    self.parse_nested(inner, chain, rules);
                } else if self.media_depth < MAX_CSS_MEDIA_DEPTH
                    && is_at_keyword(header, "@supports")
                {
                    if supports_condition_matches(header) {
                        let chain = self.media_chain.clone();
                        self.parse_nested(inner, chain, rules);
                    }
                } else if is_at_keyword(header, "@font-face") {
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

fn strip_important_suffix(val: &str) -> Option<&str> {
    let before_kw = strip_suffix_ci(val.trim_end(), "important")?;
    let before_bang = before_kw.trim_end().strip_suffix('!')?;
    Some(before_bang.trim_end())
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
        if let Some(stripped) = strip_important_suffix(val_raw) {
            important = true;
            val_raw = stripped;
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
