use std::collections::{HashMap, HashSet};

use super::{FormSubmission, InputKey, PageDocument};
use crate::engine::arena::NodeId;
use crate::engine::dom::DomTree;
use crate::engine::layout::{
    collect_select_options, is_button_input_type, is_check_input_type, is_non_text_input_type,
    FormFieldState,
};

impl PageDocument {
    pub fn focus_node(&mut self, node_id: Option<usize>) -> bool {
        let new_focus = node_id.and_then(|idx| {
            let nid = NodeId(idx);
            self.dom
                .get(nid)
                .filter(|n| n.as_element().is_some())
                .map(|_| nid)
        });
        if new_focus == self.focused_node {
            return false;
        }
        self.focused_node = new_focus;
        if let Some(nid) = new_focus {
            if let Some(st) = self.form_values.get_mut(&nid) {
                st.cursor = st.value.chars().count();
            }
        }
        self.recompute_styles_and_layout();
        true
    }

    #[inline]
    pub fn focused_node(&self) -> Option<usize> {
        self.focused_node.map(|n| n.0)
    }

    #[inline]
    pub fn focused_is_text_input(&self) -> bool {
        self.focused_node
            .map(|nid| self.form_values.contains_key(&nid))
            .unwrap_or(false)
    }

    pub fn handle_focused_text_input(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        let Some(nid) = self.focused_node else {
            return false;
        };
        let Some(state) = self.form_values.get_mut(&nid) else {
            return false;
        };
        let byte_idx = char_to_byte_idx(&state.value, state.cursor);
        state.value.insert(byte_idx, ch);
        state.cursor += 1;
        self.relayout_with_current_styles();
        true
    }

    pub fn handle_focused_key(&mut self, key: InputKey) -> Option<FormSubmission> {
        let nid = self.focused_node?;
        if !self.form_values.contains_key(&nid) {
            if key == InputKey::Enter {
                return self.submit_form_for_node(nid.0);
            }
            return None;
        }

        let is_textarea = self.form_values[&nid].is_textarea;
        if key == InputKey::Enter && !is_textarea {
            return self.submit_enclosing_form(nid.0);
        }

        let mut changed = false;
        if let Some(state) = self.form_values.get_mut(&nid) {
            let char_len = state.value.chars().count();
            match key {
                InputKey::Backspace => {
                    if state.cursor > 0 {
                        let start = char_to_byte_idx(&state.value, state.cursor - 1);
                        let end = char_to_byte_idx(&state.value, state.cursor);
                        state.value.replace_range(start..end, "");
                        state.cursor -= 1;
                        changed = true;
                    }
                }
                InputKey::Delete => {
                    if state.cursor < char_len {
                        let start = char_to_byte_idx(&state.value, state.cursor);
                        let end = char_to_byte_idx(&state.value, state.cursor + 1);
                        state.value.replace_range(start..end, "");
                        changed = true;
                    }
                }
                InputKey::Left => {
                    if state.cursor > 0 {
                        state.cursor -= 1;
                        changed = true;
                    }
                }
                InputKey::Right => {
                    if state.cursor < char_len {
                        state.cursor += 1;
                        changed = true;
                    }
                }
                InputKey::Home => {
                    if state.cursor != 0 {
                        state.cursor = 0;
                        changed = true;
                    }
                }
                InputKey::End => {
                    if state.cursor != char_len {
                        state.cursor = char_len;
                        changed = true;
                    }
                }
                InputKey::Enter => {
                    // Multi-line textarea inserts newline
                    let idx = char_to_byte_idx(&state.value, state.cursor);
                    state.value.insert(idx, '\n');
                    state.cursor += 1;
                    changed = true;
                }
            }
        }

        if changed {
            self.relayout_with_current_styles();
        }
        None
    }

