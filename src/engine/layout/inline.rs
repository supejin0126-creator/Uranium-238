use super::float_ctx::{
    advance_band_to_fit, commit_float_box, current_band, layout_float_candidate, FloatContext,
};
use super::geometry::resolve_len;
use super::positioned::{
    collect_inline_pieces_with_oof, flush_inline_oof_markers, has_inline_oof, OutOfFlowChild,
};
use super::text::{collect_inline_pieces_range, InlinePiece};
use super::{layout_node, InlineFragment, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{FloatMode, Length, TextAlign, WhiteSpace};
use crate::engine::{Color, Rect};

enum LineItem {
    Text {
        node_id: NodeId,
        inline_elem: Option<NodeId>,
        x_rel: f32,
        width: f32,
        font_size: f32,
        bold: bool,
        line_height: f32,
        text: String,
        color: Color,
        underline: bool,
        line_through: bool,
    },
    Box {
        x_rel: f32,
        height: f32,
        layout_box: LayoutBox,
    },
}

#[derive(Clone, Copy)]
struct PendingSpace {
    node_id: NodeId,
    inline_elem: Option<NodeId>,
    width: f32,
    font_size: f32,
    bold: bool,
    line_height: f32,
    color: Color,
    underline: bool,
    line_through: bool,
}

#[allow(clippy::too_many_arguments)]
fn push_or_merge_text(
    items: &mut Vec<LineItem>,
    node_id: NodeId,
    inline_elem: Option<NodeId>,
    x_rel: f32,
    width: f32,
    font_size: f32,
    bold: bool,
    line_height: f32,
    text: String,
    color: Color,
    underline: bool,
    line_through: bool,
) {
    let can_merge = matches!(
        items.last(),
        Some(LineItem::Text {
            node_id: pid,
            inline_elem: pel,
            font_size: pfs,
            bold: pbold,
            color: pcol,
            underline: pul,
            line_through: plt,
            ..
        }) if *pid == node_id
            && *pel == inline_elem
            && (*pfs - font_size).abs() < 0.01
            && *pbold == bold
            && *pcol == color
            && *pul == underline
            && *plt == line_through
    );
    if can_merge {
        if let Some(LineItem::Text {
            width: prev_w,
            text: prev_text,
            ..
        }) = items.last_mut()
        {
            prev_text.push_str(&text);
            *prev_w += width;
            return;
        }
    }
    items.push(LineItem::Text {
        node_id,
        inline_elem,
        x_rel,
        width,
        font_size,
        bold,
        line_height,
        text,
        color,
        underline,
        line_through,
    });
}

#[inline]
fn emit_pending_space(
    space_info: Option<PendingSpace>,
    cur_items: &mut Vec<LineItem>,
    cur_x: &mut f32,
) {
    if let Some(sp) = space_info {
        push_or_merge_text(
            cur_items,
            sp.node_id,
            sp.inline_elem,
            *cur_x,
            sp.width,
            sp.font_size,
            sp.bold,
            sp.line_height,
            " ".to_owned(),
            sp.color,
            sp.underline,
            sp.line_through,
        );
        *cur_x += sp.width;
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_line_fragments(
    ctx: &LayoutContext,
    origin_x: f32,
    line_left: f32,
    line_avail_w: f32,
    y: &mut f32,
    cur_items: &mut Vec<LineItem>,
    cur_x: &mut f32,
    cur_h: &mut f32,
    pending_space: &mut Option<PendingSpace>,
    text_align: TextAlign,
    ellipsis: bool,
    max_used_w: &mut f32,
    fragments: &mut Vec<InlineFragment>,
) {
    let mut items = std::mem::take(cur_items);
    let mut line_w = *cur_x;
    let line_h = *cur_h;
    *cur_x = 0.0;
    *cur_h = 0.0;
    *pending_space = None;

    let avail = line_avail_w.max(1.0);
    if ellipsis && line_w > avail + 0.01 {
        truncate_line_with_ellipsis(ctx, &mut items, &mut line_w, avail);
    }
    if line_w > 0.0 {
        *max_used_w = (*max_used_w).max((line_left - origin_x) + line_w);
    }
    let align_dx = match text_align {
        TextAlign::Center => ((avail - line_w) * 0.5).max(0.0),
        TextAlign::Right => (avail - line_w).max(0.0),
        _ => 0.0,
    };

    let mut active_bg: Option<(NodeId, f32, f32)> = None;
    for item in &items {
        if let LineItem::Text {
            inline_elem: Some(eid),
            x_rel,
            width,
            ..
        } = item
        {
            let estyle = &ctx.styles[eid.0];
            let has_bg = estyle.is_focused
                || estyle.background_color.a > 0
                || estyle.border_top_width != Length::Px(0.0)
                || estyle.border_bottom_width != Length::Px(0.0);
            if has_bg {
                let x0 = line_left + align_dx + *x_rel;
                let x1 = x0 + *width;
                match active_bg {
                    Some((prev_id, start_x, _)) if prev_id == *eid => {
                        active_bg = Some((prev_id, start_x, x1));
                    }
                    Some((prev_id, start_x, end_x)) => {
                        push_inline_bg(ctx, prev_id, start_x, end_x, *y, line_h, fragments);
                        active_bg = Some((*eid, x0, x1));
                    }
                    None => active_bg = Some((*eid, x0, x1)),
                }
            } else if let Some((prev_id, start_x, end_x)) = active_bg.take() {
                push_inline_bg(ctx, prev_id, start_x, end_x, *y, line_h, fragments);
            }
        } else if let Some((prev_id, start_x, end_x)) = active_bg.take() {
            push_inline_bg(ctx, prev_id, start_x, end_x, *y, line_h, fragments);
        }
    }
    if let Some((prev_id, start_x, end_x)) = active_bg.take() {
        push_inline_bg(ctx, prev_id, start_x, end_x, *y, line_h, fragments);
    }

    for item in items {
        match item {
            LineItem::Text {
                node_id,
                x_rel,
                width,
                font_size,
                bold,
                line_height,
                text,
                color,
                underline,
                line_through,
                ..
            } => {
                let item_y = *y + ((line_h - line_height) * 0.5).max(0.0);
                fragments.push(InlineFragment::Text {
                    node_id,
                    rect: Rect::new(line_left + align_dx + x_rel, item_y, width, line_height),
                    text,
                    color,
                    font_size,
                    bold,
                    underline,
                    line_through,
                });
            }
            LineItem::Box {
                x_rel,
                height,
                mut layout_box,
                ..
            } => {
                let item_y = *y + ((line_h - height) * 0.5).max(0.0);
                layout_box.translate(line_left + align_dx + x_rel, item_y);
                fragments.push(InlineFragment::InlineBox(layout_box));
            }
        }
    }
    *y += line_h;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_inline_range(
    ctx: &LayoutContext,
    first: NodeId,
    stop_before: Option<NodeId>,
    origin_x: f32,
    origin_y: f32,
    max_width: f32,
    positioned_cb: Rect,
    text_align: TextAlign,
    white_space: WhiteSpace,
    ellipsis: bool,
    floats: &mut Option<FloatContext>,
    out_of_flow: &mut Vec<OutOfFlowChild>,
) -> (Vec<InlineFragment>, f32, f32) {
    let mut pieces = Vec::new();
    let mut oof_markers = Vec::new();
    if has_inline_oof(ctx, first, stop_before) {
        collect_inline_pieces_with_oof(
            ctx, first, stop_before, None, white_space, &mut pieces, &mut oof_markers,
        );
    } else {
        collect_inline_pieces_range(ctx, first, stop_before, None, white_space, &mut pieces);
    }
    if pieces.is_empty() && oof_markers.is_empty() {
        return (Vec::new(), 0.0, 0.0);
    }

    let allow_wrap = !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
    let full_w = max_width.max(1.0);
    let mut fragments = Vec::new();
    let mut y = origin_y;
    let mut max_used_w = 0.0_f32;
    let mut cur_items: Vec<LineItem> = Vec::new();
    let mut cur_x = 0.0_f32;
    let mut cur_h = 0.0_f32;
    let mut pending_space: Option<PendingSpace> = None;
    let mut oof_cursor = 0usize;
    let (mut line_left, mut line_avail_w) =
        current_band(floats.as_ref(), y, 1.0, origin_x, full_w);

    for (piece_idx, piece) in pieces.into_iter().enumerate() {
        if !oof_markers.is_empty() {
            let sp_w = pending_space.map(|p| p.width).unwrap_or(0.0);
            flush_inline_oof_markers(
                ctx, &oof_markers, &mut oof_cursor, piece_idx, false, origin_x, line_left, cur_x,
                cur_h, y, sp_w, !cur_items.is_empty(), out_of_flow,
            );
        }
        match piece {
            InlinePiece::Newline { line_height } => {
                cur_h = cur_h.max(line_height);
                flush_line_fragments(
                    ctx, origin_x, line_left, line_avail_w, &mut y, &mut cur_items,
                    &mut cur_x, &mut cur_h, &mut pending_space, text_align, ellipsis,
                    &mut max_used_w, &mut fragments,
                );
                (line_left, line_avail_w) =
                    current_band(floats.as_ref(), y, 1.0, origin_x, full_w);
            }
            InlinePiece::Space {
                node_id,
                inline_elem,
                width,
                font_size,
                bold,
                line_height,
                color,
                underline,
                line_through,
            } => {
                if !cur_items.is_empty() {
                    pending_space = Some(PendingSpace {
                        node_id,
                        inline_elem,
                        width,
                        font_size,
                        bold,
                        line_height,
                        color,
                        underline,
                        line_through,
                    });
                }
            }
            InlinePiece::Float {
                node_id,
                elem_index,
            } => {
                let lb = layout_float_candidate(ctx, node_id, elem_index, full_w, None, positioned_cb);
                let outer_w = (lb.rect.width + lb.margin.horizontal()).max(0.0);
                let min_y = if cur_items.is_empty() || cur_x + outer_w <= line_avail_w + 0.5 {
                    y
                } else {
                    y + cur_h.max(1.0)
                };
                let fctx = floats.get_or_insert_with(FloatContext::default);
                let (placed_lb, placed_x, _) = commit_float_box(
                    ctx, fctx, lb, full_w, min_y, origin_x, origin_x + full_w,
                );
                if ctx.styles[node_id.0].float_mode == FloatMode::Left {
                    max_used_w = max_used_w.max((placed_x + outer_w - origin_x).max(0.0));
                }
                fragments.push(InlineFragment::InlineBox(placed_lb));
                (line_left, line_avail_w) =
                    current_band(Some(fctx), y, cur_h.max(1.0), origin_x, full_w);
            }
            InlinePiece::InlineBox {
                node_id,
                elem_index,
            } => {
                let mut lb = layout_node(
                    ctx, node_id, elem_index, 0.0, 0.0, full_w, None, positioned_cb, None, None,
                    true,
                );
                let space_w = pending_space.map(|p| p.width).unwrap_or(0.0);
                let box_outer_w = lb.rect.width + lb.margin.horizontal();
                let box_outer_h = lb.rect.height + lb.margin.vertical();

                if !cur_items.is_empty() {
                    if floats.is_some() && box_outer_h > cur_h {
                        (line_left, line_avail_w) =
                            current_band(floats.as_ref(), y, box_outer_h, origin_x, full_w);
                    }
                    if allow_wrap && cur_x + space_w + box_outer_w > line_avail_w + 0.5 {
                        flush_line_fragments(
                            ctx, origin_x, line_left, line_avail_w, &mut y, &mut cur_items,
                            &mut cur_x, &mut cur_h, &mut pending_space, text_align, ellipsis,
                            &mut max_used_w, &mut fragments,
                        );
                    } else if pending_space.is_some() {
                        emit_pending_space(pending_space.take(), &mut cur_items, &mut cur_x);
                    }
                }
                if cur_items.is_empty() {
                    (line_left, line_avail_w) = advance_band_to_fit(
                        floats.as_ref(), &mut y, box_outer_w, box_outer_h, origin_x, full_w,
                    );
                }

                let dx = lb.margin.left - lb.rect.x;
                let dy = lb.margin.top - lb.rect.y;
                lb.translate(dx, dy);

                cur_items.push(LineItem::Box {
                    x_rel: cur_x,
                    height: box_outer_h,
                    layout_box: lb,
                });
                cur_x += box_outer_w;
                cur_h = cur_h.max(box_outer_h);
            }
            InlinePiece::Word {
                node_id,
                inline_elem,
                text,
                width,
                font_size,
                bold,
                line_height,
                color,
                underline,
                line_through,
            } => {
                let space_info = pending_space.take();
                let space_w = if cur_items.is_empty() {
                    0.0
                } else {
                    space_info.map(|s| s.width).unwrap_or(0.0)
                };
                if cur_items.is_empty() {
                    (line_left, line_avail_w) = advance_band_to_fit(
                        floats.as_ref(), &mut y, width, line_height, origin_x, full_w,
                    );
                } else if floats.is_some() && line_height > cur_h {
                    (line_left, line_avail_w) =
                        current_band(floats.as_ref(), y, line_height, origin_x, full_w);
                }

                if allow_wrap && cur_x + space_w + width > line_avail_w + 0.5 {
                    let narrowed = line_avail_w + 0.01 < full_w;
                    if !cur_items.is_empty()
                        && (width <= line_avail_w
                            || (narrowed && width <= full_w)
                            || cur_x + space_w >= line_avail_w - font_size)
                    {
                        flush_line_fragments(
                            ctx, origin_x, line_left, line_avail_w, &mut y, &mut cur_items,
                            &mut cur_x, &mut cur_h, &mut pending_space, text_align, ellipsis,
                            &mut max_used_w, &mut fragments,
                        );
                        (line_left, line_avail_w) = advance_band_to_fit(
                            floats.as_ref(), &mut y, width, line_height, origin_x, full_w,
                        );
                        if width <= line_avail_w + 0.5 {
                            push_or_merge_text(
                                &mut cur_items, node_id, inline_elem, 0.0, width, font_size, bold,
                                line_height, text, color, underline, line_through,
                            );
                            cur_x = width;
                            cur_h = cur_h.max(line_height);
                            continue;
                        }
                    } else if space_w > 0.0 {
                        emit_pending_space(space_info, &mut cur_items, &mut cur_x);
                    }

                    let mut chunk = String::new();
                    let mut chunk_w = 0.0_f32;
                    let fam = ctx.styles[node_id.0].font_family.as_deref();
                    for ch in text.chars() {
                        let cw = ctx.char_advance_family(ch, font_size, bold, fam);
                        if !chunk.is_empty() && cur_x + chunk_w + cw > line_avail_w + 0.5 {
                            push_or_merge_text(
                                &mut cur_items, node_id, inline_elem, cur_x, chunk_w, font_size,
                                bold, line_height, std::mem::take(&mut chunk), color, underline,
                                line_through,
                            );
                            cur_h = cur_h.max(line_height);
                            flush_line_fragments(
                                ctx, origin_x, line_left, line_avail_w, &mut y, &mut cur_items,
                                &mut cur_x, &mut cur_h, &mut pending_space, text_align, ellipsis,
                                &mut max_used_w, &mut fragments,
                            );
                            (line_left, line_avail_w) = advance_band_to_fit(
                                floats.as_ref(), &mut y, cw, line_height, origin_x, full_w,
                            );
                            chunk_w = 0.0;
                        }
                        chunk.push(ch);
                        chunk_w += cw;
                    }
                    if !chunk.is_empty() {
                        push_or_merge_text(
                            &mut cur_items, node_id, inline_elem, cur_x, chunk_w, font_size, bold,
                            line_height, chunk, color, underline, line_through,
                        );
                        cur_x += chunk_w;
                        cur_h = cur_h.max(line_height);
                    }
                    continue;
                }

                if space_w > 0.0 {
                    emit_pending_space(space_info, &mut cur_items, &mut cur_x);
                }

                push_or_merge_text(
                    &mut cur_items, node_id, inline_elem, cur_x, width, font_size, bold,
                    line_height, text, color, underline, line_through,
                );
                cur_x += width;
                cur_h = cur_h.max(line_height);
            }
        }
    }

    if !oof_markers.is_empty() {
        let sp_w = pending_space.map(|p| p.width).unwrap_or(0.0);
        flush_inline_oof_markers(
            ctx, &oof_markers, &mut oof_cursor, usize::MAX, true, origin_x, line_left, cur_x,
            cur_h, y, sp_w, !cur_items.is_empty(), out_of_flow,
        );
    }

    if !cur_items.is_empty() {
        flush_line_fragments(
            ctx, origin_x, line_left, line_avail_w, &mut y, &mut cur_items, &mut cur_x,
            &mut cur_h, &mut pending_space, text_align, ellipsis, &mut max_used_w,
            &mut fragments,
        );
    }

    (fragments, (y - origin_y).max(0.0), max_used_w)
}

fn push_inline_bg(
    ctx: &LayoutContext,
    eid: NodeId,
    start_x: f32,
    end_x: f32,
    line_y: f32,
    line_h: f32,
    fragments: &mut Vec<InlineFragment>,
) {
    let style = &ctx.styles[eid.0];
    let pad_h = resolve_len(style.padding_left, 0.0, ctx)
        .max(resolve_len(style.padding_right, 0.0, ctx))
        .min(6.0);
    let pad_v = resolve_len(style.padding_top, 0.0, ctx)
        .max(resolve_len(style.padding_bottom, 0.0, ctx))
        .min(3.0);
    let mut bw = resolve_len(style.border_top_width, 0.0, ctx)
        .max(resolve_len(style.border_left_width, 0.0, ctx));
    let mut radius = resolve_len(style.border_radius, 0.0, ctx);

    let mut bg = style.background_color;
    bg.a = ((bg.a as f32) * style.inline_opacity).round() as u8;
    let mut bc = style.border_color;
    if style.is_focused && bw < 1.5 {
        bw = 2.0;
        bc = Color::rgb(59, 130, 246);
        radius = radius.max(3.0);
    }
    bc.a = ((bc.a as f32) * style.inline_opacity).round() as u8;

    fragments.push(InlineFragment::BoxBg {
        node_id: eid,
        rect: Rect::new(
            start_x - pad_h,
            line_y - pad_v * 0.5,
            (end_x - start_x) + pad_h * 2.0,
            line_h + pad_v,
        ),
        bg_color: bg,
        border_color: bc,
        border_width: bw,
        border_radius: radius,
    });
}

fn truncate_line_with_ellipsis(
    ctx: &LayoutContext,
    items: &mut Vec<LineItem>,
    line_w: &mut f32,
    max_w: f32,
) {
    let default_meta = items.iter().find_map(|it| match *it {
        LineItem::Text {
            node_id, inline_elem, font_size, bold, line_height, color, underline, line_through, ..
        } => Some((node_id, inline_elem, font_size, bold, line_height, color, underline, line_through)),
        LineItem::Box { .. } => None,
    });

    for idx in 0..items.len() {
        let next_x = items.get(idx + 1).map(|it| match it {
            LineItem::Text { x_rel, .. } | LineItem::Box { x_rel, .. } => *x_rel,
        });
        match &mut items[idx] {
            LineItem::Text { node_id, x_rel, width, font_size, bold, text, .. } => {
                let fam = ctx.styles[node_id.0].font_family.as_deref();
                let ell_w = ctx.measure_text_family("...", *font_size, *bold, fam);
                if next_x.is_some_and(|nx| *x_rel + *width <= max_w + 0.01 && nx + ell_w <= max_w + 0.01) {
                    continue;
                }
                let base_x = *x_rel;
                let (mut fit_end, mut fit_w) = (0usize, 0.0_f32);
                for (byte_i, ch) in text.char_indices() {
                    let cw = ctx.char_advance_family(ch, *font_size, *bold, fam);
                    if base_x + fit_w + cw + ell_w > max_w + 0.01 {
                        break;
                    }
                    fit_w += cw;
                    fit_end = byte_i + ch.len_utf8();
                }
                text.truncate(fit_end);
                text.push_str("...");
                *width = fit_w + ell_w;
                *line_w = base_x + *width;
                items.truncate(idx + 1);
                return;
            }
            LineItem::Box { x_rel, layout_box, .. } => {
                let box_end = *x_rel + layout_box.rect.width;
                let (fs, b) = default_meta.map(|m| (m.2, m.3)).unwrap_or((16.0, false));
                let fam = default_meta.and_then(|m| ctx.styles[m.0 .0].font_family.as_deref());
                let ell_w = ctx.measure_text_family("...", fs, b, fam);
                if next_x.is_some() && box_end + ell_w <= max_w + 0.01 {
                    continue;
                }
                let bx = *x_rel;
                items.truncate(idx);
                if let Some((nid, el, fs, b, lh, col, ul, lt)) = default_meta {
                    if bx + ell_w <= max_w + 0.01 {
                        items.push(LineItem::Text {
                            node_id: nid, inline_elem: el, x_rel: bx, width: ell_w,
                            font_size: fs, bold: b, line_height: lh, text: "...".to_owned(),
                            color: col, underline: ul, line_through: lt,
                        });
                        *line_w = bx + ell_w;
                        return;
                    }
                }
                *line_w = bx;
                return;
            }
        }
    }
}
