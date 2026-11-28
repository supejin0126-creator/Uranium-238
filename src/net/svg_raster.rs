use super::svg_path::{
    draw_circle, draw_ellipse, draw_line, draw_poly, draw_rect, parse_svg_path, rasterize_subpaths,
    SvgCanvas,
};
use super::{DecodedImage, NetError, MAX_IMAGE_DIM};

const MAX_SVG_ELEMENTS: usize = 2048;

#[derive(Clone, Copy)]
pub(super) struct Rgba {
    pub(super) r: u8,
    pub(super) g: u8,
    pub(super) b: u8,
    pub(super) a: u8,
}

impl Rgba {
    fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub(super) fn with_opacity(self, opacity: f32) -> Self {
        let a = ((self.a as f32) * opacity.clamp(0.0, 1.0)).round() as u8;
        Self { a, ..self }
    }
}

#[derive(Clone, Copy)]
pub(super) struct PaintState {
    pub(super) fill: Option<Rgba>,
    pub(super) fill_opacity: f32,
    pub(super) stroke: Option<Rgba>,
    pub(super) stroke_width: f32,
    pub(super) stroke_opacity: f32,
    pub(super) opacity: f32,
    pub(super) even_odd: bool,
    pub(super) xform: [f32; 6],
}

impl Default for PaintState {
    fn default() -> Self {
        Self {
            fill: Some(Rgba::from_u8(0, 0, 0, 255)),
            fill_opacity: 1.0,
            stroke: None,
            stroke_width: 1.0,
            stroke_opacity: 1.0,
            opacity: 1.0,
            even_odd: false,
            xform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

/// Quick prefix sniffer distinguishing inline/external SVG payloads from binary raster formats.
pub(super) fn looks_like_svg(bytes: &[u8]) -> bool {
    let mut s = bytes;
    if s.starts_with(&[0xEF, 0xBB, 0xBF]) {
        s = &s[3..];
    }
    let head = &s[..s.len().min(512)];
    let Ok(txt) = std::str::from_utf8(head) else {
        return false;
    };
    let trimmed = txt.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("<svg")
        || (lower.starts_with("<?xml") || lower.starts_with("<!doctype svg"))
            && lower.contains("<svg")
}

/// Pure-Rust CPU SVG-to-RGBA8 rasterizer supporting basic shapes, `<path d>`, `<g>` inheritance, and `viewBox`.
pub(super) fn decode_svg_rgba(bytes: &[u8]) -> Result<DecodedImage, NetError> {
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| NetError::Decode("SVG payload is not valid UTF-8".to_string()))?;
    let text = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);

    let tokens = tokenize_svg(text);
    let root_attrs = tokens
        .iter()
        .find_map(|t| match t {
            SvgTok::Open { tag, attrs, .. } if tag.eq_ignore_ascii_case("svg") => Some(attrs),
            _ => None,
        })
        .ok_or_else(|| NetError::Decode("Missing <svg> root element".to_string()))?;

    let view_box = parse_attr(root_attrs, "viewBox").and_then(parse_view_box);
    let attr_w = parse_attr(root_attrs, "width").and_then(parse_svg_len);
    let attr_h = parse_attr(root_attrs, "height").and_then(parse_svg_len);

    let (vb_x, vb_y, vb_w, vb_h) = match (view_box, attr_w, attr_h) {
        (Some(vb), _, _) => vb,
        (None, Some(w), Some(h)) => (0.0, 0.0, w.max(1.0), h.max(1.0)),
        (None, Some(w), None) => (0.0, 0.0, w.max(1.0), w.max(1.0)),
        (None, None, Some(h)) => (0.0, 0.0, h.max(1.0), h.max(1.0)),
        (None, None, None) => (0.0, 0.0, 64.0, 64.0),
    };

    let (out_wf, out_hf) = match (attr_w, attr_h) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w * (vb_h / vb_w.max(0.001))),
        (None, Some(h)) => (h * (vb_w / vb_h.max(0.001)), h),
        (None, None) => (vb_w, vb_h),
    };
    let out_w = (out_wf.round() as u32).clamp(1, MAX_IMAGE_DIM);
    let out_h = (out_hf.round() as u32).clamp(1, MAX_IMAGE_DIM);

    let mut canvas = SvgCanvas::new(out_w, out_h);
    let root_scale_x = out_w as f32 / vb_w.max(0.001);
    let root_scale_y = out_h as f32 / vb_h.max(0.001);
    let root_xform = [
        root_scale_x,
        0.0,
        0.0,
        root_scale_y,
        -vb_x * root_scale_x,
        -vb_y * root_scale_y,
    ];

    let mut stack = vec![PaintState {
        xform: root_xform,
        ..Default::default()
    }];
    let mut skip_depth = 0usize;

    for tok in tokens.iter().take(MAX_SVG_ELEMENTS) {
        match tok {
            SvgTok::Close { tag } => {
                if skip_depth > 0 {
                    if is_ignored_container(tag) {
                        skip_depth -= 1;
                    }
                    continue;
                }
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            SvgTok::Open {
                tag,
                attrs,
                self_closing,
            } => {
                if skip_depth > 0 {
                    if !*self_closing && is_ignored_container(tag) {
                        skip_depth += 1;
                    }
                    continue;
                }
                if is_ignored_container(tag) {
                    if !*self_closing {
                        skip_depth += 1;
                    }
                    continue;
                }

                let parent = *stack.last().unwrap();
                let state = apply_paint_attrs(parent, attrs);
                if tag.eq_ignore_ascii_case("rect") {
                    draw_rect(&mut canvas, state, attrs);
                } else if tag.eq_ignore_ascii_case("circle") {
                    draw_circle(&mut canvas, state, attrs);
                } else if tag.eq_ignore_ascii_case("ellipse") {
                    draw_ellipse(&mut canvas, state, attrs);
                } else if tag.eq_ignore_ascii_case("line") {
                    draw_line(&mut canvas, state, attrs);
                } else if tag.eq_ignore_ascii_case("polygon") {
                    draw_poly(&mut canvas, state, attrs, true);
                } else if tag.eq_ignore_ascii_case("polyline") {
                    draw_poly(&mut canvas, state, attrs, false);
                } else if tag.eq_ignore_ascii_case("path") {
                    if let Some(d) = parse_attr(attrs, "d") {
                        let subs = parse_svg_path(d);
                        rasterize_subpaths(&mut canvas, state, &subs);
                    }
                }
                if !*self_closing {
                    stack.push(state);
                }
            }
        }
    }

    Ok(DecodedImage {
        width: canvas.w,
        height: canvas.h,
        rgba: canvas.buf,
    })
}

