use super::colors::parse_color;
use super::values::{
    parse_border_shorthand, parse_four_lengths, parse_four_lengths_or_auto, parse_length,
    parse_length_or_auto, split_ws_respecting_parens,
};
use super::{BoxSizing, Declaration, Property};

/// Expands box-model sizing, margin, padding, border, and inset CSS properties.
pub(super) fn expand_box_property(
    name: &str,
    val: &str,
    important: bool,
    out: &mut Vec<Declaration>,
) -> bool {
    let mut push = |property: Property| out.push(Declaration { property, important });

    match name {
        "box-sizing" => {
            if val.eq_ignore_ascii_case("border-box") {
                push(Property::BoxSizing(BoxSizing::BorderBox));
            } else if val.eq_ignore_ascii_case("content-box") {
                push(Property::BoxSizing(BoxSizing::ContentBox));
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
        _ => return false,
    }
    true
}
