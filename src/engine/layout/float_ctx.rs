use super::geometry::{compute_relative_offset, is_out_of_flow, resolve_edges};
use super::{layout_node, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{ClearMode, Display, FloatMode, LengthOrAuto, Overflow};
use crate::engine::style::ComputedStyle;
use crate::engine::Rect;

/// Tracks active left/right float margin boxes in document coordinates for one BFC.
#[derive(Debug, Clone, Default)]
pub(super) struct FloatContext {
    pub(super) left_floats: Vec<Rect>,
    pub(super) right_floats: Vec<Rect>,
    pub(super) last_float_top: f32,
}

impl FloatContext {
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.left_floats.is_empty() && self.right_floats.is_empty()
    }

    #[inline]
    pub(super) fn float_count(&self) -> usize {
        self.left_floats.len() + self.right_floats.len()
    }

    pub(super) fn max_bottom(&self) -> f32 {
        self.left_floats
            .iter()
            .chain(self.right_floats.iter())
            .map(|r| r.y + r.height)
            .fold(0.0_f32, f32::max)
    }

    pub(super) fn clearance_y(&self, clear: ClearMode, current_y: f32) -> f32 {
        let mut y = current_y;
        if matches!(clear, ClearMode::Left | ClearMode::Both) {
            for r in &self.left_floats {
                y = y.max(r.y + r.height);
            }
        }
        if matches!(clear, ClearMode::Right | ClearMode::Both) {
            for r in &self.right_floats {
                y = y.max(r.y + r.height);
            }
        }
        y
    }

    fn band_edges(
        &self,
        y: f32,
        h: f32,
        left_bound: f32,
        right_bound: f32,
    ) -> (f32, f32, Option<f32>) {
        let band_bottom = y + h.max(1.0);
        let mut avail_left = left_bound;
        let mut avail_right = right_bound.max(left_bound);
        let mut next_bottom: Option<f32> = None;

        for r in &self.left_floats {
            let rb = r.y + r.height;
            if rb > y + 0.01 && r.y < band_bottom - 0.01 {
                avail_left = avail_left.max(r.x + r.width);
                if rb > y + 0.001 {
                    next_bottom = Some(next_bottom.map_or(rb, |b| b.min(rb)));
                }
            }
        }
        for r in &self.right_floats {
            let rb = r.y + r.height;
            if rb > y + 0.01 && r.y < band_bottom - 0.01 {
                avail_right = avail_right.min(r.x);
                if rb > y + 0.001 {
                    next_bottom = Some(next_bottom.map_or(rb, |b| b.min(rb)));
                }
            }
        }
        (avail_left, avail_right, next_bottom)
    }

    pub(super) fn line_band(
        &self,
        y: f32,
        line_h: f32,
        left_bound: f32,
        right_bound: f32,
    ) -> (f32, f32) {
        let (avail_left, avail_right, _) = self.band_edges(y, line_h, left_bound, right_bound);
        let rb = right_bound.max(left_bound);
        let l = avail_left.min(rb);
        (l, avail_right.max(l))
    }

    pub(super) fn has_overlap(&self, y: f32, h: f32) -> bool {
        let band_bottom = y + h.max(1.0);
        self.left_floats
            .iter()
            .chain(self.right_floats.iter())
            .any(|r| r.y + r.height > y + 0.01 && r.y < band_bottom - 0.01)
    }

    pub(super) fn next_bottom_for_band(&self, y: f32, h: f32) -> Option<f32> {
        let band_bottom = y + h.max(1.0);
        let mut next_bottom: Option<f32> = None;
        for r in self.left_floats.iter().chain(self.right_floats.iter()) {
            let rb = r.y + r.height;
            if rb > y + 0.01 && r.y < band_bottom - 0.01 && rb > y + 0.001 {
                next_bottom = Some(next_bottom.map_or(rb, |b| b.min(rb)));
            }
        }
        next_bottom
    }

    pub(super) fn place_float(
        &mut self,
        side: FloatMode,
        outer_w: f32,
        outer_h: f32,
        min_y: f32,
        left_bound: f32,
        right_bound: f32,
    ) -> (f32, f32) {
        let w = outer_w.max(0.0);
        let h = outer_h.max(0.0);
        let check_h = h.max(1.0);
        let mut y = min_y.max(self.last_float_top);
        let max_iters = self.float_count() + 1;

        let mut placed_x = left_bound;
        for _ in 0..max_iters {
            let (avail_left, avail_right, next_bottom) =
                self.band_edges(y, check_h, left_bound, right_bound);
            if avail_right - avail_left + 0.01 >= w || next_bottom.is_none() {
                placed_x = match side {
                    FloatMode::Left => avail_left,
                    FloatMode::Right => (avail_right - w).max(avail_left),
                    FloatMode::None => left_bound,
                };
                break;
            }
            if let Some(ny) = next_bottom {
                if ny > y {
                    y = ny;
                    continue;
                }
            }
            placed_x = match side {
                FloatMode::Left => avail_left,
                FloatMode::Right => (avail_right - w).max(avail_left),
                FloatMode::None => left_bound,
            };
            break;
        }

        self.last_float_top = self.last_float_top.max(y);
        let rect = Rect::new(placed_x, y, w, h);
        match side {
            FloatMode::Left => self.left_floats.push(rect),
            FloatMode::Right => self.right_floats.push(rect),
            FloatMode::None => {}
        }
        (placed_x, y)
    }
}

