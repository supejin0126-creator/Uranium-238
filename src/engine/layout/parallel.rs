use super::block::collapse_margins;
use super::geometry::resolve_len_auto;
use super::{layout_node, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{LengthOrAuto, Overflow};
use crate::engine::style::ComputedStyle;
use crate::engine::Rect;

pub(super) const PARALLEL_LAYOUT_THRESHOLD: usize = 1024;
pub(super) const PARALLEL_MIN_BLOCK_RUN: usize = 16;

struct BlockChunkOut {
    first_mt: f32,
    last_mb: f32,
    local_end_y: f32,
    max_right: f32,
    boxes: Vec<LayoutBox>,
}

/// Lays out a contiguous slice of in-flow block-level children `(NodeId, elem_index)` in parallel
/// across `std::thread::scope`, preserving exact margin collapsing and fixed-box viewport coords.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_block_run_parallel(
    ctx: &LayoutContext<'_>,
    run: &[(NodeId, usize)],
    content_x: f32,
    cursor_y: &mut f32,
    prev_margin_bottom: &mut f32,
    available_cw: f32,
    definite_ch: Option<f32>,
    child_pos_cb: Rect,
    parent_shrink_auto_w: bool,
    max_child_right: &mut f32,
    children_boxes: &mut Vec<LayoutBox>,
) {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min((run.len() / 4).max(1));

    let chunk_size = run.len().div_ceil(workers);
    let worker_ctx = LayoutContext {
        allow_parallel: false,
        ..*ctx
    };

    // Phase 1: lay out each contiguous chunk starting from local_y = 0.0 in parallel.
    let mut chunks: Vec<BlockChunkOut> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for slice in run.chunks(chunk_size) {
            handles.push(s.spawn(move || {
                let mut local_y = 0.0_f32;
                let mut prev_mb = 0.0_f32;
                let mut first_mt = 0.0_f32;
                let mut max_r = content_x;
                let mut boxes = Vec::with_capacity(slice.len());

                for (idx_in_chunk, &(cid, child_elem_idx)) in slice.iter().enumerate() {
                    let cstyle = &worker_ctx.styles[cid.0];
                    let child_mt =
                        resolve_len_auto(cstyle.margin_top, available_cw, &worker_ctx)
                            .unwrap_or(0.0);
                    let collapsed_gap = if idx_in_chunk == 0 {
                        first_mt = child_mt;
                        0.0
                    } else {
                        collapse_margins(prev_mb, child_mt) - child_mt
                    };
                    let child_shrink =
                        parent_shrink_auto_w && matches!(cstyle.width, LengthOrAuto::Auto);
                    let child_box = layout_node(
                        &worker_ctx,
                        cid,
                        child_elem_idx,
                        content_x,
                        local_y + collapsed_gap,
                        available_cw,
                        definite_ch,
                        child_pos_cb,
                        None,
                        None,
                        child_shrink,
                    );
                    local_y = child_box.rect.y + child_box.rect.height;
                    prev_mb = child_box.margin.bottom;
                    max_r = max_r.max(child_box.rect.x + child_box.rect.width);
                    boxes.push(child_box);
                }

                BlockChunkOut {
                    first_mt,
                    last_mb: prev_mb,
                    local_end_y: local_y,
                    max_right: max_r,
                    boxes,
                }
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("layout worker thread panicked"))
            .collect()
    });

    // Phase 2: compute exact Y-offset per chunk sequentially (O(num_workers)).
    let mut offsets = Vec::with_capacity(chunks.len());
    for chunk in &chunks {
        let gap = collapse_margins(*prev_margin_bottom, chunk.first_mt) - chunk.first_mt;
        let dy = *cursor_y + gap;
        offsets.push(dy);
        *cursor_y = dy + chunk.local_end_y;
        *prev_margin_bottom = chunk.last_mb;
        *max_child_right = (*max_child_right).max(chunk.max_right);
    }

    // Phase 3: shift chunk coordinates in parallel (preserving fixed descendants) and merge.
    std::thread::scope(|s| {
        for (chunk, dy) in chunks.iter_mut().zip(offsets.iter().copied()) {
            if dy != 0.0 {
                s.spawn(move || {
                    for b in &mut chunk.boxes {
                        b.translate_flow(0.0, dy);
                    }
                });
            }
        }
    });

    children_boxes.reserve(run.len());
    for chunk in chunks {
        children_boxes.extend(chunk.boxes);
    }
}

/// Counts all boxes in `lb`, splitting top-level children across `std::thread::scope`.
pub(super) fn count_boxes_parallel(lb: &LayoutBox) -> usize {
    count_boxes_depth(lb, 0)
}

fn count_boxes_depth(lb: &LayoutBox, depth: usize) -> usize {
    if lb.children.len() >= 32 && depth < 6 {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min((lb.children.len() / 8).max(1));
        if workers > 1 {
            let chunk_sz = lb.children.len().div_ceil(workers);
            let child_sum: usize = std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(workers);
                for chunk in lb.children.chunks(chunk_sz) {
                    handles.push(s.spawn(move || chunk.iter().map(count_boxes_seq).sum::<usize>()));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().expect("count_boxes worker panicked"))
                    .sum()
            });
            let inline_sum: usize = lb
                .inline_items
                .iter()
                .map(|frag| match frag {
                    super::InlineFragment::InlineBox(b) => count_boxes_seq(b),
                    _ => 0,
                })
                .sum();
            return 1 + child_sum + inline_sum;
        }
    }
    let mut count = 1usize;
    for c in &lb.children {
        count += count_boxes_depth(c, depth + 1);
    }
    for frag in &lb.inline_items {
        if let super::InlineFragment::InlineBox(b) = frag {
            count += count_boxes_seq(b);
        }
    }
    count
}

