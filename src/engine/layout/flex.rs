use std::ops::Range;

use super::flex_lines::{layout_flex_lines, partition_flex_lines, resolve_align_self, FlexItemMeta};
use super::geometry::{
    clamp_border_width, compute_box_geometry, compute_relative_offset, finalize_scroll_extent,
    is_out_of_flow, resolve_border_height, resolve_definite_content_height, resolve_edges,
    resolve_explicit_height, resolve_len, resolve_slot_len, z_info,
};
use super::positioned::{layout_out_of_flow_node, OutOfFlowChild};
use super::{
    layout_node, BoxType, CullBounds, EdgeOffsets, InlineFragment, LayoutBox, LayoutContext,
};
use crate::engine::arena::NodeId;
use crate::engine::css::ext_parse::StyleMathSlot;
use crate::engine::css::{
    AlignItems, BoxSizing, CalcLength, Display, FlexDirection, FlexWrap, Length, LengthOrAuto,
    Position, TextDecoration,
};
use crate::engine::dom::NodeKind;
use crate::engine::Rect;

#[inline]
fn resolve_flex_len(len: Length, main_pct_base: Option<f32>, ctx: &LayoutContext) -> Option<f32> {
    match len {
        Length::Percent(p) => main_pct_base.map(|b| b * (p / 100.0)),
        Length::Calc(id) => {
            let c = CalcLength::get(id);
            if c.percent != 0.0 {
                main_pct_base.map(|b| c.eval(b, ctx.viewport_width, ctx.viewport_height))
            } else {
                Some(c.eval(0.0, ctx.viewport_width, ctx.viewport_height))
            }
        }
        _ => Some(resolve_len(len, 0.0, ctx)),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_flex_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
    positioned_cb: Rect,
    forced_border_width: Option<f32>,
    forced_border_height: Option<f32>,
    shrink_to_fit: bool,
) -> LayoutBox {
    let style = &ctx.styles[node_id.0];
    let geom = compute_box_geometry(
        style,
        origin_x,
        origin_y,
        containing_width,
        forced_border_width,
        ctx,
    );
    let available_cw = geom.available_cw;

    let is_row = matches!(
        style.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let is_reverse = matches!(
        style.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    );

    let col_gap = resolve_slot_len(style, StyleMathSlot::ColumnGap, style.column_gap, available_cw, ctx).max(0.0);
    let row_gap = resolve_slot_len(style, StyleMathSlot::RowGap, style.row_gap, available_cw, ctx).max(0.0);
    let main_gap = if is_row { col_gap } else { row_gap };
    let cross_gap = if is_row { row_gap } else { col_gap };

    let explicit_container_ch = resolve_definite_content_height(
        style,
        &geom.padding,
        &geom.border,
        forced_border_height,
        containing_height,
        ctx,
    );

    let container_main = if is_row {
        available_cw
    } else {
        explicit_container_ch.unwrap_or(0.0)
    };
    let main_pct_base = if is_row {
        Some(available_cw)
    } else {
        explicit_container_ch
    };

    let child_pos_cb = if style.position != Position::Static {
        Rect::new(
            geom.box_x + geom.border.left,
            geom.box_y + geom.border.top,
            available_cw + geom.padding.horizontal(),
            explicit_container_ch
                .map(|h| h + geom.padding.vertical())
                .unwrap_or(positioned_cb.height),
        )
    } else {
        positioned_cb
    };

    let container_shrink_auto_w =
        shrink_to_fit && geom.explicit_cw.is_none() && forced_border_width.is_none();
    let mut metas: Vec<FlexItemMeta> = Vec::with_capacity(4);
    let mut out_of_flow: Vec<(NodeId, usize, usize)> = Vec::new();
    let mut child_elem_idx = 0usize;
    for item_id in ctx.dom.children(node_id) {
        match &ctx.dom.node(item_id).kind {
            NodeKind::Comment(_) => continue,
            NodeKind::Text(t) if t.trim().is_empty() => continue,
            NodeKind::Element(_) if ctx.styles[item_id.0].display == Display::None => continue,
            _ => {}
        }

        if matches!(ctx.dom.node(item_id).kind, NodeKind::Element(_))
            && is_out_of_flow(&ctx.styles[item_id.0])
        {
            child_elem_idx += 1;
            out_of_flow.push((item_id, child_elem_idx, metas.len()));
            continue;
        }

        if let Some(text) = ctx.dom.node(item_id).as_text() {
            let trimmed_cow = super::text::apply_text_transform(text.trim(), ctx.styles[item_id.0].text_transform);
            let trimmed = trimmed_cow.as_ref();
            let tstyle = &ctx.styles[item_id.0];
            let raw_w = ctx.measure_text_family(
                trimmed,
                tstyle.font_size,
                tstyle.bold,
                tstyle.font_family.as_deref(),
            );
            let w = (if raw_w > 0.0 { raw_w + 0.5 } else { 0.0 }).min(available_cw);
            let h = tstyle.line_height_px;
            metas.push(FlexItemMeta {
                node_id: item_id,
                elem_index: 1,
                base_main: if is_row { w } else { h },
                resolved_main: if is_row { w } else { h },
                pad_border_main: 0.0,
                grow: 0.0,
                shrink: 1.0,
                margin_main_start: 0.0,
                margin_main_end: 0.0,
                margin_cross_start: 0.0,
                margin_cross_end: 0.0,
                auto_margins: [false; 4],
                explicit_cross: false,
                forced_cross_w: None,
                probe: None,
                laid_out: Some(LayoutBox {
                    node_id: Some(item_id),
                    box_type: BoxType::Block,
                    rect: Rect::new(0.0, 0.0, w, h),
                    padding_rect: Rect::new(0.0, 0.0, w, h),
                    content_rect: Rect::new(0.0, 0.0, w, h),
                    margin: EdgeOffsets::default(),
                    padding: EdgeOffsets::default(),
                    border: EdgeOffsets::default(),
                    is_fixed: false,
                    z_index: 0,
                    has_z_index: false,
                    max_scroll_y: 0.0,
                    image_src: None,
                    children: Vec::new(),
                    cull: CullBounds::default(),
                    inline_items: vec![InlineFragment::Text {
                        node_id: item_id,
                        rect: Rect::new(0.0, 0.0, w, h),
                        text: trimmed.to_owned(),
                        color: tstyle.color,
                        font_size: tstyle.font_size,
                        bold: tstyle.bold,
                        underline: tstyle.text_decoration == TextDecoration::Underline,
                        line_through: tstyle.text_decoration == TextDecoration::LineThrough,
                    }],
                }),
            });
            continue;
        }

        child_elem_idx += 1;
        let istyle = &ctx.styles[item_id.0];
        let (imargin, ipadding, iborder, ml_auto, mr_auto) = resolve_edges(istyle, available_cw, ctx);
        let mt_auto = matches!(istyle.margin_top, LengthOrAuto::Auto);
        let mb_auto = matches!(istyle.margin_bottom, LengthOrAuto::Auto);
        let (mm_s, mm_e, mc_s, mc_e, auto_margins) = if is_row {
            (imargin.left, imargin.right, imargin.top, imargin.bottom, [ml_auto, mr_auto, mt_auto, mb_auto])
        } else {
            (imargin.top, imargin.bottom, imargin.left, imargin.right, [mt_auto, mb_auto, ml_auto, mr_auto])
        };

        let pad_border_main = if is_row {
            ipadding.horizontal() + iborder.horizontal()
        } else {
            ipadding.vertical() + iborder.vertical()
        };
        let basis_opt = match istyle.flex_basis {
            LengthOrAuto::Length(l) => resolve_flex_len(l, main_pct_base, ctx).map(|raw| {
                if istyle.box_sizing == BoxSizing::BorderBox {
                    raw
                } else {
                    raw + pad_border_main
                }
            }),
            LengthOrAuto::Auto => {
                let dim = if is_row { istyle.width } else { istyle.height };
                match dim {
                    LengthOrAuto::Auto => None,
                    LengthOrAuto::Length(l) => resolve_flex_len(l, main_pct_base, ctx).map(|raw| {
                        if istyle.box_sizing == BoxSizing::BorderBox {
                            raw
                        } else {
                            raw + pad_border_main
                        }
                    }),
                }
            }
        };

        let explicit_cross = if is_row {
            !matches!(istyle.height, LengthOrAuto::Auto)
        } else {
            !matches!(istyle.width, LengthOrAuto::Auto)
        };
        let effective_align = resolve_align_self(istyle.align_self, style.align_items);
        let forced_cross_w = if !is_row
            && effective_align == AlignItems::Stretch
            && !explicit_cross
            && !container_shrink_auto_w
        {
            Some((available_cw - mc_s - mc_e).max(0.0))
        } else {
            None
        };

        let (base_main, probe) = if let Some(b) = basis_opt {
            (b.max(0.0), None)
        } else if is_row {
            let p = layout_node(
                ctx,
                item_id,
                child_elem_idx,
                0.0,
                0.0,
                available_cw,
                explicit_container_ch,
                child_pos_cb,
                None,
                None,
                true,
            );
            let w = p.rect.width;
            (w, Some(p))
        } else {
            let p = layout_node(
                ctx,
                item_id,
                child_elem_idx,
                0.0,
                0.0,
                available_cw,
                explicit_container_ch,
                child_pos_cb,
                forced_cross_w,
                None,
                forced_cross_w.is_none(),
            );
            let h = p.rect.height;
            (h, Some(p))
        };

        metas.push(FlexItemMeta {
            node_id: item_id,
            elem_index: child_elem_idx,
            base_main,
            resolved_main: base_main,
            pad_border_main,
            grow: istyle.flex_grow,
            shrink: istyle.flex_shrink,
            margin_main_start: mm_s,
            margin_main_end: mm_e,
            margin_cross_start: mc_s,
            margin_cross_end: mc_e,
            auto_margins,
            explicit_cross,
            forced_cross_w,
            probe,
            laid_out: None,
        });
    }

    let single_range: Range<usize>;
    let wrap_lines: Vec<Range<usize>>;
    let lines: &[Range<usize>] = if metas.is_empty() {
        &[]
    } else if !(style.flex_wrap == FlexWrap::Wrap && (is_row || explicit_container_ch.is_some())) {
        single_range = 0..metas.len();
        std::slice::from_ref(&single_range)
    } else {
        wrap_lines = partition_flex_lines(
            &metas,
            style.flex_wrap,
            is_row,
            explicit_container_ch,
            container_main,
            main_gap,
        );
        &wrap_lines
    };

    let mut children_boxes: Vec<LayoutBox> = Vec::with_capacity(metas.len() + out_of_flow.len());
    let (cross_cursor, max_line_main) = layout_flex_lines(
        ctx,
        &mut metas,
        lines,
        is_row,
        is_reverse,
        container_shrink_auto_w,
        available_cw,
        explicit_container_ch,
        geom.explicit_cw,
        container_main,
        main_gap,
        cross_gap,
        style.justify_content,
        style.align_items,
        geom.content_x,
        geom.content_y,
        child_pos_cb,
        &mut children_boxes,
    );

    let final_cw = if container_shrink_auto_w {
        let used_w = if is_row { max_line_main } else { cross_cursor };
        let desired_cw = if used_w > 0.0 { used_w + 0.5 } else { 0.0 };
        let desired_bw = desired_cw + geom.padding.horizontal() + geom.border.horizontal();
        let clamped_bw = clamp_border_width(
            desired_bw
                .min((containing_width - geom.margin.horizontal()).max(0.0))
                .max(0.0),
            style,
            containing_width,
            &geom.padding,
            &geom.border,
            ctx,
        );
        (clamped_bw - geom.padding.horizontal() - geom.border.horizontal()).max(0.0)
    } else {
        available_cw
    };

    let auto_ch = if is_row { cross_cursor } else { max_line_main };
    let final_ch = resolve_explicit_height(
        style,
        &geom.padding,
        &geom.border,
        forced_border_height,
        containing_height,
        auto_ch,
        ctx,
    );

    let border_w = final_cw + geom.padding.horizontal() + geom.border.horizontal();
    let border_h = resolve_border_height(
        style,
        &geom.padding,
        &geom.border,
        containing_height,
        final_ch,
        ctx,
    );
    let padding_rect = Rect::new(
        geom.box_x + geom.border.left,
        geom.box_y + geom.border.top,
        (border_w - geom.border.horizontal()).max(0.0),
        (border_h - geom.border.vertical()).max(0.0),
    );

    let oof_cb = if style.position != Position::Static {
        padding_rect
    } else {
        positioned_cb
    };
    let flow_len = children_boxes.len();
    for (oof_id, oof_idx, before_idx) in out_of_flow {
        let (static_x, static_y) = if before_idx == 0 || flow_len == 0 {
            (geom.content_x, geom.content_y)
        } else {
            let prev_idx = if is_reverse {
                flow_len.saturating_sub(before_idx).min(flow_len - 1)
            } else {
                before_idx.saturating_sub(1).min(flow_len - 1)
            };
            let prev = &children_boxes[prev_idx];
            if is_row {
                (prev.rect.x + prev.rect.width + prev.margin.right + main_gap, prev.rect.y)
            } else {
                (geom.content_x, prev.rect.y + prev.rect.height + prev.margin.bottom + main_gap)
            }
        };
        children_boxes.push(layout_out_of_flow_node(
            ctx,
            OutOfFlowChild {
                node_id: oof_id,
                elem_index: oof_idx,
                static_x,
                static_y,
            },
            oof_cb,
        ));
    }

    let (z_index, has_z_index) = z_info(style);
    let mut lb = LayoutBox {
        node_id: Some(node_id),
        box_type: BoxType::Flex,
        rect: Rect::new(geom.box_x, geom.box_y, border_w, border_h),
        padding_rect,
        content_rect: Rect::new(geom.content_x, geom.content_y, final_cw, final_ch),
        margin: geom.margin,
        padding: geom.padding,
        border: geom.border,
        is_fixed: style.position == Position::Fixed,
        z_index,
        has_z_index,
        max_scroll_y: 0.0,
        image_src: None,
        children: children_boxes,
        inline_items: Vec::new(),
        cull: CullBounds::default(),
    };

    finalize_scroll_extent(&mut lb, style);
    let (dx, dy) = compute_relative_offset(style, containing_width, border_h, ctx);
    lb.translate(dx, dy);
    lb
}
