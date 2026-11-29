use super::geometry::{min_content_border_width, resolve_edges, resolve_len};
use super::{layout_node, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{GridAutoRepeat, GridTemplate, GridTrack, GridTrackBound};
use crate::engine::Rect;

pub(super) const MAX_GRID_COLS: usize = 64;
pub(super) const MAX_GRID_ROWS: usize = 65_536;

#[derive(Clone, Copy)]
pub(super) struct GridItemPlacement {
    pub(super) node_id: NodeId,
    pub(super) elem_index: usize,
    pub(super) col_start: usize,
    pub(super) col_span: usize,
    pub(super) row_start: usize,
    pub(super) row_span: usize,
}

#[inline]
pub(super) fn span_extent(sizes: &[f32], start: usize, span: usize, gap: f32) -> f32 {
    if start >= sizes.len() || span == 0 {
        return 0.0;
    }
    let end = (start + span).min(sizes.len());
    let sum: f32 = sizes[start..end].iter().sum();
    let gaps = (end - start).saturating_sub(1) as f32 * gap;
    (sum + gaps).max(0.0)
}

pub(super) fn expand_col_tracks(
    tpl: Option<&GridTemplate>,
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
            let existing_w: f32 = if out.is_empty() {
                0.0
            } else {
                out.iter()
                    .map(|tr| track_min_hint(*tr, available_cw, ctx))
                    .sum::<f32>()
                    + col_gap * out.len() as f32
            };
            let rem_w = (available_cw - existing_w).max(0.0);
            let unit_w: f32 = pattern
                .iter()
                .map(|tr| track_min_hint(*tr, available_cw, ctx).max(20.0))
                .sum::<f32>()
                + col_gap * pattern.len().saturating_sub(1) as f32;
            let stride = (unit_w + col_gap).max(20.0);
            let reps = (((rem_w + col_gap) / stride).floor() as usize)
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

pub(super) fn expand_row_tracks(tpl: Option<&GridTemplate>, count: usize) -> Vec<GridTrack> {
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

/// Resolves Grid track sizes across fixed lengths, intrinsic `auto` tracks, `minmax(...)`,
/// and flexible `fr` tracks, distributing remaining space across `fr` (or stretching `auto`
/// tracks when no `fr` tracks exist and `shrink_to_fit` is false).
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_track_sizes(
    tracks: &[GridTrack],
    total_space: f32,
    gap: f32,
    shrink_to_fit: bool,
    ctx: &LayoutContext,
    mut auto_size_fn: impl FnMut(usize, f32) -> f32,
    mut min_content_fn: impl FnMut(usize) -> f32,
) -> Vec<f32> {
    let n = tracks.len();
    if n == 0 {
        return Vec::new();
    }
    let mut sizes = vec![0.0_f32; n];
    let mut fr_weights = vec![0.0_f32; n];
    let mut min_floors = vec![0.0_f32; n];
    let mut auto_expandable = vec![false; n];
    let mut used = gap * n.saturating_sub(1) as f32;

    // Pass 1: Definite fixed/percentage tracks first so `auto` tracks know remaining budget.
    for (i, &tr) in tracks.iter().enumerate() {
        if let GridTrack::Length(l) = tr {
            let s = resolve_len(l, total_space, ctx).max(0.0);
            sizes[i] = s;
            used += s;
        }
    }
    let auto_budget = (total_space - used).max(0.0);

    // Pass 2: Intrinsic `auto`, `fr`, and `minmax(...)` tracks.
    for (i, &tr) in tracks.iter().enumerate() {
        match tr {
            GridTrack::Length(_) => {}
            GridTrack::Auto => {
                let s = auto_size_fn(i, auto_budget).max(0.0);
                sizes[i] = s;
                used += s;
                auto_expandable[i] = true;
            }
            GridTrack::Fr(w) => {
                if shrink_to_fit {
                    let s = auto_size_fn(i, auto_budget).max(0.0);
                    sizes[i] = s;
                    used += s;
                } else {
                    fr_weights[i] = w.max(0.0);
                }
            }
            GridTrack::MinMax(min_b, max_b) => {
                let min_s = match min_b {
                    GridTrackBound::Length(l) => resolve_len(l, total_space, ctx).max(0.0),
                    GridTrackBound::MinContent | GridTrackBound::Auto => min_content_fn(i).max(0.0),
                    GridTrackBound::MaxContent => auto_size_fn(i, auto_budget).max(0.0),
                    GridTrackBound::Fr(_) => 0.0,
                };
                match max_b {
                    GridTrackBound::Fr(w) => {
                        if shrink_to_fit {
                            let s = auto_size_fn(i, auto_budget).max(min_s);
                            sizes[i] = s;
                            used += s;
                        } else {
                            min_floors[i] = min_s;
                            fr_weights[i] = w.max(0.0);
                        }
                    }
                    _ => {
                        let auto_s = auto_size_fn(i, auto_budget).max(0.0);
                        let max_s = bound_px(max_b, total_space, ctx, auto_s).max(min_s);
                        let s = auto_s.clamp(min_s, max_s);
                        sizes[i] = s;
                        used += s;
                        if matches!(max_b, GridTrackBound::Auto) {
                            auto_expandable[i] = true;
                        }
                    }
                }
            }
        }
    }

    // Pass 3: Distribute remaining space across `fr` tracks, or stretch `auto` tracks if no `fr`.
    let fr_sum: f32 = fr_weights.iter().sum();
    if fr_sum > 0.0 {
        let min_sum: f32 = min_floors.iter().sum();
        let avail = (total_space - used).max(min_sum);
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
    } else if !shrink_to_fit {
        let remaining = (total_space - used).max(0.0);
        let auto_cnt = auto_expandable.iter().filter(|&&b| b).count();
        if remaining > 0.01 && auto_cnt > 0 {
            let extra = remaining / auto_cnt as f32;
            for i in 0..n {
                if auto_expandable[i] {
                    sizes[i] += extra;
                }
            }
        }
    }

    sizes
}

pub(super) fn measure_col_auto_width(
    ctx: &LayoutContext,
    placements: &[GridItemPlacement],
    col_idx: usize,
    max_w: f32,
) -> f32 {
    let measure_cw = max_w.max(1.0);
    let mut w = 0.0_f32;
    let dummy_cb = Rect::new(0.0, 0.0, measure_cw, 0.0);
    let mut found_single = false;
    for p in placements {
        if p.col_start == col_idx && p.col_span == 1 {
            found_single = true;
            let lb = layout_node(
                ctx, p.node_id, p.elem_index, 0.0, 0.0, measure_cw, None, dummy_cb, None, None,
                true,
            );
            w = w.max(lb.rect.width + lb.margin.horizontal());
        }
    }
    if !found_single {
        for p in placements {
            if p.col_span > 1 && col_idx >= p.col_start && col_idx < p.col_start + p.col_span {
                let lb = layout_node(
                    ctx, p.node_id, p.elem_index, 0.0, 0.0, measure_cw, None, dummy_cb, None, None,
                    true,
                );
                let per_col = (lb.rect.width + lb.margin.horizontal()) / p.col_span as f32;
                w = w.max(per_col);
            }
        }
    }
    if w > 0.0 {
        (w + 0.5).min(measure_cw)
    } else {
        0.0
    }
}

pub(super) fn measure_col_min_content_width(
    ctx: &LayoutContext,
    placements: &[GridItemPlacement],
    col_idx: usize,
    available_cw: f32,
) -> f32 {
    let mut w = 0.0_f32;
    for p in placements {
        if p.col_start == col_idx && p.col_span == 1 {
            let st = &ctx.styles[p.node_id.0];
            let (margin, _, _, _, _) = resolve_edges(st, available_cw, ctx);
            let min_bw = min_content_border_width(ctx, p.node_id, available_cw);
            w = w.max(min_bw + margin.horizontal());
        }
    }
    w
}
