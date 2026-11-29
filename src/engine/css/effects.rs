use super::colors::parse_color;
use super::values::{
    parse_length, split_top_level, split_ws_respecting_parens, strip_prefix_ci, strip_suffix_ci,
};
use super::{CalcLength, Length};
use crate::engine::Color;

/// Parsed CSS `box-shadow` value prior to resolving optional `currentColor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadowSpec {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur_radius: f32,
    pub spread_radius: f32,
    pub color: Option<Color>,
}

/// Resolved CSS `box-shadow` with concrete RGBA color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur_radius: f32,
    pub spread_radius: f32,
    pub color: Color,
}

impl BoxShadowSpec {
    #[inline]
    pub fn resolve(self, current_color: Color) -> BoxShadow {
        BoxShadow {
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            blur_radius: self.blur_radius,
            spread_radius: self.spread_radius,
            color: self.color.unwrap_or(current_color),
        }
    }
}

/// Parsed CSS `linear-gradient(...)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearGradient {
    pub angle_deg: f32,
    pub start_color: Color,
    pub end_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridTrackBound {
    Length(Length),
    Fr(f32),
    MinContent,
    MaxContent,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridTrack {
    Length(Length),
    Fr(f32),
    Auto,
    MinMax(GridTrackBound, GridTrackBound),
}

#[derive(Debug, Clone, PartialEq)]
pub enum GridAutoRepeat {
    None,
    AutoFill(Vec<GridTrack>),
    AutoFit(Vec<GridTrack>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridTemplate {
    pub tracks: Vec<GridTrack>,
    pub auto_repeat: Option<GridAutoRepeat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GridPlacement {
    pub start: Option<i32>,
    pub end: Option<i32>,
    pub span: Option<u16>,
}

/// Returns `Some(None)` for `box-shadow: none`, `Some(Some(spec))` for a valid outer shadow,
/// or `None` if malformed (note: `inset` layers are skipped cleanly without panicking).
pub fn parse_box_shadow(val: &str) -> Option<Option<BoxShadowSpec>> {
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let mut parsed_any_valid = false;
    for layer in split_top_level(trimmed, ',') {
        let lt = layer.trim();
        if lt.is_empty() {
            continue;
        }
        let toks = split_ws_respecting_parens(lt);
        let mut is_inset = false;
        let mut color: Option<Color> = None;
        let mut lengths = [0.0f32; 4];
        let mut len_count = 0usize;
        let mut invalid = false;

        for tok in toks {
            if tok.eq_ignore_ascii_case("inset") {
                is_inset = true;
            } else if let Some(c) = parse_color(tok) {
                if color.is_some() {
                    invalid = true;
                    break;
                }
                color = Some(c);
            } else if let Some(px) = parse_px_only_shadow_len(tok) {
                if len_count >= 4 {
                    invalid = true;
                    break;
                }
                lengths[len_count] = px;
                len_count += 1;
            } else {
                invalid = true;
                break;
            }
        }
        if invalid || len_count < 2 {
            continue;
        }
        parsed_any_valid = true;
        if is_inset {
            continue;
        }
        let blur = lengths[2].max(0.0);
        return Some(Some(BoxShadowSpec {
            offset_x: lengths[0],
            offset_y: lengths[1],
            blur_radius: blur,
            spread_radius: lengths[3],
            color,
        }));
    }
    if parsed_any_valid {
        Some(None)
    } else {
        None
    }
}

fn parse_px_only_shadow_len(tok: &str) -> Option<f32> {
    let len = parse_length(tok)?;
    let px = match len {
        Length::Px(p) => p,
        Length::Em(e) => e * 16.0,
        Length::Rem(r) => r * 16.0,
        Length::Vw(v) => v * 12.8,
        Length::Vh(v) => v * 8.0,
        Length::Calc(id) => CalcLength::get(id).eval(0.0, 1280.0, 800.0),
        Length::Percent(_) => return None,
    };
    if px.is_finite() {
        Some(px)
    } else {
        None
    }
}

pub fn parse_linear_gradient(val: &str) -> Option<LinearGradient> {
    let trimmed = val.trim();
    let after = strip_prefix_ci(trimmed, "linear-gradient(")?;
    let inside = after.strip_suffix(')')?;
    let args = split_top_level(inside, ',');
    if args.len() < 2 {
        return None;
    }

    let mut idx = 0usize;
    let angle_deg = if let Some(deg) = parse_gradient_angle_or_dir(args[0].trim()) {
        idx = 1;
        deg
    } else {
        180.0
    };

    if args.len() - idx < 2 {
        return None;
    }
    let mut colors = Vec::with_capacity(args.len() - idx);
    for arg in &args[idx..] {
        let mut found = None;
        for tok in split_ws_respecting_parens(arg.trim()) {
            if let Some(c) = parse_color(tok) {
                found = Some(c);
                break;
            }
        }
        colors.push(found?);
    }

    Some(LinearGradient {
        angle_deg,
        start_color: *colors.first()?,
        end_color: *colors.last()?,
    })
}

fn parse_gradient_angle_or_dir(tok: &str) -> Option<f32> {
    if let Some(d) = strip_suffix_ci(tok, "deg") {
        let v: f32 = d.trim().parse().ok()?;
        return v.is_finite().then_some(v);
    }
    if let Some(t) = strip_suffix_ci(tok, "turn") {
        let v: f32 = t.trim().parse().ok()?;
        return v.is_finite().then_some(v * 360.0);
    }
    if let Some(r) = strip_suffix_ci(tok, "rad") {
        let v: f32 = r.trim().parse().ok()?;
        return v.is_finite().then_some(v.to_degrees());
    }
    if let Some(g) = strip_suffix_ci(tok, "grad") {
        let v: f32 = g.trim().parse().ok()?;
        return v.is_finite().then_some(v * 0.9);
    }
    let rest = strip_prefix_ci(tok, "to")?.trim();
    if rest.is_empty() {
        return None;
    }
    let mut has_top = false;
    let mut has_bottom = false;
    let mut has_left = false;
    let mut has_right = false;
    for w in rest.split_whitespace() {
        if w.eq_ignore_ascii_case("top") {
            has_top = true;
        } else if w.eq_ignore_ascii_case("bottom") {
            has_bottom = true;
        } else if w.eq_ignore_ascii_case("left") {
            has_left = true;
        } else if w.eq_ignore_ascii_case("right") {
            has_right = true;
        } else {
            return None;
        }
    }
    if (has_top && has_bottom) || (has_left && has_right) {
        return None;
    }
    Some(match (has_top, has_right, has_bottom, has_left) {
        (true, false, false, false) => 0.0,
        (true, true, false, false) => 45.0,
        (false, true, false, false) => 90.0,
        (false, true, true, false) => 135.0,
        (false, false, true, false) => 180.0,
        (false, false, true, true) => 225.0,
        (false, false, false, true) => 270.0,
        (true, false, false, true) => 315.0,
        _ => return None,
    })
}

pub fn parse_grid_template(val: &str) -> Option<GridTemplate> {
    let t = val.trim();
    if t.eq_ignore_ascii_case("none") || t.is_empty() {
        return Some(GridTemplate::default());
    }
    let mut out = GridTemplate::default();
    for tok in split_ws_respecting_parens(t) {
        if let Some(after) = strip_prefix_ci(tok, "repeat(") {
            let inner = after.strip_suffix(')')?;
            let comma = find_top_level_comma(inner)?;
            let count_str = inner[..comma].trim();
            let pattern_str = inner[comma + 1..].trim();
            let pattern = parse_track_list_tokens(pattern_str)?;
            if pattern.is_empty() {
                return None;
            }
            if count_str.eq_ignore_ascii_case("auto-fill") {
                out.auto_repeat = Some(GridAutoRepeat::AutoFill(pattern));
            } else if count_str.eq_ignore_ascii_case("auto-fit") {
                out.auto_repeat = Some(GridAutoRepeat::AutoFit(pattern));
            } else {
                let n: usize = count_str.parse().ok()?;
                if n == 0 || n > 128 {
                    return None;
                }
                for _ in 0..n {
                    out.tracks.extend_from_slice(&pattern);
                }
            }
        } else {
            out.tracks.push(parse_single_track(tok)?);
        }
    }
    if out.tracks.is_empty() && out.auto_repeat.is_none() {
        None
    } else {
        Some(out)
    }
}

fn find_top_level_comma(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn parse_track_list_tokens(s: &str) -> Option<Vec<GridTrack>> {
    let mut v = Vec::new();
    for tok in split_ws_respecting_parens(s) {
        v.push(parse_single_track(tok)?);
    }
    Some(v)
}

fn parse_single_track(tok: &str) -> Option<GridTrack> {
    let t = tok.trim();
    if t.eq_ignore_ascii_case("auto") {
        return Some(GridTrack::Auto);
    }
    if let Some(fr) = strip_suffix_ci(t, "fr") {
        let v: f32 = fr.trim().parse().ok()?;
        if v >= 0.0 && v.is_finite() {
            return Some(GridTrack::Fr(v));
        }
        return None;
    }
    if let Some(after) = strip_prefix_ci(t, "minmax(") {
        let inner = after.strip_suffix(')')?;
        let comma = find_top_level_comma(inner)?;
        let a = parse_track_bound(inner[..comma].trim())?;
        let b = parse_track_bound(inner[comma + 1..].trim())?;
        return Some(GridTrack::MinMax(a, b));
    }
    if let Some(len) = parse_length(t) {
        return Some(GridTrack::Length(len));
    }
    None
}

fn parse_track_bound(tok: &str) -> Option<GridTrackBound> {
    let t = tok.trim();
    if t.eq_ignore_ascii_case("auto") {
        return Some(GridTrackBound::Auto);
    }
    if t.eq_ignore_ascii_case("min-content") {
        return Some(GridTrackBound::MinContent);
    }
    if t.eq_ignore_ascii_case("max-content") {
        return Some(GridTrackBound::MaxContent);
    }
    if let Some(fr) = strip_suffix_ci(t, "fr") {
        let v: f32 = fr.trim().parse().ok()?;
        if v >= 0.0 && v.is_finite() {
            return Some(GridTrackBound::Fr(v));
        }
        return None;
    }
    if let Some(len) = parse_length(t) {
        return Some(GridTrackBound::Length(len));
    }
    None
}

pub fn parse_grid_placement(val: &str) -> Option<GridPlacement> {
    let t = val.trim();
    if t.eq_ignore_ascii_case("auto") {
        return Some(GridPlacement::default());
    }
    if let Some((lhs, rhs)) = t.split_once('/') {
        let left = lhs.trim();
        let right = rhs.trim();
        let start = if left.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(parse_nonzero_grid_line(left)?)
        };
        if let Some(span) = parse_span_token(right) {
            return Some(GridPlacement {
                start,
                end: None,
                span: Some(span),
            });
        }
        let end = if right.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(parse_nonzero_grid_line(right)?)
        };
        return Some(GridPlacement {
            start,
            end,
            span: None,
        });
    }
    if let Some(span) = parse_span_token(t) {
        return Some(GridPlacement {
            start: None,
            end: None,
            span: Some(span),
        });
    }
    let line = parse_nonzero_grid_line(t)?;
    Some(GridPlacement {
        start: Some(line),
        end: None,
        span: None,
    })
}

fn parse_nonzero_grid_line(s: &str) -> Option<i32> {
    let n: i32 = s.trim().parse().ok()?;
    (n != 0).then_some(n)
}

fn parse_span_token(s: &str) -> Option<u16> {
    let rest = strip_prefix_ci(s.trim(), "span")?.trim();
    let n: u16 = rest.parse().ok()?;
    (n > 0).then_some(n.min(64))
}
