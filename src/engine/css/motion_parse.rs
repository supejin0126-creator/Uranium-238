use super::motion::{
    AnimationDirection, AnimationFillMode, AnimationPlayState, AnimationSpec, KeyframeStop,
    KeyframesRule, StepPosition, TimingFunction, TransformOp, TransformOrigin, TransitionProperty,
    TransitionSpec,
};
use super::values::{
    parse_length, split_top_level, starts_with_ci, strip_quotes, strip_suffix_ci,
};
use super::{Declaration, Length, Property};

pub fn parse_time_ms(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(ms) = strip_suffix_ci(s, "ms") {
        let v: f32 = ms.trim().parse().ok()?;
        return v.is_finite().then_some(v);
    }
    if let Some(sec) = strip_suffix_ci(s, "s") {
        let v: f32 = sec.trim().parse().ok()?;
        return v.is_finite().then_some(v * 1000.0);
    }
    if s == "0" || s == "0.0" {
        return Some(0.0);
    }
    None
}

pub fn parse_angle_rad(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(deg) = strip_suffix_ci(s, "deg") {
        let v: f32 = deg.trim().parse().ok()?;
        return v.is_finite().then(|| v.to_radians());
    }
    if let Some(grad) = strip_suffix_ci(s, "grad") {
        let v: f32 = grad.trim().parse().ok()?;
        return v.is_finite().then(|| v * std::f32::consts::PI / 200.0);
    }
    if let Some(rad) = strip_suffix_ci(s, "rad") {
        let v: f32 = rad.trim().parse().ok()?;
        return v.is_finite().then_some(v);
    }
    if let Some(turn) = strip_suffix_ci(s, "turn") {
        let v: f32 = turn.trim().parse().ok()?;
        return v.is_finite().then_some(v * std::f32::consts::TAU);
    }
    if s == "0" || s == "0.0" {
        return Some(0.0);
    }
    None
}

pub fn parse_timing_function(raw: &str) -> Option<TimingFunction> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("linear") {
        return Some(TimingFunction::Linear);
    }
    if s.eq_ignore_ascii_case("ease") {
        return Some(TimingFunction::Ease);
    }
    if s.eq_ignore_ascii_case("ease-in") {
        return Some(TimingFunction::EaseIn);
    }
    if s.eq_ignore_ascii_case("ease-out") {
        return Some(TimingFunction::EaseOut);
    }
    if s.eq_ignore_ascii_case("ease-in-out") {
        return Some(TimingFunction::EaseInOut);
    }
    if s.eq_ignore_ascii_case("step-start") {
        return Some(TimingFunction::Steps(1, StepPosition::Start));
    }
    if s.eq_ignore_ascii_case("step-end") {
        return Some(TimingFunction::Steps(1, StepPosition::End));
    }
    let open = s.find('(')?;
    if !s.ends_with(')') {
        return None;
    }
    let fname = s[..open].trim();
    let args = split_top_level(&s[open + 1..s.len() - 1], ',');
    if fname.eq_ignore_ascii_case("cubic-bezier") && args.len() == 4 {
        let x1: f32 = args[0].trim().parse().ok()?;
        let y1: f32 = args[1].trim().parse().ok()?;
        let x2: f32 = args[2].trim().parse().ok()?;
        let y2: f32 = args[3].trim().parse().ok()?;
        if x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite() {
            return Some(TimingFunction::CubicBezier(x1, y1, x2, y2));
        }
    } else if fname.eq_ignore_ascii_case("steps") && (1..=2).contains(&args.len()) {
        let n: u32 = args[0].trim().parse().ok()?;
        if n == 0 {
            return None;
        }
        let pos = if args.len() == 2 {
            let kw = args[1].trim();
            if kw.eq_ignore_ascii_case("start") || kw.eq_ignore_ascii_case("jump-start") {
                StepPosition::Start
            } else if kw.eq_ignore_ascii_case("end") || kw.eq_ignore_ascii_case("jump-end") {
                StepPosition::End
            } else {
                return None;
            }
        } else {
            StepPosition::End
        };
        return Some(TimingFunction::Steps(n, pos));
    }
    None
}

