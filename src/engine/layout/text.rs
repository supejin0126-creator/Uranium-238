use std::borrow::Cow;

use super::geometry::is_out_of_flow;
use super::LayoutContext;
use crate::engine::arena::NodeId;
use crate::engine::css::{Display, TextDecoration, WhiteSpace};
use crate::engine::dom::NodeKind;
use crate::engine::style::ComputedStyle;
use crate::engine::Color;

#[derive(Clone)]
pub(super) enum InlinePiece {
    Word {
        node_id: NodeId,
        inline_elem: Option<NodeId>,
        text: String,
        width: f32,
        font_size: f32,
        bold: bool,
        line_height: f32,
        color: Color,
        underline: bool,
        line_through: bool,
    },
    Space {
        node_id: NodeId,
        inline_elem: Option<NodeId>,
        width: f32,
        font_size: f32,
        bold: bool,
        line_height: f32,
        color: Color,
        underline: bool,
        line_through: bool,
    },
    Newline {
        line_height: f32,
    },
    InlineBox {
        node_id: NodeId,
        elem_index: usize,
    },
}

pub(super) fn collect_inline_pieces_range(
    ctx: &LayoutContext,
    first: NodeId,
    stop_before: Option<NodeId>,
    active_inline: Option<NodeId>,
    inherited_ws: WhiteSpace,
    out: &mut Vec<InlinePiece>,
) {
    let mut cur = Some(first);
    let mut elem_idx = 0usize;
    while let Some(id) = cur {
        if Some(id) == stop_before {
            break;
        }
        match &ctx.dom.node(id).kind {
            NodeKind::Comment(_) => {}
            NodeKind::Text(text) => {
                let style = &ctx.styles[id.0];
                let ws = if active_inline.is_some() {
                    style.white_space
                } else {
                    inherited_ws
                };
                tokenize_text_into_pieces(id, active_inline, text, style, ws, out);
            }
            NodeKind::Element(el) => {
                let style = &ctx.styles[id.0];
                if style.display != Display::None && !is_out_of_flow(style) {
                    elem_idx += 1;
                    if el.tag == "br" {
                        out.push(InlinePiece::Newline {
                            line_height: style.line_height_px,
                        });
                    } else if matches!(
                        style.display,
                        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
                    ) || el.tag == "img"
                        || el.tag == "input"
                        || el.tag == "textarea"
                        || el.tag == "select"
                        || el.tag == "svg"
                    {
                        out.push(InlinePiece::InlineBox {
                            node_id: id,
                            elem_index: elem_idx,
                        });
                    } else if let Some(fc) = ctx.dom.node(id).first_child {
                        collect_inline_pieces_range(
                            ctx,
                            fc,
                            None,
                            Some(id),
                            style.white_space,
                            out,
                        );
                    }
                }
            }
            NodeKind::Document => {}
        }
        cur = ctx.dom.node(id).next_sibling;
    }
}