    /// Toggle checkbox, select radio (exclusive within form+name), or cycle `<select>` option.
    pub fn activate_control(&mut self, node_id: usize) -> bool {
        let nid = NodeId(node_id);
        let Some((tag, ty, name, disabled)) = self
            .dom
            .get(nid)
            .and_then(|n| n.as_element())
            .filter(|el| el.attr("disabled").is_none())
            .map(|el| {
                (
                    el.tag.clone(),
                    el.attr("type").unwrap_or("text").to_owned(),
                    el.attr("name").map(str::to_owned),
                    el.attr("disabled").is_some(),
                )
            })
        else {
            return false;
        };
        if disabled {
            return false;
        }
        if tag == "input" && ty.eq_ignore_ascii_case("checkbox") {
            if !self.checked_nodes.remove(&nid) {
                self.checked_nodes.insert(nid);
            }
            self.focused_node = Some(nid);
            self.recompute_styles_and_layout();
            return true;
        }
        if tag == "input" && ty.eq_ignore_ascii_case("radio") {
            let group_form = enclosing_form(&self.dom, nid);
            if let Some(ref gname) = name.filter(|n| !n.is_empty()) {
                let mut to_remove = Vec::new();
                for &existing in &self.checked_nodes {
                    if existing != nid {
                        if let Some(eel) = self.dom.node(existing).as_element() {
                            if eel.tag == "input"
                                && eel
                                    .attr("type")
                                    .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                                && eel.attr("name") == Some(gname.as_str())
                                && enclosing_form(&self.dom, existing) == group_form
                            {
                                to_remove.push(existing);
                            }
                        }
                    }
                }
                for r in to_remove {
                    self.checked_nodes.remove(&r);
                }
            }
            self.checked_nodes.insert(nid);
            self.focused_node = Some(nid);
            self.recompute_styles_and_layout();
            return true;
        }
        if tag == "select" {
            let (opts, init_idx) = collect_select_options(&self.dom, nid);
            if opts.is_empty() {
                return false;
            }
            let cur = self.select_values.get(&nid).copied().unwrap_or(init_idx);
            let next = (cur + 1) % opts.len();
            self.select_values.insert(nid, next);
            self.focused_node = Some(nid);
            self.recompute_styles_and_layout();
            return true;
        }
        false
    }

    pub fn submit_form_for_node(&self, node_id: usize) -> Option<FormSubmission> {
        let node = self.dom.get(NodeId(node_id))?;
        let el = node.as_element()?;
        let is_submit_trigger = match el.tag.as_str() {
            "form" => true,
            "button" => el
                .attr("type")
                .map(|t| !t.eq_ignore_ascii_case("button") && !t.eq_ignore_ascii_case("reset"))
                .unwrap_or(true),
            "input" => el
                .attr("type")
                .map(|t| t.eq_ignore_ascii_case("submit"))
                .unwrap_or(false),
            _ => false,
        };
        if !is_submit_trigger {
            return None;
        }
        self.submit_enclosing_form(node_id)
    }

    fn submit_enclosing_form(&self, node_id: usize) -> Option<FormSubmission> {
        let target = NodeId(node_id);
        self.dom.get(target)?;

        let form_id = enclosing_form(&self.dom, target)?;
        let form_el = self.dom.node(form_id).as_element()?;
        let action = form_el.attr("action").unwrap_or("").to_owned();
        let method = if form_el
            .attr("method")
            .map(|m| m.eq_ignore_ascii_case("POST"))
            .unwrap_or(false)
        {
            "POST".to_owned()
        } else {
            "GET".to_owned()
        };

        let mut params = Vec::new();
        let mut stack = vec![form_id];
        while let Some(id) = stack.pop() {
            if let Some(el) = self.dom.node(id).as_element() {
                if (el.tag == "input" || el.tag == "textarea" || el.tag == "select")
                    && el.attr("disabled").is_none()
                {
                    if let Some(name) = el.attr("name").filter(|n| !n.is_empty()) {
                        if el.tag == "textarea" {
                            let val = self
                                .form_values
                                .get(&id)
                                .map(|s| s.value.clone())
                                .unwrap_or_else(|| self.dom.collect_text(id));
                            params.push((name.to_owned(), val));
                        } else if el.tag == "select" {
                            let (opts, init_idx) = collect_select_options(&self.dom, id);
                            let idx = self.select_values.get(&id).copied().unwrap_or(init_idx);
                            if let Some((val, _)) = opts.get(idx) {
                                params.push((name.to_owned(), val.clone()));
                            }
                        } else {
                            let ty = el.attr("type").unwrap_or("text");
                            if is_button_input_type(ty) {
                                if id == target {
                                    params.push((
                                        name.to_owned(),
                                        el.attr("value").unwrap_or("").to_owned(),
                                    ));
                                }
                            } else if is_check_input_type(ty) {
                                if self.checked_nodes.contains(&id) {
                                    params.push((
                                        name.to_owned(),
                                        el.attr("value").unwrap_or("on").to_owned(),
                                    ));
                                }
                            } else if ty.eq_ignore_ascii_case("hidden") {
                                params.push((
                                    name.to_owned(),
                                    el.attr("value").unwrap_or("").to_owned(),
                                ));
                            } else {
                                let val = self
                                    .form_values
                                    .get(&id)
                                    .map(|s| s.value.clone())
                                    .unwrap_or_else(|| el.attr("value").unwrap_or("").to_owned());
                                params.push((name.to_owned(), val));
                            }
                        }
                    }
                }
            }
            let mut c = self.dom.node(id).last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = self.dom.node(cid).prev_sibling;
            }
        }

