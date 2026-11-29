use std::borrow::Cow;
use std::cell::RefCell;

use super::geometry::is_out_of_flow;
use super::LayoutContext;
use crate::engine::arena::NodeId;
use crate::engine::css::{Display, FloatMode, TextDecoration, TextTransform, WhiteSpace};
use crate::engine::dom::NodeKind;
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, TextMeasurer};

/// Precomputed relative character width factors for ASCII (0..128) matching built-in metrics.
const ASCII_ADVANCE_FACTORS: [f32; 128] = {
    let mut table = [0.54_f32; 128];
    let mut i = 0usize;
    while i < 128 {
        table[i] = match i as u8 {
            b' ' => 0.28,
            b'\t' => 1.12,
            b'i' | b'l' | b'I' | b'j' | b't' | b'f' | b'r' | b'1' | b'.' | b',' | b':' | b';'
            | b'!' | b'|' | b'\'' => 0.34,
            b'W' | b'M' | b'w' | b'm' | b'@' | b'%' | b'#' => 0.76,
            b'A'..=b'Z' => 0.65,
            _ => 0.54,
        };
        i += 1;
    }
    table
};

const TEXT_CACHE_SLOTS: usize = 512;
const ASCII_WIDTH_CACHE_SLOTS: usize = 16;

struct AsciiWidthTable {
    measurer_id: u64,
    size_bits: u32,
    bold: bool,
    widths: [f32; 96],
}

struct TextWidthSlot {
    measurer_id: u64,
    size_bits: u32,
    bold: bool,
    hash: u64,
    text: String,
    width: f32,
}

impl Default for TextWidthSlot {
    fn default() -> Self {
        Self {
            measurer_id: 0,
            size_bits: 0,
            bold: false,
            hash: 0,
            text: String::new(),
            width: 0.0,
        }
    }
}

thread_local! {
    static TEXT_WIDTH_CACHE: RefCell<Vec<TextWidthSlot>> = const { RefCell::new(Vec::new()) };
    static ASCII_WIDTH_CACHE: RefCell<Vec<AsciiWidthTable>> = const { RefCell::new(Vec::new()) };
}

