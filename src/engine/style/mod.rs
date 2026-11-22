mod apply;
mod matcher;
mod ua;

#[cfg(test)]
mod tests;

pub(crate) use matcher::query_selector_dom;
pub use matcher::{hover_chain_could_match, hover_chain_could_match_with_state};

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use apply::{
    apply_custom_vars_from_decls, apply_decls_pass, apply_font_size_from_decls,
    propagate_body_background, resolve_em_rem, LengthExt,
};
use matcher::{selector_matches, IndexedSelector, RuleIndex};
use ua::apply_ua_defaults;

use crate::engine::arena::NodeId;
use crate::engine::css::{
    parse_inline_declarations, AlignItems, AlignSelf, BoxShadowSpec, BoxSizing, Cursor,
    Declaration, Display, FlexDirection, FlexWrap, GridPlacement, GridTemplate, JustifyContent,
    Length, LengthOrAuto, LineHeightValue, LinearGradient, ListStyleType, Overflow, Position,
    Specificity, Stylesheet, TextAlign, TextDecoration, TextOverflow, Visibility, WhiteSpace,
    ZIndex,
};
use crate::engine::dom::{DomTree, NodeKind};
use crate::engine::Color;

/// Resolved style values per DOM node (indexed by `NodeId.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub box_sizing: BoxSizing,
    pub position: Position,
    pub z_index: ZIndex,
    pub cursor: Cursor,
    pub top: LengthOrAuto,
    pub right: LengthOrAuto,
    pub bottom: LengthOrAuto,
    pub left: LengthOrAuto,
    pub width: LengthOrAuto,
    pub height: LengthOrAuto,
    pub min_width: Length,
    pub max_width: Option<Length>,
    pub min_height: Length,
    pub max_height: Option<Length>,
    pub margin_top: LengthOrAuto,
    pub margin_right: LengthOrAuto,
    pub margin_bottom: LengthOrAuto,
    pub margin_left: LengthOrAuto,
    pub padding_top: Length,
    pub padding_right: Length,
    pub padding_bottom: Length,
    pub padding_left: Length,
    pub border_top_width: Length,
    pub border_right_width: Length,
    pub border_bottom_width: Length,
    pub border_left_width: Length,
    pub border_color: Color,
    pub border_radius: Length,
    pub background_color: Color,
    pub background_image: Option<Box<LinearGradient>>,
    pub box_shadow: Option<Box<BoxShadowSpec>>,
    pub color: Color,
    pub own_opacity: f32,
    pub effective_opacity: f32,
    pub inline_opacity: f32,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub is_focused: bool,
    pub line_height_px: f32,
    pub line_height_spec: LineHeightValue,
    pub text_align: TextAlign,
    pub text_decoration: TextDecoration,
    pub text_overflow: TextOverflow,
    pub white_space: WhiteSpace,
    pub overflow: Overflow,
    pub visibility: Visibility,
    pub list_style_type: ListStyleType,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: LengthOrAuto,
    pub row_gap: Length,
    pub column_gap: Length,
    pub grid_template_columns: Option<Box<GridTemplate>>,
    pub grid_template_rows: Option<Box<GridTemplate>>,
    pub grid_column: GridPlacement,
    pub grid_row: GridPlacement,
    pub custom_vars: Rc<HashMap<String, String>>,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            box_sizing: BoxSizing::ContentBox,
            position: Position::Static,
            z_index: ZIndex::Auto,
            cursor: Cursor::Auto,
            top: LengthOrAuto::Auto,
            right: LengthOrAuto::Auto,
            bottom: LengthOrAuto::Auto,
            left: LengthOrAuto::Auto,
            width: LengthOrAuto::Auto,
            height: LengthOrAuto::Auto,
            min_width: Length::zero(),
            max_width: None,
            min_height: Length::zero(),
            max_height: None,
            margin_top: LengthOrAuto::Length(Length::zero()),
            margin_right: LengthOrAuto::Length(Length::zero()),
            margin_bottom: LengthOrAuto::Length(Length::zero()),
            margin_left: LengthOrAuto::Length(Length::zero()),
            padding_top: Length::zero(),
            padding_right: Length::zero(),
            padding_bottom: Length::zero(),
            padding_left: Length::zero(),
            border_top_width: Length::zero(),
            border_right_width: Length::zero(),
            border_bottom_width: Length::zero(),
            border_left_width: Length::zero(),
            border_color: Color::rgba(0, 0, 0, 255),
            border_radius: Length::zero(),
            background_color: Color::rgba(0, 0, 0, 0),
            background_image: None,
            box_shadow: None,
            color: Color::rgb(17, 24, 39),
            own_opacity: 1.0,
            effective_opacity: 1.0,
            inline_opacity: 1.0,
            font_size: 16.0,
            bold: false,
            italic: false,
            is_focused: false,
            line_height_px: 22.4,
            line_height_spec: LineHeightValue::Multiplier(1.4),
            text_align: TextAlign::Left,
            text_decoration: TextDecoration::None,
            text_overflow: TextOverflow::Clip,
            white_space: WhiteSpace::Normal,
            overflow: Overflow::Visible,
            visibility: Visibility::Visible,
            list_style_type: ListStyleType::Disc,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Nowrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            align_self: AlignSelf::Auto,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: LengthOrAuto::Auto,
            row_gap: Length::zero(),
            column_gap: Length::zero(),
            grid_template_columns: None,
            grid_template_rows: None,
            grid_column: GridPlacement::default(),
            grid_row: GridPlacement::default(),
            custom_vars: Rc::new(HashMap::new()),
        }
    }
}

