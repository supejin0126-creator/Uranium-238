mod block;
mod flex;
mod float_ctx;
mod geometry;
mod grid;
mod hit_test;
mod inline;
mod parallel;
mod replaced;
mod selection;
pub(crate) mod sticky;
mod svg;
mod table;
mod text;

#[cfg(test)]
mod tests;

pub use hit_test::{
    collect_fixed_boxes, find_node_box_with_scroll, find_node_rect, find_node_rect_with_scroll,
    find_scrollable_chain_at_viewport, hit_test_layout, hit_test_layout_with_scroll,
    hit_test_raw_element_viewport, hit_test_raw_element_viewport_with_scroll, hit_test_viewport,
    hit_test_viewport_with_scroll, hover_href_for_node, ordered_child_indices, ChildPaintOrder,
    NodeLayoutInfo,
};
pub use sticky::{
    hit_test_raw_element_viewport_with_motion, hit_test_viewport_with_motion, StickyViewport,
};
pub(crate) use replaced::{
    collect_select_options, is_button_input_type, is_check_input_type, is_non_text_input_type,
};
pub use selection::{find_text_matches_in_display_list, select_text_in_display_list};
pub use text::{char_advance, measure_text};

use std::collections::{HashMap, HashSet};

use block::layout_block_node;
use flex::layout_flex_node;
use grid::layout_grid_node;
use replaced::{layout_form_control_node, layout_image_node};
use svg::layout_svg_node;
use table::layout_table_node;

use crate::engine::arena::NodeId;
use crate::engine::css::Display;
use crate::engine::dom::DomTree;
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DisplayCommand, Rect, TextMeasurer};

/// Tight vertical visual bounds and fixed-descendant hint used for O(1) subtree culling.
#[derive(Debug, Clone, Copy, Default)]
pub struct CullBounds {
    pub min_y: f32,
    pub max_y: f32,
    pub has_fixed: bool,
    pub has_sticky: bool,
    pub has_transform: bool,
}

