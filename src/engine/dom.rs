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
    pub fn new(tag: String, mut raw_attrs: Vec<(String, String)>) -> Self {
        if raw_attrs.is_empty() {
            return Self { tag, id: None, classes: Vec::new(), attrs: raw_attrs };
        }
        let (mut id, mut classes) = (None, Vec::new());
        let mut i = 0;
        // HTML5 rule: on duplicate attribute names, keep the first attribute only.
        while i < raw_attrs.len() {
            if i > 0 && raw_attrs[..i].iter().any(|(ek, _)| ek == &raw_attrs[i].0) {
                raw_attrs.remove(i);
                continue;
            }
            let (ref k, ref v) = raw_attrs[i];
            if k == "id" && !v.is_empty() {
                id = Some(v.clone());
            } else if k == "class" && !v.is_empty() {
                if !v.bytes().any(|b| b >= 0x80 || b.is_ascii_whitespace()) {
                    if classes.is_empty() {
                        classes = vec![v.clone()];
                    } else if !classes.iter().any(|c| c == v) {
                        classes.push(v.clone());
                    }
                } else {
                    for cls in v.split_whitespace() {
                        if !cls.is_empty() && !classes.iter().any(|c| c == cls) {
                            classes.push(cls.to_owned());
                        }
                    }
                }
            }
            i += 1;
        }
        Self { tag, id, classes, attrs: raw_attrs }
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
    pub(crate) fn new(kind: NodeKind) -> Self {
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
    pub(crate) arena: Arena<DomNode>,
    pub root: NodeId,
    pub style_nodes: Vec<NodeId>,
    pub form_control_nodes: Vec<NodeId>,
    pub(crate) has_script: bool,
    pub(crate) has_template: bool,
    pub has_inline_style: bool,
}

impl Default for DomTree {
    fn default() -> Self {
        Self::new()
    }
}

impl DomTree {
    pub fn new() -> Self {
        Self::with_capacity(64)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self::build_with_capacity(capacity, true)
    }

    pub(crate) fn with_capacity_chunk(capacity: usize) -> Self {
        Self::build_with_capacity(capacity, false)
    }

    fn build_with_capacity(capacity: usize, with_root: bool) -> Self {
        let mut arena = Arena::with_capacity(capacity);
        let root = if with_root {
            arena.alloc(DomNode::new(NodeKind::Document))
        } else {
            NodeId(usize::MAX)
        };
        let form_cap = if capacity >= 1024 { (capacity / 16).min(65_536) } else { 0 };
        let style_cap = if capacity >= 1024 { 8 } else { 0 };
        Self {
            arena,
            root,
            style_nodes: Vec::with_capacity(style_cap),
            form_control_nodes: Vec::with_capacity(form_cap),
            has_script: false,
            has_template: false,
            has_inline_style: false,
        }
    }

    #[inline]
    pub fn node(&self, id: NodeId) -> &DomNode {
        &self.arena[id]
    }

    #[inline]
    pub fn node_mut(&mut self, id: NodeId) -> &mut DomNode {
        &mut self.arena[id]
    }

    #[inline]
    pub fn get(&self, id: NodeId) -> Option<&DomNode> {
        self.arena.get(id)
    }

    #[inline]
    pub fn node_count(&self) -> usize {
        self.arena.len()
    }

    #[inline]
    pub fn create_element(&mut self, tag: String, attrs: Vec<(String, String)>) -> NodeId {
        let (mut is_style, mut is_script, mut is_tpl, mut is_form) = (false, false, false, false);
        match tag.as_str() {
            "style" => is_style = true,
            "script" => is_script = true,
            "template" => is_tpl = true,
            "input" | "textarea" | "select" | "button" | "option" | "label" | "fieldset" | "form" => {
                is_form = true;
            }
            _ => {}
        }
        let el = ElementData::new(tag, attrs);
        let has_inl = !self.has_inline_style && el.inline_style().is_some();
        let id = self.arena.alloc(DomNode::new(NodeKind::Element(el)));
        if is_style { self.style_nodes.push(id); }
        if is_form { self.form_control_nodes.push(id); }
        if is_script { self.has_script = true; }
        if is_tpl { self.has_template = true; }
        if has_inl { self.has_inline_style = true; }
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
        if let Some(last_id) = self.arena[parent].last_child {
            if self.try_coalesce_text(last_id, child) {
                return;
            }
        }
        self.append_child_non_text(parent, child);
    }

    #[inline]
    pub(crate) fn try_coalesce_text(&mut self, last_id: NodeId, child: NodeId) -> bool {
        if let NodeKind::Text(ref new_text) = self.arena[child].kind {
            if let NodeKind::Text(ref existing) = self.arena[last_id].kind {
                let mut combined = String::with_capacity(existing.len() + new_text.len());
                combined.push_str(existing);
                combined.push_str(new_text);
                self.arena[last_id].kind = NodeKind::Text(combined);
                return true;
            }
        }
        false
    }

    #[inline]
    pub(crate) fn append_child_non_text(&mut self, parent: NodeId, child: NodeId) {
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
