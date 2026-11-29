use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use super::apply::apply_declaration;
use super::{ComputedStyle, MathLengthList, StyleContext};
use crate::engine::css::ext_parse::{MathLenExpr, StyleMathSlot};
use crate::engine::css::{
    expand_property_resolved, resolve_css_vars_fast, CalcLength, Declaration, Length, LengthOrAuto,
    Property,
};

static EMPTY_VARS: OnceLock<HashMap<String, String>> = OnceLock::new();

#[inline]
fn vars_map(opt: &Option<Arc<HashMap<String, String>>>) -> &HashMap<String, String> {
    opt.as_deref()
        .unwrap_or_else(|| EMPTY_VARS.get_or_init(HashMap::new))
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
pub(super) fn resolve_em_rem_auto(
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

#[inline]
pub(super) fn clear_math_slot(style: &mut ComputedStyle, slot: StyleMathSlot) {
    if style.math_lengths.is_some() {
        if let Some(list) = style.math_lengths.as_deref_mut() {
            list.0.retain(|(s, _)| *s != slot);
        }
    }
}

pub(super) fn apply_deferred_math(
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
        clear_math_slot(style, slot);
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