#[derive(Debug, Clone)]
pub struct FormFieldState {
    pub value: String,
    pub cursor: usize,
    pub is_textarea: bool,
    pub is_password: bool,
    pub placeholder: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EdgeOffsets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl EdgeOffsets {
    #[inline]
    pub fn horizontal(&self) -> f32 {
        self.left + self.right
    }

    #[inline]
    pub fn vertical(&self) -> f32 {
        self.top + self.bottom
    }
}

#[derive(Debug, Clone)]
pub enum InlineFragment {
    BoxBg {
        node_id: NodeId,
        rect: Rect,
        bg_color: Color,
        border_color: Color,
        border_width: f32,
        border_radius: f32,
    },
    Text {
        node_id: NodeId,
        rect: Rect,
        text: String,
        color: Color,
        font_size: f32,
        bold: bool,
        underline: bool,
        line_through: bool,
    },
    InlineBox(LayoutBox),
    Vector(DisplayCommand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxType {
    Block,
    Flex,
    Grid,
    InlineBlock,
    AnonymousBlock,
    Table,
    TableRowGroup,
    TableRow,
    TableCell,
    Image,
    Svg,
    FormControl,
}

#[derive(Debug, Clone)]
pub struct LayoutBox {
    pub node_id: Option<NodeId>,
    pub box_type: BoxType,
    pub rect: Rect,         // border box
    pub padding_rect: Rect, // padding box (used for overflow clip)
    pub content_rect: Rect, // content box
    pub margin: EdgeOffsets,
    pub padding: EdgeOffsets,
    pub border: EdgeOffsets,
    pub is_fixed: bool,
    pub z_index: i32,
    pub has_z_index: bool,
    pub max_scroll_y: f32,
    pub image_src: Option<String>,
    pub children: Vec<LayoutBox>,
    pub inline_items: Vec<InlineFragment>,
    pub cull: CullBounds,
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<LayoutBox>();
    assert_send_sync::<DisplayCommand>();
};

impl LayoutBox {
    pub fn count_boxes(&self) -> usize {
        let mut count = 1usize;
        for c in &self.children {
            count += c.count_boxes();
        }
        for frag in &self.inline_items {
            if let InlineFragment::InlineBox(b) = frag {
                count += b.count_boxes();
            }
        }
        count
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.rect.x += dx;
        self.rect.y += dy;
        self.padding_rect.x += dx;
        self.padding_rect.y += dy;
        self.content_rect.x += dx;
        self.content_rect.y += dy;
        for c in &mut self.children {
            c.translate(dx, dy);
        }
        for frag in &mut self.inline_items {
            match frag {
                InlineFragment::BoxBg { rect, .. } | InlineFragment::Text { rect, .. } => {
                    rect.x += dx;
                    rect.y += dy;
                }
                InlineFragment::InlineBox(b) => b.translate(dx, dy),
                InlineFragment::Vector(cmd) => translate_display_cmd(cmd, dx, dy),
            }
        }
    }

    /// Translates normal-flow descendants by `(dx, dy)` while leaving viewport-anchored
    /// `position: fixed` descendants untouched.
    pub fn translate_flow(&mut self, dx: f32, dy: f32) {
        if (dx == 0.0 && dy == 0.0) || self.is_fixed {
            return;
        }
        self.rect.x += dx;
        self.rect.y += dy;
        self.padding_rect.x += dx;
        self.padding_rect.y += dy;
        self.content_rect.x += dx;
        self.content_rect.y += dy;
        for c in &mut self.children {
            if !c.is_fixed {
                c.translate_flow(dx, dy);
            }
        }
        for frag in &mut self.inline_items {
            match frag {
                InlineFragment::BoxBg { rect, .. } | InlineFragment::Text { rect, .. } => {
                    rect.x += dx;
                    rect.y += dy;
                }
                InlineFragment::InlineBox(b) => b.translate_flow(dx, dy),
                InlineFragment::Vector(cmd) => translate_display_cmd(cmd, dx, dy),
            }
        }
    }
}

#[inline]
fn translate_display_cmd(cmd: &mut DisplayCommand, dx: f32, dy: f32) {
    match cmd {
        DisplayCommand::SolidRect { rect, .. }
        | DisplayCommand::Border { rect, .. }
        | DisplayCommand::Text { rect, .. }
        | DisplayCommand::Image { rect, .. }
        | DisplayCommand::BoxShadow { rect, .. }
        | DisplayCommand::LinearGradient { rect, .. }
        | DisplayCommand::PushClip { rect }
        | DisplayCommand::PushRoundedClip { rect, .. } => {
            rect.x += dx;
            rect.y += dy;
        }
        DisplayCommand::Circle { cx, cy, .. } => {
            *cx += dx;
            *cy += dy;
        }
        DisplayCommand::Line { x1, y1, x2, y2, .. } => {
            *x1 += dx;
            *y1 += dy;
            *x2 += dx;
            *y2 += dy;
        }
        DisplayCommand::PushTransform { matrix } => {
            matrix[4] += dx - matrix[0] * dx - matrix[1] * dy;
            matrix[5] += dy - matrix[2] * dx - matrix[3] * dy;
        }
        DisplayCommand::PopClip
        | DisplayCommand::PushOpacity { .. }
        | DisplayCommand::PopOpacity
        | DisplayCommand::PopTransform
        | DisplayCommand::PushFontFamily { .. }
        | DisplayCommand::PopFontFamily
        | DisplayCommand::PushFixed
        | DisplayCommand::PopFixed => {}
    }
}

#[derive(Clone, Copy)]
pub struct LayoutContext<'a> {
    pub dom: &'a DomTree,
    pub styles: &'a [ComputedStyle],
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub image_sizes: &'a HashMap<String, (u32, u32)>,
    pub form_values: &'a HashMap<NodeId, FormFieldState>,
    pub focused_node: Option<NodeId>,
    pub checked_nodes: &'a HashSet<NodeId>,
    pub select_values: &'a HashMap<NodeId, usize>,
    pub text_measurer: Option<&'a dyn TextMeasurer>,
    pub text_measurer_id: u64,
    pub allow_parallel: bool,
}

impl<'a> LayoutContext<'a> {
    #[inline]
    pub(super) fn char_advance(&self, ch: char, font_size: f32, bold: bool) -> f32 {
        text::char_advance_with(self.text_measurer, ch, font_size, bold)
    }