pub fn parse_transform_list(raw: &str) -> Option<Vec<TransformOp>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let bytes = s.as_bytes();
    let mut ops = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != b'(' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let fname = &s[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            return None;
        }
        i += 1;
        let arg_start = i;
        let mut depth = 1usize;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if depth != 0 {
            return None;
        }
        let args: Vec<&str> = split_top_level(&s[arg_start..i - 1], ',')
            .into_iter()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect();
        ops.push(parse_transform_fn(fname, &args)?);
    }
    (!ops.is_empty()).then_some(ops)
}

fn parse_transform_fn(fname: &str, args: &[&str]) -> Option<TransformOp> {
    match fname.to_ascii_lowercase().as_str() {
        "translate" if (1..=2).contains(&args.len()) => {
            let x = parse_length(args[0])?;
            let y = if args.len() == 2 {
                parse_length(args[1])?
            } else {
                Length::Px(0.0)
            };
            Some(TransformOp::Translate(x, y))
        }
        "translatex" if args.len() == 1 => {
            Some(TransformOp::Translate(parse_length(args[0])?, Length::Px(0.0)))
        }
        "translatey" if args.len() == 1 => {
            Some(TransformOp::Translate(Length::Px(0.0), parse_length(args[0])?))
        }
        "translate3d" if args.len() == 3 => {
            Some(TransformOp::Translate(parse_length(args[0])?, parse_length(args[1])?))
        }
        "scale" if (1..=2).contains(&args.len()) => {
            let sx = parse_scale_num(args[0])?;
            let sy = if args.len() == 2 {
                parse_scale_num(args[1])?
            } else {
                sx
            };
            Some(TransformOp::Scale(sx, sy))
        }
        "scalex" if args.len() == 1 => Some(TransformOp::Scale(parse_scale_num(args[0])?, 1.0)),
        "scaley" if args.len() == 1 => Some(TransformOp::Scale(1.0, parse_scale_num(args[0])?)),
        "scale3d" if args.len() == 3 => {
            Some(TransformOp::Scale(parse_scale_num(args[0])?, parse_scale_num(args[1])?))
        }
        "rotate" | "rotatez" if args.len() == 1 => Some(TransformOp::Rotate(parse_angle_rad(args[0])?)),
        "skew" if (1..=2).contains(&args.len()) => {
            let ax = parse_angle_rad(args[0])?;
            let ay = if args.len() == 2 {
                parse_angle_rad(args[1])?
            } else {
                0.0
            };
            Some(TransformOp::Skew(ax, ay))
        }
        "skewx" if args.len() == 1 => Some(TransformOp::Skew(parse_angle_rad(args[0])?, 0.0)),
        "skewy" if args.len() == 1 => Some(TransformOp::Skew(0.0, parse_angle_rad(args[0])?)),
        "matrix" if args.len() == 6 => {
            // CSS `matrix(a, b, c, d, tx, ty)` is column-major `[a c tx; b d ty]`.
            let a: f32 = args[0].parse().ok()?;
            let b: f32 = args[1].parse().ok()?;
            let c: f32 = args[2].parse().ok()?;
            let d: f32 = args[3].parse().ok()?;
            let tx: f32 = args[4].parse().ok()?;
            let ty: f32 = args[5].parse().ok()?;
            [a, b, c, d, tx, ty]
                .iter()
                .all(|v| v.is_finite())
                .then_some(TransformOp::Matrix([a, c, b, d, tx, ty]))
        }
        _ => None,
    }
}

fn parse_scale_num(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(pct) = s.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        return v.is_finite().then_some(v / 100.0);
    }
    let v: f32 = s.parse().ok()?;
    v.is_finite().then_some(v)
}

