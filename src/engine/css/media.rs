use super::values::{parse_length, split_top_level, strip_prefix_ci};
use super::Length;

#[derive(Debug, Clone, PartialEq)]
pub enum MediaTerm {
    All,
    Screen,
    Print,
    Speech,
    MinWidth(f32),
    MaxWidth(f32),
    GtWidth(f32),
    LtWidth(f32),
    MinHeight(f32),
    MaxHeight(f32),
    GtHeight(f32),
    LtHeight(f32),
    ExactWidth(f32),
    ExactHeight(f32),
    OrientationLandscape,
    OrientationPortrait,
    PrefersDark,
    PrefersLight,
    And(Vec<MediaTerm>),
    Or(Vec<MediaTerm>),
    Not(Box<MediaTerm>),
    UnknownTrue,
    UnknownFalse,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaBranch {
    pub negated: bool,
    pub terms: Vec<MediaTerm>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaQuery {
    pub branches: Vec<MediaBranch>, // comma-separated OR
}

impl MediaQuery {
    pub fn parse(header: &str) -> Self {
        let rest = header.trim();
        let body = strip_prefix_ci(rest, "@media").unwrap_or(rest).trim();
        if body.is_empty() {
            return Self {
                branches: vec![MediaBranch {
                    negated: false,
                    terms: vec![MediaTerm::All],
                }],
            };
        }
        let mut branches = Vec::new();
        for raw_branch in split_top_level(body, ',') {
            let mut b = raw_branch.trim();
            if b.is_empty() {
                continue;
            }
            let mut negated = false;
            if let Some(after_not) = strip_media_kw(b, "not") {
                negated = true;
                b = after_not;
            } else if let Some(after_only) = strip_media_kw(b, "only") {
                b = after_only;
            }
            let terms = parse_branch_terms(b);
            branches.push(MediaBranch { negated, terms });
        }
        Self { branches }
    }

    pub fn matches(&self, vw: f32, vh: f32) -> bool {
        if self.branches.is_empty() {
            return true;
        }
        for branch in &self.branches {
            let all_ok = branch.terms.iter().all(|t| eval_term(t, vw, vh));
            let branch_result = if branch.negated { !all_ok } else { all_ok };
            if branch_result {
                return true;
            }
        }
        false
    }
}

fn eval_term(term: &MediaTerm, vw: f32, vh: f32) -> bool {
    match term {
        MediaTerm::All | MediaTerm::Screen | MediaTerm::UnknownTrue => true,
        MediaTerm::Print | MediaTerm::Speech | MediaTerm::UnknownFalse => false,
        MediaTerm::MinWidth(w) => vw >= *w,
        MediaTerm::MaxWidth(w) => vw <= *w,
        MediaTerm::GtWidth(w) => vw > *w,
        MediaTerm::LtWidth(w) => vw < *w,
        MediaTerm::MinHeight(h) => vh >= *h,
        MediaTerm::MaxHeight(h) => vh <= *h,
        MediaTerm::GtHeight(h) => vh > *h,
        MediaTerm::LtHeight(h) => vh < *h,
        MediaTerm::ExactWidth(w) => (vw - *w).abs() < 0.5,
        MediaTerm::ExactHeight(h) => (vh - *h).abs() < 0.5,
        MediaTerm::OrientationLandscape => vw >= vh,
        MediaTerm::OrientationPortrait => vh > vw,
        MediaTerm::PrefersDark => false,
        MediaTerm::PrefersLight => true,
        MediaTerm::And(list) => list.iter().all(|t| eval_term(t, vw, vh)),
        MediaTerm::Or(list) => list.iter().any(|t| eval_term(t, vw, vh)),
        MediaTerm::Not(inner) => !eval_term(inner, vw, vh),
    }
}

fn strip_media_kw<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = strip_prefix_ci(s, kw)?;
    let first = rest.as_bytes().first().copied()?;
    if first.is_ascii_whitespace() || first == b'(' {
        Some(rest.trim())
    } else {
        None
    }
}

fn parse_branch_terms(b: &str) -> Vec<MediaTerm> {
    if let Some(or_parts) = split_media_op(b, "or") {
        let alts = or_parts
            .into_iter()
            .map(|p| {
                let ts = parse_branch_terms(p.trim());
                if ts.len() == 1 {
                    ts.into_iter().next().unwrap()
                } else {
                    MediaTerm::And(ts)
                }
            })
            .collect();
        return vec![MediaTerm::Or(alts)];
    }

    let mut terms = Vec::new();
    let mut i = 0usize;
    let mut pending_not = false;
    let bytes = b.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'(' {
            i += 1;
            let start = i;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'(' {
                    depth += 1;
                } else if bytes[i] == b')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                i += 1;
            }
            let feat = b[start..i].trim();
            if i < bytes.len() {
                i += 1;
            }
            let mut term = parse_paren_media_expr(feat, 0);
            if pending_not {
                term = MediaTerm::Not(Box::new(term));
                pending_not = false;
            }
            terms.push(term);
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'(' {
                i += 1;
            }
            let tok = b[start..i].trim();
            if tok.eq_ignore_ascii_case("and") {
                continue;
            } else if tok.eq_ignore_ascii_case("not") {
                pending_not = !pending_not;
                continue;
            } else {
                let mut term = if tok.eq_ignore_ascii_case("all") {
                    MediaTerm::All
                } else if tok.eq_ignore_ascii_case("screen") {
                    MediaTerm::Screen
                } else if tok.eq_ignore_ascii_case("print") {
                    MediaTerm::Print
                } else if tok.eq_ignore_ascii_case("speech") {
                    MediaTerm::Speech
                } else {
                    MediaTerm::UnknownFalse
                };
                if pending_not {
                    term = MediaTerm::Not(Box::new(term));
                    pending_not = false;
                }
                terms.push(term);
            }
        }
    }
    if terms.is_empty() {
        terms.push(MediaTerm::All);
    }
    terms
}

