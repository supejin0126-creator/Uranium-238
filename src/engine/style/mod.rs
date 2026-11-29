mod apply;
mod cascade;
mod fast_index;
mod matcher;
mod motion;
mod parallel;
mod rule_index;
mod ua;

#[cfg(test)]
mod tests;

pub(crate) use matcher::{collect_matching_hover_roots, query_selector_dom, query_selector_first};
pub use matcher::{hover_chain_could_match, hover_chain_could_match_with_state};
pub use motion::MotionStyle;
pub(crate) use parallel::resolve_styles_incremental;

use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};

use apply::propagate_body_background;
use cascade::{
    apply_custom_vars_from_decls, apply_decls_pass, apply_font_size_from_decls, resolve_em_rem,
    LengthExt,
};
use fast_index::{
    build_style_ctx, collect_dom_checked, resolve_node_seq, resolve_single_node_cached,
    StyleShareCache,
};
use matcher::selector_matches;
use parallel::{resolve_styles_parallel, PARALLEL_STYLE_THRESHOLD};
use rule_index::{IndexedSelector, RuleIndex};
use ua::apply_ua_defaults;

use crate::engine::arena::NodeId;
use crate::engine::css::{
    ext_parse::{MathLenExpr, StyleMathSlot},
    parse_inline_declarations, AlignItems, AlignSelf, BoxShadowSpec, BoxSizing, ClearMode, Cursor,
    Declaration, Display, FlexDirection, FlexWrap, FloatMode, GridPlacement, GridTemplate,
    JustifyContent, Length, LengthOrAuto, LineHeightValue, LinearGradient, ListStyleType, Overflow,
    Position, Specificity, Stylesheet, TextAlign, TextDecoration, TextOverflow, TextTransform,
    Visibility, WhiteSpace, ZIndex,
};
use crate::engine::dom::{DomTree, NodeKind};
use crate::engine::Color;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MathLengthList(pub(crate) Vec<(StyleMathSlot, MathLenExpr)>);

/// Shared handle to resolved style values per DOM node (8 bytes, COW on mutation).
#[derive(Debug, Clone)]
pub struct ComputedStyle(pub(crate) Arc<ComputedStyleData>);

/// Resolved style data backing [`ComputedStyle`].
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyleData {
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
    pub font_family: Option<Arc<str>>,
    pub is_focused: bool,
    pub line_height_px: f32,
    pub line_height_spec: LineHeightValue,
    pub text_align: TextAlign,
    pub text_decoration: TextDecoration,
    pub text_overflow: TextOverflow,
    pub text_transform: TextTransform,
    pub clip_empty: bool,
    pub white_space: WhiteSpace,
    pub overflow: Overflow,
    pub float_mode: FloatMode,
    pub clear_mode: ClearMode,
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
    pub custom_vars: Option<Arc<HashMap<String, String>>>,
    pub motion: Option<Box<MotionStyle>>,
    pub(crate) math_lengths: Option<Box<MathLengthList>>,
}

impl Default for ComputedStyleData {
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
            font_family: None,
            is_focused: false,
            line_height_px: 22.4,
            line_height_spec: LineHeightValue::Multiplier(1.4),
            text_align: TextAlign::Left,
            text_decoration: TextDecoration::None,
            text_overflow: TextOverflow::Clip,
            text_transform: TextTransform::None,
            clip_empty: false,
            white_space: WhiteSpace::Normal,
            overflow: Overflow::Visible,
            float_mode: FloatMode::None,
            clear_mode: ClearMode::None,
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
            custom_vars: None,
            motion: None,
            math_lengths: None,
        }
    }
}

static DEFAULT_STYLE_DATA: OnceLock<Arc<ComputedStyleData>> = OnceLock::new();

impl Default for ComputedStyle {
    #[inline]
    fn default() -> Self {
        Self(DEFAULT_STYLE_DATA.get_or_init(|| Arc::new(ComputedStyleData::default())).clone())
    }
}

impl Deref for ComputedStyle {
    type Target = ComputedStyleData;
    #[inline] fn deref(&self) -> &Self::Target { &self.0 }
}

impl DerefMut for ComputedStyle {
    #[inline] fn deref_mut(&mut self) -> &mut Self::Target { Arc::make_mut(&mut self.0) }
}

impl PartialEq for ComputedStyle {
    #[inline] fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0 }
}

impl ComputedStyle {
    #[inline]
    pub(super) fn fresh_default() -> Self {
        Self(Arc::new(ComputedStyleData::default()))
    }

