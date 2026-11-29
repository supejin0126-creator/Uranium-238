use crate::engine::arena::NodeId;
use crate::engine::dom::DomTree;

/// Maximum open-element stack depth to prevent stack-overflow DoS on deeply nested HTML.
pub const MAX_DOM_DEPTH: usize = 256;

/// Parses HTML into a [`DomTree`], automatically parallelizing `<body>` chunks on large inputs.
pub fn parse_html(input: &str) -> DomTree {
    if input.len() >= super::html_fast::PARALLEL_HTML_THRESHOLD {
        if let Some(tree) = super::html_fast::try_parse_html_parallel(input) {
            return tree;
        }
    }
    parse_html_serial(input)
}

/// Single-pass serial HTML5-inspired tokenizer and tree builder.
pub fn parse_html_serial(input: &str) -> DomTree {
    let mut tree = DomTree::with_capacity((input.len() / 18).max(64));
    let mut parser = HtmlParser::new(input, &mut tree, MAX_DOM_DEPTH);
    parser.parse();
    tree
}

pub(crate) struct HtmlParser<'a, 't> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tree: &'t mut DomTree,
    stack: Vec<NodeId>,
    max_depth: usize,
    pub(crate) top_first: Option<NodeId>,
    pub(crate) top_last: Option<NodeId>,
}

impl<'a, 't> HtmlParser<'a, 't> {
    #[inline]
    pub(crate) fn new(input: &'a str, tree: &'t mut DomTree, max_depth: usize) -> Self {
        Self::with_stack(input, tree, Vec::with_capacity(32), max_depth)
    }

    #[inline]
    pub(crate) fn with_stack(input: &'a str, tree: &'t mut DomTree, stack: Vec<NodeId>, max_depth: usize) -> Self {
        Self { input, bytes: input.as_bytes(), pos: 0, tree, stack, max_depth, top_first: None, top_last: None }
    }

    #[inline]
    pub(crate) fn into_stack(self) -> Vec<NodeId> { self.stack }

    #[inline]
    fn append_node(&mut self, child: NodeId, is_text: bool) {
        if let Some(&parent) = self.stack.last() {
            if is_text { self.tree.append_child(parent, child); } else { self.tree.append_child_non_text(parent, child); }
        } else if self.tree.root.0 == usize::MAX {
            if is_text {
                if let Some(last) = self.top_last {
                    if self.tree.try_coalesce_text(last, child) { return; }
                }
            }
            let n = self.tree.node_mut(child);
            n.parent = Some(NodeId(usize::MAX));
            if let Some(last) = self.top_last {
                self.tree.node_mut(last).next_sibling = Some(child);
                self.tree.node_mut(child).prev_sibling = Some(last);
            } else {
                self.top_first = Some(child);
            }
            self.top_last = Some(child);
        } else if is_text {
            self.tree.append_child(self.tree.root, child);
        } else {
            self.tree.append_child_non_text(self.tree.root, child);
        }
    }