pub fn parse_transform_origin(raw: &str) -> Option<TransformOrigin> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let parse_axis = |tok: &str, is_x: bool| -> Option<Length> {
        if tok.eq_ignore_ascii_case("center") {
            Some(Length::Percent(50.0))
        } else if is_x && tok.eq_ignore_ascii_case("left") {
            Some(Length::Percent(0.0))
        } else if is_x && tok.eq_ignore_ascii_case("right") {
            Some(Length::Percent(100.0))
        } else if !is_x && tok.eq_ignore_ascii_case("top") {
            Some(Length::Percent(0.0))
        } else if !is_x && tok.eq_ignore_ascii_case("bottom") {
            Some(Length::Percent(100.0))
        } else {
            parse_length(tok)
        }
    };
    if tokens.len() == 1 {
        let t = tokens[0];
        if t.eq_ignore_ascii_case("top") {
            return Some(TransformOrigin { x: Length::Percent(50.0), y: Length::Percent(0.0) });
        }
        if t.eq_ignore_ascii_case("bottom") {
            return Some(TransformOrigin { x: Length::Percent(50.0), y: Length::Percent(100.0) });
        }
        return Some(TransformOrigin { x: parse_axis(t, true)?, y: Length::Percent(50.0) });
    }
    let swapped = (tokens[0].eq_ignore_ascii_case("top")
        || tokens[0].eq_ignore_ascii_case("bottom"))
        && (tokens[1].eq_ignore_ascii_case("left")
            || tokens[1].eq_ignore_ascii_case("right")
            || tokens[1].eq_ignore_ascii_case("center"));
    let (tx, ty) = if swapped { (tokens[1], tokens[0]) } else { (tokens[0], tokens[1]) };
    Some(TransformOrigin { x: parse_axis(tx, true)?, y: parse_axis(ty, false)? })
}

pub fn parse_transition_property(raw: &str) -> TransitionProperty {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("all") {
        TransitionProperty::All
    } else if s.eq_ignore_ascii_case("none") {
        TransitionProperty::None
    } else if s.eq_ignore_ascii_case("transform") {
        TransitionProperty::Transform
    } else if s.eq_ignore_ascii_case("opacity") {
        TransitionProperty::Opacity
    } else if s.eq_ignore_ascii_case("background-color") || s.eq_ignore_ascii_case("background") {
        TransitionProperty::BackgroundColor
    } else if s.eq_ignore_ascii_case("color") {
        TransitionProperty::Color
    } else if s.eq_ignore_ascii_case("border-color") {
        TransitionProperty::BorderColor
    } else if s.eq_ignore_ascii_case("border-radius") {
        TransitionProperty::BorderRadius
    } else {
        TransitionProperty::Other
    }
}

