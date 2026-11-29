use super::geometry::{is_out_of_flow, resolve_edges, resolve_slot_len_auto};
use super::text::{collect_inline_pieces_range, InlinePiece};
use super::{layout_node, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::ext_parse::StyleMathSlot;
use crate::engine::css::{Display, FloatMode, LengthOrAuto, Position, WhiteSpace};
use crate::engine::dom::NodeKind;
use crate::engine::Rect;

#[derive(Clone, Copy)]
pub(super) struct OutOfFlowChild {
    pub(super) node_id: NodeId,
    pub(super) elem_index: usize,
    pub(super) static_x: f32,
    pub(super) static_y: f32,
}

/// Lays out a `position: absolute | fixed` node against `cb` while preserving its recorded
/// static flow position `(static_x, static_y)` whenever both axes' insets are `auto`.
pub(super) fn layout_out_of_flow_node(
    ctx: &LayoutContext,
    child: OutOfFlowChild,
    cb: Rect,
) -> LayoutBox {
    let style = &ctx.styles[child.node_id.0];
    let is_fixed = style.position == Position::Fixed;
    let effective_cb = if is_fixed {
        Rect::new(0.0, 0.0, ctx.viewport_width, ctx.viewport_height)
    } else {
        cb
    };

    let (margin, _, _, ml_auto, mr_auto) = resolve_edges(style, effective_cb.width, ctx);
    let mt_auto = matches!(style.margin_top, LengthOrAuto::Auto)
        && !style.has_math_slot(StyleMathSlot::MarginTop);
    let mb_auto = matches!(style.margin_bottom, LengthOrAuto::Auto)
        && !style.has_math_slot(StyleMathSlot::MarginBottom);

    let left_opt = resolve_slot_len_auto(style, StyleMathSlot::Left, style.left, effective_cb.width, ctx);
    let right_opt = resolve_slot_len_auto(style, StyleMathSlot::Right, style.right, effective_cb.width, ctx);
    let top_opt = resolve_slot_len_auto(style, StyleMathSlot::Top, style.top, effective_cb.height, ctx);
    let bottom_opt = resolve_slot_len_auto(style, StyleMathSlot::Bottom, style.bottom, effective_cb.height, ctx);

    let width_auto =
        matches!(style.width, LengthOrAuto::Auto) && !style.has_math_slot(StyleMathSlot::Width);
    let height_auto =
        matches!(style.height, LengthOrAuto::Auto) && !style.has_math_slot(StyleMathSlot::Height);

    let forced_w = if width_auto {
        if let (Some(l), Some(r)) = (left_opt, right_opt) {
            Some((effective_cb.width - l - r - margin.horizontal()).max(0.0))
        } else {
            None
        }
    } else {
        None
    };

    let forced_h = if height_auto {
        if let (Some(t), Some(b)) = (top_opt, bottom_opt) {
            Some((effective_cb.height - t - b - margin.vertical()).max(0.0))
        } else {
            None
        }
    } else {
        None
    };

    let shrink = width_auto && forced_w.is_none();
    let mut lb = layout_node(
        ctx,
        child.node_id,
        child.elem_index,
        0.0,
        0.0,
        effective_cb.width,
        Some(effective_cb.height),
        effective_cb,
        forced_w,
        forced_h,
        shrink,
    );

    let target_x = match (left_opt, right_opt) {
        (Some(l), Some(r)) if ml_auto || mr_auto => {
            let free = (effective_cb.width - l - r - lb.rect.width).max(0.0);
            if ml_auto && mr_auto {
                effective_cb.x + l + free * 0.5
            } else if ml_auto {
                effective_cb.x + effective_cb.width - r - margin.right - lb.rect.width
            } else {
                effective_cb.x + l + margin.left
            }
        }
        (Some(l), _) => effective_cb.x + l + margin.left,
        (None, Some(r)) => effective_cb.x + effective_cb.width - r - margin.right - lb.rect.width,
        (None, None) => child.static_x + margin.left,
    };

    let target_y = match (top_opt, bottom_opt) {
        (Some(t), Some(b)) if mt_auto || mb_auto => {
            let free = (effective_cb.height - t - b - lb.rect.height).max(0.0);
            if mt_auto && mb_auto {
                effective_cb.y + t + free * 0.5
            } else if mt_auto {
                effective_cb.y + effective_cb.height - b - margin.bottom - lb.rect.height
            } else {
                effective_cb.y + t + margin.top
            }
        }
        (Some(t), _) => effective_cb.y + t + margin.top,
        (None, Some(b)) => effective_cb.y + effective_cb.height - b - margin.bottom - lb.rect.height,
        (None, None) => child.static_y + margin.top,
    };

    let dx = target_x - lb.rect.x;
    let dy = target_y - lb.rect.y;
    lb.translate(dx, dy);
    lb.is_fixed = is_fixed;
    lb
}

/// Fast check for whether an inline sibling range (including nested inline elements) contains
/// any `position: absolute | fixed` element. Avoids extra work on the common no-OOF fast path.
pub(super) fn has_inline_oof(
    ctx: &LayoutContext,
    first: NodeId,
    stop_before: Option<NodeId>,
) -> bool {
    let mut cur = Some(first);
    while let Some(id) = cur {
        if Some(id) == stop_before {
            break;
        }
        if let NodeKind::Element(el) = &ctx.dom.node(id).kind {
            let st = &ctx.styles[id.0];
            if st.display != Display::None {
                if is_out_of_flow(st) {
                    return true;
                }
                if !is_atomic_inline(el.tag.as_str(), st) {
                    if let Some(fc) = ctx.dom.node(id).first_child {
                        if has_inline_oof(ctx, fc, None) {
                            return true;
                        }
                    }
                }
            }
        }
        cur = ctx.dom.node(id).next_sibling;
    }
    false
}

/// Collects inline pieces alongside `(piece_index, oof_node_id, elem_index)` markers so
/// `inline.rs` can record each out-of-flow child's exact inline static position.
pub(super) fn collect_inline_pieces_with_oof(
    ctx: &LayoutContext,
    first: NodeId,
    stop_before: Option<NodeId>,
    active_inline: Option<NodeId>,
    inherited_ws: WhiteSpace,
    pieces: &mut Vec<InlinePiece>,
    oof_markers: &mut Vec<(usize, NodeId, usize)>,
) {
    let mut cur = Some(first);
    let mut elem_idx = 0usize;
    while let Some(id) = cur {
        if Some(id) == stop_before {
            break;
        }
        let next = ctx.dom.node(id).next_sibling;
        match &ctx.dom.node(id).kind {
            NodeKind::Element(el) => {
                let st = &ctx.styles[id.0];
                if st.display == Display::None {
                    cur = next;
                    continue;
                }
                elem_idx += 1;
                if is_out_of_flow(st) {
                    oof_markers.push((pieces.len(), id, elem_idx));
                } else if !is_atomic_inline(el.tag.as_str(), st) {
                    if let Some(fc) = ctx.dom.node(id).first_child {
                        if has_inline_oof(ctx, fc, None) {
                            collect_inline_pieces_with_oof(
                                ctx,
                                fc,
                                None,
                                Some(id),
                                st.white_space,
                                pieces,
                                oof_markers,
                            );
                        } else {
                            collect_inline_pieces_range(
                                ctx,
                                id,
                                next,
                                active_inline,
                                inherited_ws,
                                pieces,
                            );
                        }
                    }
                } else {
                    collect_inline_pieces_range(ctx, id, next, active_inline, inherited_ws, pieces);
                }
            }
            NodeKind::Text(_) => {
                collect_inline_pieces_range(ctx, id, next, active_inline, inherited_ws, pieces);
            }
            NodeKind::Comment(_) | NodeKind::Document => {}
        }
        cur = next;
    }
}

#[inline]
fn is_atomic_inline(tag: &str, st: &crate::engine::style::ComputedStyle) -> bool {
    tag == "br"
        || st.float_mode != FloatMode::None
        || matches!(
            st.display,
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        )
        || matches!(tag, "img" | "input" | "textarea" | "select" | "svg")
}

/// Records all out-of-flow children occurring at `piece_idx` (or at the end when `drain_all` is
/// true) using the current inline line cursor as their static flow position.
#[allow(clippy::too_many_arguments)]
pub(super) fn flush_inline_oof_markers(
    ctx: &LayoutContext,
    markers: &[(usize, NodeId, usize)],
    cursor: &mut usize,
    piece_idx: usize,
    drain_all: bool,
    origin_x: f32,
    line_left: f32,
    cur_x: f32,
    cur_h: f32,
    y: f32,
    pending_space_w: f32,
    has_line_items: bool,
    out_of_flow: &mut Vec<OutOfFlowChild>,
) {
    while *cursor < markers.len() && (drain_all || markers[*cursor].0 == piece_idx) {
        let (_, node_id, elem_index) = markers[*cursor];
        let st = &ctx.styles[node_id.0];
        let is_block = matches!(
            st.display,
            Display::Block | Display::Flex | Display::Grid | Display::Table
        );
        let (static_x, static_y) = if is_block {
            if has_line_items {
                (origin_x, y + cur_h)
            } else {
                (line_left, y)
            }
        } else {
            (line_left + cur_x + pending_space_w, y)
        };
        out_of_flow.push(OutOfFlowChild {
            node_id,
            elem_index,
            static_x,
            static_y,
        });
        *cursor += 1;
    }
}