    pub(crate) fn parse(&mut self) {
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == b'<' { self.parse_markup(); } else { self.parse_text(); }
        }
    }

    fn parse_text(&mut self) {
        let start = self.pos;
        if let Some(rel) = find_byte_swar(self.bytes, start, self.bytes.len(), b'<') {
            self.pos = start + rel;
        } else {
            self.pos = self.bytes.len();
        }
        let raw = &self.input[start..self.pos];
        if !raw.is_empty() {
            let decoded = if raw.as_bytes().contains(&b'&') { decode_entities(raw) } else { raw.to_owned() };
            let text_id = self.tree.create_text(decoded);
            self.append_node(text_id, true);
        }
    }

    fn parse_markup(&mut self) {
        debug_assert_eq!(self.bytes[self.pos], b'<');
        if self.starts_with(b"<!--") { self.parse_comment(); return; }
        if self.starts_with(b"<!") || self.starts_with(b"<?") { self.skip_bang_or_pi(); return; }
        if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1] == b'/' { self.parse_end_tag(); return; }
        if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1].is_ascii_alphabetic() {
            self.parse_start_tag();
        } else {
            self.pos += 1;
            let text_id = self.tree.create_text("<".to_owned());
            self.append_node(text_id, true);
        }
    }

    #[inline]
    fn starts_with(&self, pat: &[u8]) -> bool { self.bytes[self.pos..].starts_with(pat) }

    fn parse_comment(&mut self) {
        self.pos += 4;
        let start = self.pos;
        let text = if let Some(rel) = self.bytes[start..].windows(3).position(|w| w == b"-->") {
            let t = self.input[start..start + rel].to_owned();
            self.pos = start + rel + 3;
            t
        } else {
            self.pos = self.bytes.len();
            self.input[start..].to_owned()
        };
        let cid = self.tree.create_comment(text);
        self.append_node(cid, false);
    }

    fn skip_bang_or_pi(&mut self) {
        self.pos += 2;
        if let Some(rel) = self.bytes[self.pos..].iter().position(|&b| b == b'>') {
            self.pos += rel + 1;
        } else {
            self.pos = self.bytes.len();
        }
    }

    fn parse_start_tag(&mut self) {
        self.pos += 1;
        let tag_start = self.pos;
        while self.pos < self.bytes.len() && is_tag_name_char(self.bytes[self.pos]) { self.pos += 1; }
        let tag = slice_to_ascii_lower(&self.input[tag_start..self.pos]);
        let mut attrs = Vec::new();
        let mut self_closing = false;

        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'>' {
            self.pos += 1;
        } else {
            loop {
                self.skip_ws();
                if self.pos >= self.bytes.len() { break; }
                let b = self.bytes[self.pos];
                if b == b'>' { self.pos += 1; break; }
                if b == b'/' {
                    self.pos += 1;
                    if self.pos < self.bytes.len() && self.bytes[self.pos] == b'>' {
                        self.pos += 1;
                        self_closing = true;
                        break;
                    }
                    continue;
                }
                if let Some((name, val)) = self.parse_attribute() {
                    attrs.push((name, val));
                } else {
                    self.advance_char();
                }
            }
        }

        self.handle_implicit_close(&tag);
        let is_void = self_closing || is_void_element(&tag);
        if is_void {
            let elem_id = self.tree.create_element(tag, attrs);
            self.append_node(elem_id, false);
            return;
        }

        let raw_kind = if tag == "script" { 1 } else if tag == "style" { 2 } else { 0 };
        let elem_id = self.tree.create_element(tag, attrs);
        self.append_node(elem_id, false);

        if raw_kind != 0 {
            let raw_text = self.consume_raw_text(if raw_kind == 1 { "script" } else { "style" });
            if !raw_text.is_empty() {
                let tid = self.tree.create_text(raw_text);
                self.tree.append_child(elem_id, tid);
            }
            return;
        }
        if self.stack.len() < self.max_depth { self.stack.push(elem_id); }
    }

    fn parse_attribute(&mut self) -> Option<(String, String)> {
        let name_start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == b'=' || b == b'>' || b == b'/' { break; }
            self.pos += 1;
        }
        if self.pos == name_start { return None; }
        let name = slice_to_ascii_lower(&self.input[name_start..self.pos]);
        self.skip_ws();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'=' {
            self.pos += 1;
            self.skip_ws();
            let raw_val = self.parse_attr_value_slice();
            let val = if raw_val.as_bytes().contains(&b'&') { decode_entities(raw_val) } else { raw_val.to_owned() };
            Some((name, val))
        } else {
            Some((name, String::new()))
        }
    }

    fn parse_attr_value_slice(&mut self) -> &'a str {
        if self.pos >= self.bytes.len() { return ""; }
        let quote = self.bytes[self.pos];
        if quote == b'"' || quote == b'\'' {
            self.pos += 1;
            let start = self.pos;
            if let Some(rel) = find_byte_swar(self.bytes, start, self.bytes.len(), quote) {
                self.pos = start + rel;
                let val = &self.input[start..self.pos];
                self.pos += 1;
                val
            } else {
                self.pos = self.bytes.len();
                &self.input[start..]
            }
        } else {
            let start = self.pos;
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                if b.is_ascii_whitespace() || b == b'>' { break; }
                self.pos += 1;
            }
            &self.input[start..self.pos]
        }
    }

    fn parse_end_tag(&mut self) {
        self.pos += 2;
        let start = self.pos;
        while self.pos < self.bytes.len() && is_tag_name_char(self.bytes[self.pos]) { self.pos += 1; }
        let raw_tag = &self.input[start..self.pos];
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'>' {
            self.pos += 1;
        } else if let Some(rel) = find_byte_swar(self.bytes, self.pos, self.bytes.len(), b'>') {
            self.pos += rel + 1;
        } else {
            self.pos = self.bytes.len();
        }
        if raw_tag.is_empty() { return; }

        if self.stack.last().is_some_and(|&nid| {
            self.tree.node(nid).as_element().is_some_and(|el| el.tag.eq_ignore_ascii_case(raw_tag))
        }) {
            self.stack.pop();
        } else if let Some(idx) = self.stack.iter().rposition(|&nid| {
            self.tree.node(nid).as_element().is_some_and(|el| el.tag.eq_ignore_ascii_case(raw_tag))
        }) {
            self.stack.truncate(idx);
        }
    }

    fn consume_raw_text(&mut self, end_tag: &str) -> String {
        let start = self.pos;
        let tag_bytes = end_tag.as_bytes();
        while let Some(rel) = find_byte_swar(self.bytes, self.pos, self.bytes.len(), b'<') {
            self.pos += rel;
            if self.pos + 2 + tag_bytes.len() <= self.bytes.len()
                && self.bytes[self.pos + 1] == b'/'
                && self.bytes[self.pos + 2..self.pos + 2 + tag_bytes.len()].eq_ignore_ascii_case(tag_bytes)
            {
                let after = self.pos + 2 + tag_bytes.len();
                if after == self.bytes.len() || self.bytes[after] == b'>' || self.bytes[after].is_ascii_whitespace() {
                    let content = self.input[start..self.pos].to_owned();
                    self.pos = after;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'>' { self.pos += 1; }
                    if self.pos < self.bytes.len() { self.pos += 1; }
                    return content;
                }
            }
            self.pos += 1;
        }
        let content = self.input[start..].to_owned();
        self.pos = self.bytes.len();
        content
    }

    fn handle_implicit_close(&mut self, new_tag: &str) {
        if let Some(&top_id) = self.stack.last() {
            if let Some(top_el) = self.tree.node(top_id).as_element() {
                if should_implicitly_close(&top_el.tag, new_tag) { self.stack.pop(); }
            }
        }
    }

    #[inline]
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() { self.pos += 1; }
    }

    #[inline]
    fn advance_char(&mut self) {
        if self.pos < self.bytes.len() {
            let rest = &self.input[self.pos..];
            if let Some(ch) = rest.chars().next() { self.pos += ch.len_utf8(); } else { self.pos = self.bytes.len(); }
        }
    }
}

