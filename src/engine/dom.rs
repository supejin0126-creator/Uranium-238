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
        let mut attrs: Vec<(String, String)> = Vec::with_capacity(raw_attrs.len());
        let mut id = None;
        let mut classes = Vec::new();

        // HTML5 rule: on duplicate attribute names, keep the first attribute only.
        for (k, v) in raw_attrs {
            if attrs.iter().any(|(ek, _)| ek == &k) {
                continue;
            }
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

        Self {
            tag,
            id,
            classes,
            attrs,
        }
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
        let mut arena = Arena::with_capacity(capacity);
        let root = arena.alloc(DomNode::new(NodeKind::Document));
        Self { arena, root }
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
        self.arena
            .alloc(DomNode::new(NodeKind::Element(ElementData::new(tag, attrs))))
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

    /// Concatenates the text of all `<style>` elements in document order.
    pub fn extract_styles(&self) -> String {
        let mut css = String::new();
        let mut stack = vec![self.root];
        while let Some(cur) = stack.pop() {
            if let Some(el) = self.arena[cur].as_element() {
                if el.tag == "style" {
                    css.push_str(&self.collect_text(cur));
                    css.push('\n');
                    continue;
                }
            }
            let mut c = self.arena[cur].last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = self.arena[cid].prev_sibling;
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
