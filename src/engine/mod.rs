pub mod arena;
pub mod css;
pub mod display_list;
pub mod dom;
mod forms;
pub mod html;
pub mod layout;
pub mod style;
mod types;

#[cfg(test)]
mod tests;

pub use types::{
    Color, DisplayCommand, FormSubmission, HitTestResult, InputKey, PipelineMetrics, Rect,
    TextMatch,
};

use std::collections::HashMap;
use std::time::Instant;

use forms::init_form_values;

use crate::engine::arena::NodeId;
use crate::engine::css::{contains_ci, parse_stylesheet, Cursor, Stylesheet};
use crate::engine::display_list::build_display_list;
use crate::engine::dom::DomTree;
use crate::engine::html::parse_html;
use crate::engine::layout::{
    find_text_matches_in_display_list, hit_test_layout, hit_test_raw_element_viewport,
    hit_test_viewport, hover_href_for_node, layout_document_ex, select_text_in_display_list,
    FormFieldState, LayoutBox,
};
use crate::engine::style::{hover_chain_could_match, resolve_styles_ex, ComputedStyle};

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
    hovered_node: Option<NodeId>,
    focused_node: Option<NodeId>,
}

impl PageDocument {
    pub fn render_page(
        html: &str,
        extra_css: &str,
        viewport_width: f32,
        viewport_height: f32,
    ) -> Self {
        let total_start = Instant::now();

        let t_html = Instant::now();
        let dom = parse_html(html);
        let html_parse_us = t_html.elapsed().as_micros() as u64;

        let title = dom.extract_title();
        let form_values = init_form_values(&dom);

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
        let styles =
            resolve_styles_ex(&dom, &stylesheet, viewport_width, viewport_height, None, None);
        let style_us = t_style.elapsed().as_micros() as u64;

        let image_sizes = HashMap::new();
        let t_layout = Instant::now();
        let layout_res = layout_document_ex(
            &dom,
            &styles,
            viewport_width,
            viewport_height,
            &image_sizes,
            &form_values,
            None,
        );
        let layout_us = t_layout.elapsed().as_micros() as u64;

        let t_dl = Instant::now();
        let display_commands = build_display_list(&layout_res.root, &styles);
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
            hovered_node: None,
            focused_node: None,
        }
    }

    pub fn relayout(&mut self, viewport_width: f32, viewport_height: f32) {
        self.viewport_width = viewport_width;
        self.viewport_height = viewport_height;

        if self.stylesheet.has_media_queries() {
            let t_style = Instant::now();
            self.styles = resolve_styles_ex(
                &self.dom,
                &self.stylesheet,
                viewport_width,
                viewport_height,
                self.hovered_node,
                self.focused_node,
            );
            self.metrics.style_us = t_style.elapsed().as_micros() as u64;
        }

        self.relayout_with_current_styles();
    }

    fn relayout_with_current_styles(&mut self) {
        let t_layout = Instant::now();
        let layout_res = layout_document_ex(
            &self.dom,
            &self.styles,
            self.viewport_width,
            self.viewport_height,
            &self.image_sizes,
            &self.form_values,
            self.focused_node,
        );
        let layout_us = t_layout.elapsed().as_micros() as u64;

        let t_dl = Instant::now();
        let display_commands = build_display_list(&layout_res.root, &self.styles);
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
        self.styles = resolve_styles_ex(
            &self.dom,
            &self.stylesheet,
            self.viewport_width,
            self.viewport_height,
            self.hovered_node,
            self.focused_node,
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
            hover_chain_could_match(
                &self.dom,
                &self.stylesheet,
                nid,
                self.viewport_width,
                self.viewport_height,
                self.focused_node,
            )
        });
        let new_affected = new_hover.is_some_and(|nid| {
            hover_chain_could_match(
                &self.dom,
                &self.stylesheet,
                nid,
                self.viewport_width,
                self.viewport_height,
                self.focused_node,
            )
        });
        if !prev_affected && !new_affected {
            return false;
        }

        let t_style = Instant::now();
        let new_styles = resolve_styles_ex(
            &self.dom,
            &self.stylesheet,
            self.viewport_width,
            self.viewport_height,
            self.hovered_node,
            self.focused_node,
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

    pub fn hit_test(&self, doc_x: f32, doc_y: f32) -> Option<HitTestResult> {
        hit_test_layout(&self.dom, &self.styles, &self.layout_root, doc_x, doc_y)
    }

    pub fn hit_test_viewport(
        &self,
        vp_x: f32,
        vp_y: f32,
        scroll_y: f32,
    ) -> Option<HitTestResult> {
        hit_test_viewport(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
        )
    }

    pub fn cursor_is_pointer_at(&self, vp_x: f32, vp_y: f32, scroll_y: f32) -> bool {
        let Some(nid) = hit_test_raw_element_viewport(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
        ) else {
            return false;
        };
        self.styles[nid.0].cursor == Cursor::Pointer
    }

    pub fn set_hover_at(&mut self, vp_x: f32, vp_y: f32, scroll_y: f32) -> bool {
        let new_hover = hit_test_raw_element_viewport(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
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
        let hover_el = hit_test_raw_element_viewport(
            &self.dom,
            &self.styles,
            &self.layout_root,
            vp_x,
            vp_y,
            scroll_y,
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
}