    #[inline]
    pub(super) fn measure_text(&self, s: &str, font_size: f32, bold: bool) -> f32 {
        text::measure_text_with(self.text_measurer, self.text_measurer_id, s, font_size, bold)
    }

    #[inline]
    pub(super) fn char_advance_family(
        &self,
        ch: char,
        font_size: f32,
        bold: bool,
        family: Option<&str>,
    ) -> f32 {
        text::char_advance_with_family(self.text_measurer, ch, font_size, bold, family)
    }

    #[inline]
    pub(super) fn measure_text_family(
        &self,
        s: &str,
        font_size: f32,
        bold: bool,
        family: Option<&str>,
    ) -> f32 {
        text::measure_text_with_family(
            self.text_measurer,
            self.text_measurer_id,
            s,
            font_size,
            bold,
            family,
        )
    }
}

pub struct LayoutResult {
    pub root: LayoutBox,
    pub content_height: f32,
    pub box_count: usize,
}

pub fn layout_document(
    dom: &DomTree,
    styles: &[ComputedStyle],
    viewport_width: f32,
    viewport_height: f32,
) -> LayoutResult {
    let empty_imgs = HashMap::new();
    let empty_forms = HashMap::new();
    layout_document_ex(
        dom,
        styles,
        viewport_width,
        viewport_height,
        &empty_imgs,
        &empty_forms,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn layout_document_ex(
    dom: &DomTree,
    styles: &[ComputedStyle],
    viewport_width: f32,
    viewport_height: f32,
    image_sizes: &HashMap<String, (u32, u32)>,
    form_values: &HashMap<NodeId, FormFieldState>,
    focused_node: Option<NodeId>,
) -> LayoutResult {
    let mut default_checked = HashSet::new();
    for idx in 0..dom.node_count() {
        let nid = NodeId(idx);
        if let Some(el) = dom.node(nid).as_element() {
            if el.tag == "input"
                && el.attr("type").is_some_and(is_check_input_type)
                && el.attr("checked").is_some()
            {
                default_checked.insert(nid);
            }
        }
    }
    let empty_selects = HashMap::new();
    layout_document_with_state(
        dom,
        styles,
        viewport_width,
        viewport_height,
        image_sizes,
        form_values,
        focused_node,
        &default_checked,
        &empty_selects,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn layout_document_with_state(
    dom: &DomTree,
    styles: &[ComputedStyle],
    viewport_width: f32,
    viewport_height: f32,
    image_sizes: &HashMap<String, (u32, u32)>,
    form_values: &HashMap<NodeId, FormFieldState>,
    focused_node: Option<NodeId>,
    checked_nodes: &HashSet<NodeId>,
    select_values: &HashMap<NodeId, usize>,
) -> LayoutResult {
    layout_document_with_measurer(
        dom,
        styles,
        viewport_width,
        viewport_height,
        image_sizes,
        form_values,
        focused_node,
        checked_nodes,
        select_values,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn layout_document_with_measurer(
    dom: &DomTree,
    styles: &[ComputedStyle],
    viewport_width: f32,
    viewport_height: f32,
    image_sizes: &HashMap<String, (u32, u32)>,
    form_values: &HashMap<NodeId, FormFieldState>,
    focused_node: Option<NodeId>,
    checked_nodes: &HashSet<NodeId>,
    select_values: &HashMap<NodeId, usize>,
    text_measurer: Option<&dyn TextMeasurer>,
) -> LayoutResult {
    let measurer_id = if text_measurer.is_some() {
        crate::engine::dirty::next_measurer_id()
    } else {
        0
    };
    layout_document_with_measurer_id(
        dom,
        styles,
        viewport_width,
        viewport_height,
        image_sizes,
        form_values,
        focused_node,
        checked_nodes,
        select_values,
        text_measurer,
        measurer_id,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_document_with_measurer_id(
    dom: &DomTree,
    styles: &[ComputedStyle],
    viewport_width: f32,
    viewport_height: f32,
    image_sizes: &HashMap<String, (u32, u32)>,
    form_values: &HashMap<NodeId, FormFieldState>,
    focused_node: Option<NodeId>,
    checked_nodes: &HashSet<NodeId>,
    select_values: &HashMap<NodeId, usize>,
    text_measurer: Option<&dyn TextMeasurer>,
    text_measurer_id: u64,
) -> LayoutResult {
    let ctx = LayoutContext {
        dom,
        styles,
        viewport_width: viewport_width.max(1.0),
        viewport_height: viewport_height.max(1.0),
        image_sizes,
        form_values,
        focused_node,
        checked_nodes,
        select_values,
        text_measurer,
        text_measurer_id,
        allow_parallel: true,
    };

    let target = dom.find_first_tag(dom.root, "html").unwrap_or(dom.root);
    let vp_rect = Rect::new(0.0, 0.0, ctx.viewport_width, ctx.viewport_height);
    let mut root = layout_block_node(
        &ctx,
        target,
        1,
        0.0,
        0.0,
        ctx.viewport_width,
        Some(ctx.viewport_height),
        vp_rect,
        None,
        false,
    );

    parallel::finalize_cull_bounds(&mut root, styles);
    let mut natural_height = (root.rect.y + root.rect.height + root.margin.bottom)
        .max(root.cull.max_y)
        .max(0.0);
    if dom.node_count() < 50_000 || natural_height <= ctx.viewport_height + 1.0 {
        natural_height = natural_height
            .max(crate::engine::real_web::max_flow_content_bottom(&root, styles));
    }
    if root.rect.height < ctx.viewport_height {
        root.rect.height = ctx.viewport_height;
        root.padding_rect.height = ctx.viewport_height - root.border.vertical();
        root.content_rect.height = root.padding_rect.height - root.padding.vertical();
    }

    let box_count = root.count_boxes();
    LayoutResult {
        root,
        content_height: natural_height.max(ctx.viewport_height),
        box_count,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    elem_index: usize,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
    positioned_cb: Rect,
    forced_border_width: Option<f32>,
    forced_border_height: Option<f32>,
    shrink_to_fit: bool,
) -> LayoutBox {
    let style = &ctx.styles[node_id.0];
    if let Some(el) = ctx.dom.node(node_id).as_element() {
        if el.tag == "img" {
            return layout_image_node(
                ctx,
                node_id,
                el,
                origin_x,
                origin_y,
                containing_width,
                containing_height,
                forced_border_width,
                forced_border_height,
            );
        }
        if el.tag == "svg" {
            return layout_svg_node(
                ctx,
                node_id,
                el,
                origin_x,
                origin_y,
                containing_width,
                containing_height,
                forced_border_width,
                forced_border_height,
            );
        }
        if el.tag == "input" || el.tag == "textarea" || el.tag == "select" {
            return layout_form_control_node(
                ctx,
                node_id,
                el,
                origin_x,
                origin_y,
                containing_width,
                containing_height,
                forced_border_width,
                forced_border_height,
            );
        }
    }

    match style.display {
        Display::Flex | Display::InlineFlex => layout_flex_node(
            ctx,
            node_id,
            origin_x,
            origin_y,
            containing_width,
            containing_height,
            positioned_cb,
            forced_border_width,
            forced_border_height,
            shrink_to_fit || style.display == Display::InlineFlex,
        ),
        Display::Grid | Display::InlineGrid => layout_grid_node(
            ctx,
            node_id,
            origin_x,
            origin_y,
            containing_width,
            containing_height,
            positioned_cb,
            forced_border_width,
            forced_border_height,
            shrink_to_fit || style.display == Display::InlineGrid,
        ),
        Display::Table => layout_table_node(
            ctx,
            node_id,
            origin_x,
            origin_y,
            containing_width,
            containing_height,
            positioned_cb,
            forced_border_width,
            forced_border_height,
        ),
        Display::InlineBlock => layout_block_node(
            ctx,
            node_id,
            elem_index,
            origin_x,
            origin_y,
            containing_width,
            containing_height,
            positioned_cb,
            forced_border_width,
            true,
        ),
        _ => layout_block_node(
            ctx,
            node_id,
            elem_index,
            origin_x,
            origin_y,
            containing_width,
            containing_height,
            positioned_cb,
            forced_border_width,
            shrink_to_fit,
        ),
    }
}
