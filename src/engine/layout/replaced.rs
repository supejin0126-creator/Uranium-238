use super::geometry::{
    compute_box_geometry, compute_relative_offset, resolve_definite_content_height,
    resolve_explicit_height, z_info,
};
use super::{BoxType, CullBounds, InlineFragment, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::Position;
use crate::engine::dom::{DomTree, ElementData};
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DisplayCommand, Rect};

fn parse_html_px(s: &str) -> Option<f32> {
    let t = s.trim();
    let b = t.as_bytes();
    let num = if b.len() >= 2 && b[b.len() - 2..].eq_ignore_ascii_case(b"px") {
        t[..b.len() - 2].trim()
    } else {
        t
    };
    num.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_image_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    el: &ElementData,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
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
    let src = crate::engine::real_web::resolve_image_src_attr(ctx.dom, node_id, el).unwrap_or_default();
    let html_w = el.attr("width").and_then(parse_html_px);
    let html_h = el.attr("height").and_then(parse_html_px);

    let (intr_w, intr_h) = if let Some(&(w, h)) = ctx.image_sizes.get(&src) {
        if w > 0 && h > 0 {
            (w as f32, h as f32)
        } else {
            (120.0, 80.0)
        }
    } else {
        match (html_w, html_h) {
            (Some(w), Some(h)) => (w.max(1.0), h.max(1.0)),
            (Some(w), None) => (w.max(1.0), (w * 0.75).max(1.0)),
            (None, Some(h)) => ((h * 1.5).max(1.0), h.max(1.0)),
            (None, None) => (120.0, 80.0),
        }
    };

    let css_w = geom.explicit_cw.or(html_w);
    let css_h = resolve_definite_content_height(
        style,
        &geom.padding,
        &geom.border,
        forced_border_height,
        containing_height,
        ctx,
    )
    .or(html_h);

    let (mut cw, mut ch) = match (css_w, css_h) {
        (Some(w), Some(h)) => (w.max(0.0), h.max(0.0)),
        (Some(w), None) => {
            let h = if intr_w > 0.0 {
                w * (intr_h / intr_w)
            } else {
                intr_h
            };
            (w.max(0.0), h.max(0.0))
        }
        (None, Some(h)) => {
            let w = if intr_h > 0.0 {
                h * (intr_w / intr_h)
            } else {
                intr_w
            };
            (w.max(0.0), h.max(0.0))
        }
        (None, None) => (intr_w, intr_h),
    };

    if (css_w.is_none() && css_h.is_none()) || (geom.explicit_cw.is_none() && style.max_width.is_some()) {
        let max_cw = geom.available_cw;
        if cw > max_cw && max_cw > 0.0 {
            let scale = max_cw / cw;
            cw = max_cw;
            ch *= scale;
        }
    }

    let border_w = cw + geom.padding.horizontal() + geom.border.horizontal();
    let border_h = ch + geom.padding.vertical() + geom.border.vertical();
    let (z_index, has_z_index) = z_info(style);

    let mut lb = LayoutBox {
        node_id: Some(node_id),
        box_type: BoxType::Image,
        rect: Rect::new(geom.box_x, geom.box_y, border_w, border_h),
        padding_rect: Rect::new(
            geom.box_x + geom.border.left,
            geom.box_y + geom.border.top,
            border_w - geom.border.horizontal(),
            border_h - geom.border.vertical(),
        ),
        content_rect: Rect::new(geom.content_x, geom.content_y, cw, ch),
        margin: geom.margin,
        padding: geom.padding,
        border: geom.border,
        is_fixed: style.position == Position::Fixed,
        z_index,
        has_z_index,
        max_scroll_y: 0.0,
        image_src: Some(src),
        children: Vec::new(),
        inline_items: Vec::new(),
        cull: CullBounds::default(),
    };
    let (dx, dy) = compute_relative_offset(style, containing_width, border_h, ctx);
    lb.translate(dx, dy);
    lb
}

#[inline]
pub(crate) fn is_button_input_type(ty: &str) -> bool {
    ty.eq_ignore_ascii_case("submit")
        || ty.eq_ignore_ascii_case("button")
        || ty.eq_ignore_ascii_case("reset")
}

#[inline]
pub(crate) fn is_check_input_type(ty: &str) -> bool {
    ty.eq_ignore_ascii_case("checkbox") || ty.eq_ignore_ascii_case("radio")
}

