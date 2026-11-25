use super::geometry::{
    compute_box_geometry, compute_relative_offset, resolve_edges, resolve_explicit_height,
    resolve_len_auto, z_info,
};
use super::{layout_node, BoxType, CullBounds, EdgeOffsets, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{BoxSizing, Display, Position};
use crate::engine::dom::{DomTree, NodeKind};
use crate::engine::Rect;

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_table_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
    positioned_cb: Rect,
    forced_border_width: Option<f32>,
    forced_border_height: Option<f32>,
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

    struct TableRowMeta {
        row_id: Option<NodeId>,
        cell_start: usize,
        cell_end: usize,
    }

    #[inline]
    fn cell_colspan(dom: &DomTree, cell_id: NodeId) -> usize {
        dom.node(cell_id)
            .as_element()
            .and_then(|el| el.attr("colspan"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, 64))
            .unwrap_or(1)
    }

    fn collect_tr_row(
        ctx: &LayoutContext,
        tr_id: NodeId,
        all_cells: &mut Vec<(NodeId, usize, usize)>,
        rows: &mut Vec<TableRowMeta>,
        num_cols: &mut usize,
    ) {
        let cell_start = all_cells.len();
        let mut col = 0usize;
        for cell in ctx.dom.children(tr_id) {
            if matches!(ctx.dom.node(cell).kind, NodeKind::Element(_))
                && ctx.styles[cell.0].display != Display::None
            {
                let span = cell_colspan(ctx.dom, cell);
                all_cells.push((cell, col, span));
                col += span;
            }
        }
        *num_cols = (*num_cols).max(col);
        rows.push(TableRowMeta {
            row_id: Some(tr_id),
            cell_start,
            cell_end: all_cells.len(),
        });
    }

    // Gather rows (`tr` inside `table` or `thead`/`tbody`/`tfoot`) into one flat cell buffer.
    let mut all_cells: Vec<(NodeId, usize, usize)> = Vec::new();
    let mut rows: Vec<TableRowMeta> = Vec::new();
    let mut num_cols = 0usize;
    for cid in ctx.dom.children(node_id) {
        let cstyle = &ctx.styles[cid.0];
        if !matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) || cstyle.display == Display::None
        {
            continue;
        }
        match cstyle.display {
            Display::TableRowGroup => {
                for rcid in ctx.dom.children(cid) {
                    if matches!(ctx.dom.node(rcid).kind, NodeKind::Element(_))
                        && ctx.styles[rcid.0].display == Display::TableRow
                    {
                        collect_tr_row(ctx, rcid, &mut all_cells, &mut rows, &mut num_cols);
                    }
                }
            }
            Display::TableRow => {
                collect_tr_row(ctx, cid, &mut all_cells, &mut rows, &mut num_cols);
            }
            Display::TableCell => {
                let span = cell_colspan(ctx.dom, cid);
                let cell_start = all_cells.len();
                all_cells.push((cid, 0, span));
                num_cols = num_cols.max(span);
                rows.push(TableRowMeta {
                    row_id: None,
                    cell_start,
                    cell_end: all_cells.len(),
                });
            }
            _ => {}
        }
    }

    let mut col_widths = vec![0.0_f32; num_cols];
    let mut explicit_col = vec![false; num_cols];

    let measure_cell_pref = |cell_id: NodeId, col_idx: usize| -> (f32, bool) {
        let cstyle = &ctx.styles[cell_id.0];
        if let Some(w) = resolve_len_auto(cstyle.width, available_cw, ctx) {
            let (_, cpad, cborder, _, _) = resolve_edges(cstyle, available_cw, ctx);
            let bw = if cstyle.box_sizing == BoxSizing::BorderBox {
                w
            } else {
                w + cpad.horizontal() + cborder.horizontal()
            };
            (bw, true)
        } else {
            let probe = layout_node(
                ctx,
                cell_id,
                col_idx + 1,
                0.0,
                0.0,
                available_cw,
                None,
                positioned_cb,
                None,
                None,
                true,
            );
            (probe.rect.width.max(24.0), false)
        }
    };

    if num_cols > 0 {
        for &(cell_id, col_idx, span) in &all_cells {
            if span == 1 && col_idx < num_cols {
                let (w, is_explicit) = measure_cell_pref(cell_id, col_idx);
                col_widths[col_idx] = col_widths[col_idx].max(w);
                if is_explicit {
                    explicit_col[col_idx] = true;
                }
            }
        }
        for &(cell_id, col_idx, span) in &all_cells {
            if span > 1 && col_idx < num_cols {
                let end_col = (col_idx + span).min(num_cols);
                let (need_w, _) = measure_cell_pref(cell_id, col_idx);
                let cur_sum: f32 = col_widths[col_idx..end_col].iter().sum();
                if need_w > cur_sum {
                    let diff = need_w - cur_sum;
                    let flex_in_span = explicit_col[col_idx..end_col]
                        .iter()
                        .filter(|&&e| !e)
                        .count();
                    if flex_in_span > 0 {
                        let add = diff / flex_in_span as f32;
                        for c in col_idx..end_col {
                            if !explicit_col[c] {
                                col_widths[c] += add;
                            }
                        }
                    } else {
                        let add = diff / (end_col - col_idx) as f32;
                        for w in &mut col_widths[col_idx..end_col] {
                            *w += add;
                        }
                    }
                }
            }
        }

        let total_pref: f32 = col_widths.iter().sum();
        if total_pref > available_cw && total_pref > 0.0 {
            let scale = available_cw / total_pref;
            for w in &mut col_widths {
                *w *= scale;
            }
        } else if (geom.explicit_cw.is_some() || forced_border_width.is_some())
            && total_pref < available_cw
        {
            let extra = available_cw - total_pref;
            let flex_cols: usize = explicit_col.iter().filter(|&&e| !e).count();
            if flex_cols > 0 {
                let add = extra / flex_cols as f32;
                for (i, w) in col_widths.iter_mut().enumerate() {
                    if !explicit_col[i] {
                        *w += add;
                    }
                }
            } else {
                let add = extra / num_cols as f32;
                for w in &mut col_widths {
                    *w += add;
                }
            }
        }
    }

    let table_cw = if geom.explicit_cw.is_some() || forced_border_width.is_some() {
        available_cw
    } else if num_cols > 0 {
        col_widths.iter().sum::<f32>().min(available_cw)
    } else {
        0.0
    };

    let mut row_boxes = Vec::with_capacity(rows.len());
    let mut row_y = geom.content_y;

    for row in &rows {
        let row_cells = &all_cells[row.cell_start..row.cell_end];
        let mut cell_boxes = Vec::with_capacity(row_cells.len());
        let mut row_h = 0.0_f32;
        let mut col_x = geom.content_x;

        for (local_idx, &(cell_id, col_idx, span)) in row_cells.iter().enumerate() {
            let end_col = (col_idx + span).min(num_cols);
            let cw: f32 = if col_idx < end_col {
                col_widths[col_idx..end_col].iter().sum()
            } else {
                0.0
            };
            let cbox = layout_node(
                ctx,
                cell_id,
                local_idx + 1,
                col_x,
                row_y,
                table_cw,
                None,
                positioned_cb,
                Some(cw),
                None,
                false,
            );
            row_h = row_h.max(cbox.rect.height);
            col_x += cw;
            cell_boxes.push(cbox);
        }

        let row_id_opt = row.row_id;

        if let Some(rid) = row_id_opt {
            if let Some(rh) = resolve_len_auto(ctx.styles[rid.0].height, 0.0, ctx) {
                row_h = row_h.max(rh);
            }
        }

        for cb in &mut cell_boxes {
            if row_h > cb.rect.height {
                let extra = row_h - cb.rect.height;
                cb.rect.height = row_h;
                cb.padding_rect.height += extra;
                cb.content_rect.height += extra;
            }
        }

        let row_rect = Rect::new(geom.content_x, row_y, table_cw, row_h);
        let (rz, rhas_z) = row_id_opt
            .map(|rid| z_info(&ctx.styles[rid.0]))
            .unwrap_or((0, false));
        row_boxes.push(LayoutBox {
            node_id: row_id_opt,
            box_type: BoxType::TableRow,
            rect: row_rect,
            padding_rect: row_rect,
            content_rect: row_rect,
            margin: EdgeOffsets::default(),
            padding: EdgeOffsets::default(),
            border: EdgeOffsets::default(),
            is_fixed: false,
            z_index: rz,
            has_z_index: rhas_z,
            max_scroll_y: 0.0,
            image_src: None,
            children: cell_boxes,
            inline_items: Vec::new(),
            cull: CullBounds::default(),
        });
        row_y += row_h;
    }

    let auto_ch = (row_y - geom.content_y).max(0.0);
    let final_ch = resolve_explicit_height(
        style,
        &geom.padding,
        &geom.border,
        forced_border_height,
        containing_height,
        auto_ch,
        ctx,
    );
    let border_w = table_cw + geom.padding.horizontal() + geom.border.horizontal();
    let border_h = final_ch + geom.padding.vertical() + geom.border.vertical();
    let (z_index, has_z_index) = z_info(style);

    let mut lb = LayoutBox {
        node_id: Some(node_id),
        box_type: BoxType::Table,
        rect: Rect::new(geom.box_x, geom.box_y, border_w, border_h),
        padding_rect: Rect::new(
            geom.box_x + geom.border.left,
            geom.box_y + geom.border.top,
            border_w - geom.border.horizontal(),
            border_h - geom.border.vertical(),
        ),
        content_rect: Rect::new(geom.content_x, geom.content_y, table_cw, final_ch),
        margin: geom.margin,
        padding: geom.padding,
        border: geom.border,
        is_fixed: style.position == Position::Fixed,
        z_index,
        has_z_index,
        max_scroll_y: 0.0,
        image_src: None,
        children: row_boxes,
        inline_items: Vec::new(),
        cull: CullBounds::default(),
    };
    super::geometry::finalize_scroll_extent(&mut lb, style);
    let (dx, dy) = compute_relative_offset(style, containing_width, border_h, ctx);
    lb.translate(dx, dy);
    lb
}

