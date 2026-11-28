use crate::engine::arena::{Arena, NodeId};

/// Element-specific payload stored inside a DOM node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementData {
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, String)>,
}

impl ElementData {
    pub fn new(tag: String, raw_attrs: Vec<(String, String)>) -> Self {
        if raw_attrs.is_empty() {
            return Self { tag, id: None, classes: Vec::new(), attrs: Vec::new() };
        }
        let (mut attrs, mut id, mut classes) = (Vec::with_capacity(raw_attrs.len()), None, Vec::new());
        let check_dup = raw_attrs.len() > 1;
        // HTML5 rule: on duplicate attribute names, keep the first attribute only.
        for (k, v) in raw_attrs {
            if check_dup && attrs.iter().any(|(ek, _)| ek == &k) { continue; }
            if k == "id" && !v.is_empty() {
                id = Some(v.clone());
            } else if k == "class" {
                for cls in v.split_whitespace() {
                    if !cls.is_empty() && !classes.iter().any(|c| c == cls) {
                        classes.push(cls.to_owned());
                    }
                }
            }
            attrs.push((k, v));
        }
        Self { tag, id, classes, attrs }
    }

    #[inline]
    pub fn attr(&self, name: &str) -> Option<&str> {
        for (k, v) in &self.attrs {
            if k.eq_ignore_ascii_case(name) {
                return Some(v.as_str());
            }
        }
        None
    }

    #[inline]
    pub fn has_class(&self, class_name: &str) -> bool {
        self.classes.iter().any(|c| c == class_name)
    }

    #[inline]
    pub fn inline_style(&self) -> Option<&str> {
        self.attr("style")
    }

    pub fn set_attr(&mut self, name: &str, value: String) {
        let lower = name.to_ascii_lowercase();
        if lower == "id" {
            self.id = if value.is_empty() {
                None
            } else {
                Some(value.clone())
            };
        } else if lower == "class" {
            self.classes.clear();
            for cls in value.split_whitespace() {
                if !cls.is_empty() && !self.classes.iter().any(|c| c == cls) {
                    self.classes.push(cls.to_owned());
                }
            }
        }
        for (k, v) in &mut self.attrs {
            if k.eq_ignore_ascii_case(&lower) {
                *v = value;
                return;
            }
        }
        self.attrs.push((lower, value));
    }

    pub fn remove_attr(&mut self, name: &str) -> bool {
        if name.eq_ignore_ascii_case("id") {
            self.id = None;
        } else if name.eq_ignore_ascii_case("class") {
            self.classes.clear();
        }
        let before = self.attrs.len();
        self.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.attrs.len() != before
    }

    pub fn sync_class_attr(&mut self) {
        let joined = self.classes.join(" ");
        for (k, v) in &mut self.attrs {
            if k.eq_ignore_ascii_case("class") {
                *v = joined;
                return;
            }
        }
        if !joined.is_empty() {
            self.attrs.push(("class".to_owned(), joined));
        }
    }

    pub fn get_style_prop(&self, prop_kebab: &str) -> String {
        let Some(raw) = self.inline_style() else {
            return String::new();
        };
        for decl in raw.split(';') {
            if let Some((k, v)) = decl.split_once(':') {
                if k.trim().eq_ignore_ascii_case(prop_kebab) {
                    return v.trim().to_owned();
                }
            }
        }
        String::new()
    }

    pub fn set_style_prop(&mut self, prop_kebab: &str, val: &str) {
        let mut pairs: Vec<(String, String)> = Vec::new();
        if let Some(raw) = self.inline_style() {
            for decl in raw.split(';') {
                if let Some((k, v)) = decl.split_once(':') {
                    let kt = k.trim();
                    let vt = v.trim();
                    if !kt.is_empty() {
                        pairs.push((kt.to_ascii_lowercase(), vt.to_owned()));
                    }
                }
            }
        }
        let key = prop_kebab.trim().to_ascii_lowercase();
        let val_t = val.trim();
        if val_t.is_empty() {
            pairs.retain(|(k, _)| k != &key);
        } else if let Some((_, existing_v)) = pairs.iter_mut().find(|(k, _)| k == &key) {
            *existing_v = val_t.to_owned();
        } else {
            pairs.push((key, val_t.to_owned()));
        }
        let rebuilt = pairs
            .into_iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("; ");
        self.set_attr("style", rebuilt);
    }
}

/// Kind of DOM node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Element(ElementData),
    Text(String),
    Comment(String),
}

