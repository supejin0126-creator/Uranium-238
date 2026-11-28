use std::collections::HashMap;

use super::async_rt::tick_due_tasks;
use super::fetch_api::complete_fetch_and_drain;
use super::vm::HostContext;
use super::{has_inline_event_handler, JsRuntime};

use crate::engine::arena::NodeId;
use crate::engine::css::parse_stylesheet;
use crate::engine::{ConsoleEntry, JsEventResult, JsFetchRequest, JsFetchResponse, PageDocument};

impl PageDocument {
    /// Dispatch a DOM event (`"click"`, `"input"`, `"change"`, `"submit"`) to `target_node_id`
    /// (bubbling up ancestors to `document` and `window`). Recomputes styles/layout automatically if mutated.
    pub fn dispatch_js_event(&mut self, target_node_id: usize, event_type: &str) -> JsEventResult {
        if self.js_runtime.is_none()
            && !has_inline_event_handler(&self.dom, target_node_id, event_type)
        {
            return JsEventResult::default();
        }
        let mut res = JsEventResult::default();
        self.with_js_runtime(true, |rt, host| {
            res = rt.dispatch_event(target_node_id, event_type, host);
            false
        });
        res
    }

    /// Evaluate JavaScript code in the document's persistent JS VM context (for DevTools Console REPL).
    /// Recomputes styles/layout automatically if DOM/styles mutated.
    pub fn eval_js(&mut self, code: &str) -> Result<String, String> {
        let mut out = Ok(String::new());
        self.with_js_runtime(true, |rt, host| {
            out = rt.eval_code(code, host);
            false
        });
        out
    }

    /// Returns `true` if microtasks, active timers/rAF, or in-flight `fetch()` requests remain.
    #[inline]
    pub fn has_pending_js_work(&self) -> bool {
        let Some(rt) = self.js_runtime.as_ref() else {
            return false;
        };
        rt.vm
            .scheduler
            .has_pending_work(rt.vm.promises.has_microtasks())
    }

    /// Returns `Some(0)` if runnable immediately, `Some(ms)` until the next due timer/rAF,
    /// or `None` when no timed JS work is scheduled.
    #[inline]
    pub fn next_js_wakeup_ms(&self) -> Option<u64> {
        let rt = self.js_runtime.as_ref()?;
        rt.vm
            .scheduler
            .next_wakeup_ms(rt.vm.promises.has_microtasks())
    }

    /// Run due JS timers, rAF callbacks, and microtasks against wall-clock elapsed time.
    /// Returns `true` if DOM, styles, or scroll position changed.
    pub fn tick_js(&mut self) -> bool {
        self.with_js_runtime(false, |rt, host| {
            rt.vm.scheduler.advance_real_clock();
            tick_due_tasks(&mut rt.vm, host)
        })
    }

    /// Advance the virtual JS clock by `delta_ms` deterministically and execute due timers/rAF/microtasks.
    pub fn tick_js_advance(&mut self, delta_ms: u64) -> bool {
        self.with_js_runtime(false, |rt, host| {
            rt.vm.scheduler.advance_virtual_clock(delta_ms);
            tick_due_tasks(&mut rt.vm, host)
        })
    }

    /// Drain outbound network requests queued by JavaScript `fetch()`.
    pub fn take_pending_js_fetches(&mut self) -> Vec<JsFetchRequest> {
        let Some(rt) = self.js_runtime.as_mut() else {
            return Vec::new();
        };
        std::mem::take(&mut rt.vm.scheduler.pending_fetch_queue)
    }

    /// Deliver a completed `fetch()` response to JS, resolving/rejecting its Promise and draining microtasks.
    pub fn complete_js_fetch(&mut self, request_id: u64, response: JsFetchResponse) -> bool {
        self.with_js_runtime(false, |rt, host| {
            complete_fetch_and_drain(&mut rt.vm, request_id, response, host)
        })
    }

    /// Returns and clears the latest target scroll Y requested by `window.scrollTo` / `scrollBy` / `scrollIntoView`.
    #[inline]
    pub fn take_pending_scroll_y(&mut self) -> Option<f32> {
        self.pending_scroll_y.take()
    }

    /// Synchronize current viewport scroll Y and dimensions for `window.scrollY` / `innerWidth` / `innerHeight`
    /// and `Element.getBoundingClientRect()`.
    #[inline]
    pub fn sync_viewport_scroll(&mut self, scroll_y: f32, viewport_w: f32, viewport_h: f32) {
        self.page_scroll_y = scroll_y.max(0.0);
        self.viewport_width = viewport_w;
        self.viewport_height = viewport_h;
    }

    pub(in crate::engine) fn run_post_layout_dom_content_loaded(&mut self) {
        if !self
            .js_runtime
            .as_ref()
            .is_some_and(JsRuntime::has_dom_content_loaded_listeners)
        {
            return;
        }
        self.with_js_runtime(false, |rt, host| {
            rt.dispatch_dom_content_loaded(host);
            false
        });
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
    pub fn js_local_storage(&self) -> &HashMap<String, String> {
        &self.local_storage
    }

    #[inline]
    pub fn js_session_storage(&self) -> &HashMap<String, String> {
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

    fn with_js_runtime(
        &mut self,
        create_if_none: bool,
        f: impl FnOnce(&mut JsRuntime, &mut HostContext<'_>) -> bool,
    ) -> bool {
        let mut rt = match self.js_runtime.take() {
            Some(rt) => rt,
            None if create_if_none => JsRuntime::default(),
            None => return false,
        };
        let (cb_changed, dm, dn, df, fl, psy) = {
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
                dirty_nodes: Vec::new(),
                dirty_full: false,
                force_layout: false,
                layout_root: Some(&self.layout_root),
                styles: Some(&self.styles),
                scroll_offsets: Some(&self.scroll_offsets),
                viewport_width: self.viewport_width,
                viewport_height: self.viewport_height,
                page_scroll_y: self.page_scroll_y,
                pending_scroll_y: None,
                document_url: &self.document_url,
            };
            let changed = f(&mut rt, &mut host);
            (
                changed,
                host.dom_mutated,
                host.dirty_nodes,
                host.dirty_full,
                host.force_layout,
                host.pending_scroll_y,
            )
        };
        self.js_runtime = Some(rt);
        self.sync_js_outcome(dm, dn, df, fl, psy) || cb_changed
    }

    fn sync_js_outcome(
        &mut self,
        dom_mutated: bool,
        dirty_nodes: Vec<NodeId>,
        mut dirty_full: bool,
        force_layout: bool,
        pending_scroll: Option<f32>,
    ) -> bool {
        if let Some(sy) = pending_scroll {
            self.pending_scroll_y = Some(sy);
            self.page_scroll_y = sy;
        }
        if !dom_mutated {
            return pending_scroll.is_some();
        }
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
            dirty_full = true;
        }
        self.metrics.dom_nodes = self.dom.node_count();
        self.dirty.sync_len(self.metrics.dom_nodes);
        if dirty_full || self.metrics.dom_nodes != self.styles.len() {
            self.dirty.mark_all_style();
            self.recompute_styles_and_layout();
        } else if !dirty_nodes.is_empty() {
            self.restyle_dirty_roots_and_sync(&dirty_nodes, force_layout);
        } else if force_layout {
            self.relayout_with_current_styles();
        } else {
            self.recompute_styles_and_layout();
        }
        true
    }
}
