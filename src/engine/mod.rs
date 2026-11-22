pub mod arena;
pub mod css;
pub mod display_list;
pub mod dom;
mod forms;
pub mod html;
mod inspect;
pub mod js;
pub mod layout;
pub mod style;
mod types;

#[cfg(test)]
mod tests;

pub use types::{
    Color, ConsoleEntry, ConsoleLevel, DisplayCommand, DomInspectNode, FormSubmission,
    HitTestResult, InputKey, JsEventResult, NodeInspection, PipelineMetrics, Rect, TextMatch,
};

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use forms::init_forms_and_controls;

use crate::engine::arena::NodeId;
use crate::engine::css::{contains_ci, parse_stylesheet, Cursor, Position, Stylesheet};
use crate::engine::display_list::build_display_list_ex;
use crate::engine::dom::DomTree;
use crate::engine::html::parse_html;
use crate::engine::layout::{
    find_scrollable_chain_at_viewport, find_text_matches_in_display_list,
    hit_test_layout_with_scroll, hit_test_raw_element_viewport_with_scroll,
    hit_test_viewport_with_scroll, hover_href_for_node, layout_document_with_state,
    select_text_in_display_list, FormFieldState, LayoutBox,
};
use crate::engine::style::{
    hover_chain_could_match_with_state, resolve_styles_with_state, ComputedStyle,
};

#[derive(Debug)]
pub struct PageDocument {
    dom: DomTree,
    stylesheet: Stylesheet,
    styles: Vec<ComputedStyle>,
    layout_root: LayoutBox,
    display_commands: Vec<DisplayCommand>,
    content_height: f32,
    title: String,
    metrics: PipelineMetrics,
    viewport_width: f32,
    viewport_height: f32,
    image_sizes: HashMap<String, (u32, u32)>,
    form_values: HashMap<NodeId, FormFieldState>,
    checked_nodes: HashSet<NodeId>,
    select_values: HashMap<NodeId, usize>,
    scroll_offsets: HashMap<NodeId, f32>,
    hovered_node: Option<NodeId>,
    focused_node: Option<NodeId>,
    extra_css: String,
    js_runtime: Option<js::JsRuntime>,
    local_storage: HashMap<String, String>,
    session_storage: HashMap<String, String>,
    storage_dirty: bool,
    console_logs: Vec<ConsoleEntry>,
}

impl PageDocument {
    pub fn render_page(
        html: &str,
        extra_css: &str,
        viewport_width: f32,
        viewport_height: f32,
    ) -> Self {
        Self::render_page_with_storage(
            html,
            extra_css,
            viewport_width,
            viewport_height,
            HashMap::new(),
            HashMap::new(),
        )
    }

    /// Render page providing initial origin-scoped `localStorage` and tab `sessionStorage` maps
    /// for inline `<script>` execution.
    pub fn render_page_with_storage(
        html: &str,
        extra_css: &str,
        viewport_width: f32,
        viewport_height: f32,
        mut local_storage: HashMap<String, String>,
        mut session_storage: HashMap<String, String>,
    ) -> Self {
        let total_start = Instant::now();

        let t_html = Instant::now();
        let mut dom = parse_html(html);
        let html_parse_us = t_html.elapsed().as_micros() as u64;

        let (mut form_values, mut checked_nodes, mut select_values) = init_forms_and_controls(&dom);
        let mut focused_node = None;
        let mut storage_dirty = false;
        let mut console_logs = Vec::new();
        let mut js_runtime = None;

        if contains_ci(html, "<script") {
            let mut rt = js::JsRuntime::new();
            let mut host = js::vm::HostContext {
                dom: &mut dom,
                form_values: &mut form_values,
                checked_nodes: &mut checked_nodes,
                select_values: &mut select_values,
                focused_node: &mut focused_node,
                local_storage: &mut local_storage,
                session_storage: &mut session_storage,
                storage_dirty: &mut storage_dirty,
                console_logs: &mut console_logs,
                dom_mutated: false,
            };
            rt.run_inline_scripts(&mut host);
            js_runtime = Some(rt);
        }

        let title = dom.extract_title();

        let t_css = Instant::now();
        let mut combined_css = dom.extract_styles();
        if !extra_css.is_empty() {
            if !combined_css.is_empty() {
                combined_css.push('\n');
            }
            combined_css.push_str(extra_css);
        }
        let stylesheet = parse_stylesheet(&combined_css);
        let css_parse_us = t_css.elapsed().as_micros() as u64;

        let t_style = Instant::now();
        let styles = resolve_styles_with_state(
            &dom,
            &stylesheet,
            viewport_width,
            viewport_height,
            None,
            focused_node,
            &checked_nodes,
        );
        let style_us = t_style.elapsed().as_micros() as u64;

        let image_sizes = HashMap::new();
        let scroll_offsets = HashMap::new();
        let t_layout = Instant::now();
        let layout_res = layout_document_with_state(
            &dom,
            &styles,
            viewport_width,
            viewport_height,
            &image_sizes,
            &form_values,
            focused_node,
            &checked_nodes,
            &select_values,
        );
        let layout_us = t_layout.elapsed().as_micros() as u64;

        let t_dl = Instant::now();
        let display_commands = build_display_list_ex(&layout_res.root, &styles, &scroll_offsets);
        let display_list_us = t_dl.elapsed().as_micros() as u64;

        let total_us = total_start.elapsed().as_micros() as u64;
        let metrics = PipelineMetrics {
            html_parse_us,
            css_parse_us,
            style_us,
            layout_us,
            display_list_us,
            total_us,
            dom_nodes: dom.node_count(),
            layout_boxes: layout_res.box_count,
            display_commands: display_commands.len(),
        };

        Self {
            dom,
            stylesheet,
            styles,
            layout_root: layout_res.root,
            display_commands,
            content_height: layout_res.content_height,
            title,
            metrics,
            viewport_width,
            viewport_height,
            image_sizes,
            form_values,
            checked_nodes,
            select_values,
            scroll_offsets,
            hovered_node: None,
            focused_node,
            extra_css: extra_css.to_owned(),
            js_runtime,
            local_storage,
            session_storage,
            storage_dirty,
            console_logs,
        }
    }

