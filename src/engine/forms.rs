use std::collections::{HashMap, HashSet};

use super::{FormSubmission, HitTestResult, InputKey, PageDocument};
use crate::engine::arena::NodeId;
use crate::engine::css::{Display, Visibility};
use crate::engine::dom::{DomTree, ElementData};
use crate::engine::layout::{
    collect_select_options, find_node_box_with_scroll, find_node_rect, is_button_input_type,
    is_check_input_type, is_non_text_input_type, FormFieldState,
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
        let prev_focus = self.focused_node;
        self.focused_node = new_focus;
        let mut caret_changed = prev_focus.is_some_and(|id| self.form_values.contains_key(&id));
        if let Some(nid) = new_focus {
            if let Some(st) = self.form_values.get_mut(&nid) {
                st.cursor = st.value.chars().count();
                caret_changed = true;
            }
        }
        let mut roots = Vec::with_capacity(2);
        if let Some(p) = prev_focus {
            roots.push(p);
        }
        if let Some(n) = new_focus {
            roots.push(n);
        }
        self.restyle_dirty_roots_and_sync(&roots, caret_changed);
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

    /// Move keyboard focus to next (or previous when `backwards == true`) visible, enabled
    /// interactive element (`a[href]`, `button`, `input`, `textarea`, `select`) in DOM order.
    pub fn focus_next_interactive(&mut self, backwards: bool) -> bool {
        let mut focusables = Vec::new();
        let mut stack = vec![self.dom.root];
        while let Some(id) = stack.pop() {
            if let Some(el) = self.dom.node(id).as_element() {
                let st = &self.styles[id.0];
                if st.display == Display::None || el.attr("hidden").is_some() {
                    continue;
                }
                if st.visibility == Visibility::Visible
                    && el.attr("disabled").is_none()
                    && is_focusable_interactive(el)
                {
                    focusables.push(id);
                }
            }
            let mut c = self.dom.node(id).last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = self.dom.node(cid).prev_sibling;
            }
        }

        let len = focusables.len();
        if len == 0 {
            return false;
        }
        let next = match self.focused_node {
            Some(cur) => {
                if let Some(pos) = focusables.iter().position(|&id| id == cur) {
                    if backwards {
                        focusables[(pos + len - 1) % len]
                    } else {
                        focusables[(pos + 1) % len]
                    }
                } else if backwards {
                    focusables
                        .iter()
                        .rev()
                        .find(|&&id| id.0 < cur.0)
                        .copied()
                        .unwrap_or(focusables[len - 1])
                } else {
                    focusables
                        .iter()
                        .find(|&&id| id.0 > cur.0)
                        .copied()
                        .unwrap_or(focusables[0])
                }
            }
            None => {
                if backwards {
                    focusables[len - 1]
                } else {
                    focusables[0]
                }
            }
        };

        if self.focused_node != Some(next) {
            self.focus_node(Some(next.0));
        }
        true
    }

    /// Return tag, href, text, and document-space rect of the currently focused node.
    pub fn focused_node_info(&self) -> Option<HitTestResult> {
        let nid = self.focused_node?;
        let el = self.dom.node(nid).as_element()?;
        let rect = find_node_box_with_scroll(
            &self.dom,
            &self.styles,
            &self.layout_root,
            nid,
            &self.scroll_offsets,
        )
        .map(|info| info.rect)
        .or_else(|| find_node_rect(&self.dom, &self.layout_root, nid))?;
        Some(HitTestResult {
            node_id: nid.0,
            tag: el.tag.clone(),
            href: el.attr("href").map(str::to_owned),
            text: self.dom.collect_text(nid).trim().to_owned(),
            rect,
        })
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
            let prev_focus = self.focused_node.replace(nid);
            let mut roots = vec![nid];
            if let Some(p) = prev_focus {
                roots.push(p);
            }
            self.restyle_dirty_roots_and_sync(&roots, true);
            return true;
        }
        if tag == "input" && ty.eq_ignore_ascii_case("radio") {
            let group_form = enclosing_form(&self.dom, nid);
            let mut dirty_roots = vec![nid];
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
                    dirty_roots.push(r);
                }
            }
            self.checked_nodes.insert(nid);
            if let Some(p) = self.focused_node.replace(nid) {
                dirty_roots.push(p);
            }
            self.restyle_dirty_roots_and_sync(&dirty_roots, true);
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
            let mut roots = vec![nid];
            if let Some(p) = self.focused_node.replace(nid) {
                roots.push(p);
            }
            self.restyle_dirty_roots_and_sync(&roots, true);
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

