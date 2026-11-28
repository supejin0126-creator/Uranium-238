pub mod ast;
pub mod async_exec;
pub mod async_lower;
pub mod async_lower_expr;
pub mod async_page;
pub mod async_rt;
pub mod async_unwind;
pub mod builtins;
pub mod builtins_async;
pub mod dom_bindings;
pub mod dom_viewport;
pub mod es6;
pub mod es6_class;
pub mod es6_parse;
pub mod fetch_api;
pub mod json;
pub mod lexer;
pub mod parser;
pub mod parser_helpers;
pub mod promise;
pub mod regex_lit;
pub mod value;
pub mod vm;
pub mod vm_expr;
pub mod web_apis;

#[cfg(test)]
mod async_tests;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use builtins::make_event_value;
use vm::{HostContext, JsValue, JsVm, ListenerTarget};

use crate::engine::arena::NodeId;
use crate::engine::css::contains_ci;
use crate::engine::dom::DomTree;
use crate::engine::html::parse_html;
use crate::engine::{ConsoleEntry, ConsoleLevel, JsEventResult};

#[derive(Debug, Default)]
pub struct JsRuntime {
    pub vm: JsVm,
}

#[derive(Debug, Clone)]
pub struct ScriptEntry {
    pub code: String,
    pub defer: bool,
}

impl JsRuntime {
    pub fn new() -> Self {
        Self { vm: JsVm::new() }
    }

    pub fn eval_code(
        &mut self,
        code: &str,
        host: &mut HostContext<'_>,
    ) -> Result<String, String> {
        let val = self.vm.eval_script(code, host)?;
        Ok(val.to_js_string())
    }

    pub fn run_inline_scripts(&mut self, host: &mut HostContext<'_>) {
        let empty = HashMap::new();
        self.run_scripts_with_resources(&empty, host);
    }

    pub fn run_scripts_with_resources(
        &mut self,
        external_scripts: &HashMap<String, String>,
        host: &mut HostContext<'_>,
    ) {
        let entries = collect_script_entries(host.dom, external_scripts);
        for entry in &entries {
            if !entry.defer && !entry.code.trim().is_empty() {
                let _ = self.vm.eval_script(&entry.code, host);
            }
        }
        for entry in &entries {
            if entry.defer && !entry.code.trim().is_empty() {
                let _ = self.vm.eval_script(&entry.code, host);
            }
        }
    }

    #[inline]
    pub fn has_dom_content_loaded_listeners(&self) -> bool {
        self.vm
            .listeners
            .get(&(ListenerTarget::Document, "DOMContentLoaded".to_owned()))
            .is_some_and(|v| !v.is_empty())
            || self
                .vm
                .listeners
                .get(&(ListenerTarget::Window, "DOMContentLoaded".to_owned()))
                .is_some_and(|v| !v.is_empty())
    }

    pub fn dispatch_dom_content_loaded(&mut self, host: &mut HostContext<'_>) {
        let (ev_rc, ev_val) =
            make_event_value("DOMContentLoaded", None, ListenerTarget::Document);
        for target in [ListenerTarget::Document, ListenerTarget::Window] {
            ev_rc.borrow_mut().current_target = target;
            let this_val = match target {
                ListenerTarget::Window => JsValue::Window,
                _ => JsValue::Document,
            };
            let fids = self
                .vm
                .listeners
                .get(&(target, "DOMContentLoaded".to_owned()))
                .cloned()
                .unwrap_or_default();
            for fid in fids {
                self.vm.steps = 0;
                if let Err(e) =
                    self.vm
                        .call_func_id(fid, this_val.clone(), std::slice::from_ref(&ev_val), host)
                {
                    host.console_logs.push(ConsoleEntry {
                        level: ConsoleLevel::Error,
                        message: e,
                    });
                }
            }
            if ev_rc.borrow().propagation_stopped {
                break;
            }
        }
        self.vm.steps = 0;
        self.vm.drain_microtasks(host);
    }

    pub fn dispatch_event(
        &mut self,
        target_node_id: usize,
        event_type: &str,
        host: &mut HostContext<'_>,
    ) -> JsEventResult {
        if target_node_id >= host.dom.node_count() {
            return JsEventResult::default();
        }
        let mut start_id = NodeId(target_node_id);
        if event_type == "submit" {
            if let Some(fid) = find_enclosing_form(host.dom, start_id) {
                start_id = fid;
            }
        } else {
            while host.dom.node(start_id).as_element().is_none() {
                if let Some(p) = host.dom.node(start_id).parent {
                    start_id = p;
                } else {
                    break;
                }
            }
        }

        let mut bubble_path: Vec<ListenerTarget> = Vec::new();
        let mut cur = Some(start_id);
        while let Some(nid) = cur {
            if host.dom.node(nid).as_element().is_some() {
                bubble_path.push(ListenerTarget::Element(nid));
            }
            cur = host.dom.node(nid).parent;
        }
        bubble_path.push(ListenerTarget::Document);
        bubble_path.push(ListenerTarget::Window);

        let attr_name = format!("on{event_type}");
        let (ev_rc, ev_val) =
            make_event_value(event_type, Some(start_id), ListenerTarget::Element(start_id));
        let mut handled = false;

        for target in bubble_path {
            ev_rc.borrow_mut().current_target = target;
            let this_val = match target {
                ListenerTarget::Document => JsValue::Document,
                ListenerTarget::Window => JsValue::Window,
                ListenerTarget::Element(id) => JsValue::Element(id),
            };

            if let ListenerTarget::Element(nid) = target {
                let inline_code = host
                    .dom
                    .node(nid)
                    .as_element()
                    .and_then(|el| el.attr(&attr_name))
                    .map(str::to_owned);
                if let Some(code) = inline_code {
                    if !code.trim().is_empty() {
                        handled = true;
                        if let Err(e) =
                            self.exec_inline_handler(&code, this_val.clone(), ev_val.clone(), host)
                        {
                            host.console_logs.push(ConsoleEntry {
                                level: ConsoleLevel::Error,
                                message: e,
                            });
                        }
                    }
                }
            }

            if let Some(&fid) = self.vm.prop_listeners.get(&(target, event_type.to_owned())) {
                handled = true;
                self.vm.steps = 0;
                if let Err(e) =
                    self.vm
                        .call_func_id(fid, this_val.clone(), std::slice::from_ref(&ev_val), host)
                {
                    host.console_logs.push(ConsoleEntry {
                        level: ConsoleLevel::Error,
                        message: e,
                    });
                }
            }

            let fids = self
                .vm
                .listeners
                .get(&(target, event_type.to_owned()))
                .cloned()
                .unwrap_or_default();
            for fid in fids {
                handled = true;
                self.vm.steps = 0;
                if let Err(e) =
                    self.vm
                        .call_func_id(fid, this_val.clone(), std::slice::from_ref(&ev_val), host)
                {
                    host.console_logs.push(ConsoleEntry {
                        level: ConsoleLevel::Error,
                        message: e,
                    });
                }
            }

            if ev_rc.borrow().propagation_stopped {
                break;
            }
        }

        self.vm.steps = 0;
        self.vm.drain_microtasks(host);

        let prevent_default = ev_rc.borrow().default_prevented;
        JsEventResult {
            handled,
            prevent_default,
            mutated: host.dom_mutated,
        }
    }

