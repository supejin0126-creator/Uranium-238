use super::values::{parse_length, split_top_level, strip_prefix_ci};
use super::Length;

#[derive(Debug, Clone, PartialEq)]
pub enum MediaTerm {
    All,
    Screen,
    Print,
    MinWidth(f32),
    MaxWidth(f32),
    MinHeight(f32),
    MaxHeight(f32),
    ExactWidth(f32),
    ExactHeight(f32),
    OrientationLandscape,
    OrientationPortrait,
    PrefersDark,
    PrefersLight,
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
            if let Some(after_not) = strip_prefix_ci(b, "not ") {
                negated = true;
                b = after_not.trim();
            } else if let Some(after_only) = strip_prefix_ci(b, "only ") {
                b = after_only.trim();
            }
            let mut terms = Vec::new();
            let mut i = 0usize;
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
                    terms.push(parse_media_feature(feat));
                } else {
                    let start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'(' {
                        i += 1;
                    }
                    let tok = b[start..i].trim();
                    if tok.eq_ignore_ascii_case("and") {
                        continue;
                    } else if tok.eq_ignore_ascii_case("all") {
                        terms.push(MediaTerm::All);
                    } else if tok.eq_ignore_ascii_case("screen") {
                        terms.push(MediaTerm::Screen);
                    } else if tok.eq_ignore_ascii_case("print") {
                        terms.push(MediaTerm::Print);
                    } else {
                        terms.push(MediaTerm::UnknownFalse);
                    }
                }
            }
            if terms.is_empty() {
                terms.push(MediaTerm::All);
            }
            branches.push(MediaBranch { negated, terms });
        }
        Self { branches }
    }

    pub fn matches(&self, vw: f32, vh: f32) -> bool {
        if self.branches.is_empty() {
            return true;
        }
        for branch in &self.branches {
            let mut all_ok = true;
            for term in &branch.terms {
                let ok = match *term {
                    MediaTerm::All | MediaTerm::Screen | MediaTerm::UnknownTrue => true,
                    MediaTerm::Print | MediaTerm::UnknownFalse => false,
                    MediaTerm::MinWidth(w) => vw >= w - 0.01,
                    MediaTerm::MaxWidth(w) => vw <= w + 0.01,
                    MediaTerm::MinHeight(h) => vh >= h - 0.01,
                    MediaTerm::MaxHeight(h) => vh <= h + 0.01,
                    MediaTerm::ExactWidth(w) => (vw - w).abs() < 0.5,
                    MediaTerm::ExactHeight(h) => (vh - h).abs() < 0.5,
                    MediaTerm::OrientationLandscape => vw >= vh,
                    MediaTerm::OrientationPortrait => vh > vw,
                    MediaTerm::PrefersDark => false,
                    MediaTerm::PrefersLight => true,
                };
                if !ok {
                    all_ok = false;
                    break;
                }
            }
            let branch_result = if branch.negated { !all_ok } else { all_ok };
            if branch_result {
                return true;
            }
        }
        false
    }
}

fn parse_media_feature(feat: &str) -> MediaTerm {
    let Some(colon) = feat.find(':') else {
        let f = feat.trim();
        if f.eq_ignore_ascii_case("hover") || f.eq_ignore_ascii_case("pointer") {
            return MediaTerm::UnknownTrue;
        }
        return MediaTerm::UnknownTrue;
    };
    let name = feat[..colon].trim();
    let val = feat[colon + 1..].trim();
    let px = parse_length(val).and_then(|l| match l {
        Length::Px(p) => Some(p),
        Length::Em(e) | Length::Rem(e) => Some(e * 16.0),
        _ => None,
    });
    if name.eq_ignore_ascii_case("min-width") {
        px.map(MediaTerm::MinWidth).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("max-width") {
        px.map(MediaTerm::MaxWidth).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("min-height") {
        px.map(MediaTerm::MinHeight).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("max-height") {
        px.map(MediaTerm::MaxHeight).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("width") {
        px.map(MediaTerm::ExactWidth).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("height") {
        px.map(MediaTerm::ExactHeight).unwrap_or(MediaTerm::UnknownFalse)
    } else if name.eq_ignore_ascii_case("orientation") {
        if val.eq_ignore_ascii_case("landscape") {
            MediaTerm::OrientationLandscape
        } else if val.eq_ignore_ascii_case("portrait") {
            MediaTerm::OrientationPortrait
        } else {
            MediaTerm::UnknownFalse
        }
    } else if name.eq_ignore_ascii_case("prefers-color-scheme") {
        if val.eq_ignore_ascii_case("dark") {
            MediaTerm::PrefersDark
        } else {
            MediaTerm::PrefersLight
        }
    } else {
        MediaTerm::UnknownTrue
    }
}
