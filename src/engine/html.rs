use crate::engine::arena::NodeId;
use crate::engine::dom::DomTree;

/// Maximum open-element stack depth to prevent stack-overflow DoS on deeply nested HTML.
pub const MAX_DOM_DEPTH: usize = 256;

/// Single-pass HTML5-inspired tokenizer and tree builder.
pub fn parse_html(input: &str) -> DomTree {
    let mut tree = DomTree::with_capacity((input.len() / 24).clamp(32, 2_097_152));
    let mut parser = HtmlParser {
        input,
        bytes: input.as_bytes(),
        pos: 0,
        tree: &mut tree,
        stack: Vec::with_capacity(32),
    };
    parser.parse();
    tree
}

struct HtmlParser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tree: &'a mut DomTree,
    stack: Vec<(String, NodeId)>,
}

impl<'a> HtmlParser<'a> {
    #[inline]
    fn current_parent(&self) -> NodeId {
        self.stack.last().map(|(_, id)| *id).unwrap_or(self.tree.root)
    }

    fn parse(&mut self) {
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == b'<' {
                self.parse_markup();
            } else {
                self.parse_text();
            }
        }
    }

    fn parse_text(&mut self) {
        let start = self.pos;
        if let Some(rel) = self.bytes[start..].iter().position(|&b| b == b'<') {
            self.pos = start + rel;
        } else {
            self.pos = self.bytes.len();
        }
        let raw = &self.input[start..self.pos];
        if !raw.is_empty() {
            let decoded = if raw.as_bytes().contains(&b'&') {
                decode_entities(raw)
            } else {
                raw.to_owned()
            };
            let parent = self.current_parent();
            let text_id = self.tree.create_text(decoded);
            self.tree.append_child(parent, text_id);
        }
    }

    fn parse_markup(&mut self) {
        debug_assert_eq!(self.bytes[self.pos], b'<');
        if self.starts_with("<!--") {
            self.parse_comment();
            return;
        }
        if self.starts_with("<!") || self.starts_with("<?") {
            self.skip_bang_or_pi();
            return;
        }
        if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1] == b'/' {
            self.parse_end_tag();
            return;
        }
        // Must start an ASCII tag name after '<', otherwise treat '<' as literal text.
        if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1].is_ascii_alphabetic() {
            self.parse_start_tag();
        } else {
            self.pos += 1;
            let parent = self.current_parent();
            let text_id = self.tree.create_text("<".to_owned());
            self.tree.append_child(parent, text_id);
        }
    }

    #[inline]
    fn starts_with(&self, pat: &str) -> bool {
        self.bytes[self.pos..].starts_with(pat.as_bytes())
    }

    fn parse_comment(&mut self) {
        self.pos += 4; // skip "<!--"
        let start = self.pos;
        while self.pos + 2 < self.bytes.len() {
            if &self.bytes[self.pos..self.pos + 3] == b"-->" {
                let text = self.input[start..self.pos].to_owned();
                self.pos += 3;
                let parent = self.current_parent();
                let cid = self.tree.create_comment(text);
                self.tree.append_child(parent, cid);
                return;
            }
            self.pos += 1;
        }
        // Unterminated comment: consume to EOF
        let text = self.input[start..].to_owned();
        self.pos = self.bytes.len();
        let parent = self.current_parent();
        let cid = self.tree.create_comment(text);
        self.tree.append_child(parent, cid);
    }

    fn skip_bang_or_pi(&mut self) {
        self.pos += 2;
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == b'>' {
                self.pos += 1;
                return;
            }
            self.pos += 1;
        }
    }

    fn parse_start_tag(&mut self) {
        self.pos += 1; // skip '<'
        let tag_start = self.pos;
        while self.pos < self.bytes.len() && is_tag_name_char(self.bytes[self.pos]) {
            self.pos += 1;
        }
        let tag = self.input[tag_start..self.pos].to_ascii_lowercase();
        let mut attrs = Vec::new();
        let mut self_closing = false;

        loop {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                break;
            }
            let b = self.bytes[self.pos];
            if b == b'>' {
                self.pos += 1;
                break;
            }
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
                // Unexpected character inside tag, advance safely
                self.advance_char();
            }
        }

        self.handle_implicit_close(&tag);

        let is_void = self_closing || is_void_element(&tag);
        let parent = self.current_parent();
        if is_void {
            let elem_id = self.tree.create_element(tag, attrs);
            self.tree.append_child(parent, elem_id);
            return;
        }

        let is_raw = tag == "script" || tag == "style";
        let elem_id = self.tree.create_element(tag.clone(), attrs);
        self.tree.append_child(parent, elem_id);

        if is_raw {
            let raw_text = self.consume_raw_text(&tag);
            if !raw_text.is_empty() {
                let tid = self.tree.create_text(raw_text);
                self.tree.append_child(elem_id, tid);
            }
            return;
        }

        if self.stack.len() < MAX_DOM_DEPTH {
            self.stack.push((tag, elem_id));
        }
    }

    fn parse_attribute(&mut self) -> Option<(String, String)> {
        let name_start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == b'=' || b == b'>' || b == b'/' {
                break;
            }
            self.pos += 1;
        }
        if self.pos == name_start {
            return None;
        }
        let name_slice = &self.input[name_start..self.pos];
        let name = if name_slice.bytes().any(|b| b.is_ascii_uppercase()) {
            name_slice.to_ascii_lowercase()
        } else {
            name_slice.to_owned()
        };
        self.skip_ws();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'=' {
            self.pos += 1;
            self.skip_ws();
            let raw_val = self.parse_attr_value_slice();
            let val = if raw_val.as_bytes().contains(&b'&') {
                decode_entities(raw_val)
            } else {
                raw_val.to_owned()
            };
            Some((name, val))
        } else {
            Some((name, String::new()))
        }
    }

    fn parse_attr_value_slice(&mut self) -> &'a str {
        if self.pos >= self.bytes.len() {
            return "";
        }
        let quote = self.bytes[self.pos];
        if quote == b'"' || quote == b'\'' {
            self.pos += 1;
            let start = self.pos;
            if let Some(rel) = self.bytes[start..].iter().position(|&b| b == quote) {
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
                if b.is_ascii_whitespace() || b == b'>' {
                    break;
                }
                self.pos += 1;
            }
            &self.input[start..self.pos]
        }
    }

    fn parse_end_tag(&mut self) {
        self.pos += 2; // skip "</"
        let start = self.pos;
        while self.pos < self.bytes.len() && is_tag_name_char(self.bytes[self.pos]) {
            self.pos += 1;
        }
        let raw_tag = &self.input[start..self.pos];
        if let Some(rel) = self.bytes[self.pos..].iter().position(|&b| b == b'>') {
            self.pos += rel + 1;
        } else {
            self.pos = self.bytes.len();
        }

        if raw_tag.is_empty() {
            return;
        }

        // Unwind stack to matching open tag if present without allocating a String.
        if let Some(idx) = self
            .stack
            .iter()
            .rposition(|(t, _)| t.eq_ignore_ascii_case(raw_tag))
        {
            self.stack.truncate(idx);
        }
    }

    fn consume_raw_text(&mut self, end_tag: &str) -> String {
        let start = self.pos;
        let tag_bytes = end_tag.as_bytes();
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == b'<'
                && self.pos + 2 + tag_bytes.len() <= self.bytes.len()
                && self.bytes[self.pos + 1] == b'/'
                && self.bytes[self.pos + 2..self.pos + 2 + tag_bytes.len()]
                    .eq_ignore_ascii_case(tag_bytes)
            {
                let after = self.pos + 2 + tag_bytes.len();
                if after == self.bytes.len()
                    || self.bytes[after] == b'>'
                    || self.bytes[after].is_ascii_whitespace()
                {
                    let content = self.input[start..self.pos].to_owned();
                    self.pos = after;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'>' {
                        self.pos += 1;
                    }
                    if self.pos < self.bytes.len() {
                        self.pos += 1;
                    }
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
        if let Some((top, _)) = self.stack.last() {
            let should_close = match top.as_str() {
                "p" => matches!(
                    new_tag,
                    "p" | "div"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "ul"
                        | "ol"
                        | "li"
                        | "table"
                        | "section"
                        | "article"
                        | "header"
                        | "footer"
                        | "main"
                        | "nav"
                        | "aside"
                        | "blockquote"
                        | "pre"
                        | "hr"
                        | "form"
                ),
                "li" => new_tag == "li",
                "dt" | "dd" => matches!(new_tag, "dt" | "dd"),
                "td" | "th" => matches!(new_tag, "td" | "th" | "tr"),
                "tr" => new_tag == "tr",
                "option" => new_tag == "option",
                "head" => new_tag == "body",
                _ => false,
            };
            if should_close {
                self.stack.pop();
            }
        }
    }

    #[inline]
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    #[inline]
    fn advance_char(&mut self) {
        if self.pos < self.bytes.len() {
            let rest = &self.input[self.pos..];
            if let Some(ch) = rest.chars().next() {
                self.pos += ch.len_utf8();
            } else {
                self.pos = self.bytes.len();
            }
        }
    }
}

#[inline]
fn is_tag_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':'
}