fn is_ignored_container(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("defs")
        || tag.eq_ignore_ascii_case("style")
        || tag.eq_ignore_ascii_case("title")
        || tag.eq_ignore_ascii_case("desc")
        || tag.eq_ignore_ascii_case("clippath")
        || tag.eq_ignore_ascii_case("mask")
        || tag.eq_ignore_ascii_case("lineargradient")
        || tag.eq_ignore_ascii_case("radialgradient")
}

enum SvgTok<'a> {
    Open {
        tag: &'a str,
        attrs: Vec<(&'a str, &'a str)>,
        self_closing: bool,
    },
    Close {
        tag: &'a str,
    },
}

fn tokenize_svg(s: &str) -> Vec<SvgTok<'_>> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < MAX_SVG_ELEMENTS {
        let Some(lt) = s[i..].find('<').map(|p| i + p) else {
            break;
        };
        i = lt + 1;
        if s[i..].starts_with("!--") {
            i = s[i..].find("-->").map(|p| i + p + 3).unwrap_or(bytes.len());
            continue;
        }
        if s[i..].starts_with('?') || s[i..].starts_with('!') {
            i = s[i..].find('>').map(|p| i + p + 1).unwrap_or(bytes.len());
            continue;
        }
        let Some(gt) = find_tag_end(s, i) else {
            break;
        };
        let inside = s[i..gt].trim();
        i = gt + 1;
        if let Some(rest) = inside.strip_prefix('/') {
            let tag = rest.split_whitespace().next().unwrap_or("");
            if !tag.is_empty() {
                out.push(SvgTok::Close { tag });
            }
            continue;
        }
        let self_closing = inside.ends_with('/');
        let body = inside.strip_suffix('/').unwrap_or(inside).trim();
        let mut split_at = body.len();
        for (idx, ch) in body.char_indices() {
            if ch.is_ascii_whitespace() {
                split_at = idx;
                break;
            }
        }
        let tag = &body[..split_at];
        if !tag.is_empty() {
            let attrs = parse_attrs(&body[split_at..]);
            out.push(SvgTok::Open {
                tag,
                attrs,
                self_closing,
            });
        }
    }
    out
}