    pub fn relayout(&mut self, viewport_width: f32, viewport_height: f32) {
        self.viewport_width = viewport_width;
        self.viewport_height = viewport_height;

        if self.stylesheet.has_media_queries() {
            let t_style = Instant::now();
            self.styles = resolve_styles_with_state(
                &self.dom,
                &self.stylesheet,
                viewport_width,
                viewport_height,
                self.hovered_node,
                self.focused_node,
                &self.checked_nodes,
            );
            self.metrics.style_us = t_style.elapsed().as_micros() as u64;
        }

        self.relayout_with_current_styles();
    }

    fn relayout_with_current_styles(&mut self) {
        let t_layout = Instant::now();
        let layout_res = layout_document_with_state(
            &self.dom,
            &self.styles,
            self.viewport_width,
            self.viewport_height,
            &self.image_sizes,
            &self.form_values,
            self.focused_node,
            &self.checked_nodes,
            &self.select_values,
        );
        let layout_us = t_layout.elapsed().as_micros() as u64;

        clamp_scroll_offsets(&layout_res.root, &mut self.scroll_offsets);

        let t_dl = Instant::now();
        let display_commands =
            build_display_list_ex(&layout_res.root, &self.styles, &self.scroll_offsets);
        let display_list_us = t_dl.elapsed().as_micros() as u64;

        self.layout_root = layout_res.root;
        self.content_height = layout_res.content_height;
        self.display_commands = display_commands;
        self.metrics.layout_us = layout_us;
        self.metrics.display_list_us = display_list_us;
        self.metrics.layout_boxes = layout_res.box_count;
        self.metrics.display_commands = self.display_commands.len();
        self.metrics.total_us = self.metrics.html_parse_us
            + self.metrics.css_parse_us
            + self.metrics.style_us
            + layout_us
            + display_list_us;
    }

    fn recompute_styles_and_layout(&mut self) {
        let t_style = Instant::now();
        self.styles = resolve_styles_with_state(
            &self.dom,
            &self.stylesheet,
            self.viewport_width,
            self.viewport_height,
            self.hovered_node,
            self.focused_node,
            &self.checked_nodes,
        );
        self.metrics.style_us = t_style.elapsed().as_micros() as u64;
        self.relayout_with_current_styles();
    }