fn parse_paren_media_expr(feat: &str, depth: usize) -> MediaTerm {
    if depth > 12 {
        return MediaTerm::UnknownFalse;
    }
    let f = feat.trim();
    if f.is_empty() {
        return MediaTerm::UnknownFalse;
    }
    if let Some(or_parts) = split_media_op(f, "or") {
        let alts = or_parts
            .into_iter()
            .map(|p| parse_paren_media_expr(p, depth + 1))
            .collect();
        return MediaTerm::Or(alts);
    }
    if let Some(and_parts) = split_media_op(f, "and") {
        let parts = and_parts
            .into_iter()
            .map(|p| parse_paren_media_expr(p, depth + 1))
            .collect();
        return MediaTerm::And(parts);
    }
    if let Some(rest) = strip_media_kw(f, "not") {
        return MediaTerm::Not(Box::new(parse_paren_media_expr(rest, depth + 1)));
    }
    if f.starts_with('(') && f.ends_with(')') && matching_outer_parens(f) {
        return parse_paren_media_expr(&f[1..f.len() - 1], depth + 1);
    }
    parse_media_feature(f)
}

fn matching_outer_parens(s: &str) -> bool {
    let mut depth = 0usize;
    for (i, b) in s.bytes().enumerate() {
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i == s.len() - 1;
            }
        }
    }
    false
}

