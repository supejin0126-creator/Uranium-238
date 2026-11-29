use std::ops::Range;

use super::geometry::{
    flex_cross_offset, min_content_border_width, resolve_len, resolve_slot_len,
};
use super::{layout_node, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::ext_parse::StyleMathSlot;
use crate::engine::css::{AlignItems, AlignSelf, BoxSizing, FlexWrap, JustifyContent, Overflow};
use crate::engine::Rect;

pub(super) struct FlexItemMeta {
    pub(super) node_id: NodeId,
    pub(super) elem_index: usize,
    pub(super) base_main: f32,
    pub(super) resolved_main: f32,
    pub(super) pad_border_main: f32,
    pub(super) grow: f32,
    pub(super) shrink: f32,
    pub(super) margin_main_start: f32,
    pub(super) margin_main_end: f32,
    pub(super) margin_cross_start: f32,
    pub(super) margin_cross_end: f32,
    pub(super) auto_margins: [bool; 4], // [main_start, main_end, cross_start, cross_end]
    pub(super) explicit_cross: bool,
    pub(super) forced_cross_w: Option<f32>,
    pub(super) probe: Option<LayoutBox>,
    pub(super) laid_out: Option<LayoutBox>,
}

#[inline]
pub(super) fn resolve_align_self(align_self: AlignSelf, align_items: AlignItems) -> AlignItems {
    match align_self {
        AlignSelf::Auto => align_items,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
    }
}

pub(super) fn partition_flex_lines(
    metas: &[FlexItemMeta],
    flex_wrap: FlexWrap,
    is_row: bool,
    explicit_container_ch: Option<f32>,
    container_main: f32,
    main_gap: f32,
) -> Vec<Range<usize>> {
    if metas.is_empty() {
        return Vec::new();
    }
    if !(flex_wrap == FlexWrap::Wrap && (is_row || explicit_container_ch.is_some())) {
        return std::iter::once(0..metas.len()).collect();
    }
    let mut lines = Vec::new();
    let mut line_start = 0usize;
    let mut cur_used = 0.0_f32;
    for (idx, m) in metas.iter().enumerate() {
        let outer = m.base_main + m.margin_main_start + m.margin_main_end;
        let needed = if idx == line_start {
            outer
        } else {
            main_gap + outer
        };
        if idx > line_start && cur_used + needed > container_main + 0.5 {
            lines.push(line_start..idx);
            line_start = idx;
            cur_used = outer;
        } else {
            cur_used += needed;
        }
    }
    lines.push(line_start..metas.len());
    lines
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_flex_lines(
    ctx: &LayoutContext,
    metas: &mut [FlexItemMeta],
    lines: &[Range<usize>],
    is_row: bool,
    is_reverse: bool,
    shrink_auto_w: bool,
    available_cw: f32,
    explicit_container_ch: Option<f32>,
    explicit_cw: Option<f32>,
    container_main: f32,
    main_gap: f32,
    cross_gap: f32,
    justify_content: JustifyContent,
    align_items: AlignItems,
    content_x: f32,
    content_y: f32,
    child_pos_cb: Rect,
    children_boxes: &mut Vec<LayoutBox>,
) -> (f32, f32) {
    let mut cross_cursor = 0.0_f32;
    let mut max_line_main = 0.0_f32;
    let can_flex_main = is_row || explicit_container_ch.is_some();

    for line_range in lines {
        let n = line_range.len();
        let gap_total = main_gap * (n.saturating_sub(1) as f32);
        let used_base: f32 = metas[line_range.clone()]
            .iter()
            .map(|m| m.base_main + m.margin_main_start + m.margin_main_end)
            .sum::<f32>()
            + gap_total;

        if can_flex_main {
            resolve_line_flexible_lengths(
                ctx,
                &mut metas[line_range.clone()],
                is_row,
                available_cw,
                container_main,
                container_main - used_base,
            );
        }

        let mut line_cross = 0.0_f32;
        for m in &mut metas[line_range.clone()] {
            if m.laid_out.is_none() {
                let rm = m.resolved_main.max(m.pad_border_main);
                if (rm - m.base_main).abs() < 0.01 {
                    if let Some(p) = m.probe.take() {
                        m.laid_out = Some(p);
                    }
                }
                if m.laid_out.is_none() {
                    let lb = if is_row {
                        layout_node(
                            ctx, m.node_id, m.elem_index, 0.0, 0.0, available_cw,
                            explicit_container_ch, child_pos_cb, Some(rm), None, false,
                        )
                    } else {
                        let fw = m.forced_cross_w;
                        layout_node(
                            ctx, m.node_id, m.elem_index, 0.0, 0.0, available_cw,
                            explicit_container_ch, child_pos_cb, fw, Some(rm), fw.is_none(),
                        )
                    };
                    m.laid_out = Some(lb);
                }
            }
            let lb = m.laid_out.as_ref().unwrap();
            let item_cross = if is_row { lb.rect.height } else { lb.rect.width }
                + m.margin_cross_start
                + m.margin_cross_end;
            line_cross = line_cross.max(item_cross);
        }

        if lines.len() == 1 {
            if is_row {
                if let Some(ch) = explicit_container_ch {
                    line_cross = line_cross.max(ch);
                }
            } else if let Some(cw) = explicit_cw {
                line_cross = line_cross.max(cw);
            }
        }
        if !is_row && explicit_container_ch.is_none() && !shrink_auto_w {
            line_cross = line_cross.max(available_cw);
        }

        if is_row {
            for m in &mut metas[line_range.clone()] {
                let istyle = &ctx.styles[m.node_id.0];
                let effective_align = resolve_align_self(istyle.align_self, align_items);
                if effective_align == AlignItems::Stretch && !m.explicit_cross {
                    let target_h =
                        (line_cross - m.margin_cross_start - m.margin_cross_end).max(0.0);
                    let lb = m.laid_out.as_mut().unwrap();
                    if target_h > lb.rect.height {
                        let extra = target_h - lb.rect.height;
                        lb.rect.height = target_h;
                        lb.padding_rect.height += extra;
                        lb.content_rect.height += extra;
                    }
                }
            }
        } else if shrink_auto_w {
            for m in &mut metas[line_range.clone()] {
                let istyle = &ctx.styles[m.node_id.0];
                let effective_align = resolve_align_self(istyle.align_self, align_items);
                if effective_align == AlignItems::Stretch && !m.explicit_cross {
                    let target_w =
                        (line_cross - m.margin_cross_start - m.margin_cross_end).max(0.0);
                    let lb = m.laid_out.as_mut().unwrap();
                    if target_w > lb.rect.width {
                        let extra = target_w - lb.rect.width;
                        lb.rect.width = target_w;
                        lb.padding_rect.width += extra;
                        lb.content_rect.width += extra;
                    }
                }
            }
        }

        let resolved_used: f32 = metas[line_range.clone()]
            .iter()
            .map(|m| {
                let lb = m.laid_out.as_ref().unwrap();
                let main_sz = if is_row { lb.rect.width } else { lb.rect.height };
                main_sz + m.margin_main_start + m.margin_main_end
            })
            .sum::<f32>()
            + gap_total;

        max_line_main = max_line_main.max(resolved_used);
        let mut remaining = (container_main - resolved_used).max(0.0);
        let auto_main_count: usize = metas[line_range.clone()]
            .iter()
            .map(|m| usize::from(m.auto_margins[0]) + usize::from(m.auto_margins[1]))
            .sum();
        if can_flex_main && remaining > 0.0 && auto_main_count > 0 {
            let extra = remaining / auto_main_count as f32;
            for m in &mut metas[line_range.clone()] {
                if m.auto_margins[0] {
                    m.margin_main_start += extra;
                }
                if m.auto_margins[1] {
                    m.margin_main_end += extra;
                }
            }
            remaining = 0.0;
        }

        let (mut main_cursor, extra_gap) = if !can_flex_main {
            (0.0, 0.0)
        } else {
            match justify_content {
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

        for pos_in_line in 0..n {
            let i = if is_reverse {
                line_range.end - 1 - pos_in_line
            } else {
                line_range.start + pos_in_line
            };
            if pos_in_line > 0 {
                main_cursor += main_gap + extra_gap;
            }
            let m = &mut metas[i];
            let istyle = &ctx.styles[m.node_id.0];
            let effective_align = resolve_align_self(istyle.align_self, align_items);
            let mut lb = m.laid_out.take().unwrap();
            let item_main = if is_row { lb.rect.width } else { lb.rect.height };
            let item_cross = if is_row { lb.rect.height } else { lb.rect.width };

            let cross_offset = flex_cross_offset(
                effective_align,
                line_cross,
                item_cross,
                m.margin_cross_start,
                m.margin_cross_end,
                m.auto_margins[2],
                m.auto_margins[3],
            );

            let target_x = content_x
                + if is_row {
                    main_cursor + m.margin_main_start
                } else {
                    cross_cursor + cross_offset
                };
            let target_y = content_y
                + if is_row {
                    cross_cursor + cross_offset
                } else {
                    main_cursor + m.margin_main_start
                };

            let dx = target_x - lb.rect.x;
            let dy = target_y - lb.rect.y;
            lb.translate(dx, dy);
            children_boxes.push(lb);

            main_cursor += m.margin_main_start + item_main + m.margin_main_end;
        }

        cross_cursor += line_cross + cross_gap;
    }

    if !lines.is_empty() {
        cross_cursor = (cross_cursor - cross_gap).max(0.0);
    }
    (cross_cursor, max_line_main)
}

fn item_main_bounds(
    ctx: &LayoutContext,
    m: &FlexItemMeta,
    is_row: bool,
    available_cw: f32,
    container_main: f32,
    shrinking: bool,
) -> (f32, Option<f32>) {
    let st = &ctx.styles[m.node_id.0];
    let raw_min = if is_row {
        resolve_slot_len(st, StyleMathSlot::MinWidth, st.min_width, available_cw, ctx)
    } else {
        resolve_slot_len(st, StyleMathSlot::MinHeight, st.min_height, container_main, ctx)
    }
    .max(0.0);
    let mut min_bw = if st.box_sizing == BoxSizing::BorderBox {
        raw_min.max(m.pad_border_main)
    } else {
        raw_min + m.pad_border_main
    };
    if is_row && shrinking && st.overflow == Overflow::Visible && raw_min <= 0.01 {
        let auto_min = min_content_border_width(ctx, m.node_id, available_cw).min(m.base_main);
        min_bw = min_bw.max(auto_min);
    }

    let raw_max = if is_row {
        st.math_len(StyleMathSlot::MaxWidth, available_cw, ctx.viewport_width, ctx.viewport_height)
            .or_else(|| st.max_width.map(|l| resolve_len(l, available_cw, ctx)))
    } else {
        st.math_len(StyleMathSlot::MaxHeight, container_main, ctx.viewport_width, ctx.viewport_height)
            .or_else(|| st.max_height.map(|l| resolve_len(l, container_main, ctx)))
    };
    let max_bw = raw_max.map(|mx| {
        let mx = mx.max(0.0);
        let bw = if st.box_sizing == BoxSizing::BorderBox {
            mx
        } else {
            mx + m.pad_border_main
        };
        bw.max(min_bw)
    });
    (min_bw, max_bw)
}

fn resolve_line_flexible_lengths(
    ctx: &LayoutContext,
    line: &mut [FlexItemMeta],
    is_row: bool,
    available_cw: f32,
    container_main: f32,
    initial_free: f32,
) {
    let n = line.len();
    if n == 0 {
        return;
    }
    if initial_free > 0.0 {
        let mut frozen = vec![false; n];
        let mut bounds = Vec::with_capacity(n);
        for (i, m) in line.iter().enumerate() {
            let b = item_main_bounds(ctx, m, is_row, available_cw, container_main, false);
            bounds.push(b);
            if m.grow <= 0.0 {
                frozen[i] = true;
            }
        }
        let mut rem_free = initial_free;
        for _ in 0..n {
            let total_grow: f32 = line
                .iter()
                .enumerate()
                .filter(|&(i, _)| !frozen[i])
                .map(|(_, m)| m.grow)
                .sum();
            if total_grow <= 0.0 || rem_free <= 0.01 {
                break;
            }
            let mut clamped_any = false;
            for i in 0..n {
                if frozen[i] {
                    continue;
                }
                let target = line[i].base_main + rem_free * (line[i].grow / total_grow);
                let (min_b, max_b) = bounds[i];
                if target < min_b {
                    line[i].resolved_main = min_b;
                    rem_free = (rem_free - (min_b - line[i].base_main)).max(0.0);
                    frozen[i] = true;
                    clamped_any = true;
                    continue;
                }
                if let Some(mx) = max_b {
                    if target > mx {
                        line[i].resolved_main = mx;
                        rem_free = (rem_free - (mx - line[i].base_main)).max(0.0);
                        frozen[i] = true;
                        clamped_any = true;
                        continue;
                    }
                }
                line[i].resolved_main = target;
            }
            if !clamped_any {
                break;
            }
        }
    } else if initial_free < 0.0 {
        let mut frozen = vec![false; n];
        let mut bounds = Vec::with_capacity(n);
        for (i, m) in line.iter().enumerate() {
            let b = item_main_bounds(ctx, m, is_row, available_cw, container_main, true);
            bounds.push(b);
            if m.shrink <= 0.0 {
                frozen[i] = true;
            }
        }
        let mut rem_deficit = initial_free;
        for _ in 0..n {
            let weighted: f32 = line
                .iter()
                .enumerate()
                .filter(|&(i, _)| !frozen[i])
                .map(|(_, m)| m.shrink * m.base_main.max(1.0))
                .sum();
            if weighted <= 0.0 || rem_deficit >= -0.01 {
                break;
            }
            let mut clamped_any = false;
            for i in 0..n {
                if frozen[i] {
                    continue;
                }
                let ratio = (line[i].shrink * line[i].base_main.max(1.0)) / weighted;
                let target = line[i].base_main + rem_deficit * ratio;
                let min_b = bounds[i].0;
                if target < min_b {
                    let shrunk = line[i].base_main - min_b;
                    line[i].resolved_main = min_b;
                    rem_deficit = (rem_deficit + shrunk).min(0.0);
                    frozen[i] = true;
                    clamped_any = true;
                } else {
                    line[i].resolved_main = target;
                }
            }
            if !clamped_any {
                break;
            }
        }
    }
}