pub(super) fn init_forms_and_controls(
    dom: &DomTree,
) -> (
    HashMap<NodeId, FormFieldState>,
    HashSet<NodeId>,
    HashMap<NodeId, usize>,
) {
    let mut map = HashMap::new();
    let mut checked = HashSet::new();
    let mut selects = HashMap::new();
    let mut radio_groups: HashMap<(Option<NodeId>, &str), NodeId> = HashMap::new();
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
                if ty.eq_ignore_ascii_case("checkbox") {
                    if el.attr("checked").is_some() {
                        checked.insert(id);
                    }
                } else if ty.eq_ignore_ascii_case("radio") {
                    if el.attr("checked").is_some() {
                        if let Some(gname) = el.attr("name").filter(|n| !n.is_empty()) {
                            let group_form = enclosing_form(dom, id);
                            if let Some(prev) = radio_groups.insert((group_form, gname), id) {
                                checked.remove(&prev);
                            }
                        }
                        checked.insert(id);
                    }
                } else if !is_non_text_input_type(ty) {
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
    (map, checked, selects)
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
fn is_focusable_interactive(el: &ElementData) -> bool {
    match el.tag.as_str() {
        "a" => el.attr("href").is_some(),
        "button" | "textarea" | "select" => true,
        "input" => !el
            .attr("type")
            .unwrap_or("text")
            .eq_ignore_ascii_case("hidden"),
        _ => false,
    }
}

#[inline]
fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use crate::engine::{DisplayCommand, PageDocument};

    #[test]
    fn tab_focus_traversal_focus_rings_inline_opacity_and_ancestor_fixed() {
        let html = r##"<html><head><style>
            body { margin: 0; font-size: 16px; }
            .fixed-bar { position: fixed; top: 0; left: 0; width: 300px; height: 32px; }
            .none-box { display: none; }
            .vis-hide { visibility: hidden; }
        </style></head><body>
            <div id="fbar" class="fixed-bar"><span id="fixed-child"><a id="l1" href="twfwb://one">FirstLink</a></span></div>
            <div class="none-box"><a id="skip-none" href="twfwb://skip">SkipNone</a></div>
            <button id="skip-dis" disabled>DisabledBtn</button>
            <input type="hidden" id="skip-hid" value="x" />
            <a id="skip-nohref">AnchorNoHref</a>
            <button id="skip-vis" class="vis-hide">HiddenBtn</button>
            <button id="b1">Submit</button>
            <input id="c1" type="checkbox" />
            <select id="s1"><option value="a">OptA</option><option value="b">OptB</option></select>
            <span style="opacity: 0.5;">
                <img id="inl-img" src="twfwb://logo.png" width="24" height="24" />
                <svg width="20" height="20" viewBox="0 0 20 20"><rect x="1" y="1" width="10" height="10" fill="#ff0000" /></svg>
                <span style="display: inline-block; opacity: 0.4;">BoxOp</span>
            </span>
        </body></html>"##;

        let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
        let l1 = doc.dom.find_by_id("l1").unwrap().0;
        let b1 = doc.dom.find_by_id("b1").unwrap().0;
        let c1 = doc.dom.find_by_id("c1").unwrap().0;
        let s1 = doc.dom.find_by_id("s1").unwrap().0;
        let fixed_child = doc.dom.find_by_id("fixed-child").unwrap().0;
        let fbar = doc.dom.find_by_id("fbar").unwrap().0;

        // 1. Ancestor-aware is_node_fixed (#128 Polish Fix #2)
        assert!(doc.is_node_fixed(fbar));
        assert!(doc.is_node_fixed(fixed_child));
        assert!(doc.is_node_fixed(l1));
        assert!(!doc.is_node_fixed(b1));
        assert!(!doc.is_node_fixed(usize::MAX));

        // 2. Inline opacity propagation onto <img>, <svg>, & inline-block without double-scaling (#128 Polish Fix #1)
        let cmds = doc.display_list();
        assert!(cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushOpacity { opacity } if (*opacity - 0.5).abs() < 0.01)));
        assert!(cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushOpacity { opacity } if (*opacity - 0.2).abs() < 0.01)));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::Text { text, color, .. } if text == "BoxOp" && color.a == 255
        )));

        // 3. Tab forward & Shift+Tab wrap-around skipping none/disabled/hidden/no-href, plus focus info & ring
        assert!(doc.focus_next_interactive(false));
        assert_eq!(doc.focused_node(), Some(l1));
        let info = doc.focused_node_info().unwrap();
        assert_eq!(info.tag, "a");
        assert_eq!(info.href.as_deref(), Some("twfwb://one"));
        assert_eq!(info.text, "FirstLink");
        assert!(info.rect.width > 10.0 && info.rect.height > 8.0);
        assert!(doc.display_list().iter().any(|c| matches!(
            c,
            DisplayCommand::Border { color, .. } if *color == crate::engine::Color::rgb(59, 130, 246)
        )));

        assert!(doc.focus_next_interactive(false));
        assert_eq!(doc.focused_node(), Some(b1));
        assert!(doc.display_list().iter().any(|c| matches!(
            c,
            DisplayCommand::Border { color, .. } if *color == crate::engine::Color::rgb(59, 130, 246)
        )));

        assert!(doc.focus_next_interactive(false));
        assert_eq!(doc.focused_node(), Some(c1));
        assert!(doc.display_list().iter().any(|c| matches!(
            c,
            DisplayCommand::Border { color, .. } if *color == crate::engine::Color::rgb(59, 130, 246)
        )));

        assert!(doc.focus_next_interactive(false));
        assert_eq!(doc.focused_node(), Some(s1));
        assert!(doc.focus_next_interactive(false));
        assert_eq!(doc.focused_node(), Some(l1));
        assert!(doc.focus_next_interactive(true));
        assert_eq!(doc.focused_node(), Some(s1));

        // 4. Page with no interactive focusables returns false cleanly
        let mut plain = PageDocument::render_page("<div>Static</div>", "", 400.0, 300.0);
        assert!(!plain.focus_next_interactive(false));
        assert!(plain.focused_node_info().is_none());
    }
}
