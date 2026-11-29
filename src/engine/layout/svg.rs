use super::geometry::{
    compute_box_geometry, compute_relative_offset, resolve_definite_content_height, z_info,
};
use super::{BoxType, CullBounds, InlineFragment, LayoutBox, LayoutContext};
use crate::engine::arena::NodeId;
use crate::engine::css::{parse_color, Display, Position};
use crate::engine::dom::ElementData;
use crate::engine::{Color, DisplayCommand, Rect};

const MAX_SVG_SEGMENTS: usize = 2048;

#[derive(Clone, Copy)]
struct SvgPaint {
    fill: Option<Color>,
    stroke: Option<Color>,
    stroke_width: f32,
    dx: f32,
    dy: f32,
}

impl Default for SvgPaint {
    fn default() -> Self {
        Self {
            fill: Some(Color::rgb(0, 0, 0)),
            stroke: None,
            stroke_width: 1.0,
            dx: 0.0,
            dy: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct SvgViewport {
    off_x: f32,
    off_y: f32,
    scale: f32,
    clip_min_y: f32,
    clip_max_y: f32,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_svg_node(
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

    let viewbox = el.attr("viewbox").and_then(parse_viewbox);
    let html_w = el.attr("width").and_then(|s| parse_svg_dim(s, style.font_size));
    let html_h = el.attr("height").and_then(|s| parse_svg_dim(s, style.font_size));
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

    let vb_aspect = viewbox
        .filter(|vb| vb.3 > 0.0)
        .map(|vb| vb.2 / vb.3)
        .unwrap_or(1.0);
    let (cw, ch) = match (css_w, css_h) {
        (Some(w), Some(h)) => (w.max(0.0), h.max(0.0)),
        (Some(w), None) => (w.max(0.0), (w / vb_aspect).max(0.0)),
        (None, Some(h)) => ((h * vb_aspect).max(0.0), h.max(0.0)),
        (None, None) => match viewbox {
            Some((_, _, vw, vh)) if vw <= 64.0 && vh <= 64.0 => (vw.max(1.0), vh.max(1.0)),
            Some((_, _, vw, vh)) => {
                let s = 24.0 / vw.max(vh);
                ((vw * s).max(1.0), (vh * s).max(1.0))
            }
            None => {
                let base = style.font_size.clamp(16.0, 24.0);
                (base, base)
            }
        },
    };

    let (vx, vy, vw, vh) = viewbox.unwrap_or((0.0, 0.0, cw.max(1.0), ch.max(1.0)));
    let scale = if vw > 0.0 && vh > 0.0 {
        (cw / vw).min(ch / vh)
    } else {
        1.0
    };
    let vp = SvgViewport {
        off_x: geom.content_x + (cw - vw * scale) * 0.5 - vx * scale,
        off_y: geom.content_y + (ch - vh * scale) * 0.5 - vy * scale,
        scale,
        clip_min_y: geom.content_y,
        clip_max_y: geom.content_y + ch,
    };

    let mut inline_items = Vec::new();
    if cw > 0.0 && ch > 0.0 {
        let root_paint = apply_svg_attrs(el, SvgPaint::default());
        collect_svg_children(ctx, node_id, root_paint, vp, &mut inline_items);
    }

    let border_w = cw + geom.padding.horizontal() + geom.border.horizontal();
    let border_h = ch + geom.padding.vertical() + geom.border.vertical();
    let (z_index, has_z_index) = z_info(style);

    let mut lb = LayoutBox {
        node_id: Some(node_id),
        box_type: BoxType::Svg,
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
        image_src: None,
        children: Vec::new(),
        inline_items,
        cull: CullBounds::default(),
    };
    let (dx, dy) = compute_relative_offset(style, containing_width, border_h, ctx);
    lb.translate(dx, dy);
    lb
}

fn collect_svg_children(
    ctx: &LayoutContext,
    parent_id: NodeId,
    paint: SvgPaint,
    vp: SvgViewport,
    out: &mut Vec<InlineFragment>,
) {
    let mut cur = ctx.dom.node(parent_id).first_child;
    while let Some(cid) = cur {
        if out.len() >= MAX_SVG_SEGMENTS {
            break;
        }
        if let Some(el) = ctx.dom.node(cid).as_element() {
            if ctx.styles[cid.0].display == Display::None
                || matches!(
                    el.tag.as_str(),
                    "defs" | "symbol" | "clippath" | "lineargradient" | "radialgradient"
                        | "mask" | "pattern" | "title" | "desc" | "style" | "metadata" | "marker"
                )
            {
                cur = ctx.dom.node(cid).next_sibling;
                continue;
            }
            let cur_paint = apply_svg_attrs(el, paint);
            let tx = |x: f32| vp.off_x + (x + cur_paint.dx) * vp.scale;
            let ty = |y: f32| vp.off_y + (y + cur_paint.dy) * vp.scale;
            let scale = vp.scale;
            let sw = (cur_paint.stroke_width * scale).max(0.5);

            match el.tag.as_str() {
                "g" => collect_svg_children(ctx, cid, cur_paint, vp, out),
                "rect" => {
                    let x = el.attr("x").and_then(parse_svg_len).unwrap_or(0.0);
                    let y = el.attr("y").and_then(parse_svg_len).unwrap_or(0.0);
                    let w = el.attr("width").and_then(parse_svg_len).unwrap_or(0.0).max(0.0);
                    let h = el.attr("height").and_then(parse_svg_len).unwrap_or(0.0).max(0.0);
                    let r = el
                        .attr("rx")
                        .or_else(|| el.attr("ry"))
                        .and_then(parse_svg_len)
                        .unwrap_or(0.0)
                        .max(0.0)
                        * scale;
                    let rect = Rect::new(tx(x), ty(y), w * scale, h * scale);
                    if w > 0.0 && h > 0.0 {
                        if let Some(fill) = cur_paint.fill.filter(|c| c.a > 0) {
                            out.push(InlineFragment::Vector(DisplayCommand::SolidRect {
                                rect,
                                color: fill,
                                border_radius: r,
                            }));
                        }
                        if let Some(stroke) = cur_paint.stroke.filter(|c| c.a > 0) {
                            out.push(InlineFragment::Vector(DisplayCommand::Border {
                                rect,
                                width: sw,
                                color: stroke,
                            }));
                        }
                    }
                }
                "circle" => {
                    let cx = el.attr("cx").and_then(parse_svg_len).unwrap_or(0.0);
                    let cy = el.attr("cy").and_then(parse_svg_len).unwrap_or(0.0);
                    let r = el.attr("r").and_then(parse_svg_len).unwrap_or(0.0).max(0.0);
                    if r > 0.0 {
                        out.push(InlineFragment::Vector(DisplayCommand::Circle {
                            cx: tx(cx),
                            cy: ty(cy),
                            rx: r * scale,
                            ry: r * scale,
                            fill: cur_paint.fill.unwrap_or(Color::rgba(0, 0, 0, 0)),
                            stroke: cur_paint.stroke.unwrap_or(Color::rgba(0, 0, 0, 0)),
                            stroke_width: if cur_paint.stroke.is_some() { sw } else { 0.0 },
                        }));
                    }
                }
                "ellipse" => {
                    let cx = el.attr("cx").and_then(parse_svg_len).unwrap_or(0.0);
                    let cy = el.attr("cy").and_then(parse_svg_len).unwrap_or(0.0);
                    let rx = el.attr("rx").and_then(parse_svg_len).unwrap_or(0.0).max(0.0);
                    let ry = el.attr("ry").and_then(parse_svg_len).unwrap_or(0.0).max(0.0);
                    if rx > 0.0 && ry > 0.0 {
                        out.push(InlineFragment::Vector(DisplayCommand::Circle {
                            cx: tx(cx),
                            cy: ty(cy),
                            rx: rx * scale,
                            ry: ry * scale,
                            fill: cur_paint.fill.unwrap_or(Color::rgba(0, 0, 0, 0)),
                            stroke: cur_paint.stroke.unwrap_or(Color::rgba(0, 0, 0, 0)),
                            stroke_width: if cur_paint.stroke.is_some() { sw } else { 0.0 },
                        }));
                    }
                }
                "line" => {
                    let x1 = el.attr("x1").and_then(parse_svg_len).unwrap_or(0.0);
                    let y1 = el.attr("y1").and_then(parse_svg_len).unwrap_or(0.0);
                    let x2 = el.attr("x2").and_then(parse_svg_len).unwrap_or(0.0);
                    let y2 = el.attr("y2").and_then(parse_svg_len).unwrap_or(0.0);
                    let col = cur_paint.stroke.or(cur_paint.fill).unwrap_or(Color::rgba(0, 0, 0, 0));
                    if col.a > 0 {
                        out.push(InlineFragment::Vector(DisplayCommand::Line {
                            x1: tx(x1),
                            y1: ty(y1),
                            x2: tx(x2),
                            y2: ty(y2),
                            color: col,
                            width: sw,
                        }));
                    }
                }
                "polyline" | "polygon" => {
                    let closed = el.tag == "polygon";
                    let pts = parse_points(el.attr("points").unwrap_or(""));
                    if pts.len() >= 2 {
                        let mapped: Vec<(f32, f32)> =
                            pts.into_iter().map(|(x, y)| (tx(x), ty(y))).collect();
                        if closed {
                            emit_polygon_fill(
                                &mapped,
                                cur_paint.fill,
                                vp.clip_min_y,
                                vp.clip_max_y,
                                out,
                            );
                        }
                        emit_polyline_stroke(&mapped, closed, &cur_paint, sw, &vp, out);
                    }
                }
                "path" => {
                    let subpaths = parse_svg_path(el.attr("d").unwrap_or(""));
                    for (pts, closed) in subpaths {
                        if pts.len() >= 2 {
                            let mapped: Vec<(f32, f32)> =
                                pts.into_iter().map(|(x, y)| (tx(x), ty(y))).collect();
                            if closed {
                                emit_polygon_fill(
                                    &mapped,
                                    cur_paint.fill,
                                    vp.clip_min_y,
                                    vp.clip_max_y,
                                    out,
                                );
                            }
                            emit_polyline_stroke(&mapped, closed, &cur_paint, sw, &vp, out);
                        }
                    }
                }
                _ => {}
            }
        }
        cur = ctx.dom.node(cid).next_sibling;
    }
}

fn emit_polyline_stroke(
    pts: &[(f32, f32)],
    closed: bool,
    paint: &SvgPaint,
    sw: f32,
    vp: &SvgViewport,
    out: &mut Vec<InlineFragment>,
) {
    let col = paint
        .stroke
        .or(if closed { paint.fill } else { None })
        .unwrap_or(Color::rgba(0, 0, 0, 0));
    if col.a == 0 {
        return;
    }
    let count = if closed { pts.len() } else { pts.len() - 1 };
    let pad = sw * 0.5;
    for i in 0..count {
        if out.len() >= MAX_SVG_SEGMENTS {
            break;
        }
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % pts.len()];
        if (y1 + pad < vp.clip_min_y && y2 + pad < vp.clip_min_y)
            || (y1 - pad > vp.clip_max_y && y2 - pad > vp.clip_max_y)
        {
            continue;
        }
        out.push(InlineFragment::Vector(DisplayCommand::Line {
            x1,
            y1,
            x2,
            y2,
            color: col,
            width: sw,
        }));
    }
}

fn emit_polygon_fill(
    pts: &[(f32, f32)],
    fill: Option<Color>,
    clip_min_y: f32,
    clip_max_y: f32,
    out: &mut Vec<InlineFragment>,
) {
    let Some(col) = fill.filter(|c| c.a > 0) else {
        return;
    };
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for &(_, y) in pts {
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    if !min_y.is_finite() || !max_y.is_finite() || max_y - min_y < 1.0 {
        return;
    }
    min_y = min_y.max(clip_min_y);
    max_y = max_y.min(clip_max_y);
    if !min_y.is_finite() || !max_y.is_finite() || max_y < min_y {
        return;
    }
    let y0 = min_y.ceil() as i32;
    let y1 = (max_y.floor() as i32).min(y0.saturating_add(4096));
    let mut xs = Vec::with_capacity(8);
    let n = pts.len();
    for yi in y0..=y1 {
        if out.len() >= MAX_SVG_SEGMENTS {
            break;
        }
        let sy = yi as f32 + 0.5;
        xs.clear();
        for i in 0..n {
            let (ax, ay) = pts[i];
            let (bx, by) = pts[(i + 1) % n];
            if (ay <= sy && by > sy) || (by <= sy && ay > sy) {
                let t = (sy - ay) / (by - ay);
                xs.push(ax + t * (bx - ax));
            }
        }
        xs.sort_by(f32::total_cmp);
        for &[x1, x2] in xs.as_chunks::<2>().0 {
            if out.len() >= MAX_SVG_SEGMENTS {
                break;
            }
            if x2 > x1 + 0.2 {
                out.push(InlineFragment::Vector(DisplayCommand::Line {
                    x1,
                    y1: sy,
                    x2,
                    y2: sy,
                    color: col,
                    width: 1.2,
                }));
            }
        }
    }
}

fn apply_svg_attrs(el: &ElementData, mut p: SvgPaint) -> SvgPaint {
    if let Some(f) = el.attr("fill") {
        let ft = f.trim();
        if ft.eq_ignore_ascii_case("none") || ft.eq_ignore_ascii_case("transparent") {
            p.fill = None;
        } else if let Some(c) = parse_color(ft) {
            p.fill = Some(c);
        }
    }
    if let Some(s) = el.attr("stroke") {
        let st = s.trim();
        if st.eq_ignore_ascii_case("none") || st.eq_ignore_ascii_case("transparent") {
            p.stroke = None;
        } else if let Some(c) = parse_color(st) {
            p.stroke = Some(c);
        }
    }
    if let Some(sw) = el.attr("stroke-width").and_then(parse_svg_len) {
        p.stroke_width = sw.max(0.0);
    }
    if let Some(tr) = el.attr("transform") {
        if let Some((tx, ty)) = parse_translate(tr) {
            p.dx += tx;
            p.dy += ty;
        }
    }
    p
}

fn parse_translate(s: &str) -> Option<(f32, f32)> {
    let low = s.to_ascii_lowercase();
    let idx = low.find("translate(")?;
    let rest = &s[idx + 10..];
    let end = rest.find(')')?;
    let nums = parse_number_list(&rest[..end]);
    match nums.as_slice() {
        [x] => Some((*x, 0.0)),
        [x, y, ..] => Some((*x, *y)),
        _ => None,
    }
}

fn parse_viewbox(s: &str) -> Option<(f32, f32, f32, f32)> {
    let nums = parse_number_list(s);
    if nums.len() >= 4 && nums[2] > 0.0 && nums[3] > 0.0 {
        Some((nums[0], nums[1], nums[2], nums[3]))
    } else {
        None
    }
}

fn parse_svg_dim(s: &str, font_size: f32) -> Option<f32> {
    let t = s.trim();
    let b = t.as_bytes();
    if b.is_empty() || b.last() == Some(&b'%') {
        return None;
    }
    let (num_str, mult) = if b.len() >= 3 && b[b.len() - 3..].eq_ignore_ascii_case(b"rem") {
        (t[..b.len() - 3].trim(), 16.0)
    } else if b.len() >= 2 && b[b.len() - 2..].eq_ignore_ascii_case(b"em") {
        (t[..b.len() - 2].trim(), font_size.max(1.0))
    } else if b.len() >= 2 && b[b.len() - 2..].eq_ignore_ascii_case(b"px") {
        (t[..b.len() - 2].trim(), 1.0)
    } else {
        (t, 1.0)
    };
    num_str
        .parse::<f32>()
        .ok()
        .map(|v| v * mult)
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_svg_len(s: &str) -> Option<f32> {
    let t = s.trim().trim_end_matches("px").trim();
    t.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_points(s: &str) -> Vec<(f32, f32)> {
    let nums = parse_number_list(s);
    nums.as_chunks::<2>()
        .0
        .iter()
        .map(|&[x, y]| (x, y))
        .collect()
}

fn parse_number_list(s: &str) -> Vec<f32> {
    s.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .collect()
}

fn parse_svg_path(d: &str) -> Vec<(Vec<(f32, f32)>, bool)> {
    let mut subpaths = Vec::new();
    let mut cur_pts: Vec<(f32, f32)> = Vec::new();
    let mut cx = 0.0_f32;
    let mut cy = 0.0_f32;
    let mut start_x = 0.0_f32;
    let mut start_y = 0.0_f32;

    let bytes = d.as_bytes();
    let mut i = 0usize;
    let mut cmd: Option<u8> = None;

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let b = bytes[i];
        if b.is_ascii_alphabetic() {
            cmd = Some(b);
            i += 1;
            if b == b'Z' || b == b'z' {
                if !cur_pts.is_empty() {
                    subpaths.push((std::mem::take(&mut cur_pts), true));
                }
                cx = start_x;
                cy = start_y;
                cmd = None;
            }
            continue;
        }
        let Some(c) = cmd else {
            break;
        };
        match c {
            b'M' | b'm' => {
                let Some((x, n1)) = next_svg_num(d, i) else { break; };
                let Some((y, n2)) = next_svg_num(d, n1) else { break; };
                i = n2;
                if !cur_pts.is_empty() {
                    subpaths.push((std::mem::take(&mut cur_pts), false));
                }
                if c == b'm' { cx += x; cy += y; } else { cx = x; cy = y; }
                start_x = cx;
                start_y = cy;
                cur_pts.push((cx, cy));
                cmd = Some(if c == b'm' { b'l' } else { b'L' });
            }
            b'L' | b'l' => {
                let Some((x, n1)) = next_svg_num(d, i) else { break; };
                let Some((y, n2)) = next_svg_num(d, n1) else { break; };
                i = n2;
                if c == b'l' { cx += x; cy += y; } else { cx = x; cy = y; }
                if cur_pts.is_empty() { cur_pts.push((start_x, start_y)); }
                cur_pts.push((cx, cy));
            }
            b'H' | b'h' => {
                let Some((x, n1)) = next_svg_num(d, i) else { break; };
                i = n1;
                cx = if c == b'h' { cx + x } else { x };
                if cur_pts.is_empty() { cur_pts.push((start_x, start_y)); }
                cur_pts.push((cx, cy));
            }
            b'V' | b'v' => {
                let Some((y, n1)) = next_svg_num(d, i) else { break; };
                i = n1;
                cy = if c == b'v' { cy + y } else { y };
                if cur_pts.is_empty() { cur_pts.push((start_x, start_y)); }
                cur_pts.push((cx, cy));
            }
            _ => {
                if let Some((_, ni)) = next_svg_num(d, i) { i = ni; } else { i += 1; }
            }
        }
    }
    if !cur_pts.is_empty() {
        subpaths.push((cur_pts, false));
    }
    subpaths
}

fn next_svg_num(d: &str, mut i: usize) -> Option<(f32, usize)> {
    let bytes = d.as_bytes();
    while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
        i += 1;
    }
    let start = i;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            seen_digit = true;
            i += 1;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if !seen_digit {
        return None;
    }
    let v: f32 = d[start..i].parse().ok()?;
    v.is_finite().then_some((v, i))
}