    #[inline]
    pub(crate) fn math_len(&self, slot: StyleMathSlot, pct_base: f32, vw: f32, vh: f32) -> Option<f32> {
        self.math_lengths.as_deref().and_then(|list| {
            list.0
                .iter()
                .rev()
                .find(|(s, _)| *s == slot)
                .map(|(_, expr)| expr.eval(pct_base, vw, vh))
        })
    }

    #[inline]
    pub(crate) fn has_math_slot(&self, slot: StyleMathSlot) -> bool {
        self.math_lengths
            .as_deref()
            .is_some_and(|list| list.0.iter().any(|(s, _)| *s == slot))
    }
}

// Compile-time guarantee that core style & DOM structures can cross `std::thread::scope` safely.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ComputedStyle>();
    assert_send_sync::<DomTree>();
    assert_send_sync::<Stylesheet>();
};

type MatchedRule<'a> = (Specificity, usize, &'a [Declaration], bool, bool, bool);

struct StyleScratch<'a, 'idx> {
    candidates: Vec<&'idx IndexedSelector<'a>>,
    matched: Vec<MatchedRule<'a>>,
    deferred: Vec<Declaration>,
    var_buf: String,
    share_cache: StyleShareCache,
}

impl<'a, 'idx> StyleScratch<'a, 'idx> {
    fn new() -> Self {
        Self {
            candidates: Vec::with_capacity(32),
            matched: Vec::with_capacity(32),
            deferred: Vec::with_capacity(8),
            var_buf: String::with_capacity(64),
            share_cache: StyleShareCache::new(),
        }
    }
}