fn count_boxes_seq(lb: &LayoutBox) -> usize {
    let mut count = 1usize;
    for c in &lb.children {
        count += count_boxes_seq(c);
    }
    for frag in &lb.inline_items {
        if let super::InlineFragment::InlineBox(b) = frag {
            count += count_boxes_seq(b);
        }
    }
    count
}

/// Computes exact vertical visual bounds `(min_y, max_y)` and `has_fixed` flags bottom-up
/// so viewport culling (`display_list_for_viewport`) and `collect_fixed_boxes` skip
/// offscreen / non-fixed subtrees in O(1) without any false culls.
#[allow(dead_code)]
pub(super) fn finalize_cull_bounds(lb: &mut LayoutBox, styles: &[ComputedStyle]) {
    let _ = finalize_cull_bounds_and_count(lb, styles);
}

/// Computes cull bounds and total box count in a single parallel pass over large subtrees.
pub(super) fn finalize_cull_bounds_and_count(
    lb: &mut LayoutBox,
    styles: &[ComputedStyle],
) -> usize {
    finalize_cull_depth(lb, styles, 0)
}

fn finalize_cull_depth(lb: &mut LayoutBox, styles: &[ComputedStyle], depth: usize) -> usize {
    let (mut min_y, mut max_y, mut has_fixed, mut has_sticky, mut has_transform, clips) =
        cull_init_box(lb, styles);

    let mut box_count = 1usize;
    for frag in &mut lb.inline_items {
        match frag {
            super::InlineFragment::InlineBox(ib) => {
                box_count += finalize_cull_seq(ib, styles);
                has_fixed |= ib.cull.has_fixed;
                has_sticky |= ib.cull.has_sticky;
                has_transform |= ib.cull.has_transform;
                if !clips && !ib.is_fixed {
                    min_y = min_y.min(ib.cull.min_y);
                    max_y = max_y.max(ib.cull.max_y);
                }
            }
            super::InlineFragment::Text { rect, .. }
            | super::InlineFragment::BoxBg { rect, .. } => {
                if !clips {
                    min_y = min_y.min(rect.y);
                    max_y = max_y.max(rect.y + rect.height);
                }
            }
            super::InlineFragment::Vector(_) => {}
        }
    }

    if lb.children.len() >= 32 && depth < 6 {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min((lb.children.len() / 8).max(1));
        if workers > 1 {
            let chunk_sz = lb.children.len().div_ceil(workers);
            let child_count: usize = std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(workers);
                for chunk in lb.children.chunks_mut(chunk_sz) {
                    handles.push(s.spawn(move || {
                        let mut cnt = 0usize;
                        for child in chunk {
                            cnt += finalize_cull_seq(child, styles);
                        }
                        cnt
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().expect("cull bounds worker panicked"))
                    .sum()
            });
            box_count += child_count;
            for child in &lb.children {
                has_fixed |= child.cull.has_fixed;
                has_sticky |= child.cull.has_sticky;
                has_transform |= child.cull.has_transform;
                if !clips && !child.is_fixed {
                    min_y = min_y.min(child.cull.min_y);
                    max_y = max_y.max(child.cull.max_y);
                }
            }
            lb.cull.min_y = min_y;
            lb.cull.max_y = max_y;
            lb.cull.has_fixed = has_fixed;
            lb.cull.has_sticky = has_sticky;
            lb.cull.has_transform = has_transform;
            return box_count;
        }
    }

    for child in &mut lb.children {
        box_count += finalize_cull_depth(child, styles, depth + 1);
        has_fixed |= child.cull.has_fixed;
        has_sticky |= child.cull.has_sticky;
        has_transform |= child.cull.has_transform;
        if !clips && !child.is_fixed {
            min_y = min_y.min(child.cull.min_y);
            max_y = max_y.max(child.cull.max_y);
        }
    }

    lb.cull.min_y = min_y;
    lb.cull.max_y = max_y;
    lb.cull.has_fixed = has_fixed;
    lb.cull.has_sticky = has_sticky;
    lb.cull.has_transform = has_transform;
    box_count
}

fn finalize_cull_seq(lb: &mut LayoutBox, styles: &[ComputedStyle]) -> usize {
    let (mut min_y, mut max_y, mut has_fixed, mut has_sticky, mut has_transform, clips) =
        cull_init_box(lb, styles);
    let mut box_count = 1usize;

    for frag in &mut lb.inline_items {
        match frag {
            super::InlineFragment::InlineBox(ib) => {
                box_count += finalize_cull_seq(ib, styles);
                has_fixed |= ib.cull.has_fixed;
                has_sticky |= ib.cull.has_sticky;
                has_transform |= ib.cull.has_transform;
                if !clips && !ib.is_fixed {
                    min_y = min_y.min(ib.cull.min_y);
                    max_y = max_y.max(ib.cull.max_y);
                }
            }
            super::InlineFragment::Text { rect, .. }
            | super::InlineFragment::BoxBg { rect, .. } => {
                if !clips {
                    min_y = min_y.min(rect.y);
                    max_y = max_y.max(rect.y + rect.height);
                }
            }
            super::InlineFragment::Vector(_) => {}
        }
    }

    for child in &mut lb.children {
        box_count += finalize_cull_seq(child, styles);
        has_fixed |= child.cull.has_fixed;
        has_sticky |= child.cull.has_sticky;
        has_transform |= child.cull.has_transform;
        if !clips && !child.is_fixed {
            min_y = min_y.min(child.cull.min_y);
            max_y = max_y.max(child.cull.max_y);
        }
    }

    lb.cull.min_y = min_y;
    lb.cull.max_y = max_y;
    lb.cull.has_fixed = has_fixed;
    lb.cull.has_sticky = has_sticky;
    lb.cull.has_transform = has_transform;
    box_count
}

#[inline]
fn cull_init_box(lb: &LayoutBox, styles: &[ComputedStyle]) -> (f32, f32, bool, bool, bool, bool) {
    let mut min_y = lb.rect.y;
    let mut max_y = lb.rect.y + lb.rect.height;
    let has_fixed = lb.is_fixed;
    let mut has_sticky = false;
    let mut has_transform = false;
    let mut css_clips = false;
    if let Some(st) = lb.node_id.map(|id| &*styles[id.0].0) {
        has_sticky = st.position == crate::engine::css::Position::Sticky;
        has_transform = st
            .motion
            .as_deref()
            .is_some_and(|m| m.has_transform() || m.has_animations() || m.has_transitions());
        if let Some(sh) = st.box_shadow.as_deref() {
            let expand = sh.blur_radius.abs() + sh.spread_radius.abs() + 2.0;
            min_y = min_y.min(lb.rect.y + sh.offset_y - expand);
            max_y = max_y.max(lb.rect.y + lb.rect.height + sh.offset_y + expand);
        }
        if st.is_focused {
            min_y = min_y.min(lb.rect.y - 3.0);
            max_y = max_y.max(lb.rect.y + lb.rect.height + 3.0);
        }
        css_clips = matches!(
            st.overflow,
            Overflow::Hidden | Overflow::Scroll | Overflow::Auto
        );
    }
    let clips = matches!(
        lb.box_type,
        super::BoxType::FormControl | super::BoxType::Svg
    ) || css_clips;
    (min_y, max_y, has_fixed, has_sticky, has_transform, clips)
}
