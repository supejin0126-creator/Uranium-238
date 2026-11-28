use super::svg_raster::{extract_nums, parse_attr, parse_svg_len, PaintState, Rgba};

pub(super) struct Subpath {
    pts: Vec<[f32; 2]>,
    closed: bool,
}

/// Rasterizes an SVG `<rect>` primitive (with optional `rx`/`ry` corner radii).
pub(super) fn draw_rect(c: &mut SvgCanvas, st: PaintState, attrs: &[(&str, &str)]) {
    let x = parse_attr(attrs, "x").and_then(parse_svg_len).unwrap_or(0.0);
    let y = parse_attr(attrs, "y").and_then(parse_svg_len).unwrap_or(0.0);
    let w = parse_attr(attrs, "width").and_then(parse_svg_len).unwrap_or(0.0);
    let h = parse_attr(attrs, "height").and_then(parse_svg_len).unwrap_or(0.0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let rx = parse_attr(attrs, "rx").and_then(parse_svg_len).unwrap_or(0.0).min(w * 0.5);
    let ry = parse_attr(attrs, "ry").and_then(parse_svg_len).unwrap_or(rx).min(h * 0.5);
    let sub = if rx <= 0.01 && ry <= 0.01 {
        Subpath {
            pts: vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            closed: true,
        }
    } else {
        let mut pts = Vec::with_capacity(28);
        let corners = [
            (x + w - rx, y + ry, -std::f32::consts::FRAC_PI_2, 0.0),
            (x + w - rx, y + h - ry, 0.0, std::f32::consts::FRAC_PI_2),
            (x + rx, y + h - ry, std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
            (x + rx, y + ry, std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        ];
        for (cx, cy, a0, a1) in corners {
            for s in 0..=6 {
                let a = a0 + (a1 - a0) * (s as f32 / 6.0);
                pts.push([cx + rx * a.cos(), cy + ry * a.sin()]);
            }
        }
        Subpath { pts, closed: true }
    };
    rasterize_subpaths(c, st, &[sub]);
}

/// Rasterizes an SVG `<circle>` primitive.
pub(super) fn draw_circle(c: &mut SvgCanvas, st: PaintState, attrs: &[(&str, &str)]) {
    let cx = parse_attr(attrs, "cx").and_then(parse_svg_len).unwrap_or(0.0);
    let cy = parse_attr(attrs, "cy").and_then(parse_svg_len).unwrap_or(0.0);
    let r = parse_attr(attrs, "r").and_then(parse_svg_len).unwrap_or(0.0);
    if r > 0.0 {
        rasterize_subpaths(c, st, &[approx_ellipse(cx, cy, r, r)]);
    }
}

/// Rasterizes an SVG `<ellipse>` primitive.
pub(super) fn draw_ellipse(c: &mut SvgCanvas, st: PaintState, attrs: &[(&str, &str)]) {
    let cx = parse_attr(attrs, "cx").and_then(parse_svg_len).unwrap_or(0.0);
    let cy = parse_attr(attrs, "cy").and_then(parse_svg_len).unwrap_or(0.0);
    let rx = parse_attr(attrs, "rx").and_then(parse_svg_len).unwrap_or(0.0);
    let ry = parse_attr(attrs, "ry").and_then(parse_svg_len).unwrap_or(0.0);
    if rx > 0.0 && ry > 0.0 {
        rasterize_subpaths(c, st, &[approx_ellipse(cx, cy, rx, ry)]);
    }
}

fn approx_ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Subpath {
    let steps = 32usize;
    let pts = (0..steps)
        .map(|i| {
            let a = (i as f32 / steps as f32) * std::f32::consts::TAU;
            [cx + rx * a.cos(), cy + ry * a.sin()]
        })
        .collect();
    Subpath { pts, closed: true }
}

/// Rasterizes an SVG `<line>` primitive.
pub(super) fn draw_line(c: &mut SvgCanvas, st: PaintState, attrs: &[(&str, &str)]) {
    let x1 = parse_attr(attrs, "x1").and_then(parse_svg_len).unwrap_or(0.0);
    let y1 = parse_attr(attrs, "y1").and_then(parse_svg_len).unwrap_or(0.0);
    let x2 = parse_attr(attrs, "x2").and_then(parse_svg_len).unwrap_or(0.0);
    let y2 = parse_attr(attrs, "y2").and_then(parse_svg_len).unwrap_or(0.0);
    rasterize_subpaths(
        c,
        st,
        &[Subpath {
            pts: vec![[x1, y1], [x2, y2]],
            closed: false,
        }],
    );
}

/// Rasterizes an SVG `<polygon>` (`closed = true`) or `<polyline>` (`closed = false`).
pub(super) fn draw_poly(c: &mut SvgCanvas, st: PaintState, attrs: &[(&str, &str)], closed: bool) {
    let Some(raw) = parse_attr(attrs, "points") else {
        return;
    };
    let n = extract_nums(raw);
    let pts: Vec<[f32; 2]> = n.as_chunks::<2>().0.to_vec();
    if pts.len() >= 2 {
        rasterize_subpaths(c, st, &[Subpath { pts, closed }]);
    }
}

/// Parses SVG `<path d="...">` commands (`M/L/H/V/C/S/Q/A/Z`) into flattened polyline subpaths.
pub(super) fn parse_svg_path(d: &str) -> Vec<Subpath> {
    let mut subpaths = Vec::new();
    let mut cur_pts: Vec<[f32; 2]> = Vec::new();
    let mut cur = [0.0f32, 0.0f32];
    let mut start_pt = [0.0f32, 0.0f32];
    let mut last_ctrl: Option<[f32; 2]> = None;
    let mut last_cmd = b' ';
    let b = d.as_bytes();
    let mut i = 0;

    let skip_sep = |pos: &mut usize| {
        while *pos < b.len() && (b[*pos].is_ascii_whitespace() || b[*pos] == b',') {
            *pos += 1;
        }
    };
    let next_num = |pos: &mut usize| -> Option<f32> {
        skip_sep(pos);
        let s = *pos;
        if s >= b.len() {
            return None;
        }
        if b[*pos] == b'+' || b[*pos] == b'-' {
            *pos += 1;
        }
        let mut dot = false;
        while *pos < b.len() {
            if b[*pos].is_ascii_digit() {
                *pos += 1;
            } else if b[*pos] == b'.' && !dot {
                dot = true;
                *pos += 1;
            } else if (b[*pos] == b'e' || b[*pos] == b'E') && *pos > s {
                *pos += 1;
                if b.get(*pos).is_some_and(|c| *c == b'+' || *c == b'-') {
                    *pos += 1;
                }
            } else {
                break;
            }
        }
        (*pos > s).then(|| d[s..*pos].parse::<f32>().ok()).flatten()
    };

    let mut cmd = b'M';
    while i < b.len() {
        skip_sep(&mut i);
        if i >= b.len() {
            break;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
        } else if cmd == b'M' {
            cmd = b'L';
        } else if cmd == b'm' {
            cmd = b'l';
        }
        let rel = cmd.is_ascii_lowercase();
        let abs = |p: [f32; 2], base: [f32; 2]| if rel { [base[0] + p[0], base[1] + p[1]] } else { p };

        match cmd.to_ascii_uppercase() {
            b'M' => {
                if !cur_pts.is_empty() {
                    subpaths.push(Subpath { pts: std::mem::take(&mut cur_pts), closed: false });
                }
                let (Some(x), Some(y)) = (next_num(&mut i), next_num(&mut i)) else { break };
                cur = abs([x, y], cur);
                start_pt = cur;
                cur_pts.push(cur);
                last_ctrl = None;
            }
            b'L' => {
                let (Some(x), Some(y)) = (next_num(&mut i), next_num(&mut i)) else { break };
                cur = abs([x, y], cur);
                cur_pts.push(cur);
                last_ctrl = None;
            }
            b'H' => {
                let Some(x) = next_num(&mut i) else { break };
                cur[0] = if rel { cur[0] + x } else { x };
                cur_pts.push(cur);
                last_ctrl = None;
            }
            b'V' => {
                let Some(y) = next_num(&mut i) else { break };
                cur[1] = if rel { cur[1] + y } else { y };
                cur_pts.push(cur);
                last_ctrl = None;
            }
            b'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(&mut i), next_num(&mut i), next_num(&mut i),
                    next_num(&mut i), next_num(&mut i), next_num(&mut i),
                ) else { break };
                let (p1, p2, p3) = (abs([x1, y1], cur), abs([x2, y2], cur), abs([x, y], cur));
                flatten_cubic(cur, p1, p2, p3, &mut cur_pts);
                last_ctrl = Some(p2);
                cur = p3;
            }
            b'S' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(&mut i), next_num(&mut i), next_num(&mut i), next_num(&mut i),
                ) else { break };
                let p1 = match (last_ctrl, last_cmd.to_ascii_uppercase()) {
                    (Some(lc), b'C' | b'S') => [2.0 * cur[0] - lc[0], 2.0 * cur[1] - lc[1]],
                    _ => cur,
                };
                let (p2, p3) = (abs([x2, y2], cur), abs([x, y], cur));
                flatten_cubic(cur, p1, p2, p3, &mut cur_pts);
                last_ctrl = Some(p2);
                cur = p3;
            }
            b'Q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) = (
                    next_num(&mut i), next_num(&mut i), next_num(&mut i), next_num(&mut i),
                ) else { break };
                let (p1, p2) = (abs([x1, y1], cur), abs([x, y], cur));
                flatten_quad(cur, p1, p2, &mut cur_pts);
                last_ctrl = Some(p1);
                cur = p2;
            }
            b'A' => {
                let (Some(_rx), Some(_ry), Some(_rot), Some(_la), Some(_sw), Some(x), Some(y)) = (
                    next_num(&mut i), next_num(&mut i), next_num(&mut i), next_num(&mut i),
                    next_num(&mut i), next_num(&mut i), next_num(&mut i),
                ) else { break };
                cur = abs([x, y], cur);
                cur_pts.push(cur);
                last_ctrl = None;
            }
            b'Z' => {
                if !cur_pts.is_empty() {
                    subpaths.push(Subpath { pts: std::mem::take(&mut cur_pts), closed: true });
                }
                cur = start_pt;
                last_ctrl = None;
            }
            _ => break,
        }
        last_cmd = cmd;
    }
    if !cur_pts.is_empty() {
        subpaths.push(Subpath { pts: cur_pts, closed: false });
    }
    subpaths
}