#[inline]
pub(crate) fn is_non_text_input_type(ty: &str) -> bool {
    ty.eq_ignore_ascii_case("hidden") || is_button_input_type(ty) || is_check_input_type(ty)
}

/// Collects `(value, label)` pairs and initial selected index for a `<select>` element.
pub(crate) fn collect_select_options(
    dom: &DomTree,
    select_id: NodeId,
) -> (Vec<(String, String)>, usize) {
    let mut opts = Vec::new();
    let mut initial_selected = 0usize;
    let mut stack = vec![select_id];
    let mut children = Vec::new();
    while let Some(id) = stack.pop() {
        children.clear();
        let mut c = dom.node(id).last_child;
        while let Some(cid) = c {
            children.push(cid);
            c = dom.node(cid).prev_sibling;
        }
        for &cid in &children {
            stack.push(cid);
        }
        if id != select_id {
            if let Some(el) = dom.node(id).as_element() {
                if el.tag == "option" {
                    let raw_label = dom.collect_text(id).trim().to_owned();
                    let val = el
                        .attr("value")
                        .map(str::to_owned)
                        .unwrap_or_else(|| raw_label.clone());
                    let display = if raw_label.is_empty() {
                        val.clone()
                    } else {
                        raw_label
                    };
                    if el.attr("selected").is_some() {
                        initial_selected = opts.len();
                    }
                    opts.push((val, display));
                }
            }
        }
    }
    if initial_selected >= opts.len() {
        initial_selected = 0;
    }
    (opts, initial_selected)
}