pub(super) struct StyleContext<'a> {
    pub(super) dom: &'a DomTree,
    pub(super) stylesheet: &'a Stylesheet,
    pub(super) vw: f32,
    pub(super) vh: f32,
    pub(super) hovered_chain: Vec<NodeId>,
    pub(super) focused: Option<NodeId>,
    pub(super) checked: &'a HashSet<NodeId>,
    pub(super) force_hover: bool,
}

/// Resolves computed styles for every node in `dom` using default viewport and no active hover/focus.
pub fn resolve_styles(dom: &DomTree, stylesheet: &Stylesheet) -> Vec<ComputedStyle> {
    resolve_styles_ex(dom, stylesheet, 1280.0, 800.0, None, None)
}

/// Resolves computed styles with viewport dimensions (for `@media`) and interaction state (`:hover`, `:focus`).
pub fn resolve_styles_ex(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    viewport_width: f32,
    viewport_height: f32,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
) -> Vec<ComputedStyle> {
    let default_checked = collect_dom_checked(dom);
    resolve_styles_with_state(
        dom,
        stylesheet,
        viewport_width,
        viewport_height,
        hovered,
        focused,
        &default_checked,
    )
}

/// Resolves computed styles with viewport dimensions and live `:hover`, `:focus`, and `:checked` state.
pub fn resolve_styles_with_state(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    viewport_width: f32,
    viewport_height: f32,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    checked: &HashSet<NodeId>,
) -> Vec<ComputedStyle> {
    let mut styles = vec![ComputedStyle::default(); dom.node_count()];
    let index = RuleIndex::build(stylesheet);
    let mut candidates = Vec::with_capacity(32);
    let mut matched = Vec::with_capacity(32);
    let mut deferred_scratch = Vec::with_capacity(8);
    let mut var_scratch = String::with_capacity(64);

    let mut hovered_chain = Vec::new();
    let mut cur = hovered;
    while let Some(id) = cur {
        hovered_chain.push(id);
        cur = dom.node(id).parent;
    }

    let ctx = StyleContext {
        dom,
        stylesheet,
        vw: viewport_width,
        vh: viewport_height,
        hovered_chain,
        focused,
        checked,
        force_hover: false,
    };

    let mut elem_indices = vec![0u32; dom.node_count()];

    resolve_node(
        &ctx,
        dom.root,
        1,
        None,
        1.0,
        16.0,
        &index,
        &mut candidates,
        &mut matched,
        &mut deferred_scratch,
        &mut var_scratch,
        &mut elem_indices,
        &mut styles,
    );

    propagate_body_background(dom, &mut styles);

    styles
}

fn collect_dom_checked(dom: &DomTree) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    for idx in 0..dom.node_count() {
        let nid = NodeId(idx);
        if let Some(el) = dom.node(nid).as_element() {
            if el.tag == "input"
                && el
                    .attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio"))
                && el.attr("checked").is_some()
            {
                set.insert(nid);
            }
        }
    }
    set
}

