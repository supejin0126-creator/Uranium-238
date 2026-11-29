use super::calc::{parse_calc, CalcLength};
use super::parser::parse_selector_list;
use super::values::{parse_length, split_top_level, starts_with_ci, strip_suffix_ci};
use super::{
    ClearMode, Combinator, CompoundSelector, Declaration, FloatMode, Length, Property,
    PseudoClass, Selector, Specificity,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StyleMathSlot {
    Width,
    Height,
    MinWidth,
    MaxWidth,
    MinHeight,
    MaxHeight,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    Top,
    Right,
    Bottom,
    Left,
    BorderRadius,
    FlexBasis,
    RowGap,
    ColumnGap,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MathLenExpr {
    Term(CalcLength),
    Min(Vec<MathLenExpr>),
    Max(Vec<MathLenExpr>),
    Clamp(Box<MathLenExpr>, Box<MathLenExpr>, Box<MathLenExpr>),
}

impl MathLenExpr {
    pub fn resolve_units(&self, fs: f32, root_fs: f32, vw: f32, vh: f32) -> Self {
        match self {
            Self::Term(c) => Self::Term(c.resolve_units(fs, root_fs, vw, vh)),
            Self::Min(args) => {
                Self::Min(args.iter().map(|a| a.resolve_units(fs, root_fs, vw, vh)).collect())
            }
            Self::Max(args) => {
                Self::Max(args.iter().map(|a| a.resolve_units(fs, root_fs, vw, vh)).collect())
            }
            Self::Clamp(lo, val, hi) => Self::Clamp(
                Box::new(lo.resolve_units(fs, root_fs, vw, vh)),
                Box::new(val.resolve_units(fs, root_fs, vw, vh)),
                Box::new(hi.resolve_units(fs, root_fs, vw, vh)),
            ),
        }
    }

    pub fn has_percent(&self) -> bool {
        match self {
            Self::Term(c) => c.percent != 0.0,
            Self::Min(args) | Self::Max(args) => args.iter().any(Self::has_percent),
            Self::Clamp(a, b, c) => a.has_percent() || b.has_percent() || c.has_percent(),
        }
    }

    pub fn eval(&self, pct_base: f32, vw: f32, vh: f32) -> f32 {
        let v = match self {
            Self::Term(c) => c.eval(pct_base, vw, vh),
            Self::Min(args) => args
                .iter()
                .map(|a| a.eval(pct_base, vw, vh))
                .fold(f32::INFINITY, f32::min),
            Self::Max(args) => args
                .iter()
                .map(|a| a.eval(pct_base, vw, vh))
                .fold(f32::NEG_INFINITY, f32::max),
            Self::Clamp(lo, val, hi) => {
                let l = lo.eval(pct_base, vw, vh);
                let v = val.eval(pct_base, vw, vh);
                let h = hi.eval(pct_base, vw, vh);
                // CSS Values 4: max(MIN, min(VAL, MAX))
                v.min(h).max(l)
            }
        };
        if v.is_finite() { v } else { 0.0 }
    }
}

/// Evaluates `@supports (...)` condition header (e.g., `@supports (display: grid)` or `not (...)`).
pub fn supports_condition_matches(header: &str) -> bool {
    let body = header
        .get("@supports".len()..)
        .map(str::trim)
        .unwrap_or("");
    if body.is_empty() {
        return true;
    }
    eval_supports_expr(body, 0)
}

fn eval_supports_expr(expr: &str, depth: usize) -> bool {
    if depth > 12 {
        return false;
    }
    let s = expr.trim();
    if let Some(or_parts) = split_keyword_top_level(s, "or") {
        return or_parts.into_iter().any(|p| eval_supports_expr(p, depth + 1));
    }
    if let Some(and_parts) = split_keyword_top_level(s, "and") {
        return and_parts.into_iter().all(|p| eval_supports_expr(p, depth + 1));
    }
    if let Some(rest) = strip_ci_word(s, "not") {
        return !eval_supports_expr(rest, depth + 1);
    }
    if s.starts_with('(') && s.ends_with(')') && has_matching_outer_parens(s) {
        let inner = s[1..s.len() - 1].trim();
        if let Some(colon) = inner.find(':') {
            let prop = inner[..colon].trim();
            let val = inner[colon + 1..].trim();
            return supports_declaration(prop, val);
        }
        return eval_supports_expr(inner, depth + 1);
    }
    if let Some(rest) = s
        .strip_prefix("selector(")
        .or_else(|| (starts_with_ci(s, "selector(")).then(|| &s["selector(".len()..]))
    {
        if let Some(inner) = rest.strip_suffix(')') {
            return !parse_selector_list(inner).is_empty();
        }
    }
    true
}

fn supports_declaration(prop: &str, val: &str) -> bool {
    if prop.starts_with("--") {
        return !val.is_empty();
    }
    let prop_l = if prop.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(prop.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(prop)
    };
    let mut tmp = Vec::new();
    super::properties::expand_property_resolved(prop_l.as_ref(), val, false, &mut tmp);
    !tmp.is_empty() || super::values::contains_ci(val, "var(")
}

fn has_matching_outer_parens(s: &str) -> bool {
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q && (i == 0 || bytes[i - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i == bytes.len() - 1;
            }
        }
    }
    false
}

fn split_keyword_top_level<'a>(s: &'a str, kw: &str) -> Option<Vec<&'a str>> {
    let bytes = s.as_bytes();
    let kbytes = kw.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            _ if paren == 0
                && i + kbytes.len() < bytes.len()
                && bytes[i..i + kbytes.len()].eq_ignore_ascii_case(kbytes)
                && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')')
                && (bytes[i + kbytes.len()].is_ascii_whitespace()
                    || bytes[i + kbytes.len()] == b'(') =>
            {
                out.push(&s[start..i]);
                i += kbytes.len();
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if out.is_empty() {
        None
    } else {
        out.push(&s[start..]);
        Some(out)
    }
}