fn find_tag_end(s: &str, start: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, &b) in s.as_bytes()[start..].iter().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(start + idx),
            None => {}
        }
    }
    None
}

fn parse_attrs(mut s: &str) -> Vec<(&str, &str)> {
    let mut attrs = Vec::new();
    while !s.is_empty() {
        s = s.trim_start();
        let Some(eq) = s.find('=') else {
            break;
        };
        let name = s[..eq].trim();
        s = s[eq + 1..].trim_start();
        let val = if let Some(rest) = s.strip_prefix('"') {
            let end = rest.find('"').unwrap_or(rest.len());
            let v = &rest[..end];
            s = rest.get(end + 1..).unwrap_or("");
            v
        } else if let Some(rest) = s.strip_prefix('\'') {
            let end = rest.find('\'').unwrap_or(rest.len());
            let v = &rest[..end];
            s = rest.get(end + 1..).unwrap_or("");
            v
        } else {
            let end = s.find(char::is_whitespace).unwrap_or(s.len());
            let v = &s[..end];
            s = &s[end..];
            v
        };
        if !name.is_empty() {
            attrs.push((name, val));
        }
    }
    attrs
}

pub(super) fn parse_attr<'a>(attrs: &[(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}

fn apply_paint_attrs(mut state: PaintState, attrs: &[(&str, &str)]) -> PaintState {
    if let Some(style_str) = parse_attr(attrs, "style") {
        for decl in style_str.split(';') {
            if let Some((k, v)) = decl.split_once(':') {
                state = apply_single_paint(state, k.trim(), v.trim());
            }
        }
    }
    for &(k, v) in attrs {
        state = apply_single_paint(state, k, v);
    }
    state
}

fn apply_single_paint(mut state: PaintState, k: &str, v: &str) -> PaintState {
    if k.eq_ignore_ascii_case("fill") {
        let t = v.trim();
        state.fill = if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("transparent") {
            None
        } else if t.starts_with("url(") {
            Some(Rgba::from_u8(56, 189, 248, 255))
        } else {
            parse_svg_color(t).or(state.fill)
        };
    } else if k.eq_ignore_ascii_case("stroke") {
        let t = v.trim();
        state.stroke = if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("transparent") {
            None
        } else {
            parse_svg_color(t).or(state.stroke)
        };
    } else if k.eq_ignore_ascii_case("stroke-width") {
        if let Some(n) = parse_svg_len(v) {
            state.stroke_width = n.max(0.0);
        }
    } else if k.eq_ignore_ascii_case("opacity") {
        if let Ok(n) = v.trim().parse::<f32>() {
            state.opacity *= n.clamp(0.0, 1.0);
        }
    } else if k.eq_ignore_ascii_case("fill-opacity") {
        if let Ok(n) = v.trim().parse::<f32>() {
            state.fill_opacity = n.clamp(0.0, 1.0);
        }
    } else if k.eq_ignore_ascii_case("stroke-opacity") {
        if let Ok(n) = v.trim().parse::<f32>() {
            state.stroke_opacity = n.clamp(0.0, 1.0);
        }
    } else if k.eq_ignore_ascii_case("fill-rule") {
        state.even_odd = v.trim().eq_ignore_ascii_case("evenodd");
    } else if k.eq_ignore_ascii_case("transform") {
        state.xform = mul_mat(state.xform, parse_svg_transform(v));
    }
    state
}

fn parse_view_box(s: &str) -> Option<(f32, f32, f32, f32)> {
    let nums = extract_nums(s);
    (nums.len() >= 4 && nums[2] > 0.0 && nums[3] > 0.0)
        .then(|| (nums[0], nums[1], nums[2], nums[3]))
}

pub(super) fn parse_svg_len(s: &str) -> Option<f32> {
    let t = s.trim();
    if t.ends_with('%') {
        return None;
    }
    let clean = t.strip_suffix("px").unwrap_or(t).trim();
    clean.parse::<f32>().ok().filter(|n| n.is_finite())
}

