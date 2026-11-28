use super::block::layout_out_of_flow_node;
use super::geometry::{
    clamp_border_width, compute_box_geometry, compute_relative_offset, finalize_scroll_extent,
    flex_cross_offset, is_out_of_flow, resolve_definite_content_height, resolve_edges,
    resolve_explicit_height, resolve_len, resolve_slot_len, z_info,
};
use super::{
    layout_node, BoxType, CullBounds, EdgeOffsets, InlineFragment, LayoutBox, LayoutContext,
};
use crate::engine::arena::NodeId;
use crate::engine::css::ext_parse::StyleMathSlot;
use crate::engine::css::{
    AlignItems, AlignSelf, BoxSizing, Display, FlexDirection, FlexWrap, JustifyContent, Length,
    LengthOrAuto, Position, TextDecoration,
};
use crate::engine::dom::NodeKind;
use crate::engine::Rect;

#[inline]
fn resolve_flex_len(len: Length, main_pct_base: Option<f32>, ctx: &LayoutContext) -> Option<f32> {
    match len {
        Length::Percent(p) => main_pct_base.map(|b| b * (p / 100.0)),
        Length::Calc(c) => {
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

    struct FlexItemMeta {
        node_id: NodeId,
        elem_index: usize,
        base_main: f32,
        resolved_main: f32,
        grow: f32,
        shrink: f32,
        margin_main_start: f32,
        margin_main_end: f32,
        margin_cross_start: f32,
        margin_cross_end: f32,
        auto_margins: [bool; 4], // [main_start, main_end, cross_start, cross_end]
        explicit_cross: bool,
        forced_cross_w: Option<f32>,
        probe: Option<LayoutBox>,
        laid_out: Option<LayoutBox>,
    }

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

    let mut metas: Vec<FlexItemMeta> = Vec::new();
    let mut out_of_flow: Vec<(NodeId, usize)> = Vec::new();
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
            out_of_flow.push((item_id, child_elem_idx));
            continue;
        }

        if let Some(text) = ctx.dom.node(item_id).as_text() {
            let trimmed_cow = super::text::apply_text_transform(text.trim(), ctx.styles[item_id.0].text_transform);
            let trimmed = trimmed_cow.as_ref();
            let tstyle = &ctx.styles[item_id.0];
            let w = ctx.measure_text(trimmed, tstyle.font_size, tstyle.bold).min(available_cw);
            let h = tstyle.line_height_px;
            metas.push(FlexItemMeta {
                node_id: item_id,
                elem_index: 1,
                base_main: if is_row { w } else { h },
                resolved_main: if is_row { w } else { h },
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

        let basis_opt = match istyle.flex_basis {
            LengthOrAuto::Length(l) => resolve_flex_len(l, main_pct_base, ctx).map(|raw| {
                if istyle.box_sizing == BoxSizing::BorderBox {
                    raw
                } else if is_row {
                    raw + ipadding.horizontal() + iborder.horizontal()
                } else {
                    raw + ipadding.vertical() + iborder.vertical()
                }
            }),
            LengthOrAuto::Auto => {
                let dim = if is_row { istyle.width } else { istyle.height };
                match dim {
                    LengthOrAuto::Auto => None,
                    LengthOrAuto::Length(l) => resolve_flex_len(l, main_pct_base, ctx).map(|raw| {
                        if istyle.box_sizing == BoxSizing::BorderBox {
                            raw
                        } else if is_row {
                            raw + ipadding.horizontal() + iborder.horizontal()
                        } else {
                            raw + ipadding.vertical() + iborder.vertical()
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
        let forced_cross_w = if !is_row && effective_align == AlignItems::Stretch && !explicit_cross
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

    // Partition into flex lines
    let mut lines: Vec<Vec<usize>> = Vec::new();
    if style.flex_wrap == FlexWrap::Wrap && (is_row || explicit_container_ch.is_some()) {
        let mut cur_line: Vec<usize> = Vec::new();
        let mut cur_used = 0.0_f32;
        for (idx, m) in metas.iter().enumerate() {
            let outer = m.base_main + m.margin_main_start + m.margin_main_end;
            let needed = if cur_line.is_empty() {
                outer
            } else {
                main_gap + outer
            };
            if !cur_line.is_empty() && cur_used + needed > container_main + 0.5 {
                lines.push(cur_line);
                cur_line = vec![idx];
                cur_used = outer;
            } else {
                cur_line.push(idx);
                cur_used += needed;
            }
        }
        if !cur_line.is_empty() {
            lines.push(cur_line);
        }
    } else if !metas.is_empty() {
        lines.push((0..metas.len()).collect());
    }

    let mut children_boxes: Vec<LayoutBox> = Vec::with_capacity(metas.len() + out_of_flow.len());
    let mut cross_cursor = 0.0_f32;
    let mut max_line_main = 0.0_f32;

    for line_indices in &lines {
        let gap_total = main_gap * (line_indices.len().saturating_sub(1) as f32);
        let used_base: f32 = line_indices
            .iter()
            .map(|&i| metas[i].base_main + metas[i].margin_main_start + metas[i].margin_main_end)
            .sum::<f32>()
            + gap_total;

        let can_flex_main = is_row || explicit_container_ch.is_some();
        if can_flex_main {
            let free = container_main - used_base;
            if free > 0.0 {
                let total_grow: f32 = line_indices.iter().map(|&i| metas[i].grow).sum();
                if total_grow > 0.0 {
                    for &i in line_indices {
                        metas[i].resolved_main =
                            metas[i].base_main + free * (metas[i].grow / total_grow);
                    }
                }
            } else if free < 0.0 {
                let weighted_shrink: f32 = line_indices
                    .iter()
                    .map(|&i| metas[i].shrink * metas[i].base_main.max(1.0))
                    .sum();
                if weighted_shrink > 0.0 {
                    for &i in line_indices {
                        let ratio =
                            (metas[i].shrink * metas[i].base_main.max(1.0)) / weighted_shrink;
                        let istyle = &ctx.styles[metas[i].node_id.0];
                        let min_m = if is_row {
                            resolve_slot_len(istyle, StyleMathSlot::MinWidth, istyle.min_width, available_cw, ctx)
                        } else {
                            resolve_slot_len(istyle, StyleMathSlot::MinHeight, istyle.min_height, container_main, ctx)
                        }
                        .max(0.0);
                        metas[i].resolved_main = (metas[i].base_main + free * ratio).max(min_m);
                    }
                }
            }
        }

        let mut line_cross = 0.0_f32;
        for &i in line_indices {
            if metas[i].laid_out.is_none() {
                let rm = metas[i].resolved_main;
                let unchanged = (rm - metas[i].base_main).abs() < 0.01;
                if unchanged {
                    if let Some(p) = metas[i].probe.take() {
                        metas[i].laid_out = Some(p);
                    }
                }
                if metas[i].laid_out.is_none() {
                    let lb = if is_row {
                        layout_node(
                            ctx,
                            metas[i].node_id,
                            metas[i].elem_index,
                            0.0,
                            0.0,
                            available_cw,
                            explicit_container_ch,
                            child_pos_cb,
                            Some(rm),
                            None,
                            false,
                        )
                    } else {
                        let fw = metas[i].forced_cross_w;
                        layout_node(
                            ctx,
                            metas[i].node_id,
                            metas[i].elem_index,
                            0.0,
                            0.0,
                            available_cw,
                            explicit_container_ch,
                            child_pos_cb,
                            fw,
                            Some(rm),
                            fw.is_none(),
                        )
                    };
                    metas[i].laid_out = Some(lb);
                }
            }
            let lb = metas[i].laid_out.as_ref().unwrap();
            let item_cross = if is_row { lb.rect.height } else { lb.rect.width }
                + metas[i].margin_cross_start
                + metas[i].margin_cross_end;
            line_cross = line_cross.max(item_cross);
        }

        if lines.len() == 1 {
            if is_row {
                if let Some(ch) = explicit_container_ch {
                    line_cross = line_cross.max(ch);
                }
            } else if let Some(cw) = geom.explicit_cw {
                line_cross = line_cross.max(cw);
            }
        }
        if !is_row && explicit_container_ch.is_none() {
            line_cross = line_cross.max(available_cw);
        }

        if is_row {
            for &i in line_indices {
                let istyle = &ctx.styles[metas[i].node_id.0];
                let effective_align = resolve_align_self(istyle.align_self, style.align_items);
                if effective_align == AlignItems::Stretch && !metas[i].explicit_cross {
                    let target_h =
                        (line_cross - metas[i].margin_cross_start - metas[i].margin_cross_end)
                            .max(0.0);
                    let lb = metas[i].laid_out.as_mut().unwrap();
                    if target_h > lb.rect.height {
                        let extra = target_h - lb.rect.height;
                        lb.rect.height = target_h;
                        lb.padding_rect.height += extra;
                        lb.content_rect.height += extra;
                    }
                }
            }
        }

        let resolved_used: f32 = line_indices
            .iter()
            .map(|&i| {
                let lb = metas[i].laid_out.as_ref().unwrap();
                let main_sz = if is_row { lb.rect.width } else { lb.rect.height };
                main_sz + metas[i].margin_main_start + metas[i].margin_main_end
            })
            .sum::<f32>()
            + gap_total;

        max_line_main = max_line_main.max(resolved_used);
        let mut remaining = (container_main - resolved_used).max(0.0);
        let auto_main_count: usize = line_indices
            .iter()
            .map(|&i| usize::from(metas[i].auto_margins[0]) + usize::from(metas[i].auto_margins[1]))
            .sum();
        if can_flex_main && remaining > 0.0 && auto_main_count > 0 {
            let extra = remaining / auto_main_count as f32;
            for &i in line_indices {
                if metas[i].auto_margins[0] {
                    metas[i].margin_main_start += extra;
                }
                if metas[i].auto_margins[1] {
                    metas[i].margin_main_end += extra;
                }
            }
            remaining = 0.0;
        }
        let n = line_indices.len();

        let (mut main_cursor, extra_gap) = if !can_flex_main {
            (0.0, 0.0)
        } else {
            match style.justify_content {
                JustifyContent::FlexStart => (0.0, 0.0),
                JustifyContent::Center => (remaining * 0.5, 0.0),
                JustifyContent::FlexEnd => (remaining, 0.0),
                JustifyContent::SpaceBetween => {
                    if n > 1 {
                        (0.0, remaining / (n - 1) as f32)
                    } else {
                        (0.0, 0.0)
                    }
                }
                JustifyContent::SpaceAround => {
                    let step = remaining / n as f32;
                    (step * 0.5, step)
                }
                JustifyContent::SpaceEvenly => {
                    let step = remaining / (n + 1) as f32;
                    (step, step)
                }
            }
        };

        let ordered: Vec<usize> = if is_reverse {
            line_indices.iter().copied().rev().collect()
        } else {
            line_indices.clone()
        };

        for (pos_in_line, &i) in ordered.iter().enumerate() {
            if pos_in_line > 0 {
                main_cursor += main_gap + extra_gap;
            }
            let istyle = &ctx.styles[metas[i].node_id.0];
            let effective_align = resolve_align_self(istyle.align_self, style.align_items);
            let mut lb = metas[i].laid_out.take().unwrap();
            let item_main = if is_row { lb.rect.width } else { lb.rect.height };
            let item_cross = if is_row { lb.rect.height } else { lb.rect.width };

            let cross_offset = flex_cross_offset(
                effective_align,
                line_cross,
                item_cross,
                metas[i].margin_cross_start,
                metas[i].margin_cross_end,
                metas[i].auto_margins[2],
                metas[i].auto_margins[3],
            );

            let target_x = geom.content_x
                + if is_row {
                    main_cursor + metas[i].margin_main_start
                } else {
                    cross_cursor + cross_offset
                };
            let target_y = geom.content_y
                + if is_row {
                    cross_cursor + cross_offset
                } else {
                    main_cursor + metas[i].margin_main_start
                };

            let dx = target_x - lb.rect.x;
            let dy = target_y - lb.rect.y;
            lb.translate(dx, dy);
            children_boxes.push(lb);

            main_cursor += metas[i].margin_main_start + item_main + metas[i].margin_main_end;
        }

        cross_cursor += line_cross + cross_gap;
    }

    if !lines.is_empty() {
        cross_cursor = (cross_cursor - cross_gap).max(0.0);
    }

    let final_cw = if shrink_to_fit && geom.explicit_cw.is_none() && forced_border_width.is_none()
    {
        let used_w = if is_row { max_line_main } else { cross_cursor };
        let desired_bw = used_w + geom.padding.horizontal() + geom.border.horizontal();
        let clamped_bw = clamp_border_width(
            desired_bw
                .min(containing_width - geom.margin.horizontal())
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
    let border_h = final_ch + geom.padding.vertical() + geom.border.vertical();
    let padding_rect = Rect::new(
        geom.box_x + geom.border.left,
        geom.box_y + geom.border.top,
        border_w - geom.border.horizontal(),
        border_h - geom.border.vertical(),
    );

    let oof_cb = if style.position != Position::Static {
        padding_rect
    } else {
        positioned_cb
    };
    for (oof_id, oof_idx) in out_of_flow {
        children_boxes.push(layout_out_of_flow_node(ctx, oof_id, oof_idx, oof_cb));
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

#[inline]
fn resolve_align_self(align_self: AlignSelf, align_items: AlignItems) -> AlignItems {
    match align_self {
        AlignSelf::Auto => align_items,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
    }
}