#[inline]
fn slice_to_ascii_lower(s: &str) -> String {
    if s.bytes().any(|b| b.is_ascii_uppercase()) { s.to_ascii_lowercase() } else { s.to_owned() }
}

#[inline]
pub(crate) fn should_implicitly_close(top: &str, new_tag: &str) -> bool {
    match top {
        "p" => matches!(
            new_tag,
            "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li"
                | "table" | "section" | "article" | "header" | "footer" | "main" | "nav"
                | "aside" | "blockquote" | "pre" | "hr" | "form"
        ),
        "li" => new_tag == "li",
        "dt" | "dd" => matches!(new_tag, "dt" | "dd"),
        "td" | "th" => matches!(new_tag, "td" | "th" | "tr"),
        "tr" => new_tag == "tr",
        "option" => new_tag == "option",
        "head" => new_tag == "body",
        _ => false,
    }
}

#[inline]
pub(crate) fn is_tag_name_char(b: u8) -> bool {
    const LUT: [bool; 256] = {
        let mut t = [false; 256];
        let mut i = 0usize;
        while i < 256 {
            let c = i as u8;
            t[i] = c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b':';
            i += 1;
        }
        t
    };
    LUT[b as usize]
}

#[inline]
pub(crate) fn find_byte_swar(bytes: &[u8], pos: usize, end_limit: usize, needle: u8) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let rep = (needle as u64) * LO;
    let slice = &bytes[pos..end_limit];
    let mut i = 0usize;
    while i + 8 <= slice.len() {
        let w = u64::from_le_bytes([
            slice[i], slice[i + 1], slice[i + 2], slice[i + 3],
            slice[i + 4], slice[i + 5], slice[i + 6], slice[i + 7],
        ]);
        let x = w ^ rep;
        let hit = x.wrapping_sub(LO) & !x & HI;
        if hit != 0 {
            return Some(i + (hit.trailing_zeros() as usize >> 3));
        }
        i += 8;
    }
    while i < slice.len() {
        if slice[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub fn is_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input"
            | "link" | "meta" | "param" | "source" | "track" | "wbr"
    )
}