fn split_ws_top_level(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, &b) in s.as_bytes().iter().enumerate() {
        match b {
            b'(' => {
                start.get_or_insert(i);
                depth += 1;
            }
            b')' => depth = depth.saturating_sub(1),
            b' ' | b'\t' | b'\n' | b'\r' if depth == 0 => {
                if let Some(st) = start.take() {
                    parts.push(&s[st..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(st) = start {
        parts.push(&s[st..]);
    }
    parts
}

fn parse_transition_shorthand(val: &str) -> Vec<TransitionSpec> {
    let mut out = Vec::new();
    for item in split_top_level(val, ',') {
        let tokens = split_ws_top_level(item);
        if tokens.is_empty() {
            continue;
        }
        let mut spec = TransitionSpec::default();
        let mut seen_duration = false;
        let mut seen_prop = false;
        for tok in tokens {
            if let Some(ms) = parse_time_ms(tok) {
                if !seen_duration {
                    spec.duration_ms = ms.max(0.0);
                    seen_duration = true;
                } else {
                    spec.delay_ms = ms.max(0.0);
                }
            } else if let Some(tf) = parse_timing_function(tok) {
                spec.timing = tf;
            } else if !seen_prop {
                spec.property = parse_transition_property(tok);
                seen_prop = true;
            }
        }
        out.push(spec);
    }
    out
}

fn parse_animation_direction(tok: &str) -> Option<AnimationDirection> {
    if tok.eq_ignore_ascii_case("normal") {
        Some(AnimationDirection::Normal)
    } else if tok.eq_ignore_ascii_case("reverse") {
        Some(AnimationDirection::Reverse)
    } else if tok.eq_ignore_ascii_case("alternate") {
        Some(AnimationDirection::Alternate)
    } else if tok.eq_ignore_ascii_case("alternate-reverse") {
        Some(AnimationDirection::AlternateReverse)
    } else {
        None
    }
}

fn parse_animation_fill_mode(tok: &str) -> Option<AnimationFillMode> {
    if tok.eq_ignore_ascii_case("none") {
        Some(AnimationFillMode::None)
    } else if tok.eq_ignore_ascii_case("forwards") {
        Some(AnimationFillMode::Forwards)
    } else if tok.eq_ignore_ascii_case("backwards") {
        Some(AnimationFillMode::Backwards)
    } else if tok.eq_ignore_ascii_case("both") {
        Some(AnimationFillMode::Both)
    } else {
        None
    }
}

fn parse_animation_play_state(tok: &str) -> Option<AnimationPlayState> {
    if tok.eq_ignore_ascii_case("running") {
        Some(AnimationPlayState::Running)
    } else if tok.eq_ignore_ascii_case("paused") {
        Some(AnimationPlayState::Paused)
    } else {
        None
    }
}

fn parse_iteration_count(tok: &str) -> Option<Option<f32>> {
    if tok.eq_ignore_ascii_case("infinite") {
        return Some(None);
    }
    let v: f32 = tok.trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(Some(v))
}

fn parse_animation_shorthand(val: &str) -> Vec<AnimationSpec> {
    let mut out = Vec::new();
    for item in split_top_level(val, ',') {
        let tokens = split_ws_top_level(item);
        if tokens.is_empty() {
            continue;
        }
        if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("none") {
            out.push(AnimationSpec::default());
            continue;
        }
        let mut spec = AnimationSpec::default();
        let (mut s_dur, mut s_tf, mut s_it, mut s_dir, mut s_fill, mut s_play) =
            (false, false, false, false, false, false);
        for tok in tokens {
            if let Some(ms) = parse_time_ms(tok) {
                if !s_dur {
                    spec.duration_ms = ms.max(0.0);
                    s_dur = true;
                } else {
                    spec.delay_ms = ms;
                }
            } else if !s_tf && parse_timing_function(tok).is_some() {
                spec.timing = parse_timing_function(tok).unwrap_or_default();
                s_tf = true;
            } else if !s_it && parse_iteration_count(tok).is_some() {
                spec.iteration_count = parse_iteration_count(tok).unwrap_or(Some(1.0));
                s_it = true;
            } else if !s_dir && parse_animation_direction(tok).is_some() {
                spec.direction = parse_animation_direction(tok).unwrap_or_default();
                s_dir = true;
            } else if !s_fill && parse_animation_fill_mode(tok).is_some() {
                spec.fill_mode = parse_animation_fill_mode(tok).unwrap_or_default();
                s_fill = true;
            } else if !s_play && parse_animation_play_state(tok).is_some() {
                spec.play_state = parse_animation_play_state(tok).unwrap_or_default();
                s_play = true;
            } else if spec.name.is_empty() {
                let name = strip_quotes(tok);
                if !name.eq_ignore_ascii_case("none") {
                    spec.name = name.to_owned();
                }
            }
        }
        out.push(spec);
    }
    out
}

/// Parses CSS `transform`, `transition*`, and `animation*` properties.
pub fn expand_motion_property(
    name: &str,
    val: &str,
    important: bool,
    out: &mut Vec<Declaration>,
) -> bool {
    let mut push = |property: Property| out.push(Declaration { property, important });
    match name {
        "transform" => {
            if let Some(ops) = parse_transform_list(val) {
                push(Property::Transform(ops));
            }
        }
        "transform-origin" => {
            if let Some(origin) = parse_transform_origin(val) {
                push(Property::TransformOrigin(origin));
            }
        }
        "transition" => {
            let specs = parse_transition_shorthand(val);
            if !specs.is_empty() {
                push(Property::Transition(specs));
            }
        }
        "transition-property" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().map(parse_transition_property).collect();
            if !v.is_empty() {
                push(Property::TransitionProperty(v));
            }
        }
        "transition-duration" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_time_ms).map(|x| x.max(0.0)).collect();
            if !v.is_empty() {
                push(Property::TransitionDuration(v));
            }
        }
        "transition-timing-function" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_timing_function).collect();
            if !v.is_empty() {
                push(Property::TransitionTimingFunction(v));
            }
        }
        "transition-delay" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_time_ms).collect();
            if !v.is_empty() {
                push(Property::TransitionDelay(v));
            }
        }
        "animation" => {
            let specs = parse_animation_shorthand(val);
            if !specs.is_empty() {
                push(Property::Animation(specs));
            }
        }
        "animation-name" => {
            let v: Vec<_> = split_top_level(val, ',')
                .into_iter()
                .map(|t| {
                    let s = strip_quotes(t.trim());
                    if s.eq_ignore_ascii_case("none") { String::new() } else { s.to_owned() }
                })
                .collect();
            if !v.is_empty() {
                push(Property::AnimationName(v));
            }
        }
        "animation-duration" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_time_ms).map(|x| x.max(0.0)).collect();
            if !v.is_empty() {
                push(Property::AnimationDuration(v));
            }
        }
        "animation-timing-function" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_timing_function).collect();
            if !v.is_empty() {
                push(Property::AnimationTimingFunction(v));
            }
        }
        "animation-delay" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_time_ms).collect();
            if !v.is_empty() {
                push(Property::AnimationDelay(v));
            }
        }
        "animation-iteration-count" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_iteration_count).collect();
            if !v.is_empty() {
                push(Property::AnimationIterationCount(v));
            }
        }
        "animation-direction" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_animation_direction).collect();
            if !v.is_empty() {
                push(Property::AnimationDirection(v));
            }
        }
        "animation-fill-mode" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_animation_fill_mode).collect();
            if !v.is_empty() {
                push(Property::AnimationFillMode(v));
            }
        }
        "animation-play-state" => {
            let v: Vec<_> = split_top_level(val, ',').into_iter().filter_map(parse_animation_play_state).collect();
            if !v.is_empty() {
                push(Property::AnimationPlayState(v));
            }
        }
        _ => return false,
    }
    true
}

