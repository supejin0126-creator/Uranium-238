use std::collections::HashMap;
use std::rc::Rc;

use super::{ComputedStyle, StyleContext};
use crate::engine::css::{
    expand_property_resolved, resolve_css_vars_fast, AlignItems, AlignSelf, BoxSizing, Declaration,
    Display, FlexDirection, FlexWrap, JustifyContent, Length, LengthOrAuto, Overflow, Position,
    Property, ZIndex,
};
use crate::engine::dom::DomTree;
use crate::engine::Color;

impl ComputedStyle {
    /// Creates a child style inheriting inheritable CSS properties from `parent`
    /// without allocating an intermediate `HashMap` for `custom_vars`.
    pub(super) fn inherit_from(parent: &ComputedStyle) -> Self {
        Self {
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
            color: parent.color,
            effective_opacity: parent.effective_opacity,
            font_size: parent.font_size,
            bold: parent.bold,
            line_height_px: parent.line_height_px,
            line_height_spec: parent.line_height_spec,
            text_align: parent.text_align,
            text_decoration: parent.text_decoration,
            white_space: parent.white_space,
            overflow: Overflow::Visible,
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
            custom_vars: Rc::clone(&parent.custom_vars),
        }
    }
}

/// CSS2.1 Section 14.2: propagate body background to root `<html>` if html has transparent
/// background, clearing body's background so semi-transparent colors do not double-blend.
pub(super) fn propagate_body_background(dom: &DomTree, styles: &mut [ComputedStyle]) {
    if let Some(html_id) = dom.find_first_tag(dom.root, "html") {
        if styles[html_id.0].background_color.a == 0 {
            let body_bg = dom.find_first_tag(html_id, "body").and_then(|bid| {
                let c = styles[bid.0].background_color;
                if c.a > 0 {
                    styles[bid.0].background_color = Color::rgba(0, 0, 0, 0);
                    Some(c)
                } else {
                    None
                }
            });
            styles[html_id.0].background_color = body_bg.unwrap_or(Color::rgb(255, 255, 255));
        }
    }
}

#[inline]
pub(super) fn apply_custom_vars_from_decls(
    decls: &[Declaration],
    important: bool,
    vars_rc: &mut Rc<HashMap<String, String>>,
) {
    for d in decls {
        if d.important == important {
            if let Property::CustomVar { ref name, ref value } = d.property {
                Rc::make_mut(vars_rc).insert(name.clone(), value.clone());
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
                    resolve_css_vars_fast(raw_val, &style.custom_vars, var_scratch)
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
                        resolve_css_vars_fast(raw_val, &style.custom_vars, var_scratch)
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
                            );
                        }
                    }
                }
            }
            _ => apply_declaration(&d.property, style, own_opacity, own_fs, root_fs),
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

fn resolve_font_size(len: Length, parent_fs: f32, root_fs: f32, vw: f32, vh: f32) -> f32 {
    match len {
        Length::Px(px) => px,
        Length::Percent(p) => parent_fs * (p / 100.0),
        Length::Em(e) => parent_fs * e,
        Length::Rem(r) => root_fs * r,
        Length::Vw(v) => vw * (v / 100.0),
        Length::Vh(v) => vh * (v / 100.0),
    }
}

pub(super) fn resolve_em_rem(len: Length, own_fs: f32, root_fs: f32) -> Length {
    match len {
        Length::Em(e) => Length::Px(own_fs * e),
        Length::Rem(r) => Length::Px(root_fs * r),
        other => other,
    }
}

fn resolve_em_rem_auto(len: LengthOrAuto, own_fs: f32, root_fs: f32) -> LengthOrAuto {
    match len {
        LengthOrAuto::Auto => LengthOrAuto::Auto,
        LengthOrAuto::Length(l) => LengthOrAuto::Length(resolve_em_rem(l, own_fs, root_fs)),
    }
}