    fn set_hover_target(&mut self, new_hover: Option<NodeId>) -> bool {
        if new_hover == self.hovered_node {
            return false;
        }
        let prev_hover = self.hovered_node;
        self.hovered_node = new_hover;
        if !self.stylesheet.has_hover_rules() {
            return false;
        }
        let prev_affected = prev_hover.is_some_and(|nid| {
            hover_chain_could_match_with_state(
                &self.dom,
                &self.stylesheet,
                nid,
                self.viewport_width,
                self.viewport_height,
                self.focused_node,
                &self.checked_nodes,
            )
        });
        let new_affected = new_hover.is_some_and(|nid| {
            hover_chain_could_match_with_state(
                &self.dom,
                &self.stylesheet,
                nid,
                self.viewport_width,
                self.viewport_height,
                self.focused_node,
                &self.checked_nodes,
            )
        });
        if !prev_affected && !new_affected {
            return false;
        }

        let t_style = Instant::now();
        let new_styles = resolve_styles_with_state(
            &self.dom,
            &self.stylesheet,
            self.viewport_width,
            self.viewport_height,
            self.hovered_node,
            self.focused_node,
            &self.checked_nodes,
        );
        let style_us = t_style.elapsed().as_micros() as u64;
        if new_styles == self.styles {
            return false;
        }
        self.styles = new_styles;
        self.metrics.style_us = style_us;
        self.relayout_with_current_styles();
        true
    }

    #[inline]
    pub fn display_list(&self) -> &[DisplayCommand] {
        &self.display_commands
    }

    #[inline]
    pub fn content_height(&self) -> f32 {
        self.content_height
    }

    #[inline]
    pub fn title(&self) -> &str {
        &self.title
    }

    #[inline]
    pub fn metrics(&self) -> &PipelineMetrics {
        &self.metrics
    }