/// Parses a `@keyframes <name> { ... }` (or `@-webkit-keyframes`) at-rule body.
pub fn parse_keyframes_rule(
    header: &str,
    body: &str,
    parse_decls: fn(&str) -> Vec<Declaration>,
) -> Option<KeyframesRule> {
    let rest = if starts_with_ci(header, "@keyframes") {
        header["@keyframes".len()..].trim()
    } else if starts_with_ci(header, "@-webkit-keyframes") {
        header["@-webkit-keyframes".len()..].trim()
    } else {
        return None;
    };
    let name = strip_quotes(rest).trim();
    if name.is_empty() {
        return None;
    }

    let mut stops: Vec<KeyframeStop> = Vec::new();
    let bytes = body.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let sel_start = pos;
        while pos < bytes.len() && bytes[pos] != b'{' && bytes[pos] != b'}' {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        if bytes[pos] == b'}' {
            pos += 1;
            continue;
        }
        let sel_text = body[sel_start..pos].trim();
        pos += 1;
        let block_start = pos;
        let mut depth = 1usize;
        while pos < bytes.len() && depth > 0 {
            match bytes[pos] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            pos += 1;
        }
        let block_end = if depth == 0 { pos - 1 } else { pos };
        let decls = parse_decls(&body[block_start..block_end]);
        if decls.is_empty() {
            continue;
        }
        for tok in split_top_level(sel_text, ',') {
            if let Some(offset) = parse_keyframe_offset(tok) {
                if let Some(existing) = stops.iter_mut().find(|s| (s.offset - offset).abs() < 1e-4) {
                    existing.declarations.extend(decls.clone());
                } else {
                    stops.push(KeyframeStop { offset, declarations: decls.clone() });
                }
            }
        }
    }

    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    Some(KeyframesRule { name: name.to_owned(), stops })
}

fn parse_keyframe_offset(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("from") {
        return Some(0.0);
    }
    if s.eq_ignore_ascii_case("to") {
        return Some(1.0);
    }
    let pct = s.strip_suffix('%')?;
    let v: f32 = pct.trim().parse().ok()?;
    v.is_finite().then(|| (v / 100.0).clamp(0.0, 1.0))
}