fn strip_ci_word<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let sb = s.as_bytes();
    let wb = word.as_bytes();
    if sb.len() > wb.len()
        && sb[..wb.len()].eq_ignore_ascii_case(wb)
        && (sb[wb.len()].is_ascii_whitespace() || sb[wb.len()] == b'(')
    {
        Some(s[wb.len()..].trim())
    } else {
        None
    }
}

/// Parses CSS `min(...)`, `max(...)`, or `clamp(...)` math functions into a [`MathLenExpr`].
pub fn parse_math_len_expr(raw: &str, depth: usize) -> Option<MathLenExpr> {
    if depth > 12 {
        return None;
    }
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if starts_with_ci(t, "min(") && t.ends_with(')') {
        let inner = &t[4..t.len() - 1];
        let args: Option<Vec<MathLenExpr>> = split_top_level(inner, ',')
            .into_iter()
            .map(|a| parse_math_arg(a, depth + 1))
            .collect();
        let list = args?;
        return (!list.is_empty()).then_some(MathLenExpr::Min(list));
    }
    if starts_with_ci(t, "max(") && t.ends_with(')') {
        let inner = &t[4..t.len() - 1];
        let args: Option<Vec<MathLenExpr>> = split_top_level(inner, ',')
            .into_iter()
            .map(|a| parse_math_arg(a, depth + 1))
            .collect();
        let list = args?;
        return (!list.is_empty()).then_some(MathLenExpr::Max(list));
    }
    if starts_with_ci(t, "clamp(") && t.ends_with(')') {
        let inner = &t[6..t.len() - 1];
        let parts = split_top_level(inner, ',');
        if parts.len() != 3 {
            return None;
        }
        return Some(MathLenExpr::Clamp(
            Box::new(parse_math_arg(parts[0], depth + 1)?),
            Box::new(parse_math_arg(parts[1], depth + 1)?),
            Box::new(parse_math_arg(parts[2], depth + 1)?),
        ));
    }
    parse_single_calc_term(t).map(MathLenExpr::Term)
}

fn parse_math_arg(raw: &str, depth: usize) -> Option<MathLenExpr> {
    let t = raw.trim();
    if starts_with_ci(t, "min(") || starts_with_ci(t, "max(") || starts_with_ci(t, "clamp(") {
        return parse_math_len_expr(t, depth);
    }
    if let Some(c) = parse_calc(t) {
        return Some(MathLenExpr::Term(c));
    }
    let wrapped = format!("calc({t})");
    if let Some(c) = parse_calc(&wrapped) {
        return Some(MathLenExpr::Term(c));
    }
    parse_single_calc_term(t).map(MathLenExpr::Term)
}

