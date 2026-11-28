use super::colors::parse_color;
use super::effects::{
    parse_box_shadow, parse_grid_placement, parse_grid_template, parse_linear_gradient,
};
use super::ext_parse::{parse_clip_empty, parse_math_len_expr, property_math_slot};
use super::values::{
    contains_ci, parse_background_color_fallback, parse_border_shorthand, parse_font_size,
    parse_four_lengths, parse_four_lengths_or_auto, parse_length, parse_length_or_auto,
    split_ws_respecting_parens, starts_with_ci,
};
use super::{
    AlignItems, AlignSelf, BoxSizing, Cursor, Declaration, Display, FlexDirection, FlexWrap,
    JustifyContent, Length, LengthOrAuto, LineHeightValue, ListStyleType, Overflow, Position,
    Property, TextAlign, TextDecoration, TextOverflow, TextTransform, Visibility, WhiteSpace,
    ZIndex,
};
use crate::engine::Color;

pub fn expand_property_resolved(
    name: &str,
    raw_val: &str,
    important: bool,
    out: &mut Vec<Declaration>,
) {
    let val = raw_val.trim();
    let mut push = |p: Property| {
        out.push(Declaration {
            property: p,
            important,
        });
    };

    if (starts_with_ci(val, "min(") || starts_with_ci(val, "max(") || starts_with_ci(val, "clamp("))
        && property_math_slot(name).is_some()
    {
        if let (Some(slot), Some(expr)) = (property_math_slot(name), parse_math_len_expr(val, 0)) {
            push(Property::DeferredMath { slot, expr });
            return;
        }
    }

    match name {
        "display" => {
            let d = if val.eq_ignore_ascii_case("block") {
                Some(Display::Block)
            } else if val.eq_ignore_ascii_case("inline") {
                Some(Display::Inline)
            } else if val.eq_ignore_ascii_case("inline-block") {
                Some(Display::InlineBlock)
            } else if val.eq_ignore_ascii_case("flex") {
                Some(Display::Flex)
            } else if val.eq_ignore_ascii_case("inline-flex") {
                Some(Display::InlineFlex)
            } else if val.eq_ignore_ascii_case("grid") {
                Some(Display::Grid)
            } else if val.eq_ignore_ascii_case("inline-grid") {
                Some(Display::InlineGrid)
            } else if val.eq_ignore_ascii_case("table") {
                Some(Display::Table)
            } else if val.eq_ignore_ascii_case("table-row-group")
                || val.eq_ignore_ascii_case("table-header-group")
                || val.eq_ignore_ascii_case("table-footer-group")
            {
                Some(Display::TableRowGroup)
            } else if val.eq_ignore_ascii_case("table-row") {
                Some(Display::TableRow)
            } else if val.eq_ignore_ascii_case("table-cell") {
                Some(Display::TableCell)
            } else if val.eq_ignore_ascii_case("none") {
                Some(Display::None)
            } else {
                None
            };
            if let Some(d) = d {
                push(Property::Display(d));
            }
        }
        "box-sizing" => {
            if val.eq_ignore_ascii_case("border-box") {
                push(Property::BoxSizing(BoxSizing::BorderBox));
            } else if val.eq_ignore_ascii_case("content-box") {
                push(Property::BoxSizing(BoxSizing::ContentBox));
            }
        }
        "position" => {
            if val.eq_ignore_ascii_case("static") {
                push(Property::Position(Position::Static));
            } else if val.eq_ignore_ascii_case("relative") {
                push(Property::Position(Position::Relative));
            } else if val.eq_ignore_ascii_case("absolute") {
                push(Property::Position(Position::Absolute));
            } else if val.eq_ignore_ascii_case("fixed") {
                push(Property::Position(Position::Fixed));
            } else if val.eq_ignore_ascii_case("sticky") {
                push(Property::Position(Position::Sticky));
            }
        }
        "z-index" => {
            if val.eq_ignore_ascii_case("auto") {
                push(Property::ZIndex(ZIndex::Auto));
            } else if let Ok(z) = val.parse::<i32>() {
                push(Property::ZIndex(ZIndex::Value(z)));
            }
        }
        "cursor" => {
            if val.eq_ignore_ascii_case("auto") {
                push(Property::Cursor(Cursor::Auto));
            } else if val.eq_ignore_ascii_case("default") {
                push(Property::Cursor(Cursor::Default));
            } else if val.eq_ignore_ascii_case("pointer") {
                push(Property::Cursor(Cursor::Pointer));
            } else if val.eq_ignore_ascii_case("text") {
                push(Property::Cursor(Cursor::Text));
            }
        }
        "top" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::Top(v));
            }
        }
        "right" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::Right(v));
            }
        }
        "bottom" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::Bottom(v));
            }
        }
        "left" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::Left(v));
            }
        }
        "width" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::Width(v));
            }
        }
        "height" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::Height(v));
            }
        }
        "min-width" => {
            if let Some(v) = parse_length(val) {
                push(Property::MinWidth(v));
            }
        }
        "max-width" => {
            if val.eq_ignore_ascii_case("none") {
                push(Property::MaxWidth(None));
            } else if let Some(v) = parse_length(val) {
                push(Property::MaxWidth(Some(v)));
            }
        }
        "min-height" => {
            if let Some(v) = parse_length(val) {
                push(Property::MinHeight(v));
            }
        }
        "max-height" => {
            if val.eq_ignore_ascii_case("none") {
                push(Property::MaxHeight(None));
            } else if let Some(v) = parse_length(val) {
                push(Property::MaxHeight(Some(v)));
            }
        }
        "margin" => {
            if let Some([t, r, b, l]) = parse_four_lengths_or_auto(val) {
                push(Property::MarginTop(t));
                push(Property::MarginRight(r));
                push(Property::MarginBottom(b));
                push(Property::MarginLeft(l));
            }
        }
        "margin-top" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::MarginTop(v));
            }
        }
        "margin-right" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::MarginRight(v));
            }
        }
        "margin-bottom" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::MarginBottom(v));
            }
        }
        "margin-left" => {
            if let Some(v) = parse_length_or_auto(val) {
                push(Property::MarginLeft(v));
            }
        }
        "padding" => {
            if let Some([t, r, b, l]) = parse_four_lengths(val) {
                push(Property::PaddingTop(t));
                push(Property::PaddingRight(r));
                push(Property::PaddingBottom(b));
                push(Property::PaddingLeft(l));
            }
        }
        "padding-top" => {
            if let Some(v) = parse_length(val) {
                push(Property::PaddingTop(v));
            }
        }
        "padding-right" => {
            if let Some(v) = parse_length(val) {
                push(Property::PaddingRight(v));
            }
        }
        "padding-bottom" => {
            if let Some(v) = parse_length(val) {
                push(Property::PaddingBottom(v));
            }
        }
        "padding-left" => {
            if let Some(v) = parse_length(val) {
                push(Property::PaddingLeft(v));
            }
        }
        "border" => {
            let (w, c) = parse_border_shorthand(val);
            if let Some(w) = w {
                push(Property::BorderTopWidth(w));
                push(Property::BorderRightWidth(w));
                push(Property::BorderBottomWidth(w));
                push(Property::BorderLeftWidth(w));
            }
            if let Some(c) = c {
                push(Property::BorderColor(c));
            }
        }
        "border-top" => {
            let (w, c) = parse_border_shorthand(val);
            if let Some(w) = w {
                push(Property::BorderTopWidth(w));
            }
            if let Some(c) = c {
                push(Property::BorderColor(c));
            }
        }
        "border-right" => {
            let (w, c) = parse_border_shorthand(val);
            if let Some(w) = w {
                push(Property::BorderRightWidth(w));
            }
            if let Some(c) = c {
                push(Property::BorderColor(c));
            }
        }
        "border-bottom" => {
            let (w, c) = parse_border_shorthand(val);
            if let Some(w) = w {
                push(Property::BorderBottomWidth(w));
            }
            if let Some(c) = c {
                push(Property::BorderColor(c));
            }
        }
        "border-left" => {
            let (w, c) = parse_border_shorthand(val);
            if let Some(w) = w {
                push(Property::BorderLeftWidth(w));
            }
            if let Some(c) = c {
                push(Property::BorderColor(c));
            }
        }
        "border-width" => {
            if let Some([t, r, b, l]) = parse_four_lengths(val) {
                push(Property::BorderTopWidth(t));
                push(Property::BorderRightWidth(r));
                push(Property::BorderBottomWidth(b));
                push(Property::BorderLeftWidth(l));
            }
        }
        "border-top-width" => {
            if let Some(v) = parse_length(val) {
                push(Property::BorderTopWidth(v));
            }
        }
        "border-right-width" => {
            if let Some(v) = parse_length(val) {
                push(Property::BorderRightWidth(v));
            }
        }
        "border-bottom-width" => {
            if let Some(v) = parse_length(val) {
                push(Property::BorderBottomWidth(v));
            }
        }
        "border-left-width" => {
            if let Some(v) = parse_length(val) {
                push(Property::BorderLeftWidth(v));
            }
        }
        "border-color" => {
            if let Some(c) = parse_color(val) {
                push(Property::BorderColor(c));
            }
        }
        "border-radius" => {
            let first = split_ws_respecting_parens(val)
                .into_iter()
                .next()
                .unwrap_or(val);
            if let Some(v) = parse_length(first) {
                push(Property::BorderRadius(v));
            }
        }
        "background-color" => {
            if let Some(c) = parse_color(val) {
                push(Property::BackgroundColor(c));
            }
        }
        "background-image" => {
            if val.eq_ignore_ascii_case("none") {
                push(Property::BackgroundImage(None));
            } else if let Some(lg) = parse_linear_gradient(val) {
                push(Property::BackgroundImage(Some(lg)));
            }
        }
        "background" => {
            if val.eq_ignore_ascii_case("none") {
                push(Property::BackgroundColor(Color::rgba(0, 0, 0, 0)));
                push(Property::BackgroundImage(None));
            } else if let Some(lg) = parse_linear_gradient(val) {
                push(Property::BackgroundColor(Color::rgba(0, 0, 0, 0)));
                push(Property::BackgroundImage(Some(lg)));
            } else if let Some(c) = parse_background_color_fallback(val) {
                push(Property::BackgroundColor(c));
                push(Property::BackgroundImage(None));
            }
        }
        "box-shadow" => {
            if let Some(sh) = parse_box_shadow(val) {
                push(Property::BoxShadow(sh));
            }
        }
        "color" => {
            if let Some(c) = parse_color(val) {
                push(Property::Color(c));
            }
        }
        "opacity" => {
            if let Ok(op) = val.parse::<f32>() {
                push(Property::Opacity(op.clamp(0.0, 1.0)));
            }
        }
        "font-size" => {
            if let Some(fs) = parse_font_size(val) {
                push(Property::FontSize(fs));
            }
        }
        "font-weight" => {
            if val.eq_ignore_ascii_case("bold") || val.eq_ignore_ascii_case("bolder") {
                push(Property::FontWeightBold(true));
            } else if val.eq_ignore_ascii_case("normal") || val.eq_ignore_ascii_case("lighter") {
                push(Property::FontWeightBold(false));
            } else if let Ok(num) = val.parse::<u32>() {
                push(Property::FontWeightBold(num >= 600));
            }
        }
        "font-style" => {
            if val.eq_ignore_ascii_case("italic") || val.eq_ignore_ascii_case("oblique") {
                push(Property::FontStyleItalic(true));
            } else if val.eq_ignore_ascii_case("normal") {
                push(Property::FontStyleItalic(false));
            }
        }
        "font-family" => super::font_face::expand_font_family_property(val, important, out),
        "line-height" => {
            if val.eq_ignore_ascii_case("normal") {
                push(Property::LineHeightSpec(LineHeightValue::Normal));
            } else if let Ok(mult) = val.parse::<f32>() {
                if mult > 0.0 {
                    push(Property::LineHeightSpec(LineHeightValue::Multiplier(mult)));
                }
            } else if let Some(len) = parse_length(val) {
                push(Property::LineHeightSpec(LineHeightValue::Length(len)));
            }
        }
        "text-align" => {
            if val.eq_ignore_ascii_case("left") || val.eq_ignore_ascii_case("start") {
                push(Property::TextAlign(TextAlign::Left));
            } else if val.eq_ignore_ascii_case("center") {
                push(Property::TextAlign(TextAlign::Center));
            } else if val.eq_ignore_ascii_case("right") || val.eq_ignore_ascii_case("end") {
                push(Property::TextAlign(TextAlign::Right));
            } else if val.eq_ignore_ascii_case("justify") {
                push(Property::TextAlign(TextAlign::Justify));
            }
        }
        "text-decoration" | "text-decoration-line" => {
            if contains_ci(val, "underline") {
                push(Property::TextDecoration(TextDecoration::Underline));
            } else if contains_ci(val, "line-through") {
                push(Property::TextDecoration(TextDecoration::LineThrough));
            } else if contains_ci(val, "none") {
                push(Property::TextDecoration(TextDecoration::None));
            }
        }
        "text-overflow" => {
            if val.eq_ignore_ascii_case("ellipsis") {
                push(Property::TextOverflow(TextOverflow::Ellipsis));
            } else if val.eq_ignore_ascii_case("clip") {
                push(Property::TextOverflow(TextOverflow::Clip));
            }
        }
        "text-transform" => {
            if val.eq_ignore_ascii_case("uppercase") {
                push(Property::TextTransform(TextTransform::Uppercase));
            } else if val.eq_ignore_ascii_case("lowercase") {
                push(Property::TextTransform(TextTransform::Lowercase));
            } else if val.eq_ignore_ascii_case("capitalize") {
                push(Property::TextTransform(TextTransform::Capitalize));
            } else if val.eq_ignore_ascii_case("none") {
                push(Property::TextTransform(TextTransform::None));
            }
        }
        "clip" | "clip-path" => {
            if let Some(empty) = parse_clip_empty(name, val) {
                push(Property::ClipEmpty(empty));
            }
        }
        "white-space" => {
            if val.eq_ignore_ascii_case("normal") {
                push(Property::WhiteSpace(WhiteSpace::Normal));
            } else if val.eq_ignore_ascii_case("nowrap") {
                push(Property::WhiteSpace(WhiteSpace::Nowrap));
            } else if val.eq_ignore_ascii_case("pre") {
                push(Property::WhiteSpace(WhiteSpace::Pre));
            } else if val.eq_ignore_ascii_case("pre-wrap") {
                push(Property::WhiteSpace(WhiteSpace::PreWrap));
            }
        }
        "overflow" | "overflow-x" | "overflow-y" => {
            if val.eq_ignore_ascii_case("visible") {
                push(Property::Overflow(Overflow::Visible));
            } else if val.eq_ignore_ascii_case("hidden") || val.eq_ignore_ascii_case("clip") {
                push(Property::Overflow(Overflow::Hidden));
            } else if val.eq_ignore_ascii_case("scroll") {
                push(Property::Overflow(Overflow::Scroll));
            } else if val.eq_ignore_ascii_case("auto") {
                push(Property::Overflow(Overflow::Auto));
            }
        }
        "visibility" => {
            if val.eq_ignore_ascii_case("visible") {
                push(Property::Visibility(Visibility::Visible));
            } else if val.eq_ignore_ascii_case("hidden") || val.eq_ignore_ascii_case("collapse") {
                push(Property::Visibility(Visibility::Hidden));
            }
        }
        "list-style" | "list-style-type" => {
            if contains_ci(val, "none") {
                push(Property::ListStyleType(ListStyleType::None));
            } else if contains_ci(val, "decimal") {
                push(Property::ListStyleType(ListStyleType::Decimal));
            } else if contains_ci(val, "disc") || contains_ci(val, "circle") {
                push(Property::ListStyleType(ListStyleType::Disc));
            }
        }
        "flex-direction" => {
            if val.eq_ignore_ascii_case("row") {
                push(Property::FlexDirection(FlexDirection::Row));
            } else if val.eq_ignore_ascii_case("row-reverse") {
                push(Property::FlexDirection(FlexDirection::RowReverse));
            } else if val.eq_ignore_ascii_case("column") {
                push(Property::FlexDirection(FlexDirection::Column));
            } else if val.eq_ignore_ascii_case("column-reverse") {
                push(Property::FlexDirection(FlexDirection::ColumnReverse));
            }
        }
        "flex-wrap" => {
            if val.eq_ignore_ascii_case("nowrap") {
                push(Property::FlexWrap(FlexWrap::Nowrap));
            } else if val.eq_ignore_ascii_case("wrap") || val.eq_ignore_ascii_case("wrap-reverse") {
                push(Property::FlexWrap(FlexWrap::Wrap));
            }
        }
        "justify-content" => {
            if val.eq_ignore_ascii_case("flex-start")
                || val.eq_ignore_ascii_case("start")
                || val.eq_ignore_ascii_case("left")
            {
                push(Property::JustifyContent(JustifyContent::FlexStart));
            } else if val.eq_ignore_ascii_case("center") {
                push(Property::JustifyContent(JustifyContent::Center));
            } else if val.eq_ignore_ascii_case("flex-end")
                || val.eq_ignore_ascii_case("end")
                || val.eq_ignore_ascii_case("right")
            {
                push(Property::JustifyContent(JustifyContent::FlexEnd));
            } else if val.eq_ignore_ascii_case("space-between") {
                push(Property::JustifyContent(JustifyContent::SpaceBetween));
            } else if val.eq_ignore_ascii_case("space-around") {
                push(Property::JustifyContent(JustifyContent::SpaceAround));
            } else if val.eq_ignore_ascii_case("space-evenly") {
                push(Property::JustifyContent(JustifyContent::SpaceEvenly));
            }
        }
        "align-items" => {
            if val.eq_ignore_ascii_case("stretch") {
                push(Property::AlignItems(AlignItems::Stretch));
            } else if val.eq_ignore_ascii_case("flex-start") || val.eq_ignore_ascii_case("start") {
                push(Property::AlignItems(AlignItems::FlexStart));
            } else if val.eq_ignore_ascii_case("center") {
                push(Property::AlignItems(AlignItems::Center));
            } else if val.eq_ignore_ascii_case("flex-end") || val.eq_ignore_ascii_case("end") {
                push(Property::AlignItems(AlignItems::FlexEnd));
            } else if val.eq_ignore_ascii_case("baseline") {
                push(Property::AlignItems(AlignItems::Baseline));
            }
        }
        "align-self" => {
            if val.eq_ignore_ascii_case("auto") {
                push(Property::AlignSelf(AlignSelf::Auto));
            } else if val.eq_ignore_ascii_case("stretch") {
                push(Property::AlignSelf(AlignSelf::Stretch));
            } else if val.eq_ignore_ascii_case("flex-start") || val.eq_ignore_ascii_case("start") {
                push(Property::AlignSelf(AlignSelf::FlexStart));
            } else if val.eq_ignore_ascii_case("center") {
                push(Property::AlignSelf(AlignSelf::Center));
            } else if val.eq_ignore_ascii_case("flex-end") || val.eq_ignore_ascii_case("end") {
                push(Property::AlignSelf(AlignSelf::FlexEnd));
            }
        }
        "flex-grow" => {
            if let Ok(g) = val.parse::<f32>() {
                push(Property::FlexGrow(g.max(0.0)));
            }
        }
        "flex-shrink" => {
            if let Ok(s) = val.parse::<f32>() {
                push(Property::FlexShrink(s.max(0.0)));
            }
        }
        "flex-basis" => {
            if let Some(b) = parse_length_or_auto(val) {
                push(Property::FlexBasis(b));
            }
        }
        "flex" => {
            let parts = split_ws_respecting_parens(val);
            if parts.len() == 1 {
                if parts[0].eq_ignore_ascii_case("none") {
                    push(Property::FlexGrow(0.0));
                    push(Property::FlexShrink(0.0));
                    push(Property::FlexBasis(LengthOrAuto::Auto));
                } else if parts[0].eq_ignore_ascii_case("auto") {
                    push(Property::FlexGrow(1.0));
                    push(Property::FlexShrink(1.0));
                    push(Property::FlexBasis(LengthOrAuto::Auto));
                } else if let Ok(g) = parts[0].parse::<f32>() {
                    push(Property::FlexGrow(g.max(0.0)));
                    push(Property::FlexShrink(1.0));
                    push(Property::FlexBasis(LengthOrAuto::Length(Length::Px(0.0))));
                } else if let Some(b) = parse_length_or_auto(parts[0]) {
                    push(Property::FlexBasis(b));
                }
            } else if parts.len() == 2 {
                if let Ok(g) = parts[0].parse::<f32>() {
                    push(Property::FlexGrow(g.max(0.0)));
                    if let Ok(s) = parts[1].parse::<f32>() {
                        push(Property::FlexShrink(s.max(0.0)));
                        push(Property::FlexBasis(LengthOrAuto::Length(Length::Px(0.0))));
                    } else if let Some(b) = parse_length_or_auto(parts[1]) {
                        push(Property::FlexBasis(b));
                    }
                }
            } else if parts.len() >= 3 {
                if let Ok(g) = parts[0].parse::<f32>() {
                    push(Property::FlexGrow(g.max(0.0)));
                }
                if let Ok(s) = parts[1].parse::<f32>() {
                    push(Property::FlexShrink(s.max(0.0)));
                }
                if let Some(b) = parse_length_or_auto(parts[2]) {
                    push(Property::FlexBasis(b));
                }
            }
        }
        "gap" | "grid-gap" => {
            let parts = split_ws_respecting_parens(val);
            if parts.len() == 1 {
                if let Some(g) = parse_length(parts[0]) {
                    push(Property::RowGap(g));
                    push(Property::ColumnGap(g));
                }
            } else if parts.len() >= 2 {
                if let Some(r) = parse_length(parts[0]) {
                    push(Property::RowGap(r));
                }
                if let Some(c) = parse_length(parts[1]) {
                    push(Property::ColumnGap(c));
                }
            }
        }
        "row-gap" | "grid-row-gap" => {
            if let Some(g) = parse_length(val) {
                push(Property::RowGap(g));
            }
        }
        "column-gap" | "grid-column-gap" => {
            if let Some(g) = parse_length(val) {
                push(Property::ColumnGap(g));
            }
        }
        "grid-template-columns" => {
            if let Some(gt) = parse_grid_template(val) {
                push(Property::GridTemplateColumns(gt));
            }
        }
        "grid-template-rows" => {
            if let Some(gt) = parse_grid_template(val) {
                push(Property::GridTemplateRows(gt));
            }
        }
        "grid-column" => {
            if let Some(gp) = parse_grid_placement(val) {
                push(Property::GridColumn(gp));
            }
        }
        "grid-row" => {
            if let Some(gp) = parse_grid_placement(val) {
                push(Property::GridRow(gp));
            }
        }
        other => {
            if !super::ext_parse::expand_float_clear_property(other, val, important, out) {
                let _ = super::motion_parse::expand_motion_property(other, val, important, out);
            }
        }
    }
}
