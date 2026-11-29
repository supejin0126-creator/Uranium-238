use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use super::{ComputedStyle, ComputedStyleData, MathLengthList, StyleContext};

static EMPTY_VARS: OnceLock<HashMap<String, String>> = OnceLock::new();

#[inline]
fn vars_map(opt: &Option<Arc<HashMap<String, String>>>) -> &HashMap<String, String> {
    opt.as_deref()
        .unwrap_or_else(|| EMPTY_VARS.get_or_init(HashMap::new))
}
use crate::engine::css::ext_parse::{MathLenExpr, StyleMathSlot};
use crate::engine::css::{
    expand_property_resolved, resolve_css_vars_fast, AlignItems, AlignSelf, BoxSizing, CalcLength,
    ClearMode, Declaration, Display, FlexDirection, FlexWrap, FloatMode, GridAutoRepeat,
    GridTemplate, GridTrack, GridTrackBound, JustifyContent, Length, LengthOrAuto, Overflow,
    Position, Property, TextOverflow, ZIndex,
};
use crate::engine::dom::DomTree;
use crate::engine::Color;

impl ComputedStyle {
    /// Creates a child style inheriting inheritable CSS properties from `parent`
    /// without allocating an intermediate `HashMap` for `custom_vars`.
    #[inline]
    pub(super) fn inherit_from(parent: &ComputedStyle) -> Self {
        Self(Arc::new(ComputedStyleData {
            display: Display::Inline,
            box_sizing: BoxSizing::ContentBox,
            position: Position::Static,
            z_index: ZIndex::Auto,
            cursor: parent.cursor,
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
            color: parent.color,
            own_opacity: 1.0,
            effective_opacity: parent.effective_opacity,
            inline_opacity: parent.inline_opacity,
            font_size: parent.font_size,
            bold: parent.bold,
            italic: parent.italic,
            font_family: parent.font_family.clone(),
            is_focused: false,
            line_height_px: parent.line_height_px,
            line_height_spec: parent.line_height_spec,
            text_align: parent.text_align,
            text_decoration: parent.text_decoration,
            text_overflow: TextOverflow::Clip,
            text_transform: parent.text_transform,
            clip_empty: false,
            white_space: parent.white_space,
            overflow: Overflow::Visible,
            float_mode: FloatMode::None,
            clear_mode: ClearMode::None,
            visibility: parent.visibility,
            list_style_type: parent.list_style_type,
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
            grid_column: Default::default(),
            grid_row: Default::default(),
            custom_vars: parent.custom_vars.as_ref().map(Arc::clone),
            motion: None,
            math_lengths: None,
        }))
    }

    /// Lightweight inheritance for text/comment leaf nodes that never resolve CSS `var(...)`,
    /// avoiding `Arc::clone` atomic traffic on text nodes.
    #[inline]
    pub(super) fn inherit_for_leaf(parent: &ComputedStyle, inline_opacity: f32) -> Self {
        let mut st = ComputedStyleData {
            cursor: parent.cursor,
            color: parent.color,
            effective_opacity: parent.effective_opacity,
            inline_opacity,
            font_size: parent.font_size,
            bold: parent.bold,
            italic: parent.italic,
            font_family: parent.font_family.clone(),
            line_height_px: parent.line_height_px,
            line_height_spec: parent.line_height_spec,
            text_align: parent.text_align,
            text_decoration: parent.text_decoration,
            text_transform: parent.text_transform,
            clip_empty: parent.clip_empty,
            white_space: parent.white_space,
            visibility: parent.visibility,
            list_style_type: parent.list_style_type,
            ..ComputedStyleData::default()
        };
        st.custom_vars = None;
        Self(Arc::new(st))
    }
}