#[inline]
fn fnv1a_str(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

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
    Float {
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
                tokenize_text_into_pieces(ctx, id, active_inline, text, style, ws, out);
            }
            NodeKind::Element(el) => {
                let style = &ctx.styles[id.0];
                if style.display != Display::None && !is_out_of_flow(style) {
                    elem_idx += 1;
                    if el.tag == "br" {
                        out.push(InlinePiece::Newline {
                            line_height: style.line_height_px,
                        });
                    } else if style.float_mode != FloatMode::None {
                        out.push(InlinePiece::Float {
                            node_id: id,
                            elem_index: elem_idx,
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
    ctx: &LayoutContext,
    node_id: NodeId,
    inline_elem: Option<NodeId>,
    text: &str,
    style: &ComputedStyle,
    ws: WhiteSpace,
    out: &mut Vec<InlinePiece>,
) {
    if text.is_empty() || style.clip_empty || inline_elem.is_some_and(|id| ctx.styles[id.0].clip_empty) {
        return;
    }
    let transformed = apply_text_transform(text, style.text_transform);
    let text = transformed.as_ref();
    let preserve_ws = matches!(ws, WhiteSpace::Pre | WhiteSpace::PreWrap);
    let fam = style.font_family.as_deref();
    let mut cached_space_w: Option<f32> = None;
    let get_space_w = |slot: &mut Option<f32>| -> f32 {
        *slot.get_or_insert_with(|| ctx.char_advance_family(' ', style.font_size, style.bold, fam))
    };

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
                        let w = ctx.measure_text_family(&cur, style.font_size, style.bold, fam);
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
                    let w = ctx.measure_text_family(&cur, style.font_size, style.bold, fam);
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
                let w = ctx.measure_text_family(&expanded, style.font_size, style.bold, fam);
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

    let ul = style.text_decoration == TextDecoration::Underline;
    let lt = style.text_decoration == TextDecoration::LineThrough;
    if text.is_ascii() {
        let bytes = text.as_bytes();
        if let (true, true, Some(m)) = (
            fam.is_none(),
            ctx.text_measurer_id != 0,
            ctx.text_measurer,
        ) {
            if bytes
                .iter()
                .all(|&b| b == b'\n' || b == b'\r' || (0x20..=0x7E).contains(&b))
            {
                with_ascii_widths(m, ctx.text_measurer_id, style.font_size, style.bold, |w| {
                    let sw = w[0];
                    let mut i = 0usize;
                    let mut in_space = false;
                    while i < bytes.len() {
                        if bytes[i].is_ascii_whitespace() {
                            if !in_space {
                                in_space = true;
                                out.push(InlinePiece::Space {
                                    node_id, inline_elem, width: sw, font_size: style.font_size,
                                    bold: style.bold, line_height: style.line_height_px, color: style.color,
                                    underline: ul, line_through: lt,
                                });
                            }
                            i += 1;
                        } else {
                            in_space = false;
                            let start = i;
                            let mut word_w = 0.0_f32;
                            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                                word_w += w[(bytes[i] - 0x20) as usize];
                                i += 1;
                            }
                            out.push(InlinePiece::Word {
                                node_id, inline_elem, text: text[start..i].to_owned(), width: word_w,
                                font_size: style.font_size, bold: style.bold,
                                line_height: style.line_height_px, color: style.color,
                                underline: ul, line_through: lt,
                            });
                        }
                    }
                });
                return;
            }
        }
        let mut i = 0usize;
        let mut in_space = false;
        while i < bytes.len() {
            if bytes[i].is_ascii_whitespace() {
                if !in_space {
                    in_space = true;
                    out.push(InlinePiece::Space {
                        node_id, inline_elem, width: get_space_w(&mut cached_space_w), font_size: style.font_size,
                        bold: style.bold, line_height: style.line_height_px, color: style.color,
                        underline: ul, line_through: lt,
                    });
                }
                i += 1;
            } else {
                in_space = false;
                let start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let word = &text[start..i];
                let w = ctx.measure_text_family(word, style.font_size, style.bold, fam);
                out.push(InlinePiece::Word {
                    node_id, inline_elem, text: word.to_owned(), width: w,
                    font_size: style.font_size, bold: style.bold,
                    line_height: style.line_height_px, color: style.color,
                    underline: ul, line_through: lt,
                });
            }
        }
        return;
    }

    let mut word_start: Option<usize> = None;
    let mut in_space = false;
    for (byte_idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(ws_start) = word_start.take() {
                let word = &text[ws_start..byte_idx];
                let w = ctx.measure_text_family(word, style.font_size, style.bold, fam);
                out.push(InlinePiece::Word {
                    node_id, inline_elem, text: word.to_owned(), width: w,
                    font_size: style.font_size, bold: style.bold,
                    line_height: style.line_height_px, color: style.color,
                    underline: ul, line_through: lt,
                });
            }
            if !in_space {
                in_space = true;
                out.push(InlinePiece::Space {
                    node_id, inline_elem, width: get_space_w(&mut cached_space_w), font_size: style.font_size,
                    bold: style.bold, line_height: style.line_height_px, color: style.color,
                    underline: ul, line_through: lt,
                });
            }
        } else {
            in_space = false;
            word_start.get_or_insert(byte_idx);
        }
    }
    if let Some(ws_start) = word_start {
        let word = &text[ws_start..];
        let w = ctx.measure_text_family(word, style.font_size, style.bold, fam);
        out.push(InlinePiece::Word {
            node_id, inline_elem, text: word.to_owned(), width: w,
            font_size: style.font_size, bold: style.bold,
            line_height: style.line_height_px, color: style.color,
            underline: ul, line_through: lt,
        });
    }
}

#[inline]
pub(super) fn apply_text_transform(text: &str, tf: TextTransform) -> Cow<'_, str> {
    match tf {
        TextTransform::None => Cow::Borrowed(text),
        TextTransform::Uppercase => Cow::Owned(text.to_uppercase()),
        TextTransform::Lowercase => Cow::Owned(text.to_lowercase()),
        TextTransform::Capitalize => {
            let mut out = String::with_capacity(text.len());
            let mut prev_ws = true;
            for ch in text.chars() {
                if ch.is_whitespace() {
                    prev_ws = true;
                    out.push(ch);
                } else if prev_ws {
                    prev_ws = false;
                    for uc in ch.to_uppercase() {
                        out.push(uc);
                    }
                } else {
                    prev_ws = false;
                    out.push(ch);
                }
            }
            Cow::Owned(out)
        }
    }
}

#[inline]
pub fn char_advance(ch: char, font_size: f32, bold: bool) -> f32 {
    let code = ch as u32;
    if code < 128 {
        let base = ASCII_ADVANCE_FACTORS[code as usize];
        if code == b' ' as u32 || code == b'\t' as u32 {
            return font_size * base;
        }
        return font_size * base * if bold { 1.06 } else { 1.0 };
    }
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
    let bold_mult = if bold { 1.06 } else { 1.0 };
    font_size * 0.54 * bold_mult
}

#[inline]
pub fn measure_text(text: &str, font_size: f32, bold: bool) -> f32 {
    if text.is_ascii() {
        let bold_mult = if bold { 1.06 } else { 1.0 };
        let mut sum = 0.0_f32;
        for &b in text.as_bytes() {
            let base = ASCII_ADVANCE_FACTORS[b as usize];
            if b == b' ' || b == b'\t' {
                sum += font_size * base;
            } else {
                sum += font_size * base * bold_mult;
            }
        }
        return sum;
    }
    text.chars()
        .map(|c| char_advance(c, font_size, bold))
        .sum()
}

#[inline]
fn with_ascii_widths<R>(
    m: &dyn TextMeasurer,
    measurer_id: u64,
    font_size: f32,
    bold: bool,
    f: impl FnOnce(&[f32; 96]) -> R,
) -> R {
    let size_bits = font_size.to_bits();
    ASCII_WIDTH_CACHE.with(|cell| {
        {
            let cache = cell.borrow();
            if let Some(entry) = cache
                .iter()
                .find(|e| e.measurer_id == measurer_id && e.size_bits == size_bits && e.bold == bold)
            {
                return f(&entry.widths);
            }
        }
        let mut cache = cell.borrow_mut();
        if let Some(entry) = cache
            .iter()
            .find(|e| e.measurer_id == measurer_id && e.size_bits == size_bits && e.bold == bold)
        {
            return f(&entry.widths);
        }
        let mut widths = [0.0f32; 96];
        for i in 0..95u8 {
            widths[i as usize] = m.char_advance((0x20 + i) as char, font_size, bold);
        }
        if cache.len() >= ASCII_WIDTH_CACHE_SLOTS {
            cache.remove(0);
        }
        cache.push(AsciiWidthTable {
            measurer_id,
            size_bits,
            bold,
            widths,
        });
        f(&cache.last().unwrap().widths)
    })
}

#[inline]
pub(super) fn char_advance_with_id(
    measurer: Option<&dyn TextMeasurer>,
    measurer_id: u64,
    ch: char,
    font_size: f32,
    bold: bool,
) -> f32 {
    char_advance_with_family_id(measurer, measurer_id, ch, font_size, bold, None)
}

#[inline]
pub(super) fn char_advance_with_family_id(
    measurer: Option<&dyn TextMeasurer>,
    measurer_id: u64,
    ch: char,
    font_size: f32,
    bold: bool,
    family: Option<&str>,
) -> f32 {
    if let Some(m) = measurer {
        if family.is_some() {
            m.char_advance_family(ch, font_size, bold, family)
        } else if measurer_id != 0 && (0x20..=0x7E).contains(&(ch as u32)) {
            with_ascii_widths(m, measurer_id, font_size, bold, |w| {
                w[(ch as u32 - 0x20) as usize]
            })
        } else {
            m.char_advance(ch, font_size, bold)
        }
    } else {
        char_advance(ch, font_size, bold)
    }
}

#[inline]
pub(super) fn measure_text_with(
    measurer: Option<&dyn TextMeasurer>,
    measurer_id: u64,
    text: &str,
    font_size: f32,
    bold: bool,
) -> f32 {
    measure_text_with_family(measurer, measurer_id, text, font_size, bold, None)
}

#[inline]
pub(super) fn measure_text_with_family(
    measurer: Option<&dyn TextMeasurer>,
    measurer_id: u64,
    text: &str,
    font_size: f32,
    bold: bool,
    family: Option<&str>,
) -> f32 {
    let Some(m) = measurer else {
        return measure_text(text, font_size, bold);
    };
    if text.is_empty() {
        return 0.0;
    }
    if family.is_some() {
        return m.measure_text_family(text, font_size, bold, family);
    }
    if measurer_id != 0 && text.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        return with_ascii_widths(m, measurer_id, font_size, bold, |w| {
            let mut sum = 0.0f32;
            for &b in text.as_bytes() {
                sum += w[(b - 0x20) as usize];
            }
            sum
        });
    }
    if measurer_id == 0 || text.len() > 64 {
        return m.measure_text(text, font_size, bold);
    }
    let size_bits = font_size.to_bits();
    let hash = fnv1a_str(text);
    let slot_idx = ((hash as usize) ^ (size_bits as usize) ^ (bold as usize)) & (TEXT_CACHE_SLOTS - 1);

    TEXT_WIDTH_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.is_empty() {
            cache.resize_with(TEXT_CACHE_SLOTS, TextWidthSlot::default);
        }
        let slot = &mut cache[slot_idx];
        if slot.measurer_id == measurer_id
            && slot.size_bits == size_bits
            && slot.bold == bold
            && slot.hash == hash
            && slot.text == text
        {
            return slot.width;
        }
        let w = m.measure_text(text, font_size, bold);
        slot.measurer_id = measurer_id;
        slot.size_bits = size_bits;
        slot.bold = bold;
        slot.hash = hash;
        slot.text.clear();
        slot.text.push_str(text);
        slot.width = w;
        w
    })
}