#[inline]
pub fn is_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Decodes common named and numeric HTML character references.
pub fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            // Reasonable max entity length check so stray '&' doesn't eat huge chunks.
            if semi > 0 && semi <= 12 {
                let entity = &after_amp[..semi];
                if let Some(ch) = decode_entity(entity) {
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
        let code = u32::from_str_radix(hex, 16).ok()?;
        return char::from_u32(code);
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        return char::from_u32(code);
    }
    Some(match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{00A0}',
        "ndash" => '–',
        "mdash" => '—',
        "middot" => '·',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "rarr" => '→',
        "larr" => '←',
        "uarr" => '↑',
        "darr" => '↓',
        "times" => '×',
        "divide" => '÷',
        "plusmn" => '±',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => return crate::engine::real_web::decode_extra_entity(entity),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_html5_with_entities_void_and_korean() {
        let html = r#"<!DOCTYPE html>
        <html>
          <head>
            <title>tWFWB 테스트 &amp; Demo</title>
            <style>h1 { color: #ff0000; } /* </div> inside style */</style>
          </head>
          <body>
            <h1 id="title" class="hero main">안녕하세요!</h1>
            <p>First para<br>Second line &lt;tag&gt; &#xAC00;
            <p>Unclosed paragraph auto-closes
            <div><a href="twfwb://bench" data-fast>Click</a></div>
          </body>
        </html>"#;
        let dom = parse_html(html);
        assert_eq!(dom.extract_title(), "tWFWB 테스트 & Demo");
        assert!(dom.extract_styles().contains("color: #ff0000"));
        let h1 = dom.find_by_id("title").unwrap();
        assert_eq!(dom.collect_text(h1), "안녕하세요!");
        assert!(dom.node(h1).as_element().unwrap().has_class("hero"));
        let a = dom.find_first_tag(dom.root, "a").unwrap();
        let a_el = dom.node(a).as_element().unwrap();
        assert_eq!(a_el.attr("href"), Some("twfwb://bench"));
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
        let dup_html = r#"<a id="first" id="second" href="twfwb://welcome">OK</a>"#;
        let dup_dom = parse_html(dup_html);
        let a = dup_dom.find_by_id("first").expect("first id kept");
        assert!(dup_dom.find_by_id("second").is_none());
        assert_eq!(dup_dom.collect_text(a), "OK");

        let mut deep_html = String::new();
        for _ in 0..600 {
            deep_html.push_str("<div>");
        }
        deep_html.push_str("<span>DeepText</span>");
        for _ in 0..600 {
            deep_html.push_str("</div>");
        }
        let deep_dom = parse_html(&deep_html);
        // Walk from DeepText parent chain to verify tree depth <= MAX_DOM_DEPTH + 2
        let span = deep_dom.find_first_tag(deep_dom.root, "span").unwrap();
        let mut depth = 0usize;
        let mut cur = deep_dom.node(span).parent;
        while let Some(pid) = cur {
            depth += 1;
            cur = deep_dom.node(pid).parent;
        }
        assert!(depth <= MAX_DOM_DEPTH + 2);
        assert!(deep_dom.collect_text(deep_dom.root).contains("DeepText"));
    }
}