pub(super) struct StyleContext<'a> {
    pub(super) dom: &'a DomTree,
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
    resolve_styles_with_state_tracked(
        dom,
        stylesheet,
        viewport_width,
        viewport_height,
        hovered,
        focused,
        checked,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_styles_with_state_tracked(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    viewport_width: f32,
    viewport_height: f32,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    checked: &HashSet<NodeId>,
) -> (Vec<ComputedStyle>, bool) {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    if dom.node_count() >= PARALLEL_STYLE_THRESHOLD && workers > 1 {
        let index = RuleIndex::build_for_viewport(stylesheet, viewport_width, viewport_height);
        let ctx = build_style_ctx(dom, viewport_width, viewport_height, hovered, focused, checked);
        return resolve_styles_parallel(&ctx, &index, workers);
    }
    resolve_styles_sequential_tracked(
        dom,
        stylesheet,
        viewport_width,
        viewport_height,
        hovered,
        focused,
        checked,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_styles_sequential(
    dom: &DomTree, stylesheet: &Stylesheet, vw: f32, vh: f32,
    hovered: Option<NodeId>, focused: Option<NodeId>, checked: &HashSet<NodeId>,
) -> Vec<ComputedStyle> {
    resolve_styles_sequential_tracked(dom, stylesheet, vw, vh, hovered, focused, checked).0
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_styles_sequential_tracked(
    dom: &DomTree, stylesheet: &Stylesheet, viewport_width: f32, viewport_height: f32,
    hovered: Option<NodeId>, focused: Option<NodeId>, checked: &HashSet<NodeId>,
) -> (Vec<ComputedStyle>, bool) {
    let mut styles = vec![ComputedStyle::default(); dom.node_count()];
    let index = RuleIndex::build_for_viewport(stylesheet, viewport_width, viewport_height);
    let mut scratch = StyleScratch::new();
    let ctx = build_style_ctx(dom, viewport_width, viewport_height, hovered, focused, checked);
    let mut elem_indices = if index.has_ancestor_nth_child {
        vec![0u32; dom.node_count()]
    } else {
        Vec::new()
    };
    let mut has_inline_motion = false;

    resolve_node_seq(
        &ctx,
        dom.root,
        1,
        None,
        1,
        1.0,
        16.0,
        &index,
        &mut scratch,
        &mut elem_indices,
        &mut styles,
        &mut has_inline_motion,
    );

    propagate_body_background(dom, &mut styles);
    (styles, has_inline_motion)
}

#[allow(clippy::too_many_arguments)]
fn resolve_single_node_style<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: Option<&ComputedStyle>,
    parent_inline_op: f32,
    root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    elem_indices: &[u32],
    scratch: &mut StyleScratch<'a, 'idx>,
) -> (ComputedStyle, f32, f32) {
    let mut dummy = false;
    resolve_single_node_style_inner(
        ctx,
        node_id,
        elem_index,
        parent_style,
        parent_inline_op,
        root_font_size,
        index,
        elem_indices,
        scratch,
        &mut dummy,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_single_node_style_inner<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: Option<&ComputedStyle>,
    parent_inline_op: f32,
    mut root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    elem_indices: &[u32],
    scratch: &mut StyleScratch<'a, 'idx>,
    had_inline_style: &mut bool,
) -> (ComputedStyle, f32, f32) {
    let is_element = matches!(ctx.dom.node(node_id).kind, NodeKind::Element(_));
    if !is_element {
        let style = match parent_style {
            Some(p) => ComputedStyle::inherit_for_leaf(p, parent_inline_op),
            None => ComputedStyle::default(),
        };
        return (style, parent_inline_op, root_font_size);
    }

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

        index.collect_candidates(el, &mut scratch.candidates);
        scratch.matched.clear();
        let mut any_custom_vars = false;
        let mut any_font_size = false;
        let mut any_important = false;
        for cand in scratch.candidates.iter() {
            if selector_matches(ctx, elem_indices, node_id, elem_index, cand.selector) {
                any_custom_vars |= cand.has_custom_vars;
                any_font_size |= cand.has_font_size;
                any_important |= cand.has_important;
                scratch.matched.push((
                    cand.selector.specificity,
                    cand.source_order,
                    cand.declarations,
                    cand.has_custom_vars,
                    cand.has_font_size,
                    cand.has_important,
                ));
            }
        }

        let inline_decls = el
            .inline_style()
            .map(parse_inline_declarations)
            .unwrap_or_default();
        let has_inline = !inline_decls.is_empty();
        *had_inline_style = has_inline;

        if scratch.matched.len() > 1 {
            scratch.matched.sort_by_key(|m| (m.0, m.1));
        }

        // Pass 0: resolve CSS custom properties (--*)
        if any_custom_vars {
            for &(_, _, decls, hcv, _, _) in scratch.matched.iter() {
                if hcv {
                    apply_custom_vars_from_decls(decls, false, &mut style.custom_vars);
                }
            }
        }
        if has_inline {
            apply_custom_vars_from_decls(&inline_decls, false, &mut style.custom_vars);
        }
        if any_custom_vars && any_important {
            for &(_, _, decls, hcv, _, himp) in scratch.matched.iter() {
                if hcv && himp {
                    apply_custom_vars_from_decls(decls, true, &mut style.custom_vars);
                }
            }
        }
        if has_inline {
            apply_custom_vars_from_decls(&inline_decls, true, &mut style.custom_vars);
        }

        // Pass 1: resolve font-size
        if any_font_size {
            for &(_, _, decls, _, hfs, _) in scratch.matched.iter() {
                if hfs {
                    apply_font_size_from_decls(
                        ctx, decls, false, parent_fs, root_font_size, &mut style,
                        &mut scratch.deferred, &mut scratch.var_buf,
                    );
                }
            }
        }
        if has_inline {
            apply_font_size_from_decls(
                ctx, &inline_decls, false, parent_fs, root_font_size, &mut style,
                &mut scratch.deferred, &mut scratch.var_buf,
            );
        }
        if any_font_size && any_important {
            for &(_, _, decls, _, hfs, himp) in scratch.matched.iter() {
                if hfs && himp {
                    apply_font_size_from_decls(
                        ctx, decls, true, parent_fs, root_font_size, &mut style,
                        &mut scratch.deferred, &mut scratch.var_buf,
                    );
                }
            }
        }
        if has_inline {
            apply_font_size_from_decls(
                ctx, &inline_decls, true, parent_fs, root_font_size, &mut style,
                &mut scratch.deferred, &mut scratch.var_buf,
            );
        }

        let own_fs = style.font_size.max(1.0);
        style.font_size = own_fs;
        if el.tag == "html" {
            root_font_size = own_fs;
        }

        let mut own_opacity = 1.0_f32;

        // Pass 2: normal author -> normal inline -> !important author -> !important inline
        for &(_, _, decls, _, _, _) in scratch.matched.iter() {
            apply_decls_pass(
                ctx, decls, false, &mut style, &mut own_opacity, own_fs, root_font_size,
                &mut scratch.deferred, &mut scratch.var_buf,
            );
        }
        if has_inline {
            apply_decls_pass(
                ctx, &inline_decls, false, &mut style, &mut own_opacity, own_fs, root_font_size,
                &mut scratch.deferred, &mut scratch.var_buf,
            );
        }
        if any_important {
            for &(_, _, decls, _, _, himp) in scratch.matched.iter() {
                if himp {
                    apply_decls_pass(
                        ctx, decls, true, &mut style, &mut own_opacity, own_fs, root_font_size,
                        &mut scratch.deferred, &mut scratch.var_buf,
                    );
                }
            }
        }
        if has_inline {
            apply_decls_pass(
                ctx, &inline_decls, true, &mut style, &mut own_opacity, own_fs, root_font_size,
                &mut scratch.deferred, &mut scratch.var_buf,
            );
        }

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

    (style, child_inline_op, root_font_size)
}