fn parse_single_calc_term(t: &str) -> Option<CalcLength> {
    match parse_basic_len(t)? {
        Length::Px(px) => Some(CalcLength { px, ..CalcLength::zero() }),
        Length::Percent(percent) => Some(CalcLength { percent, ..CalcLength::zero() }),
        Length::Em(em) => Some(CalcLength { em, ..CalcLength::zero() }),
        Length::Rem(rem) => Some(CalcLength { rem, ..CalcLength::zero() }),
        Length::Vw(vw) => Some(CalcLength { vw, ..CalcLength::zero() }),
        Length::Vh(vh) => Some(CalcLength { vh, ..CalcLength::zero() }),
        Length::Calc(id) => Some(CalcLength::get(id)),
    }
}

fn parse_basic_len(t: &str) -> Option<Length> {
    if t == "0" {
        return Some(Length::Px(0.0));
    }
    if starts_with_ci(t, "calc(") {
        return parse_calc(t).map(Length::calc);
    }
    if let Some(num) = strip_suffix_ci(t, "px") {
        return num.trim().parse::<f32>().ok().map(Length::Px);
    }
    if let Some(num) = t.strip_suffix('%') {
        return num.trim().parse::<f32>().ok().map(Length::Percent);
    }
    if let Some(num) = strip_suffix_ci(t, "rem") {
        return num.trim().parse::<f32>().ok().map(Length::Rem);
    }
    if let Some(num) = strip_suffix_ci(t, "em") {
        return num.trim().parse::<f32>().ok().map(Length::Em);
    }
    if let Some(num) = strip_suffix_ci(t, "vw") {
        return num.trim().parse::<f32>().ok().map(Length::Vw);
    }
    if let Some(num) = strip_suffix_ci(t, "vh") {
        return num.trim().parse::<f32>().ok().map(Length::Vh);
    }
    if let Some(num) = strip_suffix_ci(t, "pt") {
        return num.trim().parse::<f32>().ok().map(|v| Length::Px(v * 4.0 / 3.0));
    }
    if let Ok(n) = t.parse::<f32>() {
        if n == 0.0 {
            return Some(Length::Px(0.0));
        }
    }
    None
}

/// Evaluates `min(...)` / `max(...)` / `clamp(...)` standalone for `parse_length` when no
/// percentage context is available yet.
pub fn eval_math_length_standalone(raw: &str) -> Option<Length> {
    let expr = parse_math_len_expr(raw, 0)?;
    if let Some(u) = uniform_unit_eval(&expr) {
        return Some(u);
    }
    Some(Length::Px(expr.eval(0.0, 1280.0, 800.0)))
}

fn uniform_unit_eval(expr: &MathLenExpr) -> Option<Length> {
    match expr {
        MathLenExpr::Term(c) => {
            if c.percent != 0.0 && c.px == 0.0 && c.em == 0.0 && c.rem == 0.0 && c.vw == 0.0 && c.vh == 0.0 {
                Some(Length::Percent(c.percent))
            } else if c.percent == 0.0 && c.em == 0.0 && c.rem == 0.0 && c.vw == 0.0 && c.vh == 0.0 {
                Some(Length::Px(c.px))
            } else {
                None
            }
        }
        MathLenExpr::Min(args) | MathLenExpr::Max(args) => {
            let is_min = matches!(expr, MathLenExpr::Min(_));
            let resolved: Option<Vec<Length>> = args.iter().map(uniform_unit_eval).collect();
            let items = resolved?;
            if items.iter().all(|l| matches!(l, Length::Px(_))) {
                let mut best = match items[0] {
                    Length::Px(v) => v,
                    _ => 0.0,
                };
                for it in &items[1..] {
                    if let Length::Px(v) = *it {
                        best = if is_min { best.min(v) } else { best.max(v) };
                    }
                }
                return Some(Length::Px(best));
            }
            if items.iter().all(|l| matches!(l, Length::Percent(_))) {
                let mut best = match items[0] {
                    Length::Percent(v) => v,
                    _ => 0.0,
                };
                for it in &items[1..] {
                    if let Length::Percent(v) = *it {
                        best = if is_min { best.min(v) } else { best.max(v) };
                    }
                }
                return Some(Length::Percent(best));
            }
            None
        }
        MathLenExpr::Clamp(lo, val, hi) => {
            match (uniform_unit_eval(lo)?, uniform_unit_eval(val)?, uniform_unit_eval(hi)?) {
                (Length::Px(l), Length::Px(v), Length::Px(h)) => Some(Length::Px(v.min(h).max(l))),
                (Length::Percent(l), Length::Percent(v), Length::Percent(h)) => {
                    Some(Length::Percent(v.min(h).max(l)))
                }
                _ => None,
            }
        }
    }
}

