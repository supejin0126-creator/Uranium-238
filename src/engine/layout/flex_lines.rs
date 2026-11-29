use std::ops::Range;

use super::geometry::{flex_cross_offset, resolve_slot_len};
use super::{layout_node, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::ext_parse::StyleMathSlot;
use crate::engine::css::{AlignItems, AlignSelf, FlexWrap, JustifyContent};
use crate::engine::Rect;

pub(super) struct FlexItemMeta {
    pub(super) node_id: NodeId,
    pub(super) elem_index: usize,
    pub(super) base_main: f32,
    pub(super) resolved_main: f32,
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
            let free = container_main - used_base;
            if free > 0.0 {
                let total_grow: f32 = metas[line_range.clone()].iter().map(|m| m.grow).sum();
                if total_grow > 0.0 {
                    for m in &mut metas[line_range.clone()] {
                        m.resolved_main = m.base_main + free * (m.grow / total_grow);
                    }
                }
            } else if free < 0.0 {
                let weighted_shrink: f32 = metas[line_range.clone()]
                    .iter()
                    .map(|m| m.shrink * m.base_main.max(1.0))
                    .sum();
                if weighted_shrink > 0.0 {
                    for m in &mut metas[line_range.clone()] {
                        let ratio = (m.shrink * m.base_main.max(1.0)) / weighted_shrink;
                        let istyle = &ctx.styles[m.node_id.0];
                        let min_m = if is_row {
                            resolve_slot_len(
                                istyle,
                                StyleMathSlot::MinWidth,
                                istyle.min_width,
                                available_cw,
                                ctx,
                            )
                        } else {
                            resolve_slot_len(
                                istyle,
                                StyleMathSlot::MinHeight,
                                istyle.min_height,
                                container_main,
                                ctx,
                            )
                        }
                        .max(0.0);
                        m.resolved_main = (m.base_main + free * ratio).max(min_m);
                    }
                }
            }
        }

        let mut line_cross = 0.0_f32;
        for m in &mut metas[line_range.clone()] {
            if m.laid_out.is_none() {
                let rm = m.resolved_main;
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
        if !is_row && explicit_container_ch.is_none() {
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
