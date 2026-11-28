use super::float_ctx::{
    commit_float_box, is_bfc_root, layout_bfc_beside_floats, layout_float_candidate, FloatContext,
};
use super::geometry::{
    clamp_border_width, compute_box_geometry, compute_relative_offset, finalize_scroll_extent,
    is_out_of_flow, resolve_definite_content_height, resolve_edges, resolve_explicit_height,
    resolve_len_auto, z_info,
};
use super::inline::layout_inline_range;
use super::parallel::{
    layout_block_run_parallel, PARALLEL_LAYOUT_THRESHOLD, PARALLEL_MIN_BLOCK_RUN,
};
use super::{
    layout_node, BoxType, CullBounds, EdgeOffsets, InlineFragment, LayoutBox, LayoutContext,
};
use crate::engine::arena::NodeId;
use crate::engine::css::{
    ClearMode, Display, FloatMode, LengthOrAuto, ListStyleType, Overflow, Position, TextOverflow,
    WhiteSpace,
};
use crate::engine::dom::NodeKind;
use crate::engine::Rect;

pub(super) fn layout_out_of_flow_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    elem_index: usize,
    cb: Rect,
) -> LayoutBox {
    let style = &ctx.styles[node_id.0];
    let is_fixed = style.position == Position::Fixed;
    let effective_cb = if is_fixed {
        Rect::new(0.0, 0.0, ctx.viewport_width, ctx.viewport_height)
    } else {
        cb
    };

    let (margin, _, _, _, _) = resolve_edges(style, effective_cb.width, ctx);
    let left_opt = resolve_len_auto(style.left, effective_cb.width, ctx);
    let right_opt = resolve_len_auto(style.right, effective_cb.width, ctx);
    let top_opt = resolve_len_auto(style.top, effective_cb.height, ctx);
    let bottom_opt = resolve_len_auto(style.bottom, effective_cb.height, ctx);

    let forced_w = if matches!(style.width, LengthOrAuto::Auto) {
        if let (Some(l), Some(r)) = (left_opt, right_opt) {
            Some((effective_cb.width - l - r - margin.horizontal()).max(0.0))
        } else {
            None
        }
    } else {
        None
    };

    let forced_h = if matches!(style.height, LengthOrAuto::Auto) {
        if let (Some(t), Some(b)) = (top_opt, bottom_opt) {
            Some((effective_cb.height - t - b - margin.vertical()).max(0.0))
        } else {
            None
        }
    } else {
        None
    };

    let shrink = matches!(style.width, LengthOrAuto::Auto) && forced_w.is_none();
    let mut lb = layout_node(
        ctx,
        node_id,
        elem_index,
        0.0,
        0.0,
        effective_cb.width,
        Some(effective_cb.height),
        effective_cb,
        forced_w,
        forced_h,
        shrink,
    );

    let target_x = if let Some(l) = left_opt {
        effective_cb.x + l + margin.left
    } else if let Some(r) = right_opt {
        effective_cb.x + effective_cb.width - r - margin.right - lb.rect.width
    } else {
        effective_cb.x + margin.left
    };

    let target_y = if let Some(t) = top_opt {
        effective_cb.y + t + margin.top
    } else if let Some(b) = bottom_opt {
        effective_cb.y + effective_cb.height - b - margin.bottom - lb.rect.height
    } else {
        effective_cb.y + margin.top
    };

    let dx = target_x - lb.rect.x;
    let dy = target_y - lb.rect.y;
    lb.translate(dx, dy);
    lb.is_fixed = is_fixed;
    lb
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_block_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    elem_index: usize,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
    positioned_cb: Rect,
    forced_border_width: Option<f32>,
    shrink_to_fit: bool,
) -> LayoutBox {
    layout_block_node_in_bfc(
        ctx,
        node_id,
        elem_index,
        origin_x,
        origin_y,
        containing_width,
        containing_height,
        positioned_cb,
        forced_border_width,
        shrink_to_fit,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_block_node_in_bfc(
    ctx: &LayoutContext,
    node_id: NodeId,
    elem_index: usize,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
    positioned_cb: Rect,
    forced_border_width: Option<f32>,
    shrink_to_fit: bool,
    inherited_floats: Option<&mut Option<FloatContext>>,
) -> LayoutBox {
    let style = &ctx.styles[node_id.0];
    let is_bfc = is_bfc_root(style) || inherited_floats.is_none();
    let mut local_floats: Option<FloatContext> = None;
    let active_floats: &mut Option<FloatContext> = match inherited_floats {
        Some(parent_floats) if !is_bfc => parent_floats,
        _ => &mut local_floats,
    };
    let geom = compute_box_geometry(
        style,
        origin_x,
        origin_y,
        containing_width,
        forced_border_width,
        ctx,
    );
    let available_cw = geom.available_cw;
    let definite_ch = resolve_definite_content_height(
        style,
        &geom.padding,
        &geom.border,
        None,
        containing_height,
        ctx,
    );

    let mut children_boxes = Vec::new();
    let mut inline_items = Vec::new();
    let mut out_of_flow: Vec<(NodeId, usize)> = Vec::new();
    let mut cursor_y = geom.content_y;
    let mut prev_margin_bottom = 0.0_f32;
    let mut max_inline_used_width = 0.0_f32;
    let mut max_child_right = geom.content_x;

    // Optional list-item marker for <li>
    if let Some(el) = ctx.dom.node(node_id).as_element() {
        if el.tag == "li" && style.list_style_type != ListStyleType::None {
            let marker_text = match style.list_style_type {
                ListStyleType::Disc => "•".to_owned(),
                ListStyleType::Decimal => format!("{elem_index}."),
                ListStyleType::None => String::new(),
            };
            if !marker_text.is_empty() {
                let mw = ctx.measure_text(&marker_text, style.font_size, style.bold);
                inline_items.push(InlineFragment::Text {
                    node_id,
                    rect: Rect::new(
                        geom.content_x - mw - 8.0,
                        geom.content_y,
                        mw,
                        style.line_height_px,
                    ),
                    text: marker_text,
                    color: style.color,
                    font_size: style.font_size,
                    bold: style.bold,
                    underline: false,
                    line_through: false,
                });
            }
        }
    }

    let child_pos_cb = if style.position != Position::Static {
        // Placeholder; updated with final height before laying out out_of_flow children.
        Rect::new(
            geom.box_x + geom.border.left,
            geom.box_y + geom.border.top,
            available_cw + geom.padding.horizontal(),
            definite_ch
                .map(|h| h + geom.padding.vertical())
                .unwrap_or(positioned_cb.height),
        )
    } else {
        positioned_cb
    };

    let first_child = ctx.dom.node(node_id).first_child;
    let mut has_any_block = false;
    let mut scan = first_child;
    while let Some(cid) = scan {
        if is_in_flow_block_level(ctx, cid) {
            has_any_block = true;
            break;
        }
        scan = ctx.dom.node(cid).next_sibling;
    }

    if !has_any_block {
        // Collect any out-of-flow children first while scanning; inline formatting skips out-of-flow.
        let mut scan_oof = first_child;
        let mut idx = 0usize;
        while let Some(cid) = scan_oof {
            if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_))
                && ctx.styles[cid.0].display != Display::None
            {
                idx += 1;
                if is_out_of_flow(&ctx.styles[cid.0]) {
                    out_of_flow.push((cid, idx));
                }
            }
            scan_oof = ctx.dom.node(cid).next_sibling;
        }
        if let Some(fc) = first_child {
            let ellipsis = matches!(style.white_space, WhiteSpace::Nowrap)
                && style.overflow != Overflow::Visible
                && style.text_overflow == TextOverflow::Ellipsis;
            let (frags, used_h, used_w) = layout_inline_range(
                ctx,
                fc,
                None,
                geom.content_x,
                cursor_y,
                available_cw,
                child_pos_cb,
                style.text_align,
                style.white_space,
                ellipsis,
                active_floats,
            );
            inline_items.extend(frags);
            cursor_y += used_h;
            max_inline_used_width = max_inline_used_width.max(used_w);
        }
    } else {
        let mut cur = first_child;
        let mut child_elem_idx = 0usize;
        while let Some(cid) = cur {
            let cstyle = &ctx.styles[cid.0];
            if matches!(ctx.dom.node(cid).kind, NodeKind::Comment(_))
                || (matches!(ctx.dom.node(cid).kind, NodeKind::Element(_))
                    && cstyle.display == Display::None)
            {
                cur = ctx.dom.node(cid).next_sibling;
                continue;
            }
            if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) && is_out_of_flow(cstyle) {
                child_elem_idx += 1;
                out_of_flow.push((cid, child_elem_idx));
                cur = ctx.dom.node(cid).next_sibling;
                continue;
            }

            if is_in_flow_block_level(ctx, cid) {
                if cstyle.float_mode != FloatMode::None {
                    child_elem_idx += 1;
                    let lb = layout_float_candidate(
                        ctx,
                        cid,
                        child_elem_idx,
                        available_cw,
                        definite_ch,
                        child_pos_cb,
                    );
                    let fctx = active_floats.get_or_insert_with(FloatContext::default);
                    let (placed_lb, placed_x, outer_w) = commit_float_box(
                        ctx,
                        fctx,
                        lb,
                        available_cw,
                        cursor_y + prev_margin_bottom,
                        geom.content_x,
                        geom.content_x + available_cw,
                    );
                    if cstyle.float_mode == FloatMode::Left {
                        max_child_right = max_child_right.max(placed_x + outer_w);
                    }
                    children_boxes.push(placed_lb);
                    cur = ctx.dom.node(cid).next_sibling;
                    continue;
                }

                let can_parallel = active_floats.is_none()
                    && ctx.allow_parallel
                    && ctx.dom.node_count() >= PARALLEL_LAYOUT_THRESHOLD
                    && std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(1)
                        > 1;
                if can_parallel {
                    let mut run: Vec<(NodeId, usize)> = Vec::new();
                    let mut scan = Some(cid);
                    let mut next_elem_idx = child_elem_idx;
                    while let Some(sid) = scan {
                        let sstyle = &ctx.styles[sid.0];
                        if matches!(ctx.dom.node(sid).kind, NodeKind::Comment(_))
                            || (matches!(ctx.dom.node(sid).kind, NodeKind::Element(_))
                                && sstyle.display == Display::None)
                        {
                            scan = ctx.dom.node(sid).next_sibling;
                            continue;
                        }
                        if is_in_flow_block_level(ctx, sid)
                            && sstyle.float_mode == FloatMode::None
                            && sstyle.clear_mode == ClearMode::None
                        {
                            next_elem_idx += 1;
                            run.push((sid, next_elem_idx));
                            scan = ctx.dom.node(sid).next_sibling;
                        } else if matches!(ctx.dom.node(sid).kind, NodeKind::Text(ref t) if t.trim().is_empty())
                        {
                            scan = ctx.dom.node(sid).next_sibling;
                        } else {
                            break;
                        }
                    }
                    if run.len() >= PARALLEL_MIN_BLOCK_RUN {
                        child_elem_idx = next_elem_idx;
                        let parent_shrink_auto_w = shrink_to_fit
                            && geom.explicit_cw.is_none()
                            && forced_border_width.is_none();
                        layout_block_run_parallel(
                            ctx,
                            &run,
                            geom.content_x,
                            &mut cursor_y,
                            &mut prev_margin_bottom,
                            available_cw,
                            definite_ch,
                            child_pos_cb,
                            parent_shrink_auto_w,
                            &mut max_child_right,
                            &mut children_boxes,
                        );
                        cur = scan;
                        continue;
                    }
                }
                child_elem_idx += 1;
                let child_mt =
                    resolve_len_auto(cstyle.margin_top, available_cw, ctx).unwrap_or(0.0);
                let hyp_border_y = cursor_y + collapse_margins(prev_margin_bottom, child_mt);
                let mut start_border_y = hyp_border_y;
                if cstyle.clear_mode != ClearMode::None {
                    if let Some(ref fctx) = *active_floats {
                        start_border_y = fctx.clearance_y(cstyle.clear_mode, hyp_border_y);
                    }
                }
                let child_shrink = shrink_to_fit
                    && geom.explicit_cw.is_none()
                    && forced_border_width.is_none()
                    && matches!(cstyle.width, LengthOrAuto::Auto);
                let child_is_bfc = is_bfc_root(cstyle) || is_replaced_elem(ctx, cid);
                let child_box = if child_is_bfc
                    && active_floats.as_ref().is_some_and(|f| !f.is_empty())
                {
                    let fctx = active_floats.as_ref().expect("checked is_some");
                    layout_bfc_beside_floats(
                        ctx,
                        fctx,
                        cid,
                        child_elem_idx,
                        geom.content_x,
                        available_cw,
                        definite_ch,
                        child_pos_cb,
                        child_shrink,
                        start_border_y,
                    )
                } else if !child_is_bfc && cstyle.display == Display::Block {
                    layout_block_node_in_bfc(
                        ctx,
                        cid,
                        child_elem_idx,
                        geom.content_x,
                        start_border_y - child_mt,
                        available_cw,
                        definite_ch,
                        child_pos_cb,
                        None,
                        child_shrink,
                        Some(active_floats),
                    )
                } else {
                    layout_node(
                        ctx,
                        cid,
                        child_elem_idx,
                        geom.content_x,
                        start_border_y - child_mt,
                        available_cw,
                        definite_ch,
                        child_pos_cb,
                        None,
                        None,
                        child_shrink,
                    )
                };
                cursor_y = child_box.rect.y + child_box.rect.height;
                prev_margin_bottom = child_box.margin.bottom;
                max_child_right = max_child_right.max(child_box.rect.x + child_box.rect.width);
                children_boxes.push(child_box);
                cur = ctx.dom.node(cid).next_sibling;
            } else {
                let start = cid;
                let mut only_ws = true;
                let mut scan_inline = Some(cid);
                while let Some(sid) = scan_inline {
                    if is_in_flow_block_level(ctx, sid) {
                        break;
                    }
                    let sstyle = &ctx.styles[sid.0];
                    if matches!(ctx.dom.node(sid).kind, NodeKind::Element(_))
                        && sstyle.display != Display::None
                    {
                        child_elem_idx += 1;
                        if is_out_of_flow(sstyle) {
                            out_of_flow.push((sid, child_elem_idx));
                        } else {
                            only_ws = false;
                        }
                    } else if let NodeKind::Text(t) = &ctx.dom.node(sid).kind {
                        if !t.trim().is_empty()
                            || (!t.is_empty()
                                && matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap))
                        {
                            only_ws = false;
                        }
                    }
                    scan_inline = ctx.dom.node(sid).next_sibling;
                }
                let stop = scan_inline;
                cur = stop;

                if !only_ws {
                    let inline_y = cursor_y + prev_margin_bottom;
                    let ellipsis = matches!(style.white_space, WhiteSpace::Nowrap)
                        && style.overflow != Overflow::Visible
                        && style.text_overflow == TextOverflow::Ellipsis;
                    let (frags, used_h, used_w) = layout_inline_range(
                        ctx,
                        start,
                        stop,
                        geom.content_x,
                        inline_y,
                        available_cw,
                        child_pos_cb,
                        style.text_align,
                        style.white_space,
                        ellipsis,
                        active_floats,
                    );
                    if used_h > 0.0 {
                        cursor_y = inline_y + used_h;
                        prev_margin_bottom = 0.0;
                    }
                    if !frags.is_empty() || used_h > 0.0 {
                        let anon = LayoutBox {
                            node_id: None,
                            box_type: BoxType::AnonymousBlock,
                            rect: Rect::new(geom.content_x, inline_y, available_cw, used_h),
                            padding_rect: Rect::new(geom.content_x, inline_y, available_cw, used_h),
                            content_rect: Rect::new(geom.content_x, inline_y, available_cw, used_h),
                            margin: EdgeOffsets::default(),
                            padding: EdgeOffsets::default(),
                            border: EdgeOffsets::default(),
                            is_fixed: false,
                            z_index: 0,
                            has_z_index: false,
                            max_scroll_y: 0.0,
                            image_src: None,
                            children: Vec::new(),
                            inline_items: frags,
                            cull: CullBounds::default(),
                        };
                        max_inline_used_width = max_inline_used_width.max(used_w);
                        children_boxes.push(anon);
                    }
                }
            }
        }
        cursor_y += prev_margin_bottom;
    }

    let final_cw = if shrink_to_fit && geom.explicit_cw.is_none() && forced_border_width.is_none()
    {
        let child_max_w = (max_child_right - geom.content_x).max(max_inline_used_width);
        let desired_bw = child_max_w + geom.padding.horizontal() + geom.border.horizontal();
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

    let mut auto_ch = (cursor_y - geom.content_y).max(0.0);
    if is_bfc {
        if let Some(ref fctx) = *active_floats {
            if !fctx.is_empty() {
                auto_ch = auto_ch.max(fctx.max_bottom() - geom.content_y);
            }
        }
    }
    let final_ch = resolve_explicit_height(
        style,
        &geom.padding,
        &geom.border,
        None,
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
        box_type: if style.display == Display::InlineBlock {
            BoxType::InlineBlock
        } else {
            BoxType::Block
        },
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
        inline_items,
        cull: CullBounds::default(),
    };

    finalize_scroll_extent(&mut lb, style);
    let (dx, dy) = compute_relative_offset(style, containing_width, border_h, ctx);
    lb.translate(dx, dy);
    lb
}

#[inline]
fn is_replaced_elem(ctx: &LayoutContext, id: NodeId) -> bool {
    ctx.dom.node(id).as_element().is_some_and(|el| {
        matches!(
            el.tag.as_str(),
            "img" | "svg" | "input" | "textarea" | "select"
        )
    })
}

#[inline]
fn is_in_flow_block_level(ctx: &LayoutContext, id: NodeId) -> bool {
    match &ctx.dom.node(id).kind {
        NodeKind::Element(_) => {
            let st = &ctx.styles[id.0];
            !is_out_of_flow(st)
                && matches!(
                    st.display,
                    Display::Block | Display::Flex | Display::Grid | Display::Table
                )
        }
        _ => false,
    }
}

#[inline]
pub(super) fn collapse_margins(m1: f32, m2: f32) -> f32 {
    if m1 >= 0.0 && m2 >= 0.0 {
        m1.max(m2)
    } else if m1 < 0.0 && m2 < 0.0 {
        m1.min(m2)
    } else {
        m1 + m2
    }
}