/// A single node stored inside [`DomTree`]'s contiguous arena.
#[derive(Debug, Clone)]
pub struct DomNode {
    pub kind: NodeKind,
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub prev_sibling: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
}

impl DomNode {
    #[inline]
    fn new(kind: NodeKind) -> Self {
        Self {
            kind,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
        }
    }

    #[inline]
    pub fn as_element(&self) -> Option<&ElementData> {
        match &self.kind {
            NodeKind::Element(data) => Some(data),
            _ => None,
        }
    }

    #[inline]
    pub fn as_element_mut(&mut self) -> Option<&mut ElementData> {
        match &mut self.kind {
            NodeKind::Element(data) => Some(data),
            _ => None,
        }
    }

    #[inline]
    pub fn as_text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

/// Zero-allocation iterator over a node's direct children.
pub struct ChildIter<'a> {
    tree: &'a DomTree,
    next: Option<NodeId>,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let cur = self.next?;
        self.next = self.tree.node(cur).next_sibling;
        Some(cur)
    }
}

/// Arena-backed DOM tree using intrusive child/sibling links.
#[derive(Debug, Clone)]
pub struct DomTree {
    arena: Arena<DomNode>,
    pub root: NodeId,
    style_nodes: Vec<NodeId>,
    pub(crate) has_script: bool,
    pub(crate) has_template: bool,
}

impl Default for DomTree {
    fn default() -> Self { Self::new() }
}

impl DomTree {
    pub fn new() -> Self { Self::with_capacity(64) }

    pub fn with_capacity(capacity: usize) -> Self {
        let mut arena = Arena::with_capacity(capacity);
        let root = arena.alloc(DomNode::new(NodeKind::Document));
        Self { arena, root, style_nodes: Vec::new(), has_script: false, has_template: false }
    }

    #[inline]
    pub fn node(&self, id: NodeId) -> &DomNode { &self.arena[id] }

    #[inline]
    pub fn node_mut(&mut self, id: NodeId) -> &mut DomNode { &mut self.arena[id] }

    #[inline]
    pub fn get(&self, id: NodeId) -> Option<&DomNode> { self.arena.get(id) }

    #[inline]
    pub fn node_count(&self) -> usize { self.arena.len() }

    #[inline]
    pub fn create_element(&mut self, tag: String, attrs: Vec<(String, String)>) -> NodeId {
        let (is_style, is_script, is_tpl) = (tag == "style", tag == "script", tag == "template");
        let id = self.arena.alloc(DomNode::new(NodeKind::Element(ElementData::new(tag, attrs))));
        if is_style { self.style_nodes.push(id); }
        if is_script { self.has_script = true; }
        if is_tpl { self.has_template = true; }
        id
    }

    #[inline]
    pub fn create_text(&mut self, text: String) -> NodeId {
        self.arena.alloc(DomNode::new(NodeKind::Text(text)))
    }

    #[inline]
    pub fn create_comment(&mut self, text: String) -> NodeId {
        self.arena.alloc(DomNode::new(NodeKind::Comment(text)))
    }