pub(super) fn extract_nums(s: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        if bytes[i] == b'+' || bytes[i] == b'-' {
            i += 1;
        }
        let mut seen_dot = false;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit() {
                i += 1;
            } else if bytes[i] == b'.' && !seen_dot {
                seen_dot = true;
                i += 1;
            } else if (bytes[i] == b'e' || bytes[i] == b'E') && i > start {
                i += 1;
                if bytes.get(i).is_some_and(|c| *c == b'+' || *c == b'-') {
                    i += 1;
                }
            } else {
                break;
            }
        }
        if i > start {
            if let Ok(n) = s[start..i].parse::<f32>() {
                if n.is_finite() {
                    out.push(n);
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

fn mul_mat(p: [f32; 6], l: [f32; 6]) -> [f32; 6] {
    [
        p[0] * l[0] + p[1] * l[2],
        p[0] * l[1] + p[1] * l[3],
        p[2] * l[0] + p[3] * l[2],
        p[2] * l[1] + p[3] * l[3],
        p[0] * l[4] + p[1] * l[5] + p[4],
        p[2] * l[4] + p[3] * l[5] + p[5],
    ]
}

fn parse_svg_transform(mut s: &str) -> [f32; 6] {
    let mut cur = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    while let Some(open) = s.find('(') {
        let name = s[..open].trim().to_ascii_lowercase();
        let rest = &s[open + 1..];
        let Some(close) = rest.find(')') else {
            break;
        };
        let args = extract_nums(&rest[..close]);
        s = &rest[close + 1..];
        let m = match name.as_str() {
            "translate" if !args.is_empty() => [
                1.0,
                0.0,
                0.0,
                1.0,
                args[0],
                args.get(1).copied().unwrap_or(0.0),
            ],
            "scale" if !args.is_empty() => {
                let sy = args.get(1).copied().unwrap_or(args[0]);
                [args[0], 0.0, 0.0, sy, 0.0, 0.0]
            }
            "rotate" if !args.is_empty() => {
                let r = args[0].to_radians();
                let (sn, cs) = r.sin_cos();
                let cx = args.get(1).copied().unwrap_or(0.0);
                let cy = args.get(2).copied().unwrap_or(0.0);
                [cs, -sn, sn, cs, cx - cs * cx + sn * cy, cy - sn * cx - cs * cy]
            }
            "matrix" if args.len() >= 6 => [args[0], args[2], args[1], args[3], args[4], args[5]],
            _ => continue,
        };
        cur = mul_mat(cur, m);
    }
    cur
}

fn parse_svg_color(raw: &str) -> Option<Rgba> {
    let t = raw.trim();
    if let Some(hex) = t.strip_prefix('#') {
        let h = |s: &str| u8::from_str_radix(s, 16).ok();
        return match hex.len() {
            3 => {
                let b = hex.as_bytes();
                let d = |c: u8| u8::from_str_radix(&format!("{}{}", c as char, c as char), 16).ok();
                Some(Rgba::from_u8(d(b[0])?, d(b[1])?, d(b[2])?, 255))
            }
            6 => Some(Rgba::from_u8(
                h(&hex[0..2])?,
                h(&hex[2..4])?,
                h(&hex[4..6])?,
                255,
            )),
            8 => Some(Rgba::from_u8(
                h(&hex[0..2])?,
                h(&hex[2..4])?,
                h(&hex[4..6])?,
                h(&hex[6..8])?,
            )),
            _ => None,
        };
    }
    let lower = t.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let n = extract_nums(inner);
        if n.len() >= 3 {
            let a = if n.len() >= 4 {
                (n[3].clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                255
            };
            return Some(Rgba::from_u8(
                n[0].clamp(0.0, 255.0) as u8,
                n[1].clamp(0.0, 255.0) as u8,
                n[2].clamp(0.0, 255.0) as u8,
                a,
            ));
        }
    }
    match lower.as_str() {
        "black" => Some(Rgba::from_u8(0, 0, 0, 255)),
        "white" => Some(Rgba::from_u8(255, 255, 255, 255)),
        "red" => Some(Rgba::from_u8(239, 68, 68, 255)),
        "green" => Some(Rgba::from_u8(16, 185, 129, 255)),
        "blue" => Some(Rgba::from_u8(37, 99, 235, 255)),
        "yellow" => Some(Rgba::from_u8(250, 204, 21, 255)),
        "orange" => Some(Rgba::from_u8(249, 115, 22, 255)),
        "purple" => Some(Rgba::from_u8(139, 92, 246, 255)),
        "cyan" => Some(Rgba::from_u8(56, 189, 248, 255)),
        "gray" | "grey" => Some(Rgba::from_u8(148, 163, 184, 255)),
        "currentcolor" => Some(Rgba::from_u8(226, 232, 240, 255)),
        _ => None,
    }
}