/// Checks whether `clip` or `clip-path` encodes a 0-pixel screen-reader clip rect (`rect(0,0,0,0)`).
pub fn parse_clip_empty(prop: &str, val: &str) -> Option<bool> {
    let t = val.trim();
    if prop == "clip" {
        if t.eq_ignore_ascii_case("auto") {
            return Some(false);
        }
        if starts_with_ci(t, "rect(") && t.ends_with(')') {
            let inner = &t[5..t.len() - 1];
            let sep = if inner.contains(',') { ',' } else { ' ' };
            let nums: Vec<f32> = inner
                .split(sep)
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .filter_map(|p| parse_length(p).and_then(|l| match l {
                    Length::Px(px) => Some(px),
                    _ => None,
                }))
                .collect();
            if nums.len() == 4 {
                let top = nums[0];
                let right = nums[1];
                let bottom = nums[2];
                let left = nums[3];
                return Some(bottom <= top || right <= left);
            }
        }
    } else if prop == "clip-path" {
        if t.eq_ignore_ascii_case("none") {
            return Some(false);
        }
        if starts_with_ci(t, "inset(50%") || starts_with_ci(t, "inset(100%") {
            return Some(true);
        }
    }
    None
}

/// Maps property name to `StyleMathSlot` for deferred responsive `min/max/clamp` evaluation.
pub fn property_math_slot(name: &str) -> Option<StyleMathSlot> {
    Some(match name {
        "width" => StyleMathSlot::Width,
        "height" => StyleMathSlot::Height,
        "min-width" => StyleMathSlot::MinWidth,
        "max-width" => StyleMathSlot::MaxWidth,
        "min-height" => StyleMathSlot::MinHeight,
        "max-height" => StyleMathSlot::MaxHeight,
        "padding-top" => StyleMathSlot::PaddingTop,
        "padding-right" => StyleMathSlot::PaddingRight,
        "padding-bottom" => StyleMathSlot::PaddingBottom,
        "padding-left" => StyleMathSlot::PaddingLeft,
        "margin-top" => StyleMathSlot::MarginTop,
        "margin-right" => StyleMathSlot::MarginRight,
        "margin-bottom" => StyleMathSlot::MarginBottom,
        "margin-left" => StyleMathSlot::MarginLeft,
        "top" => StyleMathSlot::Top,
        "right" => StyleMathSlot::Right,
        "bottom" => StyleMathSlot::Bottom,
        "left" => StyleMathSlot::Left,
        "border-radius" => StyleMathSlot::BorderRadius,
        "flex-basis" => StyleMathSlot::FlexBasis,
        "row-gap" | "grid-row-gap" => StyleMathSlot::RowGap,
        "column-gap" | "grid-column-gap" => StyleMathSlot::ColumnGap,
        _ => return None,
    })
}

/// Computes maximum specificity contributed by a selector list (`:is()` / `:not()`).
pub fn max_selector_specificity(sels: &[Selector]) -> Specificity {
    sels.iter().map(|s| s.specificity).max().unwrap_or_default()
}