fn apply_declaration(
    prop: &Property,
    style: &mut ComputedStyle,
    own_opacity: &mut f32,
    own_fs: f32,
    root_fs: f32,
) {
    match *prop {
        Property::CustomVar { .. } | Property::DeferredVar { .. } => {}
        Property::Display(d) => style.display = d,
        Property::BoxSizing(b) => style.box_sizing = b,
        Property::Position(p) => style.position = p,
        Property::ZIndex(z) => style.z_index = z,
        Property::Cursor(c) => style.cursor = c,
        Property::Top(v) => style.top = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::Right(v) => style.right = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::Bottom(v) => style.bottom = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::Left(v) => style.left = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::Width(v) => style.width = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::Height(v) => style.height = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::MinWidth(v) => style.min_width = resolve_em_rem(v, own_fs, root_fs),
        Property::MaxWidth(v) => style.max_width = v.map(|l| resolve_em_rem(l, own_fs, root_fs)),
        Property::MinHeight(v) => style.min_height = resolve_em_rem(v, own_fs, root_fs),
        Property::MaxHeight(v) => style.max_height = v.map(|l| resolve_em_rem(l, own_fs, root_fs)),
        Property::MarginTop(v) => style.margin_top = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::MarginRight(v) => style.margin_right = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::MarginBottom(v) => style.margin_bottom = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::MarginLeft(v) => style.margin_left = resolve_em_rem_auto(v, own_fs, root_fs),
        Property::PaddingTop(v) => style.padding_top = resolve_em_rem(v, own_fs, root_fs),
        Property::PaddingRight(v) => style.padding_right = resolve_em_rem(v, own_fs, root_fs),
        Property::PaddingBottom(v) => style.padding_bottom = resolve_em_rem(v, own_fs, root_fs),
        Property::PaddingLeft(v) => style.padding_left = resolve_em_rem(v, own_fs, root_fs),
        Property::BorderTopWidth(v) => style.border_top_width = resolve_em_rem(v, own_fs, root_fs),
        Property::BorderRightWidth(v) => {
            style.border_right_width = resolve_em_rem(v, own_fs, root_fs)
        }
        Property::BorderBottomWidth(v) => {
            style.border_bottom_width = resolve_em_rem(v, own_fs, root_fs)
        }
        Property::BorderLeftWidth(v) => {
            style.border_left_width = resolve_em_rem(v, own_fs, root_fs)
        }
        Property::BorderColor(c) => style.border_color = c,
        Property::BorderRadius(v) => style.border_radius = resolve_em_rem(v, own_fs, root_fs),
        Property::BackgroundColor(c) => style.background_color = c,
        Property::Color(c) => style.color = c,
        Property::Opacity(op) => *own_opacity = op,
        Property::FontSize(_) => {}
        Property::FontWeightBold(b) => style.bold = b,
        Property::LineHeightSpec(lh) => style.line_height_spec = lh,
        Property::TextAlign(ta) => style.text_align = ta,
        Property::TextDecoration(td) => style.text_decoration = td,
        Property::WhiteSpace(ws) => style.white_space = ws,
        Property::Overflow(ov) => style.overflow = ov,
        Property::Visibility(v) => style.visibility = v,
        Property::ListStyleType(lst) => style.list_style_type = lst,
        Property::FlexDirection(fd) => style.flex_direction = fd,
        Property::FlexWrap(fw) => style.flex_wrap = fw,
        Property::JustifyContent(jc) => style.justify_content = jc,
        Property::AlignItems(ai) => style.align_items = ai,
        Property::AlignSelf(aself) => style.align_self = aself,
        Property::FlexGrow(g) => style.flex_grow = g,
        Property::FlexShrink(s) => style.flex_shrink = s,
        Property::FlexBasis(b) => style.flex_basis = resolve_em_rem_auto(b, own_fs, root_fs),
        Property::RowGap(g) => style.row_gap = resolve_em_rem(g, own_fs, root_fs),
        Property::ColumnGap(g) => style.column_gap = resolve_em_rem(g, own_fs, root_fs),
    }
}
