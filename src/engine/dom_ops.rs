use crate::engine::arena::NodeId;
use crate::engine::dom::{DomTree, NodeKind};

impl DomTree {
    /// Recursively collects all descendant text content of `id` (iterative, stack-safe).
    pub fn collect_text(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            match &self.arena[cur].kind {
                NodeKind::Text(t) => out.push_str(t),
                NodeKind::Document | NodeKind::Element(_) => {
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
                    if v.contains('"') {
                        out.push_str(&v.replace('"', "&quot;"));
                    } else {
                        out.push_str(v);
                    }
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
        let had_children = self.arena[parent].first_child.is_some();
        self.clear_children(parent);
        if had_children && !self.form_control_nodes.is_empty() {
            let root = self.root;
            let mut idx = 0;
            while idx < self.form_control_nodes.len() {
                let nid = self.form_control_nodes[idx];
                if !self.is_ancestor_or_self(root, nid) {
                    self.form_control_nodes.swap_remove(idx);
                } else {
                    idx += 1;
                }
            }
        }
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