fn flatten_cubic(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], out: &mut Vec<[f32; 2]>) {
    for s in 1..=10 {
        let t = s as f32 / 10.0;
        let u = 1.0 - t;
        let x = u * u * u * p0[0] + 3.0 * u * u * t * p1[0] + 3.0 * u * t * t * p2[0] + t * t * t * p3[0];
        let y = u * u * u * p0[1] + 3.0 * u * u * t * p1[1] + 3.0 * u * t * t * p2[1] + t * t * t * p3[1];
        out.push([x, y]);
    }
}

fn flatten_quad(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], out: &mut Vec<[f32; 2]>) {
    for s in 1..=8 {
        let t = s as f32 / 8.0;
        let u = 1.0 - t;
        let x = u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0];
        let y = u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1];
        out.push([x, y]);
    }
}

/// Premultiplied-alpha RGBA8 raster surface used during CPU SVG rendering.
pub(super) struct SvgCanvas {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) buf: Vec<u8>,
}

impl SvgCanvas {
    pub(super) fn new(w: u32, h: u32) -> Self {
        Self { w, h, buf: vec![0u8; (w as usize) * (h as usize) * 4] }
    }

    fn blend_pixel(&mut self, x: u32, y: u32, c: Rgba, cov: f32) {
        let sa = (c.a as f32 / 255.0) * cov.clamp(0.0, 1.0);
        if sa <= 0.002 || x >= self.w || y >= self.h {
            return;
        }
        let idx = ((y as usize) * (self.w as usize) + (x as usize)) * 4;
        let dr = self.buf[idx] as f32 / 255.0;
        let dg = self.buf[idx + 1] as f32 / 255.0;
        let db = self.buf[idx + 2] as f32 / 255.0;
        let da = self.buf[idx + 3] as f32 / 255.0;
        let inv = 1.0 - sa;
        self.buf[idx] = (((c.r as f32 / 255.0) * sa + dr * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
        self.buf[idx + 1] = (((c.g as f32 / 255.0) * sa + dg * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
        self.buf[idx + 2] = (((c.b as f32 / 255.0) * sa + db * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
        self.buf[idx + 3] = ((sa + da * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

fn transform_pts(m: [f32; 6], pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
    pts.iter()
        .map(|&[x, y]| [m[0] * x + m[1] * y + m[4], m[2] * x + m[3] * y + m[5]])
        .collect()
}

/// Transforms flattened subpaths into canvas space and fills/strokes them according to `PaintState`.
pub(super) fn rasterize_subpaths(canvas: &mut SvgCanvas, st: PaintState, raw_subs: &[Subpath]) {
    let subs: Vec<Subpath> = raw_subs
        .iter()
        .filter(|s| s.pts.len() >= 2)
        .map(|s| Subpath {
            pts: transform_pts(st.xform, &s.pts),
            closed: s.closed,
        })
        .collect();
    if subs.is_empty() {
        return;
    }

    if let Some(fill) = st.fill {
        let col = fill.with_opacity(st.opacity * st.fill_opacity);
        if col.a > 0 {
            fill_subpaths(canvas, &subs, col, st.even_odd);
        }
    }
    if let Some(stroke) = st.stroke {
        let col = stroke.with_opacity(st.opacity * st.stroke_opacity);
        let scale = ((st.xform[0].hypot(st.xform[2]) + st.xform[1].hypot(st.xform[3])) * 0.5).max(0.5);
        let sw = (st.stroke_width * scale).max(0.75);
        if col.a > 0 {
            for s in &subs {
                stroke_polyline(canvas, &s.pts, s.closed, sw, col);
            }
        }
    }
}

fn fill_subpaths(canvas: &mut SvgCanvas, subs: &[Subpath], col: Rgba, even_odd: bool) {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for s in subs {
        for &[x, y] in &s.pts {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    let x0 = (min_x.floor() as i32).max(0) as u32;
    let y0 = (min_y.floor() as i32).max(0) as u32;
    let x1 = (max_x.ceil() as i32 + 1).clamp(0, canvas.w as i32) as u32;
    let y1 = (max_y.ceil() as i32 + 1).clamp(0, canvas.h as i32) as u32;
    const SUB: [f32; 2] = [0.25, 0.75];

    for y in y0..y1 {
        for x in x0..x1 {
            let mut hits = 0u8;
            for &sy in &SUB {
                let py = y as f32 + sy;
                for &sx in &SUB {
                    let px = x as f32 + sx;
                    let mut winding = 0i32;
                    for s in subs {
                        let n = s.pts.len();
                        for idx in 0..n {
                            let [ax, ay] = s.pts[idx];
                            let [bx, by] = s.pts[(idx + 1) % n];
                            if ay <= py && by > py {
                                if (bx - ax) * (py - ay) - (px - ax) * (by - ay) > 0.0 {
                                    winding += 1;
                                }
                            } else if ay > py && by <= py
                                && (bx - ax) * (py - ay) - (px - ax) * (by - ay) < 0.0
                            {
                                winding -= 1;
                            }
                        }
                    }
                    let inside = if even_odd { (winding & 1) != 0 } else { winding != 0 };
                    if inside {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                canvas.blend_pixel(x, y, col, hits as f32 * 0.25);
            }
        }
    }
}

fn stroke_polyline(canvas: &mut SvgCanvas, pts: &[[f32; 2]], closed: bool, width: f32, col: Rgba) {
    let half = width * 0.5;
    let seg_count = if closed { pts.len() } else { pts.len().saturating_sub(1) };
    for idx in 0..seg_count {
        let [x1, y1] = pts[idx];
        let [x2, y2] = pts[(idx + 1) % pts.len()];
        let pad = half + 1.0;
        let min_x = (x1.min(x2) - pad).floor().max(0.0) as u32;
        let min_y = (y1.min(y2) - pad).floor().max(0.0) as u32;
        let max_x = ((x1.max(x2) + pad).ceil() as u32).min(canvas.w);
        let max_y = ((y1.max(y2) + pad).ceil() as u32).min(canvas.h);
        let (dx, dy) = (x2 - x1, y2 - y1);
        let len2 = dx * dx + dy * dy;
        for y in min_y..max_y {
            for x in min_x..max_x {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let t = if len2 > 1e-6 {
                    (((px - x1) * dx + (py - y1) * dy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dist = (px - (x1 + t * dx)).hypot(py - (y1 + t * dy)) - half;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.01 {
                    canvas.blend_pixel(x, y, col, cov);
                }
            }
        }
    }
}
