use super::block::layout_out_of_flow_node;
use super::geometry::{
    compute_box_geometry, compute_relative_offset, finalize_scroll_extent, is_out_of_flow,
    resolve_definite_content_height, resolve_explicit_height, resolve_len, z_info,
};
use super::{layout_node, BoxType, CullBounds, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{
    AlignItems, AlignSelf, Display, GridAutoRepeat, GridPlacement, GridTrack, GridTrackBound,
    LengthOrAuto, Position,
};
use crate::engine::dom::NodeKind;
use crate::engine::Rect;

const MAX_GRID_COLS: usize = 64;
const MAX_GRID_ROWS: usize = 65_536;

#[derive(Clone, Copy)]
struct GridItemPlacement {
    node_id: NodeId,
    elem_index: usize,
    col_start: usize,
    col_span: usize,
    row_start: usize,
    row_span: usize,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_grid_node(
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
    let geom = compute_box_geometry(style, origin_x, origin_y, containing_width, forced_border_width, ctx);
    let available_cw = geom.available_cw;
    let definite_ch = resolve_definite_content_height(
        style, &geom.padding, &geom.border, forced_border_height, containing_height, ctx,
    );
    let col_gap = resolve_len(style.column_gap, available_cw, ctx).max(0.0);
    let row_gap = resolve_len(style.row_gap, definite_ch.unwrap_or(available_cw), ctx).max(0.0);

    let (mut flow_items, mut out_of_flow) = (Vec::new(), Vec::new());
    let mut child_elem_idx = 0usize;
    let mut cur = ctx.dom.node(node_id).first_child;
    while let Some(cid) = cur {
        if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) {
            let cstyle = &ctx.styles[cid.0];
            if cstyle.display != Display::None {
                child_elem_idx += 1;
                if is_out_of_flow(cstyle) {
                    out_of_flow.push((cid, child_elem_idx));
                } else {
                    flow_items.push((cid, child_elem_idx));
                }
            }
        }
        cur = ctx.dom.node(cid).next_sibling;
    }

    let (mut col_tracks, auto_fit) =
        expand_col_tracks(style.grid_template_columns.as_deref(), available_cw, col_gap, ctx);
    let initial_cols = col_tracks.len().max(1);
    let placements = place_grid_items(ctx, &flow_items, initial_cols);
    let used_cols = placements.iter().map(|p| p.col_start + p.col_span).max();
    let num_cols = if auto_fit {
        used_cols
            .unwrap_or(1)
            .clamp(1, col_tracks.len().clamp(1, MAX_GRID_COLS))
    } else {
        used_cols.unwrap_or(initial_cols).clamp(1, MAX_GRID_COLS)
    };
    while col_tracks.len() < num_cols {
        col_tracks.push(GridTrack::Auto);
    }

    let mut col_widths = resolve_track_sizes(&col_tracks[..num_cols], available_cw, col_gap, ctx, |c| {
        measure_col_auto_width(ctx, &placements, c, available_cw)
    });
    if shrink_to_fit && geom.explicit_cw.is_none() && forced_border_width.is_none() {
        for (c, tr) in col_tracks[..num_cols].iter().enumerate() {
            if matches!(tr, GridTrack::Auto) {
                col_widths[c] = col_widths[c].max(measure_col_auto_width(ctx, &placements, c, available_cw));
            }
        }
    }

    let num_rows = placements.iter().map(|p| p.row_start + p.row_span).max().unwrap_or(0).min(MAX_GRID_ROWS);
    let mut col_x = vec![geom.content_x; num_cols];
    for c in 1..num_cols {
        col_x[c] = col_x[c - 1] + col_widths[c - 1] + col_gap;
    }

    let mut row_tracks = expand_row_tracks(style.grid_template_rows.as_deref(), num_rows);
    while row_tracks.len() < num_rows {
        row_tracks.push(GridTrack::Auto);
    }

    let child_pos_cb = Rect::new(
        geom.box_x + geom.border.left,
        geom.box_y + geom.border.top,
        available_cw + geom.padding.horizontal(),
        definite_ch.map(|h| h + geom.padding.vertical()).unwrap_or(0.0),
    );
    let mut first_pass = Vec::with_capacity(placements.len());
    let mut row_auto_h = vec![0.0_f32; num_rows];
    for p in &placements {
        let span_w = span_extent(&col_widths, p.col_start, p.col_span, col_gap);
        let lb = layout_node(
            ctx, p.node_id, p.elem_index, col_x[p.col_start], geom.content_y,
            span_w, definite_ch, child_pos_cb, None, None, false,
        );
        let total_h = lb.rect.height + lb.margin.vertical();
        if p.row_span == 1 && p.row_start < num_rows {
            row_auto_h[p.row_start] = row_auto_h[p.row_start].max(total_h);
        }
        first_pass.push(lb);
    }

    // Account for multi-row items exceeding single-row tracks.
    for (idx, p) in placements.iter().enumerate() {
        if p.row_span > 1 && p.row_start < num_rows {
            let r_end = (p.row_start + p.row_span).min(num_rows);
            let cur_h = span_extent(&row_auto_h, p.row_start, r_end - p.row_start, row_gap);
            let need = first_pass[idx].rect.height + first_pass[idx].margin.vertical();
            if need > cur_h {
                let extra = (need - cur_h) / (r_end - p.row_start) as f32;
                for rh in &mut row_auto_h[p.row_start..r_end] {
                    *rh += extra;
                }
            }
        }
    }

    let row_heights = if num_rows == 0 {
        Vec::new()
    } else {
        let base_h = definite_ch.unwrap_or_else(|| {
            row_auto_h.iter().sum::<f32>() + row_gap * num_rows.saturating_sub(1) as f32
        });
        resolve_track_sizes(&row_tracks[..num_rows], base_h, row_gap, ctx, |r| row_auto_h[r])
    };

    let mut row_y = vec![geom.content_y; num_rows];
    for r in 1..num_rows {
        row_y[r] = row_y[r - 1] + row_heights[r - 1] + row_gap;
    }

    let mut children_boxes = Vec::with_capacity(placements.len() + out_of_flow.len());
    for (lb, p) in first_pass.into_iter().zip(placements.iter()) {
        let span_w = span_extent(&col_widths, p.col_start, p.col_span, col_gap);
        let item_x = col_x[p.col_start];
        let item_y = if p.row_start < num_rows {
            row_y[p.row_start]
        } else {
            geom.content_y
        };
        let lb_h = lb.rect.height;
        let margin_v = lb.margin.vertical();
        let cur_total_h = lb_h + margin_v;
        let span_h = if p.row_start < num_rows {
            span_extent(
                &row_heights,
                p.row_start,
                p.row_span.min(num_rows - p.row_start),
                row_gap,
            )
        } else {
            cur_total_h
        };

        let istyle = &ctx.styles[p.node_id.0];
        let align = match istyle.align_self {
            AlignSelf::Auto => style.align_items,
            AlignSelf::Stretch => AlignItems::Stretch,
            AlignSelf::FlexStart => AlignItems::FlexStart,
            AlignSelf::Center => AlignItems::Center,
            AlignSelf::FlexEnd => AlignItems::FlexEnd,
        };
        let item_box = if align == AlignItems::Stretch
            && matches!(istyle.height, LengthOrAuto::Auto)
            && span_h > cur_total_h + 0.5
        {
            let forced_bh = (span_h - margin_v).max(0.0);
            layout_node(
                ctx,
                p.node_id,
                p.elem_index,
                item_x,
                item_y,
                span_w,
                Some(span_h),
                child_pos_cb,
                None,
                Some(forced_bh),
                false,
            )
        } else {
            let mut b = lb;
            let extra_y = match align {
                AlignItems::Center => ((span_h - cur_total_h) * 0.5).max(0.0),
                AlignItems::FlexEnd => (span_h - cur_total_h).max(0.0),
                _ => 0.0,
            };
            b.translate(0.0, item_y - geom.content_y + extra_y);
            b
        };
        children_boxes.push(item_box);
    }

    let final_cw = if shrink_to_fit && geom.explicit_cw.is_none() && forced_border_width.is_none() {
        let used_w = col_widths.iter().sum::<f32>() + col_gap * num_cols.saturating_sub(1) as f32;
        used_w.min(available_cw).max(0.0)
    } else {
        available_cw
    };
    let auto_ch = if num_rows == 0 {
        0.0
    } else {
        row_heights.iter().sum::<f32>() + row_gap * num_rows.saturating_sub(1) as f32
    };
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
        box_type: BoxType::Grid,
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
fn span_extent(sizes: &[f32], start: usize, span: usize, gap: f32) -> f32 {
    if start >= sizes.len() || span == 0 {
        return 0.0;
    }
    let end = (start + span).min(sizes.len());
    let sum: f32 = sizes[start..end].iter().sum();
    let gaps = (end - start).saturating_sub(1) as f32 * gap;
    (sum + gaps).max(0.0)
}

fn expand_col_tracks(
    tpl: Option<&crate::engine::css::GridTemplate>,
    available_cw: f32,
    col_gap: f32,
    ctx: &LayoutContext,
) -> (Vec<GridTrack>, bool) {
    let Some(t) = tpl else {
        return (vec![GridTrack::Fr(1.0)], false);
    };
    let mut out = t.tracks.clone();
    let mut is_auto_fit = false;
    if let Some(ar) = &t.auto_repeat {
        let (pattern, fit) = match ar {
            GridAutoRepeat::None => return (out, false),
            GridAutoRepeat::AutoFill(v) => (v.as_slice(), false),
            GridAutoRepeat::AutoFit(v) => (v.as_slice(), true),
        };
        is_auto_fit = fit;
        if !pattern.is_empty() {
            let unit_w: f32 = pattern
                .iter()
                .map(|tr| track_min_hint(*tr, available_cw, ctx).max(20.0))
                .sum::<f32>()
                + col_gap * pattern.len().saturating_sub(1) as f32;
            let stride = (unit_w + col_gap).max(20.0);
            let reps = (((available_cw + col_gap) / stride).floor() as usize)
                .max(1)
                .min(MAX_GRID_COLS / pattern.len().max(1));
            for _ in 0..reps {
                if out.len() + pattern.len() > MAX_GRID_COLS {
                    break;
                }
                out.extend_from_slice(pattern);
            }
        }
    }
    if out.is_empty() {
        out.push(GridTrack::Fr(1.0));
    }
    (out, is_auto_fit)
}

fn expand_row_tracks(tpl: Option<&crate::engine::css::GridTemplate>, count: usize) -> Vec<GridTrack> {
    let mut out = tpl.map(|t| t.tracks.clone()).unwrap_or_default();
    if out.len() > count.max(1) && out.len() > MAX_GRID_ROWS {
        out.truncate(MAX_GRID_ROWS);
    }
    out
}

fn track_min_hint(tr: GridTrack, pct_base: f32, ctx: &LayoutContext) -> f32 {
    match tr {
        GridTrack::Length(l) => resolve_len(l, pct_base, ctx).max(0.0),
        GridTrack::MinMax(min_b, _) => bound_px(min_b, pct_base, ctx, 40.0),
        GridTrack::Fr(_) | GridTrack::Auto => 80.0,
    }
}

fn bound_px(b: GridTrackBound, pct_base: f32, ctx: &LayoutContext, auto_fallback: f32) -> f32 {
    match b {
        GridTrackBound::Length(l) => resolve_len(l, pct_base, ctx).max(0.0),
        GridTrackBound::MinContent | GridTrackBound::MaxContent | GridTrackBound::Auto => {
            auto_fallback
        }
        GridTrackBound::Fr(_) => auto_fallback,
    }
}

fn resolve_track_sizes(
    tracks: &[GridTrack],
    total_space: f32,
    gap: f32,
    ctx: &LayoutContext,
    mut auto_size_fn: impl FnMut(usize) -> f32,
) -> Vec<f32> {
    let n = tracks.len();
    if n == 0 {
        return Vec::new();
    }
    let mut sizes = vec![0.0_f32; n];
    let mut fr_weights = vec![0.0_f32; n];
    let mut min_floors = vec![0.0_f32; n];
    let mut used = gap * n.saturating_sub(1) as f32;

    for (i, &tr) in tracks.iter().enumerate() {
        match tr {
            GridTrack::Length(l) => {
                let s = resolve_len(l, total_space, ctx).max(0.0);
                sizes[i] = s;
                used += s;
            }
            GridTrack::Auto => {
                let s = auto_size_fn(i).max(0.0);
                sizes[i] = s;
                used += s;
            }
            GridTrack::Fr(w) => {
                fr_weights[i] = w.max(0.0);
            }
            GridTrack::MinMax(min_b, max_b) => {
                let needs_auto = matches!(
                    min_b,
                    GridTrackBound::MinContent | GridTrackBound::MaxContent | GridTrackBound::Auto
                ) || !matches!(max_b, GridTrackBound::Fr(_));
                let auto_s = if needs_auto {
                    auto_size_fn(i).max(0.0)
                } else {
                    0.0
                };
                let min_s = bound_px(min_b, total_space, ctx, auto_s).max(0.0);
                match max_b {
                    GridTrackBound::Fr(w) => {
                        min_floors[i] = min_s;
                        fr_weights[i] = w.max(0.0);
                    }
                    _ => {
                        let max_s = bound_px(max_b, total_space, ctx, auto_s).max(min_s);
                        let s = auto_s.clamp(min_s, max_s);
                        sizes[i] = s;
                        used += s;
                    }
                }
            }
        }
    }

    let fr_sum: f32 = fr_weights.iter().sum();
    if fr_sum > 0.0 {
        let min_sum: f32 = min_floors.iter().sum();
        let avail = (total_space - used).max(min_sum);
        // Reserve minimum floors cleanly without negative fr sizes
        let mut remaining_fr_sum = fr_sum;
        let mut remaining_space = avail;
        let mut fixed_floor = vec![false; n];
        loop {
            let mut clamped_any = false;
            for i in 0..n {
                if fr_weights[i] > 0.0 && !fixed_floor[i] {
                    let share = remaining_space * (fr_weights[i] / remaining_fr_sum);
                    if share < min_floors[i] {
                        sizes[i] = min_floors[i];
                        remaining_space = (remaining_space - min_floors[i]).max(0.0);
                        remaining_fr_sum -= fr_weights[i];
                        fixed_floor[i] = true;
                        clamped_any = true;
                    }
                }
            }
            if !clamped_any || remaining_fr_sum <= 0.0 {
                break;
            }
        }
        if remaining_fr_sum > 0.0 {
            for i in 0..n {
                if fr_weights[i] > 0.0 && !fixed_floor[i] {
                    sizes[i] = (remaining_space * (fr_weights[i] / remaining_fr_sum)).max(0.0);
                }
            }
        }
    }

    sizes
}

fn measure_col_auto_width(
    ctx: &LayoutContext,
    placements: &[GridItemPlacement],
    col_idx: usize,
    available_cw: f32,
) -> f32 {
    let mut w = 0.0_f32;
    let dummy_cb = Rect::new(0.0, 0.0, available_cw, 0.0);
    for p in placements {
        if p.col_start == col_idx && p.col_span == 1 {
            let lb = layout_node(
                ctx,
                p.node_id,
                p.elem_index,
                0.0,
                0.0,
                available_cw,
                None,
                dummy_cb,
                None,
                None,
                true,
            );
            w = w.max(lb.rect.width + lb.margin.horizontal());
        }
    }
    w
}

fn resolve_span_axis(gp: GridPlacement, explicit_tracks: usize, cap: usize) -> (Option<usize>, usize) {
    let lines = (explicit_tracks + 1) as i32;
    let norm = |l: i32| -> usize {
        if l > 0 {
            (l - 1) as usize
        } else {
            (lines + l).max(0) as usize
        }
    };
    match (gp.start, gp.end, gp.span) {
        (Some(s), Some(e), _) => {
            let a = norm(s).min(cap.saturating_sub(1));
            let b = norm(e).min(cap);
            let span = b.saturating_sub(a).max(1);
            (Some(a), span)
        }
        (Some(s), None, span_opt) => {
            let a = norm(s).min(cap.saturating_sub(1));
            (Some(a), span_opt.unwrap_or(1) as usize)
        }
        (None, Some(e), span_opt) => {
            let span = span_opt.unwrap_or(1) as usize;
            let b = norm(e).min(cap);
            let a = b.saturating_sub(span);
            (Some(a), span)
        }
        (None, None, span_opt) => (None, span_opt.unwrap_or(1).max(1) as usize),
    }
}

#[inline]
fn col_mask(c0: usize, cspan: usize) -> u64 {
    if c0 >= 64 || cspan == 0 {
        0
    } else if cspan >= 64 {
        u64::MAX << c0
    } else {
        ((1u64 << cspan) - 1) << c0
    }
}

#[inline]
fn area_free(occ: &[u64], r0: usize, c0: usize, rspan: usize, cspan: usize) -> bool {
    let mask = col_mask(c0, cspan);
    occ[r0..r0 + rspan].iter().all(|&bits| (bits & mask) == 0)
}

fn mark_and_record(occ: &mut Vec<u64>, slot: &mut Option<GridItemPlacement>, item: GridItemPlacement) {
    let (r0, rspan, c0, cspan) = (item.row_start, item.row_span, item.col_start, item.col_span);
    if occ.len() < r0 + rspan { occ.resize(r0 + rspan, 0); }
    let mask = col_mask(c0, cspan);
    for bits in &mut occ[r0..r0 + rspan] { *bits |= mask; }
    *slot = Some(item);
}

#[inline]
fn ensure_rows(occ: &mut Vec<u64>, rows: usize) {
    if occ.len() < rows { occ.resize(rows, 0); }
}

fn place_grid_items(
    ctx: &LayoutContext,
    items: &[(NodeId, usize)],
    initial_cols: usize,
) -> Vec<GridItemPlacement> {
    let mut num_cols = initial_cols.clamp(1, MAX_GRID_COLS);
    let mut parsed = Vec::with_capacity(items.len());
    for &(nid, idx) in items {
        let st = &ctx.styles[nid.0];
        let (cs, cspan) = resolve_span_axis(st.grid_column, num_cols, MAX_GRID_COLS);
        let (rs, rspan) = resolve_span_axis(st.grid_row, 0, MAX_GRID_ROWS);
        num_cols = num_cols.max(cs.map_or(cspan, |c0| c0 + cspan).min(MAX_GRID_COLS));
        parsed.push((nid, idx, cs, cspan.min(num_cols), rs, rspan.min(64)));
    }

    let mut occ: Vec<u64> = Vec::new();
    let mut placed: Vec<Option<GridItemPlacement>> = vec![None; parsed.len()];

    // Pass 1: Definite row + definite col items
    for (i, &(node_id, elem_index, cs, cspan, rs, rspan)) in parsed.iter().enumerate() {
        if let (Some(c0), Some(r0)) = (cs, rs) {
            let row_start = r0.min(MAX_GRID_ROWS - 1);
            let col_start = c0.min(num_cols.saturating_sub(1));
            let col_span = cspan.min(num_cols - col_start).max(1);
            let row_span = rspan.min(MAX_GRID_ROWS - row_start).max(1);
            mark_and_record(&mut occ, &mut placed[i], GridItemPlacement {
                node_id, elem_index, col_start, col_span, row_start, row_span,
            });
        }
    }

    // Pass 2: Definite row (auto col) items
    for (i, &(node_id, elem_index, _, col_span, rs, rspan)) in parsed.iter().enumerate() {
        if placed[i].is_some() { continue; }
        if let Some(r0) = rs {
            let row_start = r0.min(MAX_GRID_ROWS - 1);
            let row_span = rspan.min(MAX_GRID_ROWS - row_start).max(1);
            ensure_rows(&mut occ, row_start + row_span);
            let mut col_start = 0usize;
            while col_start + col_span <= num_cols
                && !area_free(&occ, row_start, col_start, row_span, col_span)
            {
                col_start += 1;
            }
            if col_start + col_span > num_cols { col_start = 0; }
            mark_and_record(&mut occ, &mut placed[i], GridItemPlacement {
                node_id, elem_index, col_start, col_span, row_start, row_span,
            });
        }
    }

    // Pass 3: Remaining items in grid cursor order (O(1) amortized via min_free_row)
    let (mut cursor_r, mut cursor_c) = (0usize, 0usize);
    let mut min_free_row = [0usize; MAX_GRID_COLS];
    for (i, &(node_id, elem_index, cs, col_span, _, rspan)) in parsed.iter().enumerate() {
        if placed[i].is_some() { continue; }
        let (row_start, col_start) = if let Some(fixed_c) = cs {
            let c0 = fixed_c.min(num_cols.saturating_sub(col_span));
            for c in c0..c0 + col_span {
                while min_free_row[c] < occ.len() && (occ[min_free_row[c]] & (1u64 << c)) != 0 {
                    min_free_row[c] += 1;
                }
            }
            let mut r = min_free_row[c0..c0 + col_span].iter().copied().max().unwrap_or(0).min(MAX_GRID_ROWS - 1);
            loop {
                ensure_rows(&mut occ, r + rspan);
                if area_free(&occ, r, c0, rspan, col_span) || r + 1 >= MAX_GRID_ROWS { break (r, c0); }
                r += 1;
            }
        } else {
            let (mut r, mut c) = (cursor_r, cursor_c);
            loop {
                if c + col_span > num_cols { r += 1; c = 0; }
                ensure_rows(&mut occ, r + rspan);
                if area_free(&occ, r, c, rspan, col_span) || r + 1 >= MAX_GRID_ROWS {
                    cursor_r = r;
                    cursor_c = c + col_span;
                    break (r, c);
                }
                c += 1;
            }
        };
        let row_span = rspan.min(MAX_GRID_ROWS - row_start).max(1);
        mark_and_record(&mut occ, &mut placed[i], GridItemPlacement {
            node_id, elem_index, col_start, col_span, row_start, row_span,
        });
    }

    placed.into_iter().flatten().collect()
}