#[allow(clippy::too_many_arguments)]
fn resolve_node<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: Option<&ComputedStyle>,
    parent_inline_op: f32,
    mut root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    candidates: &mut Vec<&'idx IndexedSelector<'a>>,
    matched: &mut Vec<(Specificity, usize, &'a [Declaration])>,
    scratch: &mut Vec<Declaration>,
    var_scratch: &mut String,
    elem_indices: &mut [u32],
    styles: &mut [ComputedStyle],
) {
    elem_indices[node_id.0] = elem_index as u32;
    let mut style = match parent_style {
        Some(p) => ComputedStyle::inherit_from(p),
        None => ComputedStyle::default(),
    };
    let child_inline_op;

    if let NodeKind::Element(ref el) = ctx.dom.node(node_id).kind {
        let parent_fs = parent_style.map(|p| p.font_size).unwrap_or(16.0);
        let is_focused = ctx.focused == Some(node_id);
        style.is_focused = is_focused;
        apply_ua_defaults(&el.tag, el, is_focused, &mut style, parent_fs);

        index.collect_candidates(el, candidates);
        matched.clear();
        for cand in candidates.iter() {
            if ctx
                .stylesheet
                .media_matches(cand.media_chain, ctx.vw, ctx.vh)
                && selector_matches(ctx, elem_indices, node_id, elem_index, cand.selector)
            {
                matched.push((
                    cand.selector.specificity,
                    cand.source_order,
                    cand.declarations,
                ));
            }
        }

        let inline_decls = el
            .inline_style()
            .map(parse_inline_declarations)
            .unwrap_or_default();

        matched.sort_by_key(|(spec, order, _)| (*spec, *order));

        // Pass 0: resolve CSS custom properties (--*)
        for &(_, _, decls) in matched.iter() {
            apply_custom_vars_from_decls(decls, false, &mut style.custom_vars);
        }
        apply_custom_vars_from_decls(&inline_decls, false, &mut style.custom_vars);
        for &(_, _, decls) in matched.iter() {
            apply_custom_vars_from_decls(decls, true, &mut style.custom_vars);
        }
        apply_custom_vars_from_decls(&inline_decls, true, &mut style.custom_vars);

        // Pass 1: resolve font-size
        for &(_, _, decls) in matched.iter() {
            apply_font_size_from_decls(
                ctx,
                decls,
                false,
                parent_fs,
                root_font_size,
                &mut style,
                scratch,
                var_scratch,
            );
        }
        apply_font_size_from_decls(
            ctx,
            &inline_decls,
            false,
            parent_fs,
            root_font_size,
            &mut style,
            scratch,
            var_scratch,
        );
        for &(_, _, decls) in matched.iter() {
            apply_font_size_from_decls(
                ctx,
                decls,
                true,
                parent_fs,
                root_font_size,
                &mut style,
                scratch,
                var_scratch,
            );
        }
        apply_font_size_from_decls(
            ctx,
            &inline_decls,
            true,
            parent_fs,
            root_font_size,
            &mut style,
            scratch,
            var_scratch,
        );

        let own_fs = style.font_size.max(1.0);
        style.font_size = own_fs;
        if el.tag == "html" {
            root_font_size = own_fs;
        }

        let mut own_opacity = 1.0_f32;

        // Pass 2: normal author -> normal inline -> !important author -> !important inline
        for &(_, _, decls) in matched.iter() {
            apply_decls_pass(
                ctx,
                decls,
                false,
                &mut style,
                &mut own_opacity,
                own_fs,
                root_font_size,
                scratch,
                var_scratch,
            );
        }
        apply_decls_pass(
            ctx,
            &inline_decls,
            false,
            &mut style,
            &mut own_opacity,
            own_fs,
            root_font_size,
            scratch,
            var_scratch,
        );
        for &(_, _, decls) in matched.iter() {
            apply_decls_pass(
                ctx,
                decls,
                true,
                &mut style,
                &mut own_opacity,
                own_fs,
                root_font_size,
                scratch,
                var_scratch,
            );
        }
        apply_decls_pass(
            ctx,
            &inline_decls,
            true,
            &mut style,
            &mut own_opacity,
            own_fs,
            root_font_size,
            scratch,
            var_scratch,
        );

        let parent_op = parent_style.map(|p| p.effective_opacity).unwrap_or(1.0);
        style.own_opacity = own_opacity.clamp(0.0, 1.0);
        style.effective_opacity = (parent_op * style.own_opacity).clamp(0.0, 1.0);
        let creates_layout_box = style.display != Display::Inline
            || matches!(
                el.tag.as_str(),
                "img" | "svg" | "input" | "textarea" | "select" | "button"
            );
        if creates_layout_box {
            style.own_opacity = (parent_inline_op * style.own_opacity).clamp(0.0, 1.0);
            style.inline_opacity = 1.0;
            child_inline_op = 1.0;
        } else {
            let inl = (parent_inline_op * style.own_opacity).clamp(0.0, 1.0);
            style.inline_opacity = inl;
            child_inline_op = inl;
        }
        style.line_height_px = match style.line_height_spec {
            LineHeightValue::Normal => own_fs * 1.4,
            LineHeightValue::Multiplier(m) => own_fs * m,
            LineHeightValue::Length(len) => {
                resolve_em_rem(len, own_fs, root_font_size, ctx.vw, ctx.vh).to_px_or(own_fs * 1.4)
            }
        };
    } else {
        style.inline_opacity = parent_inline_op;
        child_inline_op = parent_inline_op;
    }

    let mut child = ctx.dom.node(node_id).first_child;
    let mut child_elem_idx = 0usize;
    while let Some(cid) = child {
        let next_idx = if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) {
            child_elem_idx += 1;
            child_elem_idx
        } else {
            1
        };
        resolve_node(
            ctx,
            cid,
            next_idx,
            Some(&style),
            child_inline_op,
            root_font_size,
            index,
            candidates,
            matched,
            scratch,
            var_scratch,
            elem_indices,
            styles,
        );
        child = ctx.dom.node(cid).next_sibling;
    }

    styles[node_id.0] = style;
}