    /// Appends `child` as the last child of `parent`, coalescing adjacent text nodes.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        if let NodeKind::Text(ref new_text) = self.arena[child].kind {
            if let Some(last_id) = self.arena[parent].last_child {
                if let NodeKind::Text(ref existing) = self.arena[last_id].kind {
                    let mut combined = String::with_capacity(existing.len() + new_text.len());
                    combined.push_str(existing);
                    combined.push_str(new_text);
                    self.arena[last_id].kind = NodeKind::Text(combined);
                    return;
                }
            }
        }

        self.arena[child].parent = Some(parent);
        let prev_last = self.arena[parent].last_child;
        if let Some(last) = prev_last {
            self.arena[last].next_sibling = Some(child);
            self.arena[child].prev_sibling = Some(last);
            self.arena[parent].last_child = Some(child);
        } else {
            self.arena[parent].first_child = Some(child);
            self.arena[parent].last_child = Some(child);
        }
    }

    #[inline]
    pub fn children(&self, parent: NodeId) -> ChildIter<'_> {
        ChildIter {
            tree: self,
            next: self.arena[parent].first_child,
        }
    }

    #[inline]
    pub fn prev_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let mut prev = self.arena[id].prev_sibling;
        while let Some(pid) = prev {
            if matches!(self.arena[pid].kind, NodeKind::Element(_)) {
                return Some(pid);
            }
            prev = self.arena[pid].prev_sibling;
        }
        None
    }

    #[inline]
    pub fn next_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let mut next = self.arena[id].next_sibling;
        while let Some(nid) = next {
            if matches!(self.arena[nid].kind, NodeKind::Element(_)) {
                return Some(nid);
            }
            next = self.arena[nid].next_sibling;
        }
        None
    }

    /// Recursively collects all descendant text content of `id` (iterative, stack-safe).
    pub fn collect_text(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            match &self.arena[cur].kind {
                NodeKind::Text(t) => out.push_str(t),
                NodeKind::Document | NodeKind::Element(_) => {
                    // Push children in reverse order so leftmost pops first
                    let mut c = self.arena[cur].last_child;
                    while let Some(cid) = c {
                        stack.push(cid);
                        c = self.arena[cid].prev_sibling;
                    }
                }
                NodeKind::Comment(_) => {}
            }
        }
        out
    }

    /// Finds the first `<title>` element and returns its trimmed text.
    pub fn extract_title(&self) -> String {
        if let Some(title_id) = self.find_first_tag(self.root, "title") {
            return self.collect_text(title_id).trim().to_owned();
        }
        String::new()
    }

    /// Concatenates the text of all `<style>` elements in document order (O(#style_nodes)).
    pub fn extract_styles(&self) -> String {
        if self.style_nodes.is_empty() {
            return String::new();
        }
        let mut css = String::new();
        for &sid in &self.style_nodes {
            if self.is_ancestor_or_self(self.root, sid)
                && (!self.has_template || !crate::engine::real_web::has_template_ancestor(self, sid))
            {
                css.push_str(&self.collect_text(sid));
                css.push('\n');
            }
        }
        css
    }

    pub fn find_first_tag(&self, start: NodeId, tag: &str) -> Option<NodeId> {
        let mut stack = vec![start];
        while let Some(cur) = stack.pop() {
            if let Some(el) = self.arena[cur].as_element() {
                if el.tag == tag {
                    return Some(cur);
                }
            }
            let mut c = self.arena[cur].last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = self.arena[cid].prev_sibling;
            }
        }
        None
    }

    pub fn find_by_id(&self, id_name: &str) -> Option<NodeId> {
        let mut stack = vec![self.root];
        while let Some(cur) = stack.pop() {
            if let Some(el) = self.arena[cur].as_element() {
                if el.id.as_deref() == Some(id_name) {
                    return Some(cur);
                }
            }
            let mut c = self.arena[cur].last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = self.arena[cid].prev_sibling;
            }
        }
        None
    }

    #[inline]
    pub fn is_ancestor_or_self(&self, ancestor: NodeId, mut node: NodeId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            let Some(p) = self.arena.get(node).and_then(|n| n.parent) else {
                return false;
            };
            node = p;
        }
    }

    pub fn detach_node(&mut self, child: NodeId) -> bool {
        let Some(parent) = self.arena.get(child).and_then(|n| n.parent) else {
            return false;
        };
        let prev = self.arena[child].prev_sibling;
        let next = self.arena[child].next_sibling;
        if let Some(p) = prev {
            self.arena[p].next_sibling = next;
        } else {
            self.arena[parent].first_child = next;
        }
        if let Some(n) = next {
            self.arena[n].prev_sibling = prev;
        } else {
            self.arena[parent].last_child = prev;
        }
        self.arena[child].parent = None;
        self.arena[child].prev_sibling = None;
        self.arena[child].next_sibling = None;
        true
    }

    pub fn append_child_checked(&mut self, parent: NodeId, child: NodeId) -> bool {
        if parent.0 >= self.arena.len()
            || child.0 >= self.arena.len()
            || child == self.root
            || self.is_ancestor_or_self(child, parent)
        {
            return false;
        }
        self.detach_node(child);
        self.arena[child].parent = Some(parent);
        if let Some(last) = self.arena[parent].last_child {
            self.arena[last].next_sibling = Some(child);
            self.arena[child].prev_sibling = Some(last);
            self.arena[parent].last_child = Some(child);
        } else {
            self.arena[parent].first_child = Some(child);
            self.arena[parent].last_child = Some(child);
        }
        true
    }

    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        if self.arena.get(child).and_then(|n| n.parent) != Some(parent) {
            return false;
        }
        self.detach_node(child)
    }

    pub fn clear_children(&mut self, parent: NodeId) {
        let mut cur = self.arena.get(parent).and_then(|n| n.first_child);
        while let Some(cid) = cur {
            let next = self.arena[cid].next_sibling;
            self.arena[cid].parent = None;
            self.arena[cid].prev_sibling = None;
            self.arena[cid].next_sibling = None;
            cur = next;
        }
        if let Some(p) = self.arena.get_mut(parent) {
            p.first_child = None;
            p.last_child = None;
        }
    }

    pub fn set_text_content(&mut self, id: NodeId, text: String) {
        if id.0 >= self.arena.len() {
            return;
        }
        if matches!(self.arena[id].kind, NodeKind::Text(_)) {
            self.arena[id].kind = NodeKind::Text(text);
            return;
        }
        if !text.is_empty() {
            let first = self.arena[id].first_child;
            if let (Some(cid), Some(lid)) = (first, self.arena[id].last_child) {
                if cid == lid && matches!(self.arena[cid].kind, NodeKind::Text(_)) {
                    self.arena[cid].kind = NodeKind::Text(text);
                    return;
                }
            }
        }
        self.clear_children(id);
        if !text.is_empty() {
            let tid = self.create_text(text);
            self.append_child_checked(id, tid);
        }
    }

    pub fn inner_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut c = self.arena.get(id).and_then(|n| n.first_child);
        while let Some(cid) = c {
            self.serialize_node(cid, &mut out, 0);
            c = self.arena[cid].next_sibling;
        }
        out
    }

    fn serialize_node(&self, id: NodeId, out: &mut String, depth: usize) {
        if depth > 128 {
            return;
        }
        match &self.arena[id].kind {
            NodeKind::Text(t) => {
                for ch in t.chars() {
                    match ch {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        _ => out.push(ch),
                    }
                }
            }
            NodeKind::Comment(_) | NodeKind::Document => {}
            NodeKind::Element(el) => {
                out.push('<');
                out.push_str(&el.tag);
                for (k, v) in &el.attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    out.push_str(&v.replace('"', "&quot;"));
                    out.push('"');
                }
                out.push('>');
                let mut c = self.arena[id].first_child;
                while let Some(cid) = c {
                    self.serialize_node(cid, out, depth + 1);
                    c = self.arena[cid].next_sibling;
                }
                out.push_str("</");
                out.push_str(&el.tag);
                out.push('>');
            }
        }
    }

    pub fn set_inner_html(&mut self, parent: NodeId, html_fragment: &str) {
        if parent.0 >= self.arena.len() {
            return;
        }
        self.clear_children(parent);
        if html_fragment.is_empty() {
            return;
        }
        let frag = crate::engine::html::parse_html(html_fragment);
        let src_parent = frag
            .find_first_tag(frag.root, "body")
            .unwrap_or(frag.root);
        let mut c = frag.node(src_parent).first_child;
        while let Some(cid) = c {
            self.clone_subtree_from(&frag, cid, parent, 0);
            c = frag.node(cid).next_sibling;
        }
    }

    fn clone_subtree_from(&mut self, src: &DomTree, src_id: NodeId, dst_parent: NodeId, depth: usize) {
        if depth > 128 {
            return;
        }
        let new_id = match &src.node(src_id).kind {
            NodeKind::Element(el) => self.create_element(el.tag.clone(), el.attrs.clone()),
            NodeKind::Text(t) => self.create_text(t.clone()),
            NodeKind::Comment(c) => self.create_comment(c.clone()),
            NodeKind::Document => return,
        };
        self.append_child_checked(dst_parent, new_id);
        let mut c = src.node(src_id).first_child;
        while let Some(cid) = c {
            self.clone_subtree_from(src, cid, new_id, depth + 1);
            c = src.node(cid).next_sibling;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dom_tree_children_and_lookup() {
        let mut dom = DomTree::new();
        let div = dom.create_element(
            "div".into(),
            vec![
                ("id".into(), "main".into()),
                ("id".into(), "ignored".into()),
                ("class".into(), "card primary card".into()),
            ],
        );
        let title = dom.create_element("title".into(), vec![]);
        let t1 = dom.create_text("Hello ".into());
        let t2 = dom.create_text("World".into());
        dom.append_child(dom.root, title);
        dom.append_child(title, t1);
        dom.append_child(title, t2);
        dom.append_child(dom.root, div);

        assert_eq!(dom.extract_title(), "Hello World");
        let found = dom.find_by_id("main").unwrap();
        assert_eq!(found, div);
        assert!(dom.find_by_id("ignored").is_none());
        let el = dom.node(found).as_element().unwrap();
        assert_eq!(el.classes, vec!["card", "primary"]);
        assert!(el.has_class("card"));
        assert!(el.has_class("primary"));
        assert!(!el.has_class("other"));
    }
}
