use super::{EdgeOffsets, InlineFragment, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::ext_parse::StyleMathSlot;
use crate::engine::css::{
    BoxSizing, CalcLength, Display, Length, LengthOrAuto, Overflow, Position, WhiteSpace, ZIndex,
};
use crate::engine::dom::NodeKind;
use crate::engine::style::ComputedStyle;

#[inline]
pub(super) fn resolve_slot_len(
    style: &ComputedStyle,
    slot: StyleMathSlot,
    normal: Length,
    pct_base: f32,
    ctx: &LayoutContext,
) -> f32 {
    if style.math_lengths.is_some() {
        if let Some(v) = style.math_len(slot, pct_base, ctx.viewport_width, ctx.viewport_height) {
            return v;
        }
    }
    resolve_len(normal, pct_base, ctx)
}

#[inline]
pub(super) fn resolve_slot_len_auto(
    style: &ComputedStyle,
    slot: StyleMathSlot,
    normal: LengthOrAuto,
    pct_base: f32,
    ctx: &LayoutContext,
) -> Option<f32> {
    if style.math_lengths.is_some() {
        if let Some(v) = style.math_len(slot, pct_base, ctx.viewport_width, ctx.viewport_height) {
            return Some(v);
        }
    }
    resolve_len_auto(normal, pct_base, ctx)
}

#[inline]
pub(super) fn resolve_len(len: Length, pct_base: f32, ctx: &LayoutContext) -> f32 {
    match len {
        Length::Px(px) => px,
        Length::Percent(p) => pct_base * (p / 100.0),
        Length::Vw(v) => ctx.viewport_width * (v / 100.0),
        Length::Vh(v) => ctx.viewport_height * (v / 100.0),
        Length::Em(e) => e * 16.0,
        Length::Rem(r) => r * 16.0,
        Length::Calc(id) => CalcLength::get(id).eval(pct_base, ctx.viewport_width, ctx.viewport_height),
    }
}

#[inline]
pub(super) fn finalize_scroll_extent(lb: &mut LayoutBox, style: &ComputedStyle) {
    if !matches!(style.overflow, Overflow::Scroll | Overflow::Auto)
        || (lb.children.is_empty() && lb.inline_items.is_empty())
    {
        lb.max_scroll_y = 0.0;
        return;
    }
    let mut max_bottom = lb.content_rect.y;
    for child in &lb.children {
        if !child.is_fixed {
            max_bottom = max_bottom.max(child.rect.y + child.rect.height + child.margin.bottom);
        }
    }
    for frag in &lb.inline_items {
        match frag {
            InlineFragment::BoxBg { rect, .. } | InlineFragment::Text { rect, .. } => {
                max_bottom = max_bottom.max(rect.y + rect.height);
            }
            InlineFragment::InlineBox(ib) if !ib.is_fixed => {
                max_bottom = max_bottom.max(ib.rect.y + ib.rect.height + ib.margin.bottom);
            }
            InlineFragment::InlineBox(_) | InlineFragment::Vector(_) => {}
        }
    }
    let content_end = max_bottom + lb.padding.bottom;
    let view_end = lb.padding_rect.y + lb.padding_rect.height;
    lb.max_scroll_y = (content_end - view_end).max(0.0);
}

#[inline]
pub(super) fn resolve_len_auto(len: LengthOrAuto, pct_base: f32, ctx: &LayoutContext) -> Option<f32> {
    match len {
        LengthOrAuto::Auto => None,
        LengthOrAuto::Length(l) => Some(resolve_len(l, pct_base, ctx)),
    }
}

#[inline]
pub(super) fn z_info(style: &ComputedStyle) -> (i32, bool) {
    match style.z_index {
        ZIndex::Auto => (0, false),
        ZIndex::Value(z) => (z, true),
    }
}

#[inline]
pub(super) fn is_out_of_flow(style: &ComputedStyle) -> bool {
    matches!(style.position, Position::Absolute | Position::Fixed)
}

pub(super) fn resolve_edges(
    style: &ComputedStyle,
    pct_base: f32,
    ctx: &LayoutContext,
) -> (EdgeOffsets, EdgeOffsets, EdgeOffsets, bool, bool) {
    let ml_auto = matches!(style.margin_left, LengthOrAuto::Auto)
        && (style.math_lengths.is_none()
            || style
                .math_len(StyleMathSlot::MarginLeft, pct_base, ctx.viewport_width, ctx.viewport_height)
                .is_none());
    let mr_auto = matches!(style.margin_right, LengthOrAuto::Auto)
        && (style.math_lengths.is_none()
            || style
                .math_len(StyleMathSlot::MarginRight, pct_base, ctx.viewport_width, ctx.viewport_height)
                .is_none());
    let margin = EdgeOffsets {
        top: resolve_slot_len_auto(style, StyleMathSlot::MarginTop, style.margin_top, pct_base, ctx).unwrap_or(0.0),
        right: resolve_slot_len_auto(style, StyleMathSlot::MarginRight, style.margin_right, pct_base, ctx).unwrap_or(0.0),
        bottom: resolve_slot_len_auto(style, StyleMathSlot::MarginBottom, style.margin_bottom, pct_base, ctx).unwrap_or(0.0),
        left: resolve_slot_len_auto(style, StyleMathSlot::MarginLeft, style.margin_left, pct_base, ctx).unwrap_or(0.0),
    };
    let padding = EdgeOffsets {
        top: resolve_slot_len(style, StyleMathSlot::PaddingTop, style.padding_top, pct_base, ctx).max(0.0),
        right: resolve_slot_len(style, StyleMathSlot::PaddingRight, style.padding_right, pct_base, ctx).max(0.0),
        bottom: resolve_slot_len(style, StyleMathSlot::PaddingBottom, style.padding_bottom, pct_base, ctx).max(0.0),
        left: resolve_slot_len(style, StyleMathSlot::PaddingLeft, style.padding_left, pct_base, ctx).max(0.0),
    };
    let border = EdgeOffsets {
        top: resolve_len(style.border_top_width, pct_base, ctx).max(0.0),
        right: resolve_len(style.border_right_width, pct_base, ctx).max(0.0),
        bottom: resolve_len(style.border_bottom_width, pct_base, ctx).max(0.0),
        left: resolve_len(style.border_left_width, pct_base, ctx).max(0.0),
    };
    (margin, padding, border, ml_auto, mr_auto)
}

pub(super) fn compute_relative_offset(
    style: &ComputedStyle,
    cw: f32,
    ch: f32,
    ctx: &LayoutContext,
) -> (f32, f32) {
    if style.position != Position::Relative {
        return (0.0, 0.0);
    }
    let dx = if let Some(l) = resolve_slot_len_auto(style, StyleMathSlot::Left, style.left, cw, ctx) {
        l
    } else if let Some(r) = resolve_slot_len_auto(style, StyleMathSlot::Right, style.right, cw, ctx) {
        -r
    } else {
        0.0
    };
    let dy = if let Some(t) = resolve_slot_len_auto(style, StyleMathSlot::Top, style.top, ch, ctx) {
        t
    } else if let Some(b) = resolve_slot_len_auto(style, StyleMathSlot::Bottom, style.bottom, ch, ctx) {
        -b
    } else {
        0.0
    };
    (dx, dy)
}

pub(super) struct BoxGeometry {
    pub(super) margin: EdgeOffsets,
    pub(super) padding: EdgeOffsets,
    pub(super) border: EdgeOffsets,
    pub(super) explicit_cw: Option<f32>,
    pub(super) available_cw: f32,
    pub(super) box_x: f32,
    pub(super) box_y: f32,
    pub(super) content_x: f32,
    pub(super) content_y: f32,
}

pub(super) fn compute_box_geometry(
    style: &ComputedStyle,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    forced_border_width: Option<f32>,
    ctx: &LayoutContext,
) -> BoxGeometry {
    let (margin, padding, border, ml_auto, mr_auto) =
        resolve_edges(style, containing_width, ctx);

    let explicit_cw = resolve_box_width(
        style,
        containing_width,
        &padding,
        &border,
        &margin,
        forced_border_width,
        ctx,
    );

    let available_cw = if let Some(cw) = explicit_cw {
        cw
    } else {
        let avail_bw = (containing_width - margin.horizontal()).max(0.0);
        let clamped_bw =
            clamp_border_width(avail_bw, style, containing_width, &padding, &border, ctx);
        (clamped_bw - padding.horizontal() - border.horizontal()).max(0.0)
    };

    let tentative_bw = available_cw + padding.horizontal() + border.horizontal();
    let mut box_x = origin_x + margin.left;
    if forced_border_width.is_none() && (explicit_cw.is_some() || style.max_width.is_some()) {
        let free = (containing_width - tentative_bw).max(0.0);
        if ml_auto && mr_auto {
            box_x = origin_x + free * 0.5;
        } else if ml_auto {
            box_x = origin_x + (containing_width - tentative_bw - margin.right).max(0.0);
        }
    }
    let box_y = origin_y + margin.top;
    let content_x = box_x + border.left + padding.left;
    let content_y = box_y + border.top + padding.top;

    BoxGeometry {
        margin,
        padding,
        border,
        explicit_cw,
        available_cw,
        box_x,
        box_y,
        content_x,
        content_y,
    }
}

fn resolve_box_width(
    style: &ComputedStyle,
    containing_width: f32,
    padding: &EdgeOffsets,
    border: &EdgeOffsets,
    margin: &EdgeOffsets,
    forced_border_width: Option<f32>,
    ctx: &LayoutContext,
) -> Option<f32> {
    if let Some(fw) = forced_border_width {
        return Some((fw - padding.horizontal() - border.horizontal()).max(0.0));
    }
    let min_w = resolve_slot_len(style, StyleMathSlot::MinWidth, style.min_width, containing_width, ctx).max(0.0);
    let max_w = style
        .math_len(StyleMathSlot::MaxWidth, containing_width, ctx.viewport_width, ctx.viewport_height)
        .or_else(|| style.max_width.map(|l| resolve_len(l, containing_width, ctx)))
        .map(|v| v.max(0.0));

    let raw_content_w = match resolve_slot_len_auto(style, StyleMathSlot::Width, style.width, containing_width, ctx) {
        Some(w) => {
            if style.box_sizing == BoxSizing::BorderBox {
                Some((w - padding.horizontal() - border.horizontal()).max(0.0))
            } else {
                Some(w.max(0.0))
            }
        }
        None => None,
    };

    raw_content_w
        .map(|mut cw| {
            let min_cw = if style.box_sizing == BoxSizing::BorderBox {
                (min_w - padding.horizontal() - border.horizontal()).max(0.0)
            } else {
                min_w
            };
            cw = cw.max(min_cw);
            if let Some(mx) = max_w {
                let max_cw = if style.box_sizing == BoxSizing::BorderBox {
                    (mx - padding.horizontal() - border.horizontal()).max(0.0)
                } else {
                    mx
                };
                cw = cw.min(max_cw);
            }
            cw
        })
        .or_else(|| {
            let _ = margin;
            None
        })
}

pub(super) fn clamp_border_width(
    border_w: f32,
    style: &ComputedStyle,
    containing_width: f32,
    padding: &EdgeOffsets,
    border: &EdgeOffsets,
    ctx: &LayoutContext,
) -> f32 {
    let mut w = border_w;
    let min_w = resolve_slot_len(style, StyleMathSlot::MinWidth, style.min_width, containing_width, ctx).max(0.0);
    let min_bw = if style.box_sizing == BoxSizing::BorderBox {
        min_w
    } else {
        min_w + padding.horizontal() + border.horizontal()
    };
    w = w.max(min_bw);
    let max_opt = style
        .math_len(StyleMathSlot::MaxWidth, containing_width, ctx.viewport_width, ctx.viewport_height)
        .or_else(|| style.max_width.map(|mx| resolve_len(mx, containing_width, ctx)));
    if let Some(max_w_raw) = max_opt {
        let max_w = max_w_raw.max(0.0);
        let max_bw = if style.box_sizing == BoxSizing::BorderBox {
            max_w
        } else {
            max_w + padding.horizontal() + border.horizontal()
        };
        w = w.min(max_bw);
    }
    w
}

#[inline]
fn resolve_height_slot(
    style: &ComputedStyle,
    slot: StyleMathSlot,
    normal: Length,
    containing_height: Option<f32>,
    ctx: &LayoutContext,
) -> Option<f32> {
    if style.has_math_slot(slot) {
        return containing_height
            .and_then(|ch| style.math_len(slot, ch, ctx.viewport_width, ctx.viewport_height));
    }
    resolve_height_len(normal, containing_height, ctx)
}

#[inline]
fn resolve_height_len(
    len: Length,
    containing_height: Option<f32>,
    ctx: &LayoutContext,
) -> Option<f32> {
    match len {
        Length::Percent(p) => containing_height.map(|ch| ch * (p / 100.0)),
        Length::Calc(id) => {
            let c = CalcLength::get(id);
            if c.percent != 0.0 {
                containing_height.map(|ch| c.eval(ch, ctx.viewport_width, ctx.viewport_height))
            } else {
                Some(c.eval(0.0, ctx.viewport_width, ctx.viewport_height))
            }
        }
        _ => Some(resolve_len(len, 0.0, ctx)),
    }
}

pub(super) fn resolve_definite_content_height(
    style: &ComputedStyle,
    padding: &EdgeOffsets,
    border: &EdgeOffsets,
    forced_border_height: Option<f32>,
    containing_height: Option<f32>,
    ctx: &LayoutContext,
) -> Option<f32> {
    if let Some(fh) = forced_border_height {
        return Some((fh - padding.vertical() - border.vertical()).max(0.0));
    }
    let h_opt = if style.has_math_slot(StyleMathSlot::Height) {
        containing_height.and_then(|ch| {
            style.math_len(StyleMathSlot::Height, ch, ctx.viewport_width, ctx.viewport_height)
        })
    } else {
        match style.height {
            LengthOrAuto::Auto => None,
            LengthOrAuto::Length(l) => resolve_height_len(l, containing_height, ctx),
        }
    };
    h_opt.map(|h| {
        if style.box_sizing == BoxSizing::BorderBox {
            (h - padding.vertical() - border.vertical()).max(0.0)
        } else {
            h.max(0.0)
        }
    })
}

pub(super) fn resolve_explicit_height(
    style: &ComputedStyle,
    padding: &EdgeOffsets,
    border: &EdgeOffsets,
    forced_border_height: Option<f32>,
    containing_height: Option<f32>,
    auto_content_height: f32,
    ctx: &LayoutContext,
) -> f32 {
    let content_h = resolve_definite_content_height(
        style,
        padding,
        border,
        forced_border_height,
        containing_height,
        ctx,
    )
    .unwrap_or(auto_content_height);

    let min_h = resolve_height_slot(style, StyleMathSlot::MinHeight, style.min_height, containing_height, ctx)
        .unwrap_or(0.0)
        .max(0.0);
    let min_ch = if style.box_sizing == BoxSizing::BorderBox {
        (min_h - padding.vertical() - border.vertical()).max(0.0)
    } else {
        min_h
    };
    let mut h = content_h.max(min_ch);
    let max_opt = if style.has_math_slot(StyleMathSlot::MaxHeight) {
        containing_height.and_then(|ch| {
            style.math_len(StyleMathSlot::MaxHeight, ch, ctx.viewport_width, ctx.viewport_height)
        })
    } else {
        style.max_height.and_then(|mx| resolve_height_len(mx, containing_height, ctx))
    };
    if let Some(max_h) = max_opt {
        let max_h = max_h.max(0.0);
        let max_ch = if style.box_sizing == BoxSizing::BorderBox {
            (max_h - padding.vertical() - border.vertical()).max(0.0)
        } else {
            max_h
        };
        h = h.min(max_ch);
    }
    h
}

/// Computes Flex item cross-axis offset while respecting `margin-top/bottom: auto` (row) or
/// `margin-left/right: auto` (column).
#[inline]
pub(super) fn flex_cross_offset(
    align: crate::engine::css::AlignItems,
    line_cross: f32,
    item_cross: f32,
    mc_s: f32,
    mc_e: f32,
    auto_s: bool,
    auto_e: bool,
) -> f32 {
    use crate::engine::css::AlignItems;
    if auto_s || auto_e {
        let free = (line_cross - item_cross - mc_s - mc_e).max(0.0);
        if auto_s && auto_e {
            return mc_s + free * 0.5;
        }
        if auto_s {
            return mc_s + free;
        }
        return mc_s;
    }
    match align {
        AlignItems::Center => ((line_cross - item_cross - mc_s - mc_e).max(0.0)) * 0.5 + mc_s,
        AlignItems::FlexEnd => (line_cross - item_cross - mc_e).max(0.0),
        _ => mc_s,
    }
}

/// Resolves the final border-box height, clamping cleanly for `border-box` `max-height`
/// and collapsed `max-height: 0; overflow: hidden` containers.
pub(super) fn resolve_border_height(
    style: &ComputedStyle,
    padding: &EdgeOffsets,
    border: &EdgeOffsets,
    containing_height: Option<f32>,
    final_ch: f32,
    ctx: &LayoutContext,
) -> f32 {
    let raw = final_ch + padding.vertical() + border.vertical();
    let max_opt = if style.has_math_slot(StyleMathSlot::MaxHeight) {
        containing_height.and_then(|ch| {
            style.math_len(StyleMathSlot::MaxHeight, ch, ctx.viewport_width, ctx.viewport_height)
        })
    } else {
        style.max_height.and_then(|mx| resolve_height_len(mx, containing_height, ctx))
    };
    if let Some(max_h) = max_opt {
        let max_h = max_h.max(0.0);
        if style.box_sizing == BoxSizing::BorderBox
            || (style.overflow == Overflow::Hidden && max_h <= 0.5)
        {
            return raw.min(max_h);
        }
    }
    raw
}

/// Computes an item's minimum border-box width (longest unbreakable word + horizontal padding/border)
/// used to prevent 1-character vertical text wrapping during Flex shrinking or Grid `minmax(auto, 1fr)`.
pub(super) fn min_content_border_width(
    ctx: &LayoutContext,
    node_id: NodeId,
    containing_width: f32,
) -> f32 {
    let root_style = &ctx.styles[node_id.0];
    let (_, pad, bdr, _, _) = resolve_edges(root_style, containing_width, ctx);
    let own_pb = pad.horizontal() + bdr.horizontal();
    if root_style.overflow != Overflow::Visible {
        return own_pb;
    }

    let mut max_w = own_pb;
    let mut stack = vec![(node_id, own_pb)];
    let mut visited = 0usize;
    while let Some((id, acc_pb)) = stack.pop() {
        visited += 1;
        if visited > 128 {
            break;
        }
        match &ctx.dom.node(id).kind {
            NodeKind::Text(t) => {
                let st = &ctx.styles[id.0];
                if st.clip_empty {
                    continue;
                }
                let fam = st.font_family.as_deref();
                if matches!(st.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        let w = ctx.measure_text_family(trimmed, st.font_size, st.bold, fam);
                        max_w = max_w.max(acc_pb + w + 0.5);
                    }
                } else {
                    for word in t.split_whitespace() {
                        let w = ctx.measure_text_family(word, st.font_size, st.bold, fam);
                        max_w = max_w.max(acc_pb + w + 0.5);
                    }
                }
            }
            NodeKind::Element(_) => {
                let st = &ctx.styles[id.0];
                let next_pb = if id == node_id {
                    acc_pb
                } else {
                    if st.display == Display::None || is_out_of_flow(st) || st.clip_empty {
                        continue;
                    }
                    let (_, cp, cb, _, _) = resolve_edges(st, containing_width, ctx);
                    acc_pb + cp.horizontal() + cb.horizontal()
                };
                let mut c = ctx.dom.node(id).first_child;
                while let Some(cid) = c {
                    stack.push((cid, next_pb));
                    c = ctx.dom.node(cid).next_sibling;
                }
            }
            _ => {}
        }
    }
    max_w
}