#[inline]
pub(super) fn is_bfc_root(style: &ComputedStyle) -> bool {
    style.overflow != Overflow::Visible
        || matches!(
            style.display,
            Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::InlineBlock
                | Display::Table
                | Display::TableCell
        )
        || is_out_of_flow(style)
        || style.float_mode != FloatMode::None
}

/// Returns `(line_left, line_avail_w)` for `[y, y + line_h]` inside `[origin_x, origin_x + full_w]`.
#[inline]
pub(super) fn current_band(
    floats: Option<&FloatContext>,
    y: f32,
    line_h: f32,
    origin_x: f32,
    full_w: f32,
) -> (f32, f32) {
    if let Some(fctx) = floats {
        if !fctx.is_empty() {
            let (l, r) = fctx.line_band(y, line_h, origin_x, origin_x + full_w);
            return (l, (r - l).max(0.0));
        }
    }
    (origin_x, full_w)
}

/// Shifts `y` downward past narrowing floats until `piece_w` fits or no floats narrow the band.
pub(super) fn advance_band_to_fit(
    floats: Option<&FloatContext>,
    y: &mut f32,
    piece_w: f32,
    piece_h: f32,
    origin_x: f32,
    full_w: f32,
) -> (f32, f32) {
    let Some(fctx) = floats else {
        return (origin_x, full_w);
    };
    if fctx.is_empty() {
        return (origin_x, full_w);
    }
    let right_bound = origin_x + full_w;
    for _ in 0..=fctx.float_count() {
        let (l, r) = fctx.line_band(*y, piece_h, origin_x, right_bound);
        let avail = (r - l).max(0.0);
        let narrowed = avail + 0.01 < full_w && fctx.has_overlap(*y, piece_h);
        if avail + 0.5 >= piece_w || !narrowed {
            return (l, avail);
        }
        match fctx.next_bottom_for_band(*y, piece_h) {
            Some(ny) if ny > *y => *y = ny,
            _ => return (l, avail),
        }
    }
    let (l, r) = fctx.line_band(*y, piece_h, origin_x, right_bound);
    (l, (r - l).max(0.0))
}

/// Lays out a floated node at `(0, 0)` as an independent shrink-to-fit BFC before placement.
#[inline]
pub(super) fn layout_float_candidate(
    ctx: &LayoutContext,
    node_id: NodeId,
    elem_index: usize,
    containing_width: f32,
    containing_height: Option<f32>,
    positioned_cb: Rect,
) -> LayoutBox {
    let shrink = matches!(ctx.styles[node_id.0].width, LengthOrAuto::Auto);
    layout_node(
        ctx,
        node_id,
        elem_index,
        0.0,
        0.0,
        containing_width,
        containing_height,
        positioned_cb,
        None,
        None,
        shrink,
    )
}