/// Decodes common named and numeric HTML character references.
pub fn decode_entities(input: &str) -> String {
    if !input.as_bytes().contains(&b'&') { return input.to_owned(); }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            if semi > 0 && semi <= 12 {
                if let Some(ch) = decode_entity(&after_amp[..semi]) {
                    out.push(ch);
                    rest = &after_amp[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        return char::from_u32(u32::from_str_radix(hex, 16).ok()?);
    }
    if let Some(dec) = entity.strip_prefix('#') {
        return char::from_u32(dec.parse::<u32>().ok()?);
    }
    Some(match entity {
        "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'',
        "nbsp" => '\u{00A0}', "ndash" => '–', "mdash" => '—', "middot" => '·', "bull" => '•',
        "copy" => '©', "reg" => '®', "trade" => '™', "hellip" => '…',
        "rarr" => '→', "larr" => '←', "uarr" => '↑', "darr" => '↓',
        "times" => '×', "divide" => '÷', "plusmn" => '±',
        "lsquo" => '‘', "rsquo" => '’', "ldquo" => '“', "rdquo" => '”',
        _ => return crate::engine::real_web::decode_extra_entity(entity),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_html5_with_entities_void_and_korean() {
        let html = r#"<!DOCTYPE html><html><head>
            <title>Uranium-238 테스트 &amp; Demo</title>
            <style>h1 { color: #ff0000; } /* </div> inside style */</style>
          </head><body>
            <h1 id="title" class="hero main">안녕하세요!</h1>
            <p>First para<br>Second line &lt;tag&gt; &#xAC00;
            <p>Unclosed paragraph auto-closes
            <div><a href="uranium://bench" data-fast>Click</a></div>
          </body></html>"#;
        let dom = parse_html(html);
        assert_eq!(dom.extract_title(), "Uranium-238 테스트 & Demo");
        assert!(dom.extract_styles().contains("color: #ff0000"));
        let h1 = dom.find_by_id("title").unwrap();
        assert_eq!(dom.collect_text(h1), "안녕하세요!");
        assert!(dom.node(h1).as_element().unwrap().has_class("hero"));
        let a = dom.find_first_tag(dom.root, "a").unwrap();
        let a_el = dom.node(a).as_element().unwrap();
        assert_eq!(a_el.attr("href"), Some("uranium://bench"));
        assert_eq!(a_el.attr("data-fast"), Some(""));
    }

    #[test]
    fn handles_malformed_unclosed_and_stray_tags() {
        let html = "<div><span>hello</div></b><p>world";
        let dom = parse_html(html);
        assert!(dom.find_first_tag(dom.root, "div").is_some());
        assert!(dom.find_first_tag(dom.root, "p").is_some());
        assert!(dom.collect_text(dom.root).contains("hello"));
        assert!(dom.collect_text(dom.root).contains("world"));
    }

    #[test]
    fn caps_deep_dom_nesting_and_keeps_first_duplicate_attr() {
        let dup_html = r#"<a id="first" id="second" href="uranium://welcome">OK</a>"#;
        let dup_dom = parse_html(dup_html);
        let a = dup_dom.find_by_id("first").expect("first id kept");
        assert!(dup_dom.find_by_id("second").is_none());
        assert_eq!(dup_dom.collect_text(a), "OK");

        let mut deep_html = String::new();
        for _ in 0..600 { deep_html.push_str("<div>"); }
        deep_html.push_str("<span>DeepText</span>");
        for _ in 0..600 { deep_html.push_str("</div>"); }
        let deep_dom = parse_html(&deep_html);
        let span = deep_dom.find_first_tag(deep_dom.root, "span").unwrap();
        let mut depth = 0usize;
        let mut cur = deep_dom.node(span).parent;
        while let Some(pid) = cur { depth += 1; cur = deep_dom.node(pid).parent; }
        assert!(depth <= MAX_DOM_DEPTH + 2);
        assert!(deep_dom.collect_text(deep_dom.root).contains("DeepText"));
    }
}
