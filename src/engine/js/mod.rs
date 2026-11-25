pub mod ast;
pub mod builtins;
pub mod dom_bindings;
pub mod json;
pub mod lexer;
pub mod parser;
pub mod value;
pub mod vm;

#[cfg(test)]
mod tests;

use builtins::make_event_value;
use vm::{HostContext, JsValue, JsVm, ListenerTarget};

use crate::engine::arena::NodeId;
use crate::engine::css::parse_stylesheet;
use crate::engine::dom::DomTree;
use crate::engine::{ConsoleEntry, ConsoleLevel, JsEventResult, PageDocument};

#[derive(Debug, Default)]
pub struct JsRuntime {
    pub vm: JsVm,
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
        let scripts = collect_script_texts(host.dom);
        for code in scripts {
            if !code.trim().is_empty() {
                let _ = self.vm.eval_script(&code, host);
            }
        }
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

        let attr_name = format!("on{event_type}");
        let (ev_rc, ev_val) =
            make_event_value(event_type, Some(start_id), ListenerTarget::Element(start_id));
        let mut handled = false;

        for target in bubble_path {
            ev_rc.borrow_mut().current_target = target;
            let this_val = match target {
                ListenerTarget::Document => JsValue::Document,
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

impl PageDocument {
    /// Dispatch a DOM event (`"click"`, `"input"`, `"change"`, `"submit"`) to `target_node_id`
    /// (bubbling up ancestors to `document`). Recomputes styles/layout automatically if mutated.
    pub fn dispatch_js_event(&mut self, target_node_id: usize, event_type: &str) -> JsEventResult {
        if self.js_runtime.is_none() && !has_inline_event_handler(&self.dom, target_node_id, event_type) {
            return JsEventResult::default();
        }
        let mut rt = self.js_runtime.take().unwrap_or_default();
        let res = {
            let mut host = HostContext {
                dom: &mut self.dom,
                form_values: &mut self.form_values,
                checked_nodes: &mut self.checked_nodes,
                select_values: &mut self.select_values,
                focused_node: &mut self.focused_node,
                local_storage: &mut self.local_storage,
                session_storage: &mut self.session_storage,
                storage_dirty: &mut self.storage_dirty,
                console_logs: &mut self.console_logs,
                dom_mutated: false,
            };
            rt.dispatch_event(target_node_id, event_type, &mut host)
        };
        self.js_runtime = Some(rt);
        if res.mutated {
            self.sync_after_js_mutation();
        }
        res
    }

    /// Evaluate JavaScript code in the document's persistent JS VM context (for DevTools Console REPL).
    /// Recomputes styles/layout automatically if DOM/styles mutated.
    pub fn eval_js(&mut self, code: &str) -> Result<String, String> {
        let mut rt = self.js_runtime.take().unwrap_or_default();
        let mutated;
        let out = {
            let mut host = HostContext {
                dom: &mut self.dom,
                form_values: &mut self.form_values,
                checked_nodes: &mut self.checked_nodes,
                select_values: &mut self.select_values,
                focused_node: &mut self.focused_node,
                local_storage: &mut self.local_storage,
                session_storage: &mut self.session_storage,
                storage_dirty: &mut self.storage_dirty,
                console_logs: &mut self.console_logs,
                dom_mutated: false,
            };
            let r = rt.eval_code(code, &mut host);
            mutated = host.dom_mutated;
            r
        };
        self.js_runtime = Some(rt);
        if mutated {
            self.sync_after_js_mutation();
        }
        out
    }

    #[inline]
    pub fn console_logs(&self) -> &[ConsoleEntry] {
        &self.console_logs
    }

    #[inline]
    pub fn clear_console_logs(&mut self) {
        self.console_logs.clear();
    }

    #[inline]
    pub fn js_local_storage(&self) -> & std::collections::HashMap<String, String> {
        &self.local_storage
    }

    #[inline]
    pub fn js_session_storage(&self) -> &std::collections::HashMap<String, String> {
        &self.session_storage
    }

    #[inline]
    pub fn take_js_storage_dirty(&mut self) -> bool {
        std::mem::take(&mut self.storage_dirty)
    }

    /// O(1) lookup of `download` attribute on `node_id` or its enclosing `<a download>` ancestor.
    pub fn node_download_attr(&self, node_id: usize) -> Option<String> {
        let mut cur = (node_id < self.dom.node_count()).then_some(NodeId(node_id));
        while let Some(nid) = cur {
            if let Some(el) = self.dom.node(nid).as_element() {
                if el.tag == "a" {
                    if let Some(val) = el.attr("download") {
                        return Some(val.to_owned());
                    }
                }
            }
            cur = self.dom.node(nid).parent;
        }
        None
    }

    fn sync_after_js_mutation(&mut self) {
        self.title = self.dom.extract_title();
        let mut combined_css = self.dom.extract_styles();
        if !self.extra_css.is_empty() {
            if !combined_css.is_empty() {
                combined_css.push('\n');
            }
            combined_css.push_str(&self.extra_css);
        }
        let css_hash = crate::engine::dirty::hash_css_str(&combined_css);
        if css_hash != self.style_css_hash {
            self.stylesheet = parse_stylesheet(&combined_css);
            self.style_css_hash = css_hash;
        }
        self.metrics.dom_nodes = self.dom.node_count();
        self.dirty.sync_len(self.metrics.dom_nodes);
        self.recompute_styles_and_layout();
    }
}

pub fn collect_script_texts(dom: &DomTree) -> Vec<String> {
    let mut scripts = Vec::new();
    let mut stack = vec![dom.root];
    while let Some(id) = stack.pop() {
        if let Some(el) = dom.node(id).as_element() {
            if el.tag == "script" {
                if el.attr("src").is_none() && is_executable_script_type(el.attr("type")) {
                    let text = dom.collect_text(id);
                    if !text.is_empty() {
                        scripts.push(text);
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
    scripts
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

fn has_inline_event_handler(dom: &DomTree, target_node_id: usize, event_type: &str) -> bool {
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