#[inline]
fn push_caret_fragment(
    inline_items: &mut Vec<InlineFragment>,
    node_id: NodeId,
    x: f32,
    y: f32,
    style: &ComputedStyle,
) {
    inline_items.push(InlineFragment::BoxBg {
        node_id,
        rect: Rect::new(x, y + 1.0, 1.5, (style.line_height_px - 2.0).max(8.0)),
        bg_color: style.color,
        border_color: Color::rgba(0, 0, 0, 0),
        border_width: 0.0,
        border_radius: 0.0,
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_form_control_node(
    ctx: &LayoutContext,
    node_id: NodeId,
    el: &ElementData,
    origin_x: f32,
    origin_y: f32,
    containing_width: f32,
    containing_height: Option<f32>,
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
    let ty = el.attr("type").unwrap_or("text");
    let is_button_input = el.tag == "input" && is_button_input_type(ty);
    let is_check_input = el.tag == "input" && is_check_input_type(ty);

    let mut inline_items = Vec::new();
    let final_cw;
    let final_ch;

    if is_check_input {
        final_cw = geom.explicit_cw.unwrap_or(14.0);
        final_ch = resolve_explicit_height(
            style,
            &geom.padding,
            &geom.border,
            forced_border_height,
            containing_height,
            14.0,
            ctx,
        );
        if ctx.checked_nodes.contains(&node_id) {
            if ty.eq_ignore_ascii_case("radio") {
                inline_items.push(InlineFragment::Vector(DisplayCommand::Circle {
                    cx: geom.content_x + final_cw * 0.5,
                    cy: geom.content_y + final_ch * 0.5,
                    rx: ((final_cw - 6.0) * 0.5).max(3.0),
                    ry: ((final_ch - 6.0) * 0.5).max(3.0),
                    fill: Color::rgb(37, 99, 235),
                    stroke: Color::rgba(0, 0, 0, 0),
                    stroke_width: 0.0,
                }));
            } else {
                inline_items.push(InlineFragment::Vector(DisplayCommand::SolidRect {
                    rect: Rect::new(
                        geom.box_x + geom.border.left,
                        geom.box_y + geom.border.top,
                        final_cw + geom.padding.horizontal(),
                        final_ch + geom.padding.vertical(),
                    ),
                    color: Color::rgb(37, 99, 235),
                    border_radius: 2.0,
                }));
                let x1 = geom.content_x + final_cw * 0.18;
                let y1 = geom.content_y + final_ch * 0.52;
                let xm = geom.content_x + final_cw * 0.42;
                let ym = geom.content_y + final_ch * 0.78;
                let x2 = geom.content_x + final_cw * 0.84;
                let y2 = geom.content_y + final_ch * 0.24;
                let chk_col = Color::rgb(255, 255, 255);
                inline_items.push(InlineFragment::Vector(DisplayCommand::Line {
                    x1,
                    y1,
                    x2: xm,
                    y2: ym,
                    color: chk_col,
                    width: 2.0,
                }));
                inline_items.push(InlineFragment::Vector(DisplayCommand::Line {
                    x1: xm,
                    y1: ym,
                    x2,
                    y2,
                    color: chk_col,
                    width: 2.0,
                }));
            }
        }
    } else if el.tag == "select" {
        let (opts, init_idx) = collect_select_options(ctx.dom, node_id);
        let sel_idx = ctx
            .select_values
            .get(&node_id)
            .copied()
            .unwrap_or(init_idx)
            .min(opts.len().saturating_sub(1));
        let sel_label = opts.get(sel_idx).map(|(_, lbl)| lbl.as_str()).unwrap_or("");
        let arrow = " ▾";
        let display_text = if sel_label.is_empty() {
            "▾".to_owned()
        } else {
            format!("{sel_label}{arrow}")
        };
        let arrow_w = ctx.measure_text(arrow, style.font_size, style.bold);
        let max_opt_w = opts
            .iter()
            .map(|(_, lbl)| ctx.measure_text(lbl, style.font_size, style.bold))
            .fold(0.0_f32, f32::max);
        let intrinsic_cw = (max_opt_w + arrow_w + 8.0).max(80.0);
        final_cw = geom
            .explicit_cw
            .unwrap_or_else(|| intrinsic_cw.min(geom.available_cw));
        final_ch = resolve_explicit_height(
            style,
            &geom.padding,
            &geom.border,
            forced_border_height,
            containing_height,
            style.line_height_px,
            ctx,
        );
        let tw = ctx.measure_text(&display_text, style.font_size, style.bold);
        let ty_pos = geom.content_y + ((final_ch - style.line_height_px) * 0.5).max(0.0);
        inline_items.push(InlineFragment::Text {
            node_id,
            rect: Rect::new(geom.content_x, ty_pos, tw, style.line_height_px),
            text: display_text,
            color: style.color,
            font_size: style.font_size,
            bold: style.bold,
            underline: false,
            line_through: false,
        });
    } else if is_button_input {
        let label = el
            .attr("value")
            .filter(|v| !v.is_empty())
            .unwrap_or(if ty.eq_ignore_ascii_case("reset") {
                "Reset"
            } else {
                "Submit"
            });
        let tw = ctx.measure_text(label, style.font_size, style.bold);
        final_cw = geom
            .explicit_cw
            .unwrap_or_else(|| tw.min(geom.available_cw));
        final_ch = resolve_explicit_height(
            style,
            &geom.padding,
            &geom.border,
            forced_border_height,
            containing_height,
            style.line_height_px,
            ctx,
        );
        let tx = geom.content_x + ((final_cw - tw) * 0.5).max(0.0);
        let ty_pos = geom.content_y + ((final_ch - style.line_height_px) * 0.5).max(0.0);
        inline_items.push(InlineFragment::Text {
            node_id,
            rect: Rect::new(tx, ty_pos, tw, style.line_height_px),
            text: label.to_owned(),
            color: style.color,
            font_size: style.font_size,
            bold: style.bold,
            underline: false,
            line_through: false,
        });
    } else {
        // Text-like <input> or <textarea>
        let fallback_val = if el.tag == "textarea" {
            ctx.dom.collect_text(node_id)
        } else {
            el.attr("value").unwrap_or("").to_owned()
        };
        let state = ctx.form_values.get(&node_id);
        let raw_val = state.map(|s| s.value.as_str()).unwrap_or(&fallback_val);
        let is_password = state
            .map(|s| s.is_password)
            .unwrap_or_else(|| ty.eq_ignore_ascii_case("password"));
        let is_textarea = state
            .map(|s| s.is_textarea)
            .unwrap_or_else(|| el.tag == "textarea");
        let placeholder = state
            .map(|s| s.placeholder.as_str())
            .or_else(|| el.attr("placeholder"))
            .unwrap_or("");
        let cursor_chars = state
            .map(|s| s.cursor)
            .unwrap_or_else(|| raw_val.chars().count());

        final_cw = geom.explicit_cw.unwrap_or(geom.available_cw);
        let default_h = if is_textarea {
            style.line_height_px * 3.0
        } else {
            style.line_height_px
        };
        final_ch = resolve_explicit_height(
            style,
            &geom.padding,
            &geom.border,
            forced_border_height,
            containing_height,
            default_h,
            ctx,
        );

        let is_focused = ctx.focused_node == Some(node_id);
        let showing_placeholder = raw_val.is_empty() && !placeholder.is_empty();
        let display_text: String = if showing_placeholder {
            placeholder.to_owned()
        } else if is_password {
            "•".repeat(raw_val.chars().count())
        } else {
            raw_val.to_owned()
        };
        let text_col = if showing_placeholder {
            Color::rgb(148, 163, 184)
        } else {
            style.color
        };

        if !is_textarea {
            let prefix_chars = if showing_placeholder {
                0
            } else {
                cursor_chars.min(display_text.chars().count())
            };
            let prefix_w: f32 = display_text
                .chars()
                .take(prefix_chars)
                .map(|c| ctx.char_advance(c, style.font_size, style.bold))
                .sum();
            let scroll_x = if is_focused && prefix_w > final_cw - 4.0 {
                (prefix_w - (final_cw - 4.0)).max(0.0)
            } else {
                0.0
            };
            let text_y = geom.content_y + ((final_ch - style.line_height_px) * 0.5).max(0.0);
            if !display_text.is_empty() {
                let tw = ctx.measure_text(&display_text, style.font_size, style.bold);
                inline_items.push(InlineFragment::Text {
                    node_id,
                    rect: Rect::new(geom.content_x - scroll_x, text_y, tw, style.line_height_px),
                    text: display_text,
                    color: text_col,
                    font_size: style.font_size,
                    bold: style.bold,
                    underline: false,
                    line_through: false,
                });
            }
            if is_focused {
                let caret_x = geom.content_x + prefix_w - scroll_x;
                push_caret_fragment(&mut inline_items, node_id, caret_x, text_y, style);
            }
        } else {
            // Textarea: split lines by '\n'
            let mut line_y = geom.content_y;
            let mut char_offset = 0usize;
            let mut caret_pos: Option<(f32, f32)> = None;
            let lines_iter: Vec<&str> = display_text.split('\n').collect();
            for (idx, line) in lines_iter.iter().enumerate() {
                let line_chars = line.chars().count();
                if is_focused
                    && !showing_placeholder
                    && caret_pos.is_none()
                    && (cursor_chars <= char_offset + line_chars || idx + 1 == lines_iter.len())
                {
                    let local = cursor_chars.saturating_sub(char_offset).min(line_chars);
                    let pw: f32 = line
                        .chars()
                        .take(local)
                        .map(|c| ctx.char_advance(c, style.font_size, style.bold))
                        .sum();
                    caret_pos = Some((geom.content_x + pw, line_y));
                }
                if !line.is_empty() {
                    let tw = ctx.measure_text(line, style.font_size, style.bold);
                    inline_items.push(InlineFragment::Text {
                        node_id,
                        rect: Rect::new(geom.content_x, line_y, tw, style.line_height_px),
                        text: (*line).to_owned(),
                        color: text_col,
                        font_size: style.font_size,
                        bold: style.bold,
                        underline: false,
                        line_through: false,
                    });
                }
                char_offset += line_chars + 1;
                line_y += style.line_height_px;
            }
            if is_focused {
                let (cx, cy) = caret_pos.unwrap_or((geom.content_x, geom.content_y));
                push_caret_fragment(&mut inline_items, node_id, cx, cy, style);
            }
        }
    }

    let border_w = final_cw + geom.padding.horizontal() + geom.border.horizontal();
    let border_h = final_ch + geom.padding.vertical() + geom.border.vertical();
    let (z_index, has_z_index) = z_info(style);

    let mut lb = LayoutBox {
        node_id: Some(node_id),
        box_type: BoxType::FormControl,
        rect: Rect::new(geom.box_x, geom.box_y, border_w, border_h),
        padding_rect: Rect::new(
            geom.box_x + geom.border.left,
            geom.box_y + geom.border.top,
            border_w - geom.border.horizontal(),
            border_h - geom.border.vertical(),
        ),
        content_rect: Rect::new(geom.content_x, geom.content_y, final_cw, final_ch),
        margin: geom.margin,
        padding: geom.padding,
        border: geom.border,
        is_fixed: style.position == Position::Fixed,
        z_index,
        has_z_index,
        max_scroll_y: 0.0,
        image_src: None,
        children: Vec::new(),
        inline_items,
        cull: CullBounds::default(),
    };
    let (dx, dy) = compute_relative_offset(style, containing_width, border_h, ctx);
    lb.translate(dx, dy);
    lb
}