    /// Positive `delta_y` scrolls down; returns true if an inner scrollable container moved.
    pub fn scroll_element_at(
        &mut self,
        vp_x: f32,
        vp_y: f32,
        page_scroll_y: f32,
        delta_y: f32,
    ) -> bool {
        if delta_y.abs() <= f32::EPSILON {
            return false;
        }
        let chain = find_scrollable_chain_at_viewport(
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            page_scroll_y,
            &self.scroll_offsets,
        );
        for (nid, max_y) in chain {
            let old = self
                .scroll_offsets
                .get(&nid)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, max_y);
            let new = (old + delta_y).clamp(0.0, max_y);
            if (new - old).abs() > 0.01 {
                self.scroll_offsets.insert(nid, new);
                let t_dl = Instant::now();
                self.display_commands =
                    build_display_list_ex(&self.layout_root, &self.styles, &self.scroll_offsets);
                self.metrics.display_list_us = t_dl.elapsed().as_micros() as u64;
                self.metrics.display_commands = self.display_commands.len();
                return true;
            }
        }
        false
    }

    pub fn hit_test(&self, doc_x: f32, doc_y: f32) -> Option<HitTestResult> {
        hit_test_layout_with_scroll(
            &self.dom,
            &self.styles,
            &self.layout_root,
            doc_x,
            doc_y,
            &self.scroll_offsets,
        )
    }

    pub fn hit_test_viewport(
        &self,
        vp_x: f32,
        vp_y: f32,
        scroll_y: f32,
    ) -> Option<HitTestResult> {
        hit_test_viewport_with_scroll(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
            &self.scroll_offsets,
        )
    }

    pub fn cursor_is_pointer_at(&self, vp_x: f32, vp_y: f32, scroll_y: f32) -> bool {
        let Some(nid) = hit_test_raw_element_viewport_with_scroll(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
            &self.scroll_offsets,
        ) else {
            return false;
        };
        self.styles[nid.0].cursor == Cursor::Pointer
    }

    pub fn set_hover_at(&mut self, vp_x: f32, vp_y: f32, scroll_y: f32) -> bool {
        let new_hover = hit_test_raw_element_viewport_with_scroll(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
            &self.scroll_offsets,
        );
        self.set_hover_target(new_hover)
    }

    /// Performs a single viewport hit-test, updates `:hover` state if needed, and
    /// returns `(visual_changed, cursor_is_pointer, hover_href)`.
    pub fn hover_state_at(
        &mut self,
        vp_x: f32,
        vp_y: f32,
        scroll_y: f32,
    ) -> (bool, bool, Option<String>) {
        let hover_el = hit_test_raw_element_viewport_with_scroll(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
            &self.scroll_offsets,
        );
        let visual_changed = self.set_hover_target(hover_el);
        let cursor_pointer = hover_el
            .map(|nid| self.styles[nid.0].cursor == Cursor::Pointer)
            .unwrap_or(false);
        let hover_href = hover_el.and_then(|nid| hover_href_for_node(&self.dom, nid));
        (visual_changed, cursor_pointer, hover_href)
    }

    pub fn extract_external_stylesheets(html: &str) -> Vec<String> {
        if !contains_ci(html, "<link") {
            return Vec::new();
        }
        let dom = parse_html(html);
        let mut urls = Vec::new();
        let mut stack = vec![dom.root];
        while let Some(id) = stack.pop() {
            if let Some(el) = dom.node(id).as_element() {
                if el.tag == "link" {
                    let is_stylesheet = el
                        .attr("rel")
                        .map(|r| r.split_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet")))
                        .unwrap_or(false);
                    if is_stylesheet {
                        if let Some(href) = el.attr("href").filter(|h| !h.trim().is_empty()) {
                            let h = href.trim().to_owned();
                            if !urls.contains(&h) {
                                urls.push(h);
                            }
                        }
                    }
                }
            }
            let mut c = dom.node(id).last_child;
            while let Some(cid) = c {
                stack.push(cid);
                c = dom.node(cid).prev_sibling;
            }
        }
        urls
    }

    pub fn extract_image_sources(&self) -> Vec<String> {
        let mut srcs = Vec::new();
        let mut stack = vec![self.dom.root];
        while let Some(id) = stack.pop() {
            if let Some(el) = self.dom.node(id).as_element() {
                if el.tag == "img" {
                    if let Some(src) = el.attr("src").filter(|s| !s.trim().is_empty()) {
                        let s = src.trim().to_owned();
                        if !srcs.contains(&s) {
                            srcs.push(s);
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
        srcs
    }

    pub fn update_image_sizes(
        &mut self,
        sizes: &HashMap<String, (u32, u32)>,
        viewport_width: f32,
        viewport_height: f32,
    ) -> bool {
        let mut changed = false;
        for (k, &dim) in sizes {
            if self.image_sizes.get(k).copied() != Some(dim) {
                self.image_sizes.insert(k.clone(), dim);
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        self.relayout(viewport_width, viewport_height);
        true
    }

    pub fn find_text_matches(&self, query: &str) -> Vec<TextMatch> {
        find_text_matches_in_display_list(&self.display_commands, query)
    }

    pub fn select_text_in_range(
        &self,
        start_doc_x: f32,
        start_doc_y: f32,
        end_doc_x: f32,
        end_doc_y: f32,
    ) -> (Vec<Rect>, String) {
        select_text_in_display_list(
            &self.display_commands,
            start_doc_x,
            start_doc_y,
            end_doc_x,
            end_doc_y,
        )
    }

    #[inline]
    pub fn dom_node_count(&self) -> usize {
        self.dom.node_count()
    }

    pub fn inspect_node_id_at(&self, vp_x: f32, vp_y: f32, page_scroll_y: f32) -> Option<usize> {
        inspect::inspect_node_id_at(self, vp_x, vp_y, page_scroll_y)
    }

    pub fn inspect_dom_tree(&self) -> Vec<DomInspectNode> {
        inspect::inspect_dom_tree(&self.dom)
    }

    pub fn inspect_node(&self, node_id: usize) -> Option<NodeInspection> {
        inspect::inspect_node(self, node_id)
    }

    /// Returns true if `node_id` or any element ancestor uses `position: fixed`.
    #[inline]
    pub fn is_node_fixed(&self, node_id: usize) -> bool {
        let mut cur = (node_id < self.dom.node_count()).then_some(NodeId(node_id));
        while let Some(nid) = cur {
            if self
                .styles
                .get(nid.0)
                .is_some_and(|st| st.position == Position::Fixed)
            {
                return true;
            }
            cur = self.dom.node(nid).parent;
        }
        false
    }
}

fn clamp_scroll_offsets(root: &LayoutBox, scroll_offsets: &mut HashMap<NodeId, f32>) {
    if scroll_offsets.is_empty() {
        return;
    }
    let mut max_by_node: HashMap<NodeId, f32> = HashMap::new();
    collect_max_scrolls(root, &mut max_by_node);
    scroll_offsets.retain(|nid, off| {
        if let Some(&max_y) = max_by_node.get(nid) {
            if max_y > 0.0 {
                *off = off.clamp(0.0, max_y);
                return true;
            }
        }
        false
    });
}

fn collect_max_scrolls(lb: &LayoutBox, out: &mut HashMap<NodeId, f32>) {
    if lb.max_scroll_y > 0.0 {
        if let Some(nid) = lb.node_id {
            out.insert(nid, lb.max_scroll_y);
        }
    }
    for c in &lb.children {
        collect_max_scrolls(c, out);
    }
    for frag in &lb.inline_items {
        if let layout::InlineFragment::InlineBox(ib) = frag {
            collect_max_scrolls(ib, out);
        }
    }
}