    fn exec_inline_handler(
        &mut self,
        code: &str,
        this_val: JsValue,
        ev_val: JsValue,
        host: &mut HostContext<'_>,
    ) -> Result<(), String> {
        let stmts = parser::parse_program(code)?;
        let fid = self.vm.alloc_func(vec!["event".to_owned()], stmts);
        self.vm.steps = 0;
        let res = self
            .vm
            .call_func_id(fid, this_val, std::slice::from_ref(&ev_val), host)?;
        if matches!(res, JsValue::Bool(false)) {
            if let JsValue::Event(ref ev) = ev_val {
                ev.borrow_mut().default_prevented = true;
            }
        }
        Ok(())
    }
}

pub fn extract_external_scripts_from_html(html: &str) -> Vec<String> {
    if !contains_ci(html, "<script") {
        return Vec::new();
    }
    let dom = parse_html(html);
    let mut srcs = Vec::new();
    let mut stack = vec![dom.root];
    while let Some(id) = stack.pop() {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "template" {
                continue;
            }
            if el.tag == "script" {
                if is_executable_script_type(el.attr("type")) {
                    if let Some(raw_src) = el.attr("src").filter(|s| !s.trim().is_empty()) {
                        let s = raw_src.trim().to_owned();
                        if !srcs.contains(&s) {
                            srcs.push(s);
                        }
                    }
                }
                continue;
            }
        }
        let mut c = dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = dom.node(cid).prev_sibling;
        }
    }
    srcs
}

pub fn collect_script_entries(
    dom: &DomTree,
    external_scripts: &HashMap<String, String>,
) -> Vec<ScriptEntry> {
    let mut entries = Vec::new();
    let mut stack = vec![dom.root];
    while let Some(id) = stack.pop() {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "template" {
                continue;
            }
            if el.tag == "script" {
                if is_executable_script_type(el.attr("type")) {
                    if let Some(raw_src) = el.attr("src") {
                        let key = raw_src.trim();
                        if !key.is_empty() {
                            if let Some(code) = external_scripts.get(key) {
                                if !code.trim().is_empty() {
                                    entries.push(ScriptEntry {
                                        code: code.clone(),
                                        defer: el.attr("defer").is_some(),
                                    });
                                }
                            }
                        }
                    } else {
                        let text = dom.collect_text(id);
                        if !text.trim().is_empty() {
                            entries.push(ScriptEntry { code: text, defer: false });
                        }
                    }
                }
                continue;
            }
        }
        let mut c = dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = dom.node(cid).prev_sibling;
        }
    }
    entries
}

pub fn collect_script_texts(dom: &DomTree) -> Vec<String> {
    collect_script_entries(dom, &HashMap::new())
        .into_iter()
        .map(|e| e.code)
        .collect()
}

fn is_executable_script_type(raw_type: Option<&str>) -> bool {
    let Some(t) = raw_type else {
        return true;
    };
    let mime = t.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "" | "module"
            | "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript"
            | "application/x-javascript"
            | "text/x-javascript"
            | "text/jscript"
            | "text/livescript"
    )
}

pub(super) fn has_inline_event_handler(dom: &DomTree, target_node_id: usize, event_type: &str) -> bool {
    if target_node_id >= dom.node_count() {
        return false;
    }
    let attr_name = format!("on{event_type}");
    let mut cur = Some(NodeId(target_node_id));
    while let Some(nid) = cur {
        if dom
            .node(nid)
            .as_element()
            .and_then(|el| el.attr(&attr_name))
            .is_some_and(|v| !v.trim().is_empty())
        {
            return true;
        }
        cur = dom.node(nid).parent;
    }
    false
}

fn find_enclosing_form(dom: &DomTree, mut cur: NodeId) -> Option<NodeId> {
    loop {
        if dom
            .node(cur)
            .as_element()
            .is_some_and(|el| el.tag == "form")
        {
            return Some(cur);
        }
        cur = dom.node(cur).parent?;
    }
}