fn split_media_op<'a>(s: &'a str, kw: &str) -> Option<Vec<&'a str>> {
    let bytes = s.as_bytes();
    let kb = kw.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            _ if paren == 0
                && i + kb.len() < bytes.len()
                && bytes[i..i + kb.len()].eq_ignore_ascii_case(kb)
                && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')')
                && (bytes[i + kb.len()].is_ascii_whitespace()
                    || bytes[i + kb.len()] == b'(') =>
            {
                out.push(&s[start..i]);
                i += kb.len();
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

fn media_length_px(val: &str) -> Option<f32> {
    parse_length(val).and_then(|l| match l {
        Length::Px(p) => Some(p),
        Length::Em(e) | Length::Rem(e) => Some(e * 16.0),
        _ => None,
    })
}

fn parse_media_feature(feat: &str) -> MediaTerm {
    if let Some(colon) = feat.find(':') {
        let name = feat[..colon].trim();
        let val = feat[colon + 1..].trim();
        return parse_colon_feature(name, val);
    }
    if feat.contains('<') || feat.contains('>') || feat.contains('=') {
        return parse_range_feature(feat).unwrap_or(MediaTerm::UnknownFalse);
    }
    // Boolean context: (hover), (pointer), (color) are true on desktop; mobile/unknown -> false.
    let f = feat.trim();
    if f.eq_ignore_ascii_case("hover")
        || f.eq_ignore_ascii_case("any-hover")
        || f.eq_ignore_ascii_case("pointer")
        || f.eq_ignore_ascii_case("any-pointer")
        || f.eq_ignore_ascii_case("color")
    {
        MediaTerm::UnknownTrue
    } else {
        MediaTerm::UnknownFalse
    }
}

fn parse_colon_feature(name: &str, val: &str) -> MediaTerm {
    if name.eq_ignore_ascii_case("min-width") {
        media_length_px(val).map(MediaTerm::MinWidth).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("max-width") {
        media_length_px(val).map(MediaTerm::MaxWidth).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("min-height") {
        media_length_px(val).map(MediaTerm::MinHeight).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("max-height") {
        media_length_px(val).map(MediaTerm::MaxHeight).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("width") {
        media_length_px(val).map(MediaTerm::ExactWidth).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("height") {
        media_length_px(val).map(MediaTerm::ExactHeight).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("orientation") {
        if val.eq_ignore_ascii_case("landscape") {
            MediaTerm::OrientationLandscape
        } else if val.eq_ignore_ascii_case("portrait") {
            MediaTerm::OrientationPortrait
        } else {
            MediaTerm::UnknownFalse
        }
    } else if name.eq_ignore_ascii_case("prefers-color-scheme") {
        if val.eq_ignore_ascii_case("light") {
            MediaTerm::PrefersLight
        } else if val.eq_ignore_ascii_case("dark") {
            MediaTerm::PrefersDark
        } else {
            MediaTerm::UnknownFalse
        }
    } else if name.eq_ignore_ascii_case("hover") || name.eq_ignore_ascii_case("any-hover") {
        if val.eq_ignore_ascii_case("hover") {
            MediaTerm::UnknownTrue
        } else {
            MediaTerm::UnknownFalse
        }
    } else if name.eq_ignore_ascii_case("pointer") || name.eq_ignore_ascii_case("any-pointer") {
        if val.eq_ignore_ascii_case("fine") {
            MediaTerm::UnknownTrue
        } else {
            MediaTerm::UnknownFalse
        }
    } else if name.eq_ignore_ascii_case("prefers-reduced-motion")
        || name.eq_ignore_ascii_case("prefers-contrast")
    {
        if val.eq_ignore_ascii_case("no-preference") {
            MediaTerm::UnknownTrue
        } else {
            MediaTerm::UnknownFalse
        }
    } else if name.eq_ignore_ascii_case("forced-colors") {
        if val.eq_ignore_ascii_case("none") {
            MediaTerm::UnknownTrue
        } else {
            MediaTerm::UnknownFalse
        }
    } else {
        // Unknown or mobile-only features (max-device-width, inverted-colors, etc.) -> false on desktop.
        MediaTerm::UnknownFalse
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RangeOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

impl RangeOp {
    fn flip(self) -> Self {
        match self {
            Self::Lt => Self::Gt,
            Self::Le => Self::Ge,
            Self::Gt => Self::Lt,
            Self::Ge => Self::Le,
            Self::Eq => Self::Eq,
        }
    }
}

fn parse_range_feature(feat: &str) -> Option<MediaTerm> {
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    let mut ops: Vec<RangeOp> = Vec::with_capacity(2);
    let bytes = feat.as_bytes();
    let mut seg_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let op = match bytes[i] {
            b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => Some((RangeOp::Le, 2)),
            b'>' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => Some((RangeOp::Ge, 2)),
            b'<' => Some((RangeOp::Lt, 1)),
            b'>' => Some((RangeOp::Gt, 1)),
            b'=' => Some((RangeOp::Eq, 1)),
            _ => None,
        };
        if let Some((r_op, len)) = op {
            parts.push(feat[seg_start..i].trim());
            ops.push(r_op);
            i += len;
            seg_start = i;
        } else {
            i += 1;
        }
    }
    parts.push(feat[seg_start..].trim());

    match (parts.len(), ops.len()) {
        (2, 1) => {
            if let Some(dim) = parse_range_dim(parts[0]) {
                let px = media_length_px(parts[1])?;
                Some(make_range_term(dim, ops[0], px))
            } else if let Some(dim) = parse_range_dim(parts[1]) {
                let px = media_length_px(parts[0])?;
                Some(make_range_term(dim, ops[0].flip(), px))
            } else {
                None
            }
        }
        (3, 2) => {
            let same_dir = matches!(
                (ops[0], ops[1]),
                (RangeOp::Lt | RangeOp::Le, RangeOp::Lt | RangeOp::Le)
                    | (RangeOp::Gt | RangeOp::Ge, RangeOp::Gt | RangeOp::Ge)
            );
            if !same_dir {
                return None;
            }
            let dim = parse_range_dim(parts[1])?;
            let left_px = media_length_px(parts[0])?;
            let right_px = media_length_px(parts[2])?;
            let t1 = make_range_term(dim, ops[0].flip(), left_px);
            let t2 = make_range_term(dim, ops[1], right_px);
            Some(MediaTerm::And(vec![t1, t2]))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum RangeDim {
    Width,
    Height,
}

fn parse_range_dim(s: &str) -> Option<RangeDim> {
    if s.eq_ignore_ascii_case("width") {
        Some(RangeDim::Width)
    } else if s.eq_ignore_ascii_case("height") {
        Some(RangeDim::Height)
    } else {
        None
    }
}

fn make_range_term(dim: RangeDim, op: RangeOp, px: f32) -> MediaTerm {
    match (dim, op) {
        (RangeDim::Width, RangeOp::Ge) => MediaTerm::MinWidth(px),
        (RangeDim::Width, RangeOp::Le) => MediaTerm::MaxWidth(px),
        (RangeDim::Width, RangeOp::Gt) => MediaTerm::GtWidth(px),
        (RangeDim::Width, RangeOp::Lt) => MediaTerm::LtWidth(px),
        (RangeDim::Width, RangeOp::Eq) => MediaTerm::ExactWidth(px),
        (RangeDim::Height, RangeOp::Ge) => MediaTerm::MinHeight(px),
        (RangeDim::Height, RangeOp::Le) => MediaTerm::MaxHeight(px),
        (RangeDim::Height, RangeOp::Gt) => MediaTerm::GtHeight(px),
        (RangeDim::Height, RangeOp::Lt) => MediaTerm::LtHeight(px),
        (RangeDim::Height, RangeOp::Eq) => MediaTerm::ExactHeight(px),
    }
}
