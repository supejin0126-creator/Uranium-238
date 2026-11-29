use super::ComputedStyle;
use crate::engine::css::{
    Cursor, Display, Length, LengthOrAuto, ListStyleType, TextAlign, TextDecoration, WhiteSpace,
};
use crate::engine::dom::ElementData;
use crate::engine::Color;

fn set_uniform_border(style: &mut ComputedStyle, px: f32, color: Color) {
    let w = Length::Px(px);
    style.border_top_width = w;
    style.border_right_width = w;
    style.border_bottom_width = w;
    style.border_left_width = w;
    style.border_color = color;
}

pub(super) fn apply_ua_defaults(
    tag: &str,
    el: &ElementData,
    is_focused: bool,
    style: &mut ComputedStyle,
    parent_fs: f32,
) {
    if el.attr("hidden").is_some() {
        style.display = Display::None;
        return;
    }

    match tag {
        "head" | "title" | "style" | "script" | "meta" | "link" | "noscript" | "template"
        | "source" | "datalist" | "defs" | "symbol" | "clippath" | "lineargradient"
        | "radialgradient" | "mask" | "pattern" | "marker" | "metadata" | "desc" => {
            style.display = Display::None;
        }
        "dialog" => {
            style.display = if el.attr("open").is_none() {
                Display::None
            } else {
                Display::Block
            };
        }
        "html" => {
            style.display = Display::Block;
            style.background_color = Color::rgba(0, 0, 0, 0);
        }
        "body" => {
            style.display = Display::Block;
            let m = LengthOrAuto::Length(Length::Px(8.0));
            style.margin_top = m;
            style.margin_right = m;
            style.margin_bottom = m;
            style.margin_left = m;
        }
        "div" | "section" | "article" | "main" | "header" | "footer" | "nav" | "aside"
        | "form" | "address" | "dt" => {
            style.display = Display::Block;
        }
        "dl" => {
            style.display = Display::Block;
            let v = LengthOrAuto::Length(Length::Px(16.0));
            style.margin_top = v;
            style.margin_bottom = v;
        }
        "dd" => {
            style.display = Display::Block;
            style.margin_left = LengthOrAuto::Length(Length::Px(32.0));
        }
        "figure" => {
            style.display = Display::Block;
            let v = LengthOrAuto::Length(Length::Px(16.0));
            let h = LengthOrAuto::Length(Length::Px(24.0));
            style.margin_top = v;
            style.margin_bottom = v;
            style.margin_left = h;
            style.margin_right = h;
        }
        "figcaption" => {
            style.display = Display::Block;
            style.italic = true;
            style.font_size = (parent_fs * 0.92).max(12.0);
        }
        "table" => {
            style.display = Display::Table;
            if let Some(b) = el.attr("border") {
                if b != "0" {
                    set_uniform_border(style, 1.0, Color::rgb(203, 213, 225));
                }
            }
        }
        "thead" | "tbody" | "tfoot" => {
            style.display = Display::TableRowGroup;
        }
        "tr" => {
            style.display = Display::TableRow;
        }
        "td" | "th" => {
            style.display = Display::TableCell;
            style.padding_top = Length::Px(6.0);
            style.padding_bottom = Length::Px(6.0);
            style.padding_left = Length::Px(10.0);
            style.padding_right = Length::Px(10.0);
            if tag == "th" {
                style.bold = true;
                style.text_align = TextAlign::Center;
            }
        }
        "img" | "svg" => {
            style.display = Display::InlineBlock;
        }
        "select" => {
            style.display = Display::InlineBlock;
            style.padding_top = Length::Px(6.0);
            style.padding_bottom = Length::Px(6.0);
            style.padding_left = Length::Px(10.0);
            style.padding_right = Length::Px(10.0);
            style.background_color = Color::rgb(255, 255, 255);
            style.color = Color::rgb(15, 23, 42);
            style.font_size = 14.0;
            style.border_radius = Length::Px(4.0);
            style.cursor = Cursor::Pointer;
            let border_col = if is_focused {
                Color::rgb(59, 130, 246)
            } else {
                Color::rgb(148, 163, 184)
            };
            set_uniform_border(style, if is_focused { 2.0 } else { 1.0 }, border_col);
        }
        "option" => {
            style.display = Display::None;
        }
        "input" => {
            let ty = el.attr("type").unwrap_or("text");
            if ty.eq_ignore_ascii_case("hidden") {
                style.display = Display::None;
            } else if ty.eq_ignore_ascii_case("submit")
                || ty.eq_ignore_ascii_case("button")
                || ty.eq_ignore_ascii_case("reset")
            {
                style.display = Display::InlineBlock;
                style.padding_top = Length::Px(6.0);
                style.padding_bottom = Length::Px(6.0);
                style.padding_left = Length::Px(12.0);
                style.padding_right = Length::Px(12.0);
                style.background_color = Color::rgb(226, 232, 240);
                style.color = Color::rgb(15, 23, 42);
                style.border_radius = Length::Px(4.0);
                style.cursor = Cursor::Pointer;
                set_uniform_border(style, 1.0, Color::rgb(148, 163, 184));
            } else if ty.eq_ignore_ascii_case("checkbox") || ty.eq_ignore_ascii_case("radio") {
                style.display = Display::InlineBlock;
                style.width = LengthOrAuto::Length(Length::Px(16.0));
                style.height = LengthOrAuto::Length(Length::Px(16.0));
                style.background_color = Color::rgb(255, 255, 255);
                style.border_radius = if ty.eq_ignore_ascii_case("radio") {
                    Length::Percent(50.0)
                } else {
                    Length::Px(3.0)
                };
                style.cursor = Cursor::Pointer;
                let border_col = if is_focused {
                    Color::rgb(59, 130, 246)
                } else {
                    Color::rgb(100, 116, 139)
                };
                set_uniform_border(style, if is_focused { 2.0 } else { 1.0 }, border_col);
            } else {
                style.display = Display::InlineBlock;
                style.width = LengthOrAuto::Length(Length::Px(180.0));
                style.padding_top = Length::Px(6.0);
                style.padding_bottom = Length::Px(6.0);
                style.padding_left = Length::Px(10.0);
                style.padding_right = Length::Px(10.0);
                style.background_color = Color::rgb(255, 255, 255);
                style.color = Color::rgb(15, 23, 42);
                style.font_size = 14.0;
                style.border_radius = Length::Px(4.0);
                style.cursor = Cursor::Text;
                let border_col = if is_focused {
                    Color::rgb(59, 130, 246)
                } else {
                    Color::rgb(148, 163, 184)
                };
                set_uniform_border(style, if is_focused { 2.0 } else { 1.0 }, border_col);
            }
        }
        "textarea" => {
            style.display = Display::InlineBlock;
            style.width = LengthOrAuto::Length(Length::Px(240.0));
            style.height = LengthOrAuto::Length(Length::Px(72.0));
            style.padding_top = Length::Px(6.0);
            style.padding_bottom = Length::Px(6.0);
            style.padding_left = Length::Px(10.0);
            style.padding_right = Length::Px(10.0);
            style.background_color = Color::rgb(255, 255, 255);
            style.color = Color::rgb(15, 23, 42);
            style.font_size = 14.0;
            style.border_radius = Length::Px(4.0);
            style.cursor = Cursor::Text;
            let border_col = if is_focused {
                Color::rgb(59, 130, 246)
            } else {
                Color::rgb(148, 163, 184)
            };
            set_uniform_border(style, if is_focused { 2.0 } else { 1.0 }, border_col);
        }
        "p" => {
            style.display = Display::Block;
            let m = LengthOrAuto::Length(Length::Px(parent_fs));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "h1" => {
            style.display = Display::Block;
            style.font_size = 32.0;
            style.bold = true;
            let m = LengthOrAuto::Length(Length::Px(21.4));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "h2" => {
            style.display = Display::Block;
            style.font_size = 24.0;
            style.bold = true;
            let m = LengthOrAuto::Length(Length::Px(19.9));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "h3" => {
            style.display = Display::Block;
            style.font_size = 18.72;
            style.bold = true;
            let m = LengthOrAuto::Length(Length::Px(18.7));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "h4" => {
            style.display = Display::Block;
            style.font_size = 16.0;
            style.bold = true;
            let m = LengthOrAuto::Length(Length::Px(21.3));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "h5" => {
            style.display = Display::Block;
            style.font_size = 13.28;
            style.bold = true;
            let m = LengthOrAuto::Length(Length::Px(22.1));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "h6" => {
            style.display = Display::Block;
            style.font_size = 10.72;
            style.bold = true;
            let m = LengthOrAuto::Length(Length::Px(24.9));
            style.margin_top = m;
            style.margin_bottom = m;
        }
        "ul" | "ol" => {
            style.display = Display::Block;
            let m = LengthOrAuto::Length(Length::Px(16.0));
            style.margin_top = m;
            style.margin_bottom = m;
            style.padding_left = Length::Px(28.0);
            style.list_style_type = if tag == "ol" {
                ListStyleType::Decimal
            } else {
                ListStyleType::Disc
            };
        }
        "li" => {
            style.display = Display::Block;
        }
        "blockquote" => {
            style.display = Display::Block;
            let v = LengthOrAuto::Length(Length::Px(16.0));
            let h = LengthOrAuto::Length(Length::Px(32.0));
            style.margin_top = v;
            style.margin_bottom = v;
            style.margin_left = h;
            style.margin_right = h;
            style.padding_left = Length::Px(12.0);
            style.border_left_width = Length::Px(3.0);
            style.border_color = Color::rgb(203, 213, 225);
        }
        "pre" => {
            style.display = Display::Block;
            style.white_space = WhiteSpace::Pre;
            let v = LengthOrAuto::Length(Length::Px(16.0));
            style.margin_top = v;
            style.margin_bottom = v;
        }
        "hr" => {
            style.display = Display::Block;
            style.height = LengthOrAuto::Length(Length::Px(1.0));
            style.background_color = Color::rgb(203, 213, 225);
            let v = LengthOrAuto::Length(Length::Px(12.0));
            style.margin_top = v;
            style.margin_bottom = v;
        }
        "strong" | "b" => {
            style.bold = true;
        }
        "em" | "i" | "cite" | "var" | "dfn" => {
            style.italic = true;
        }
        "a" => {
            style.display = Display::Inline;
            if el.attr("href").is_some() {
                style.color = Color::rgb(37, 99, 235);
                style.text_decoration = TextDecoration::Underline;
                style.cursor = Cursor::Pointer;
                if is_focused {
                    set_uniform_border(style, 2.0, Color::rgb(59, 130, 246));
                    style.border_radius = Length::Px(3.0);
                }
            }
        }
        "button" => {
            style.display = Display::InlineBlock;
            style.padding_top = Length::Px(6.0);
            style.padding_bottom = Length::Px(6.0);
            style.padding_left = Length::Px(12.0);
            style.padding_right = Length::Px(12.0);
            style.background_color = Color::rgb(226, 232, 240);
            style.border_radius = Length::Px(4.0);
            style.cursor = Cursor::Pointer;
        }
        "code" | "kbd" | "samp" => {
            style.display = Display::Inline;
            style.font_size = (parent_fs * 0.9).max(12.0);
        }
        "center" => {
            style.display = Display::Block;
            style.text_align = TextAlign::Center;
        }
        _ => {}
    }

    if let Some(align) = el.attr("align") {
        if align.eq_ignore_ascii_case("center") {
            style.text_align = TextAlign::Center;
        } else if align.eq_ignore_ascii_case("right") {
            style.text_align = TextAlign::Right;
        } else if align.eq_ignore_ascii_case("left") {
            style.text_align = TextAlign::Left;
        }
    }
}