/// CSS2.1 Section 14.2: propagate body background to root `<html>` if html has transparent
/// background, clearing body's background so semi-transparent colors do not double-blend.
pub(super) fn propagate_body_background(dom: &DomTree, styles: &mut [ComputedStyle]) {
    if let Some(html_id) = dom.find_first_tag(dom.root, "html") {
        if styles[html_id.0].background_color.a == 0 && styles[html_id.0].background_image.is_none()
        {
            let mut body_bg = None;
            let mut body_img = None;
            if let Some(bid) = dom.find_first_tag(html_id, "body") {
                let c = styles[bid.0].background_color;
                if c.a > 0 {
                    styles[bid.0].background_color = Color::rgba(0, 0, 0, 0);
                    body_bg = Some(c);
                }
                if let Some(img) = styles[bid.0].background_image.take() {
                    body_img = Some(img);
                }
            }
            if body_img.is_some() {
                styles[html_id.0].background_image = body_img;
                if let Some(c) = body_bg {
                    styles[html_id.0].background_color = c;
                }
            } else {
                styles[html_id.0].background_color = body_bg.unwrap_or(Color::rgb(255, 255, 255));
            }
        }
    }
}

#[inline]
pub(super) fn apply_custom_vars_from_decls(
    decls: &[Declaration],
    important: bool,
    vars_opt: &mut Option<Arc<HashMap<String, String>>>,
) {
    for d in decls {
        if d.important == important {
            if let Property::CustomVar { ref name, ref value } = d.property {
                let map = Arc::make_mut(vars_opt.get_or_insert_with(|| Arc::new(HashMap::new())));
                map.insert(name.clone(), value.clone());
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_font_size_from_decls(
    ctx: &StyleContext<'_>,
    decls: &[Declaration],
    important: bool,
    parent_fs: f32,
    root_fs: f32,
    style: &mut ComputedStyle,
    scratch: &mut Vec<Declaration>,
    var_scratch: &mut String,
) {
    for d in decls {
        if d.important != important {
            continue;
        }
        match d.property {
            Property::FontSize(len) => {
                style.font_size = resolve_font_size(len, parent_fs, root_fs, ctx.vw, ctx.vh);
            }
            Property::DeferredVar {
                ref prop,
                ref raw_val,
            } if prop == "font-size" => {
                if let Some(resolved) =
                    resolve_css_vars_fast(raw_val, vars_map(&style.custom_vars), var_scratch)
                {
                    scratch.clear();
                    expand_property_resolved(prop, resolved, important, scratch);
                    for sub in scratch.iter() {
                        if let Property::FontSize(len) = sub.property {
                            style.font_size =
                                resolve_font_size(len, parent_fs, root_fs, ctx.vw, ctx.vh);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_decls_pass(
    ctx: &StyleContext<'_>,
    decls: &[Declaration],
    important: bool,
    style: &mut ComputedStyle,
    own_opacity: &mut f32,
    own_fs: f32,
    root_fs: f32,
    scratch: &mut Vec<Declaration>,
    var_scratch: &mut String,
) {
    for d in decls {
        if d.important != important {
            continue;
        }
        match d.property {
            Property::CustomVar { .. } | Property::FontSize(_) => {}
            Property::DeferredVar {
                ref prop,
                ref raw_val,
            } => {
                if prop != "font-size" {
                    if let Some(resolved) =
                        resolve_css_vars_fast(raw_val, vars_map(&style.custom_vars), var_scratch)
                    {
                        scratch.clear();
                        expand_property_resolved(prop, resolved, important, scratch);
                        for sub in scratch.iter() {
                            apply_declaration(
                                &sub.property,
                                style,
                                own_opacity,
                                own_fs,
                                root_fs,
                                ctx.vw,
                                ctx.vh,
                            );
                        }
                    }
                }
            }
            _ => apply_declaration(
                &d.property,
                style,
                own_opacity,
                own_fs,
                root_fs,
                ctx.vw,
                ctx.vh,
            ),
        }
    }
}

pub(super) trait LengthExt {
    fn to_px_or(self, fallback: f32) -> f32;
}

impl LengthExt for Length {
    fn to_px_or(self, fallback: f32) -> f32 {
        match self {
            Length::Px(px) => px,
            _ => fallback,
        }
    }
}

#[inline]
fn resolve_font_size(len: Length, parent_fs: f32, root_fs: f32, vw: f32, vh: f32) -> f32 {
    match len {
        Length::Px(px) => px,
        Length::Percent(p) => parent_fs * (p / 100.0),
        Length::Em(e) => parent_fs * e,
        Length::Rem(r) => root_fs * r,
        Length::Vw(v) => vw * (v / 100.0),
        Length::Vh(v) => vh * (v / 100.0),
        Length::Calc(id) => {
            let r = CalcLength::get(id).resolve_units(parent_fs, root_fs, vw, vh);
            r.px + parent_fs * (r.percent / 100.0)
        }
    }
}

#[inline]
pub(super) fn resolve_em_rem(len: Length, own_fs: f32, root_fs: f32, vw: f32, vh: f32) -> Length {
    match len {
        Length::Em(e) => Length::Px(own_fs * e),
        Length::Rem(r) => Length::Px(root_fs * r),
        Length::Calc(id) => {
            let c = CalcLength::get(id);
            if c.em == 0.0 && c.rem == 0.0 && c.vw == 0.0 && c.vh == 0.0 {
                Length::Calc(id)
            } else {
                Length::calc(c.resolve_units(own_fs, root_fs, vw, vh))
            }
        }
        other => other,
    }
}

#[inline]
fn resolve_em_rem_auto(
    len: LengthOrAuto,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) -> LengthOrAuto {
    match len {
        LengthOrAuto::Auto => LengthOrAuto::Auto,
        LengthOrAuto::Length(l) => LengthOrAuto::Length(resolve_em_rem(l, own_fs, root_fs, vw, vh)),
    }
}

fn resolve_grid_track(
    t: GridTrack,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) -> GridTrack {
    match t {
        GridTrack::Length(l) => GridTrack::Length(resolve_em_rem(l, own_fs, root_fs, vw, vh)),
        GridTrack::MinMax(a, b) => GridTrack::MinMax(
            resolve_grid_bound(a, own_fs, root_fs, vw, vh),
            resolve_grid_bound(b, own_fs, root_fs, vw, vh),
        ),
        other => other,
    }
}

fn resolve_grid_bound(
    b: GridTrackBound,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) -> GridTrackBound {
    match b {
        GridTrackBound::Length(l) => {
            GridTrackBound::Length(resolve_em_rem(l, own_fs, root_fs, vw, vh))
        }
        other => other,
    }
}

fn resolve_grid_template(
    gt: &GridTemplate,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) -> GridTemplate {
    GridTemplate {
        tracks: gt
            .tracks
            .iter()
            .map(|&t| resolve_grid_track(t, own_fs, root_fs, vw, vh))
            .collect(),
        auto_repeat: gt.auto_repeat.as_ref().map(|ar| match ar {
            GridAutoRepeat::None => GridAutoRepeat::None,
            GridAutoRepeat::AutoFill(v) => GridAutoRepeat::AutoFill(
                v.iter()
                    .map(|&t| resolve_grid_track(t, own_fs, root_fs, vw, vh))
                    .collect(),
            ),
            GridAutoRepeat::AutoFit(v) => GridAutoRepeat::AutoFit(
                v.iter()
                    .map(|&t| resolve_grid_track(t, own_fs, root_fs, vw, vh))
                    .collect(),
            ),
        }),
    }
}

#[inline]
fn apply_declaration(
    prop: &Property,
    style: &mut ComputedStyle,
    own_opacity: &mut f32,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) {
    match *prop {
        Property::CustomVar { .. } | Property::DeferredVar { .. } => {}
        Property::Display(d) => style.display = d,
        Property::BoxSizing(b) => style.box_sizing = b,
        Property::Position(p) => style.position = p,
        Property::ZIndex(z) => style.z_index = z,
        Property::Cursor(c) => style.cursor = c,
        Property::Top(v) => style.top = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh),
        Property::Right(v) => style.right = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh),
        Property::Bottom(v) => style.bottom = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh),
        Property::Left(v) => style.left = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh),
        Property::Width(v) => style.width = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh),
        Property::Height(v) => style.height = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh),
        Property::MinWidth(v) => style.min_width = resolve_em_rem(v, own_fs, root_fs, vw, vh),
        Property::MaxWidth(v) => {
            style.max_width = v.map(|l| resolve_em_rem(l, own_fs, root_fs, vw, vh))
        }
        Property::MinHeight(v) => style.min_height = resolve_em_rem(v, own_fs, root_fs, vw, vh),
        Property::MaxHeight(v) => {
            style.max_height = v.map(|l| resolve_em_rem(l, own_fs, root_fs, vw, vh))
        }
        Property::MarginTop(v) => {
            style.margin_top = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh)
        }
        Property::MarginRight(v) => {
            style.margin_right = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh)
        }
        Property::MarginBottom(v) => {
            style.margin_bottom = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh)
        }
        Property::MarginLeft(v) => {
            style.margin_left = resolve_em_rem_auto(v, own_fs, root_fs, vw, vh)
        }
        Property::PaddingTop(v) => style.padding_top = resolve_em_rem(v, own_fs, root_fs, vw, vh),
        Property::PaddingRight(v) => {
            style.padding_right = resolve_em_rem(v, own_fs, root_fs, vw, vh)
        }
        Property::PaddingBottom(v) => {
            style.padding_bottom = resolve_em_rem(v, own_fs, root_fs, vw, vh)
        }
        Property::PaddingLeft(v) => style.padding_left = resolve_em_rem(v, own_fs, root_fs, vw, vh),
        Property::BorderTopWidth(v) => {
            style.border_top_width = resolve_em_rem(v, own_fs, root_fs, vw, vh)
        }
        Property::BorderRightWidth(v) => {
            style.border_right_width = resolve_em_rem(v, own_fs, root_fs, vw, vh)
        }
        Property::BorderBottomWidth(v) => {
            style.border_bottom_width = resolve_em_rem(v, own_fs, root_fs, vw, vh)
        }
        Property::BorderLeftWidth(v) => {
            style.border_left_width = resolve_em_rem(v, own_fs, root_fs, vw, vh)
        }
        Property::BorderColor(c) => style.border_color = c,
        Property::BorderRadius(v) => style.border_radius = resolve_em_rem(v, own_fs, root_fs, vw, vh),
        Property::BackgroundColor(c) => style.background_color = c,
        Property::BackgroundImage(lg) => style.background_image = lg.map(Box::new),
        Property::BoxShadow(sh) => style.box_shadow = sh.map(Box::new),
        Property::Color(c) => style.color = c,
        Property::Opacity(op) => *own_opacity = op,
        Property::FontSize(_) => {}
        Property::FontWeightBold(b) => style.bold = b,
        Property::FontStyleItalic(it) => style.italic = it,
        Property::FontFamily(ref f) => style.font_family = f.clone(),
        Property::LineHeightSpec(lh) => style.line_height_spec = lh,
        Property::TextAlign(ta) => style.text_align = ta,
        Property::TextDecoration(td) => style.text_decoration = td,
        Property::TextOverflow(to) => style.text_overflow = to,
        Property::TextTransform(tt) => style.text_transform = tt,
        Property::ClipEmpty(c) => style.clip_empty = c,
        Property::DeferredMath { slot, ref expr } => {
            apply_deferred_math(style, slot, expr, own_fs, root_fs, vw, vh);
        }
        Property::WhiteSpace(ws) => style.white_space = ws,
        Property::Overflow(ov) => style.overflow = ov,
        Property::Float(f) => style.float_mode = f,
        Property::Clear(c) => style.clear_mode = c,
        Property::Visibility(v) => style.visibility = v,
        Property::ListStyleType(lst) => style.list_style_type = lst,
        Property::FlexDirection(fd) => style.flex_direction = fd,
        Property::FlexWrap(fw) => style.flex_wrap = fw,
        Property::JustifyContent(jc) => style.justify_content = jc,
        Property::AlignItems(ai) => style.align_items = ai,
        Property::AlignSelf(aself) => style.align_self = aself,
        Property::FlexGrow(g) => style.flex_grow = g,
        Property::FlexShrink(s) => style.flex_shrink = s,
        Property::FlexBasis(b) => style.flex_basis = resolve_em_rem_auto(b, own_fs, root_fs, vw, vh),
        Property::RowGap(g) => style.row_gap = resolve_em_rem(g, own_fs, root_fs, vw, vh),
        Property::ColumnGap(g) => style.column_gap = resolve_em_rem(g, own_fs, root_fs, vw, vh),
        Property::GridTemplateColumns(ref gt) => {
            style.grid_template_columns =
                Some(Box::new(resolve_grid_template(gt, own_fs, root_fs, vw, vh)));
        }
        Property::GridTemplateRows(ref gt) => {
            style.grid_template_rows =
                Some(Box::new(resolve_grid_template(gt, own_fs, root_fs, vw, vh)));
        }
        Property::GridColumn(gp) => style.grid_column = gp,
        Property::GridRow(gp) => style.grid_row = gp,
        Property::Transform(_)
        | Property::TransformOrigin(_)
        | Property::Transition(_)
        | Property::TransitionProperty(_)
        | Property::TransitionDuration(_)
        | Property::TransitionTimingFunction(_)
        | Property::TransitionDelay(_)
        | Property::Animation(_)
        | Property::AnimationName(_)
        | Property::AnimationDuration(_)
        | Property::AnimationTimingFunction(_)
        | Property::AnimationDelay(_)
        | Property::AnimationIterationCount(_)
        | Property::AnimationDirection(_)
        | Property::AnimationFillMode(_)
        | Property::AnimationPlayState(_) => {
            super::motion::apply_motion_property(style, prop, own_fs, root_fs, vw, vh);
        }
    }
}

/// Returns `true` when two `ComputedStyle`s produce identical layout geometry and
/// cull bounds (differing at most in paint-only properties such as color, block
/// background/border-color, opacity, decoration, visibility, or cursor).
/// Changes to `box_shadow`, `is_focused`, or inline `BoxBg` visibility/radius
/// return `false` so layout refreshes `CullBounds` and inline `BoxBg` fragments.
#[inline]
pub(crate) fn layout_affecting_props_equal(a: &ComputedStyle, b: &ComputedStyle) -> bool {
    if Arc::ptr_eq(&a.0, &b.0) {
        return true;
    }
    a.display == b.display
        && a.box_sizing == b.box_sizing
        && a.position == b.position
        && a.z_index == b.z_index
        && a.top == b.top
        && a.right == b.right
        && a.bottom == b.bottom
        && a.left == b.left
        && a.width == b.width
        && a.height == b.height
        && a.min_width == b.min_width
        && a.max_width == b.max_width
        && a.min_height == b.min_height
        && a.max_height == b.max_height
        && a.margin_top == b.margin_top
        && a.margin_right == b.margin_right
        && a.margin_bottom == b.margin_bottom
        && a.margin_left == b.margin_left
        && a.padding_top == b.padding_top
        && a.padding_right == b.padding_right
        && a.padding_bottom == b.padding_bottom
        && a.padding_left == b.padding_left
        && a.border_top_width == b.border_top_width
        && a.border_right_width == b.border_right_width
        && a.border_bottom_width == b.border_bottom_width
        && a.border_left_width == b.border_left_width
        && a.font_size == b.font_size
        && a.bold == b.bold
        && a.italic == b.italic
        && a.font_family == b.font_family
        && a.line_height_px == b.line_height_px
        && a.text_align == b.text_align
        && a.text_overflow == b.text_overflow
        && a.text_transform == b.text_transform
        && a.clip_empty == b.clip_empty
        && a.math_lengths == b.math_lengths
        && a.white_space == b.white_space
        && a.overflow == b.overflow
        && a.float_mode == b.float_mode
        && a.clear_mode == b.clear_mode
        && a.list_style_type == b.list_style_type
        && a.flex_direction == b.flex_direction
        && a.flex_wrap == b.flex_wrap
        && a.justify_content == b.justify_content
        && a.align_items == b.align_items
        && a.align_self == b.align_self
        && a.flex_grow == b.flex_grow
        && a.flex_shrink == b.flex_shrink
        && a.flex_basis == b.flex_basis
        && a.row_gap == b.row_gap
        && a.column_gap == b.column_gap
        && a.grid_template_columns == b.grid_template_columns
        && a.grid_template_rows == b.grid_template_rows
        && a.grid_column == b.grid_column
        && a.grid_row == b.grid_row
        && a.box_shadow == b.box_shadow
        && a.is_focused == b.is_focused
        && (a.display != Display::Inline
            || ((a.background_color.a > 0) == (b.background_color.a > 0)
                && (a.border_color.a > 0) == (b.border_color.a > 0)
                && a.border_radius == b.border_radius))
}

fn apply_deferred_math(
    style: &mut ComputedStyle,
    slot: StyleMathSlot,
    expr: &MathLenExpr,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) {
    let resolved = expr.resolve_units(own_fs, root_fs, vw, vh);
    if !resolved.has_percent() {
        let len = Length::Px(resolved.eval(0.0, vw, vh));
        if let Some(list) = style.math_lengths.as_deref_mut() {
            list.0.retain(|(s, _)| *s != slot);
        }
        match slot {
            StyleMathSlot::Width => style.width = LengthOrAuto::Length(len),
            StyleMathSlot::Height => style.height = LengthOrAuto::Length(len),
            StyleMathSlot::MinWidth => style.min_width = len,
            StyleMathSlot::MaxWidth => style.max_width = Some(len),
            StyleMathSlot::MinHeight => style.min_height = len,
            StyleMathSlot::MaxHeight => style.max_height = Some(len),
            StyleMathSlot::PaddingTop => style.padding_top = len,
            StyleMathSlot::PaddingRight => style.padding_right = len,
            StyleMathSlot::PaddingBottom => style.padding_bottom = len,
            StyleMathSlot::PaddingLeft => style.padding_left = len,
            StyleMathSlot::MarginTop => style.margin_top = LengthOrAuto::Length(len),
            StyleMathSlot::MarginRight => style.margin_right = LengthOrAuto::Length(len),
            StyleMathSlot::MarginBottom => style.margin_bottom = LengthOrAuto::Length(len),
            StyleMathSlot::MarginLeft => style.margin_left = LengthOrAuto::Length(len),
            StyleMathSlot::Top => style.top = LengthOrAuto::Length(len),
            StyleMathSlot::Right => style.right = LengthOrAuto::Length(len),
            StyleMathSlot::Bottom => style.bottom = LengthOrAuto::Length(len),
            StyleMathSlot::Left => style.left = LengthOrAuto::Length(len),
            StyleMathSlot::BorderRadius => style.border_radius = len,
            StyleMathSlot::FlexBasis => style.flex_basis = LengthOrAuto::Length(len),
            StyleMathSlot::RowGap => style.row_gap = len,
            StyleMathSlot::ColumnGap => style.column_gap = len,
        }
        return;
    }
    let list = style
        .math_lengths
        .get_or_insert_with(|| Box::new(MathLengthList(Vec::new())));
    if let Some((_, slot_expr)) = list.0.iter_mut().find(|(s, _)| *s == slot) {
        *slot_expr = resolved;
    } else {
        list.0.push((slot, resolved));
    }
}