        Some(FormSubmission {
            action,
            method,
            params,
        })
    }
}

pub(super) fn init_form_values(dom: &DomTree) -> HashMap<NodeId, FormFieldState> {
    let mut map = HashMap::new();
    let mut stack = vec![dom.root];
    while let Some(id) = stack.pop() {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "textarea" {
                let value = dom.collect_text(id);
                let cursor = value.chars().count();
                map.insert(
                    id,
                    FormFieldState {
                        value,
                        cursor,
                        is_textarea: true,
                        is_password: false,
                        placeholder: el.attr("placeholder").unwrap_or("").to_owned(),
                    },
                );
            } else if el.tag == "input" {
                let ty = el.attr("type").unwrap_or("text");
                if !is_non_text_input_type(ty) {
                    let value = el.attr("value").unwrap_or("").to_owned();
                    let cursor = value.chars().count();
                    map.insert(
                        id,
                        FormFieldState {
                            value,
                            cursor,
                            is_textarea: false,
                            is_password: ty.eq_ignore_ascii_case("password"),
                            placeholder: el.attr("placeholder").unwrap_or("").to_owned(),
                        },
                    );
                }
            }
        }
        let mut c = dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = dom.node(cid).prev_sibling;
        }
    }
    map
}

pub(super) fn init_control_states(dom: &DomTree) -> (HashSet<NodeId>, HashMap<NodeId, usize>) {
    let mut checked = HashSet::new();
    let mut selects = HashMap::new();
    let mut stack = vec![dom.root];
    while let Some(id) = stack.pop() {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "input" {
                let ty = el.attr("type").unwrap_or("text");
                if ty.eq_ignore_ascii_case("checkbox") && el.attr("checked").is_some() {
                    checked.insert(id);
                } else if ty.eq_ignore_ascii_case("radio") && el.attr("checked").is_some() {
                    let group_form = enclosing_form(dom, id);
                    if let Some(gname) = el.attr("name").filter(|n| !n.is_empty()) {
                        let to_remove: Vec<NodeId> = checked
                            .iter()
                            .copied()
                            .filter(|&prev| {
                                dom.node(prev).as_element().is_some_and(|pel| {
                                    pel.tag == "input"
                                        && pel
                                            .attr("type")
                                            .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                                        && pel.attr("name") == Some(gname)
                                        && enclosing_form(dom, prev) == group_form
                                })
                            })
                            .collect();
                        for r in to_remove {
                            checked.remove(&r);
                        }
                    }
                    checked.insert(id);
                }
            } else if el.tag == "select" {
                let (opts, init_idx) = collect_select_options(dom, id);
                if !opts.is_empty() {
                    selects.insert(id, init_idx);
                }
            }
        }
        let mut c = dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = dom.node(cid).prev_sibling;
        }
    }
    (checked, selects)
}

#[inline]
fn enclosing_form(dom: &DomTree, mut cur: NodeId) -> Option<NodeId> {
    while let Some(p) = dom.node(cur).parent {
        if let Some(el) = dom.node(p).as_element() {
            if el.tag == "form" {
                return Some(p);
            }
        }
        cur = p;
    }
    None
}

#[inline]
fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}
