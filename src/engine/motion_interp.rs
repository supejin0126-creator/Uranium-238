use crate::engine::css::{
    KeyframesRule, Length, Property, TimingFunction, TransformOp, TransformOrigin,
    TransitionProperty,
};
use crate::engine::layout::sticky::{eval_transform_ops, IDENTITY_MATRIX};
use crate::engine::motion::NodeMotionOverride;
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnimProp {
    Transform,
    Opacity,
    BackgroundColor,
    Color,
    BorderColor,
    BorderRadius,
}

impl AnimProp {
    pub(super) const ALL: [Self; 6] = [
        Self::Transform,
        Self::Opacity,
        Self::BackgroundColor,
        Self::Color,
        Self::BorderColor,
        Self::BorderRadius,
    ];

    #[inline]
    pub(super) fn matches_spec(self, tp: TransitionProperty) -> bool {
        match tp {
            TransitionProperty::All => true,
            TransitionProperty::None | TransitionProperty::Other => false,
            TransitionProperty::Transform => self == Self::Transform,
            TransitionProperty::Opacity => self == Self::Opacity,
            TransitionProperty::BackgroundColor => self == Self::BackgroundColor,
            TransitionProperty::Color => self == Self::Color,
            TransitionProperty::BorderColor => self == Self::BorderColor,
            TransitionProperty::BorderRadius => self == Self::BorderRadius,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum AnimValue {
    Transform(Vec<TransformOp>),
    Opacity(f32),
    Color(Color),
    Radius(f32),
}

pub(super) fn sample_keyframes_into_override(
    kf: &KeyframesRule,
    base: &ComputedStyle,
    progress: f32,
    timing: TimingFunction,
    ov: &mut NodeMotionOverride,
) {
    if kf.stops.is_empty() {
        return;
    }
    for prop in AnimProp::ALL {
        let mut points: Vec<(f32, AnimValue)> = Vec::new();
        for stop in &kf.stops {
            let mut found = None;
            for decl in &stop.declarations {
                if let Some(v) = extract_decl_value(&decl.property, prop) {
                    found = Some(v);
                }
            }
            if let Some(val) = found {
                points.push((stop.offset, val));
            }
        }
        if points.is_empty() {
            continue;
        }
        if points[0].0 > 1e-4 {
            points.insert(0, (0.0, extract_prop_value(base, prop)));
        }
        if points.last().is_some_and(|(o, _)| *o < 1.0 - 1e-4) {
            points.push((1.0, extract_prop_value(base, prop)));
        }

        let mut lo_idx = 0usize;
        for (i, (off, _)) in points.iter().enumerate() {
            if *off <= progress + 1e-5 {
                lo_idx = i;
            }
        }
        let hi_idx = (lo_idx + 1).min(points.len() - 1);
        let (o0, ref v0) = points[lo_idx];
        let (o1, ref v1) = points[hi_idx];
        let seg_t = if (o1 - o0).abs() < 1e-5 {
            1.0
        } else {
            ((progress - o0) / (o1 - o0)).clamp(0.0, 1.0)
        };
        let eased = timing.eval(seg_t);
        let val = lerp_anim_value(v0, v1, eased);
        apply_anim_value_to_override(ov, prop, val);
    }
}

pub(super) fn extract_prop_value(st: &ComputedStyle, prop: AnimProp) -> AnimValue {
    match prop {
        AnimProp::Transform => AnimValue::Transform(
            st.motion
                .as_deref()
                .map(|m| m.transform.clone())
                .unwrap_or_default(),
        ),
        AnimProp::Opacity => AnimValue::Opacity(st.own_opacity),
        AnimProp::BackgroundColor => AnimValue::Color(st.background_color),
        AnimProp::Color => AnimValue::Color(st.color),
        AnimProp::BorderColor => AnimValue::Color(st.border_color),
        AnimProp::BorderRadius => AnimValue::Radius(match st.border_radius {
            Length::Px(px) => px.max(0.0),
            _ => 0.0,
        }),
    }
}

fn extract_decl_value(p: &Property, prop: AnimProp) -> Option<AnimValue> {
    match (prop, p) {
        (AnimProp::Transform, Property::Transform(ops)) => Some(AnimValue::Transform(ops.clone())),
        (AnimProp::Opacity, Property::Opacity(v)) => Some(AnimValue::Opacity(v.clamp(0.0, 1.0))),
        (AnimProp::BackgroundColor, Property::BackgroundColor(c)) => Some(AnimValue::Color(*c)),
        (AnimProp::Color, Property::Color(c)) => Some(AnimValue::Color(*c)),
        (AnimProp::BorderColor, Property::BorderColor(c)) => Some(AnimValue::Color(*c)),
        (AnimProp::BorderRadius, Property::BorderRadius(Length::Px(px))) => {
            Some(AnimValue::Radius(px.max(0.0)))
        }
        _ => None,
    }
}

pub(super) fn apply_anim_value_to_override(
    ov: &mut NodeMotionOverride,
    prop: AnimProp,
    val: AnimValue,
) {
    match (prop, val) {
        (AnimProp::Transform, AnimValue::Transform(ops)) => ov.transform = Some(ops),
        (AnimProp::Opacity, AnimValue::Opacity(v)) => ov.opacity = Some(v.clamp(0.0, 1.0)),
        (AnimProp::BackgroundColor, AnimValue::Color(c)) => ov.background_color = Some(c),
        (AnimProp::Color, AnimValue::Color(c)) => ov.color = Some(c),
        (AnimProp::BorderColor, AnimValue::Color(c)) => ov.border_color = Some(c),
        (AnimProp::BorderRadius, AnimValue::Radius(r)) => ov.border_radius = Some(r.max(0.0)),
        _ => {}
    }
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let ch = |x: u8, y: u8| lerp_f32(x as f32, y as f32, t).round().clamp(0.0, 255.0) as u8;
    Color::rgba(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b), ch(a.a, b.a))
}

#[inline]
fn lerp_len(a: Length, b: Length, t: f32) -> Length {
    match (a, b) {
        (Length::Px(x), Length::Px(y)) => Length::Px(lerp_f32(x, y, t)),
        (Length::Percent(x), Length::Percent(y)) => Length::Percent(lerp_f32(x, y, t)),
        (Length::Px(0.0), Length::Percent(y)) => Length::Percent(lerp_f32(0.0, y, t)),
        (Length::Percent(x), Length::Px(0.0)) => Length::Percent(lerp_f32(x, 0.0, t)),
        _ => {
            if t < 0.5 {
                a
            } else {
                b
            }
        }
    }
}

fn identity_for_op(op: TransformOp) -> TransformOp {
    match op {
        TransformOp::Translate(Length::Percent(_), Length::Percent(_)) => {
            TransformOp::Translate(Length::Percent(0.0), Length::Percent(0.0))
        }
        TransformOp::Translate(Length::Percent(_), _) => {
            TransformOp::Translate(Length::Percent(0.0), Length::Px(0.0))
        }
        TransformOp::Translate(_, Length::Percent(_)) => {
            TransformOp::Translate(Length::Px(0.0), Length::Percent(0.0))
        }
        TransformOp::Translate(_, _) => TransformOp::Translate(Length::Px(0.0), Length::Px(0.0)),
        TransformOp::Scale(_, _) => TransformOp::Scale(1.0, 1.0),
        TransformOp::Rotate(_) => TransformOp::Rotate(0.0),
        TransformOp::Skew(_, _) => TransformOp::Skew(0.0, 0.0),
        TransformOp::Matrix(_) => TransformOp::Matrix(IDENTITY_MATRIX),
    }
}

fn lerp_transform_ops(a: &[TransformOp], b: &[TransformOp], t: f32) -> Vec<TransformOp> {
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    if a.is_empty() {
        let id: Vec<TransformOp> = b.iter().copied().map(identity_for_op).collect();
        return lerp_transform_ops(&id, b, t);
    }
    if b.is_empty() {
        let id: Vec<TransformOp> = a.iter().copied().map(identity_for_op).collect();
        return lerp_transform_ops(a, &id, t);
    }
    if a.len() == b.len() {
        let mut out = Vec::with_capacity(a.len());
        let mut matched = true;
        for (&oa, &ob) in a.iter().zip(b.iter()) {
            match (oa, ob) {
                (TransformOp::Translate(ax, ay), TransformOp::Translate(bx, by)) => {
                    out.push(TransformOp::Translate(lerp_len(ax, bx, t), lerp_len(ay, by, t)));
                }
                (TransformOp::Scale(ax, ay), TransformOp::Scale(bx, by)) => {
                    out.push(TransformOp::Scale(lerp_f32(ax, bx, t), lerp_f32(ay, by, t)));
                }
                (TransformOp::Rotate(ar), TransformOp::Rotate(br)) => {
                    out.push(TransformOp::Rotate(lerp_f32(ar, br, t)));
                }
                (TransformOp::Skew(ax, ay), TransformOp::Skew(bx, by)) => {
                    out.push(TransformOp::Skew(lerp_f32(ax, bx, t), lerp_f32(ay, by, t)));
                }
                (TransformOp::Matrix(ma), TransformOp::Matrix(mb)) => {
                    let mut m = [0.0; 6];
                    for k in 0..6 {
                        m[k] = lerp_f32(ma[k], mb[k], t);
                    }
                    out.push(TransformOp::Matrix(m));
                }
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return out;
        }
    }
    let unit = Rect::new(0.0, 0.0, 100.0, 100.0);
    let orig = TransformOrigin {
        x: Length::Px(0.0),
        y: Length::Px(0.0),
    };
    let ma = eval_transform_ops(a, unit, orig, 1280.0, 800.0);
    let mb = eval_transform_ops(b, unit, orig, 1280.0, 800.0);
    let mut m = [0.0; 6];
    for k in 0..6 {
        m[k] = lerp_f32(ma[k], mb[k], t);
    }
    vec![TransformOp::Matrix(m)]
}

pub(super) fn lerp_anim_value(a: &AnimValue, b: &AnimValue, t: f32) -> AnimValue {
    match (a, b) {
        (AnimValue::Transform(ta), AnimValue::Transform(tb)) => {
            AnimValue::Transform(lerp_transform_ops(ta, tb, t))
        }
        (AnimValue::Opacity(oa), AnimValue::Opacity(ob)) => AnimValue::Opacity(lerp_f32(*oa, *ob, t)),
        (AnimValue::Color(ca), AnimValue::Color(cb)) => AnimValue::Color(lerp_color(*ca, *cb, t)),
        (AnimValue::Radius(ra), AnimValue::Radius(rb)) => AnimValue::Radius(lerp_f32(*ra, *rb, t)),
        _ => {
            if t < 0.5 {
                a.clone()
            } else {
                b.clone()
            }
        }
    }
}