/// Computes full specificity of a selector including `:where()` (0) and `:is()`/`:not()`.
pub fn selector_specificity(segments: &[(Option<Combinator>, CompoundSelector)]) -> Specificity {
    let mut sp = Specificity::default();
    for (_, comp) in segments {
        if comp.id.is_some() {
            sp.ids = sp.ids.saturating_add(1);
        }
        sp.classes = sp
            .classes
            .saturating_add((comp.classes.len() + comp.attrs.len()) as u16);
        for p in &comp.pseudos {
            match p {
                PseudoClass::Where(_) => {}
                PseudoClass::Is(sels) | PseudoClass::Not(sels) => {
                    let sub = max_selector_specificity(sels);
                    sp.ids = sp.ids.saturating_add(sub.ids);
                    sp.classes = sp.classes.saturating_add(sub.classes);
                    sp.tags = sp.tags.saturating_add(sub.tags);
                }
                _ => sp.classes = sp.classes.saturating_add(1),
            }
        }
        if comp.tag.is_some() {
            sp.tags = sp.tags.saturating_add(1);
        }
    }
    sp
}

/// Scans `(...)` argument starting immediately after `'('`, respecting nested parens and quotes.
pub fn scan_paren_arg(input: &str, start: usize) -> (&str, usize) {
    let bytes = input.as_bytes();
    let mut pos = start;
    let mut depth = 1usize;
    let mut quote: Option<u8> = None;
    while pos < bytes.len() && depth > 0 {
        let b = bytes[pos];
        if let Some(q) = quote {
            if b == b'\\' && pos + 1 < bytes.len() {
                pos += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        pos += 1;
    }
    let arg = input[start..pos].trim();
    let next = if pos < bytes.len() { pos + 1 } else { pos };
    (arg, next)
}

/// Checks if a compound selector (or nested `:is`/`:where`/`:not`) references `:hover` or `:focus`.
pub fn compound_hover_focus(comp: &CompoundSelector) -> (bool, bool) {
    let (mut h, mut f) = (false, false);
    for p in &comp.pseudos {
        match p {
            PseudoClass::Hover => h = true,
            PseudoClass::Focus => f = true,
            PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
                for s in sels {
                    for (_, c) in &s.segments {
                        let (ch, cf) = compound_hover_focus(c);
                        h |= ch;
                        f |= cf;
                    }
                }
            }
            _ => {}
        }
    }
    (h, f)
}

/// Returns `true` if `prop` can produce `position: sticky` or any CSS transform/transition/animation.
pub(super) fn is_motion_or_sticky_decl(prop: &Property) -> bool {
    match prop {
        Property::Position(super::Position::Sticky)
        | Property::Transform(_)
        | Property::TransformOrigin(_)
        | Property::Transition(_)
        | Property::TransitionProperty(_)
        | Property::TransitionDuration(_)
        | Property::TransitionTimingFunction(_)
        | Property::TransitionDelay(_)
        | Property::Animation(_)
        | Property::AnimationName(_)
        | Property::AnimationDuration(_)
        | Property::AnimationTimingFunction(_)
        | Property::AnimationDelay(_)
        | Property::AnimationIterationCount(_)
        | Property::AnimationDirection(_)
        | Property::AnimationFillMode(_)
        | Property::AnimationPlayState(_) => true,
        Property::DeferredVar { prop, .. } => {
            prop == "position"
                || prop == "transform"
                || prop == "transform-origin"
                || prop.starts_with("transition")
                || prop.starts_with("animation")
        }
        _ => false,
    }
}

/// Parses CSS `float` and `clear` properties, returning `true` when `name` matched.
pub(super) fn expand_float_clear_property(
    name: &str,
    val: &str,
    important: bool,
    out: &mut Vec<Declaration>,
) -> bool {
    let prop = match name {
        "float" => {
            if val.eq_ignore_ascii_case("none") {
                Some(Property::Float(FloatMode::None))
            } else if val.eq_ignore_ascii_case("left") {
                Some(Property::Float(FloatMode::Left))
            } else if val.eq_ignore_ascii_case("right") {
                Some(Property::Float(FloatMode::Right))
            } else {
                None
            }
        }
        "clear" => {
            if val.eq_ignore_ascii_case("none") {
                Some(Property::Clear(ClearMode::None))
            } else if val.eq_ignore_ascii_case("left") {
                Some(Property::Clear(ClearMode::Left))
            } else if val.eq_ignore_ascii_case("right") {
                Some(Property::Clear(ClearMode::Right))
            } else if val.eq_ignore_ascii_case("both") {
                Some(Property::Clear(ClearMode::Both))
            } else {
                None
            }
        }
        _ => return false,
    };
    if let Some(property) = prop {
        out.push(Declaration { property, important });
    }
    true
}