fn tokenize_text_into_pieces(
    node_id: NodeId,
    inline_elem: Option<NodeId>,
    text: &str,
    style: &ComputedStyle,
    ws: WhiteSpace,
    out: &mut Vec<InlinePiece>,
) {
    if text.is_empty() {
        return;
    }
    let preserve_ws = matches!(ws, WhiteSpace::Pre | WhiteSpace::PreWrap);
    let space_w = char_advance(' ', style.font_size, style.bold);

    if preserve_ws {
        for (line_idx, line) in text.split('\n').enumerate() {
            if line_idx > 0 {
                out.push(InlinePiece::Newline {
                    line_height: style.line_height_px,
                });
            }
            let clean = line.strip_suffix('\r').unwrap_or(line);
            if clean.is_empty() {
                continue;
            }
            let expanded: Cow<'_, str> = if clean.contains('\t') {
                Cow::Owned(clean.replace('\t', "    "))
            } else {
                Cow::Borrowed(clean)
            };
            let ul = style.text_decoration == TextDecoration::Underline;
            let lt = style.text_decoration == TextDecoration::LineThrough;
            if ws == WhiteSpace::PreWrap {
                let mut cur = String::new();
                let mut cur_ws: Option<bool> = None;
                for ch in expanded.chars() {
                    let is_ws = ch == ' ';
                    if cur_ws.is_some_and(|p| p != is_ws) {
                        let w = measure_text(&cur, style.font_size, style.bold);
                        out.push(InlinePiece::Word {
                            node_id,
                            inline_elem,
                            text: std::mem::take(&mut cur),
                            width: w,
                            font_size: style.font_size,
                            bold: style.bold,
                            line_height: style.line_height_px,
                            color: style.color,
                            underline: ul,
                            line_through: lt,
                        });
                    }
                    cur_ws = Some(is_ws);
                    cur.push(ch);
                }
                if !cur.is_empty() {
                    let w = measure_text(&cur, style.font_size, style.bold);
                    out.push(InlinePiece::Word {
                        node_id,
                        inline_elem,
                        text: cur,
                        width: w,
                        font_size: style.font_size,
                        bold: style.bold,
                        line_height: style.line_height_px,
                        color: style.color,
                        underline: ul,
                        line_through: lt,
                    });
                }
            } else {
                let w = measure_text(&expanded, style.font_size, style.bold);
                out.push(InlinePiece::Word {
                    node_id,
                    inline_elem,
                    text: expanded.into_owned(),
                    width: w,
                    font_size: style.font_size,
                    bold: style.bold,
                    line_height: style.line_height_px,
                    color: style.color,
                    underline: ul,
                    line_through: lt,
                });
            }
        }
        return;
    }

    let mut cur = String::new();
    let mut in_space = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            if !cur.is_empty() {
                let w = measure_text(&cur, style.font_size, style.bold);
                out.push(InlinePiece::Word {
                    node_id,
                    inline_elem,
                    text: std::mem::take(&mut cur),
                    width: w,
                    font_size: style.font_size,
                    bold: style.bold,
                    line_height: style.line_height_px,
                    color: style.color,
                    underline: style.text_decoration == TextDecoration::Underline,
                    line_through: style.text_decoration == TextDecoration::LineThrough,
                });
            }
            if !in_space {
                in_space = true;
                out.push(InlinePiece::Space {
                    node_id,
                    inline_elem,
                    width: space_w,
                    font_size: style.font_size,
                    bold: style.bold,
                    line_height: style.line_height_px,
                    color: style.color,
                    underline: style.text_decoration == TextDecoration::Underline,
                    line_through: style.text_decoration == TextDecoration::LineThrough,
                });
            }
        } else {
            in_space = false;
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        let w = measure_text(&cur, style.font_size, style.bold);
        out.push(InlinePiece::Word {
            node_id,
            inline_elem,
            text: cur,
            width: w,
            font_size: style.font_size,
            bold: style.bold,
            line_height: style.line_height_px,
            color: style.color,
            underline: style.text_decoration == TextDecoration::Underline,
            line_through: style.text_decoration == TextDecoration::LineThrough,
        });
    }
}

#[inline]
pub fn char_advance(ch: char, font_size: f32, bold: bool) -> f32 {
    if ch == ' ' {
        return font_size * 0.28;
    }
    if ch == '\t' {
        return font_size * 1.12;
    }
    let code = ch as u32;
    let is_wide = (0xAC00..=0xD7A3).contains(&code)
        || (0x1100..=0x11FF).contains(&code)
        || (0x3130..=0x318F).contains(&code)
        || (0x3000..=0x30FF).contains(&code)
        || (0x4E00..=0x9FFF).contains(&code)
        || (0xFF00..=0xFFEF).contains(&code)
        || code > 0x1F000;
    if is_wide {
        let mult = if bold { 1.02 } else { 0.98 };
        return font_size * mult;
    }
    let base = match ch {
        'i' | 'l' | 'I' | 'j' | 't' | 'f' | 'r' | '1' | '.' | ',' | ':' | ';' | '!' | '|'
        | '\'' => 0.34,
        'W' | 'M' | 'w' | 'm' | '@' | '%' | '#' => 0.76,
        'A'..='Z' => 0.65,
        _ => 0.54,
    };
    let bold_mult = if bold { 1.06 } else { 1.0 };
    font_size * base * bold_mult
}

#[inline]
pub fn measure_text(text: &str, font_size: f32, bold: bool) -> f32 {
    text.chars()
        .map(|c| char_advance(c, font_size, bold))
        .sum()
}