/// Places a laid-out float candidate into `fctx` and translates it to its final coordinates.
#[allow(clippy::too_many_arguments)]
pub(super) fn commit_float_box(
    ctx: &LayoutContext,
    fctx: &mut FloatContext,
    mut lb: LayoutBox,
    containing_width: f32,
    min_y: f32,
    left_bound: f32,
    right_bound: f32,
) -> (LayoutBox, f32, f32) {
    let node_id = lb.node_id.expect("float candidate has node_id");
    let style = &ctx.styles[node_id.0];
    let mut eff_min_y = min_y;
    if style.clear_mode != ClearMode::None {
        eff_min_y = fctx.clearance_y(style.clear_mode, eff_min_y);
    }
    let outer_w = (lb.rect.width + lb.margin.horizontal()).max(0.0);
    let outer_h = (lb.rect.height + lb.margin.vertical()).max(0.0);
    let (placed_x, placed_y) = fctx.place_float(
        style.float_mode,
        outer_w,
        outer_h,
        eff_min_y,
        left_bound,
        right_bound,
    );
    let (rel_dx, rel_dy) =
        compute_relative_offset(style, containing_width, lb.rect.height, ctx);
    let dx = placed_x + lb.margin.left + rel_dx - lb.rect.x;
    let dy = placed_y + lb.margin.top + rel_dy - lb.rect.y;
    lb.translate(dx, dy);
    (lb, placed_x, outer_w)
}

/// Fits an in-flow BFC or replaced block child into an available float band or drops below floats.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_bfc_beside_floats(
    ctx: &LayoutContext,
    fctx: &FloatContext,
    cid: NodeId,
    child_elem_idx: usize,
    content_x: f32,
    available_cw: f32,
    definite_ch: Option<f32>,
    child_pos_cb: Rect,
    child_shrink: bool,
    start_border_y: f32,
) -> LayoutBox {
    let cstyle = &ctx.styles[cid.0];
    let (margin, _, _, _, _) = resolve_edges(cstyle, available_cw, ctx);
    let mut cand_y = start_border_y;
    let right_bound = content_x + available_cw;
    let auto_w = matches!(cstyle.width, LengthOrAuto::Auto);

    for _ in 0..=fctx.float_count() {
        let (band_l, band_r) = fctx.line_band(cand_y, 1.0, content_x, right_bound);
        let left_edge = (content_x + margin.left).max(band_l);
        let right_edge = (right_bound - margin.right).min(band_r);
        let avail_bw = (right_edge - left_edge).max(0.0);

        if avail_bw < 1.0 && fctx.has_overlap(cand_y, 1.0) {
            if let Some(ny) = fctx.next_bottom_for_band(cand_y, 1.0) {
                if ny > cand_y {
                    cand_y = ny;
                    continue;
                }
            }
        }

        let pass_cw = if auto_w {
            avail_bw + margin.left + margin.right
        } else {
            available_cw
        };
        let lb = layout_node(
            ctx,
            cid,
            child_elem_idx,
            left_edge - margin.left,
            cand_y - margin.top,
            pass_cw,
            definite_ch,
            child_pos_cb,
            None,
            None,
            child_shrink,
        );
        let (rel_dx, _) = compute_relative_offset(cstyle, pass_cw, lb.rect.height, ctx);
        let raw_x = lb.rect.x - rel_dx;
        let check_h = lb.rect.height.max(1.0);
        let (check_l, check_r) = fctx.line_band(cand_y, check_h, content_x, right_bound);
        let fits = raw_x >= check_l - 0.5 && raw_x + lb.rect.width <= check_r + 0.5;
        if fits || !fctx.has_overlap(cand_y, check_h) {
            return lb;
        }
        if let Some(ny) = fctx.next_bottom_for_band(cand_y, check_h) {
            if ny > cand_y {
                cand_y = ny;
                continue;
            }
        }
        return lb;
    }

    layout_node(
        ctx,
        cid,
        child_elem_idx,
        content_x,
        cand_y - margin.top,
        available_cw,
        definite_ch,
        child_pos_cb,
        None,
        None,
        child_shrink,
    )
}
