use crate::engine::css::{
    AnimationDirection, AnimationFillMode, AnimationPlayState, AnimationSpec, Length, Property,
    TimingFunction, TransformOp, TransformOrigin, TransitionProperty, TransitionSpec,
};
use crate::engine::style::ComputedStyle;

/// Heap-allocated motion/compositing properties attached to `ComputedStyle` only when used.
/// Keeps `ComputedStyle` overhead at a single `None` pointer on non-animated DOM nodes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionStyle {
    pub transform: Vec<TransformOp>,
    pub transform_origin: TransformOrigin,
    pub transition_properties: Vec<TransitionProperty>,
    pub transition_durations: Vec<f32>,
    pub transition_timings: Vec<TimingFunction>,
    pub transition_delays: Vec<f32>,
    pub anim_names: Vec<String>,
    pub anim_durations: Vec<f32>,
    pub anim_timings: Vec<TimingFunction>,
    pub anim_delays: Vec<f32>,
    pub anim_iterations: Vec<Option<f32>>,
    pub anim_directions: Vec<AnimationDirection>,
    pub anim_fill_modes: Vec<AnimationFillMode>,
    pub anim_play_states: Vec<AnimationPlayState>,
}

impl MotionStyle {
    #[inline]
    pub fn has_transform(&self) -> bool {
        !self.transform.is_empty()
    }

    #[inline]
    pub fn has_transitions(&self) -> bool {
        !self.transition_properties.is_empty()
            || self.transition_durations.iter().any(|&d| d > 0.0)
    }

    #[inline]
    pub fn has_animations(&self) -> bool {
        self.anim_names.iter().any(|n| !n.is_empty())
    }

    /// Resolves CSS `transition-*` longhands into concrete `TransitionSpec` entries.
    pub fn resolve_transitions(&self) -> Vec<TransitionSpec> {
        let props: &[TransitionProperty] = if self.transition_properties.is_empty() {
            if self.transition_durations.iter().any(|&d| d > 0.0) {
                &[TransitionProperty::All]
            } else {
                return Vec::new();
            }
        } else {
            &self.transition_properties
        };
        let mut out = Vec::with_capacity(props.len());
        for (i, &prop) in props.iter().enumerate() {
            let duration_ms = cycle_get(&self.transition_durations, i, 0.0);
            let delay_ms = cycle_get(&self.transition_delays, i, 0.0);
            let timing = cycle_get(&self.transition_timings, i, TimingFunction::Ease);
            out.push(TransitionSpec {
                property: prop,
                duration_ms,
                delay_ms,
                timing,
            });
        }
        out
    }

    /// Resolves CSS `animation-*` longhands into concrete `AnimationSpec` entries.
    pub fn resolve_animations(&self) -> Vec<AnimationSpec> {
        if self.anim_names.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.anim_names.len());
        for (i, name) in self.anim_names.iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            out.push(AnimationSpec {
                name: name.clone(),
                duration_ms: cycle_get(&self.anim_durations, i, 0.0),
                delay_ms: cycle_get(&self.anim_delays, i, 0.0),
                timing: cycle_get(&self.anim_timings, i, TimingFunction::Ease),
                iteration_count: cycle_get(&self.anim_iterations, i, Some(1.0)),
                direction: cycle_get(&self.anim_directions, i, AnimationDirection::Normal),
                fill_mode: cycle_get(&self.anim_fill_modes, i, AnimationFillMode::None),
                play_state: cycle_get(&self.anim_play_states, i, AnimationPlayState::Running),
            });
        }
        out
    }
}

#[inline]
fn cycle_get<T: Copy>(slice: &[T], idx: usize, default: T) -> T {
    if slice.is_empty() {
        default
    } else {
        slice[idx % slice.len()]
    }
}

#[inline]
fn resolve_motion_len(len: Length, own_fs: f32, root_fs: f32, vw: f32, vh: f32) -> Length {
    match len {
        Length::Em(e) => Length::Px(e * own_fs),
        Length::Rem(r) => Length::Px(r * root_fs),
        Length::Vw(v) => Length::Px(vw * (v / 100.0)),
        Length::Vh(v) => Length::Px(vh * (v / 100.0)),
        other => other,
    }
}

pub(super) fn resolve_transform_ops(
    ops: &[TransformOp],
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) -> Vec<TransformOp> {
    ops.iter()
        .map(|&op| match op {
            TransformOp::Translate(x, y) => TransformOp::Translate(
                resolve_motion_len(x, own_fs, root_fs, vw, vh),
                resolve_motion_len(y, own_fs, root_fs, vw, vh),
            ),
            other => other,
        })
        .collect()
}

pub(super) fn apply_motion_property(
    style: &mut ComputedStyle,
    prop: &Property,
    own_fs: f32,
    root_fs: f32,
    vw: f32,
    vh: f32,
) {
    let m = style
        .motion
        .get_or_insert_with(|| Box::new(MotionStyle::default()));
    match prop {
        Property::Transform(ops) => {
            m.transform = resolve_transform_ops(ops, own_fs, root_fs, vw, vh);
        }
        Property::TransformOrigin(orig) => {
            m.transform_origin = TransformOrigin {
                x: resolve_motion_len(orig.x, own_fs, root_fs, vw, vh),
                y: resolve_motion_len(orig.y, own_fs, root_fs, vw, vh),
            };
        }
        Property::Transition(specs) => {
            m.transition_properties = specs.iter().map(|s| s.property).collect();
            m.transition_durations = specs.iter().map(|s| s.duration_ms).collect();
            m.transition_timings = specs.iter().map(|s| s.timing).collect();
            m.transition_delays = specs.iter().map(|s| s.delay_ms).collect();
        }
        Property::TransitionProperty(v) => m.transition_properties = v.clone(),
        Property::TransitionDuration(v) => m.transition_durations = v.clone(),
        Property::TransitionTimingFunction(v) => m.transition_timings = v.clone(),
        Property::TransitionDelay(v) => m.transition_delays = v.clone(),
        Property::Animation(specs) => {
            m.anim_names = specs.iter().map(|s| s.name.clone()).collect();
            m.anim_durations = specs.iter().map(|s| s.duration_ms).collect();
            m.anim_timings = specs.iter().map(|s| s.timing).collect();
            m.anim_delays = specs.iter().map(|s| s.delay_ms).collect();
            m.anim_iterations = specs.iter().map(|s| s.iteration_count).collect();
            m.anim_directions = specs.iter().map(|s| s.direction).collect();
            m.anim_fill_modes = specs.iter().map(|s| s.fill_mode).collect();
            m.anim_play_states = specs.iter().map(|s| s.play_state).collect();
        }
        Property::AnimationName(v) => m.anim_names = v.clone(),
        Property::AnimationDuration(v) => m.anim_durations = v.clone(),
        Property::AnimationTimingFunction(v) => m.anim_timings = v.clone(),
        Property::AnimationDelay(v) => m.anim_delays = v.clone(),
        Property::AnimationIterationCount(v) => m.anim_iterations = v.clone(),
        Property::AnimationDirection(v) => m.anim_directions = v.clone(),
        Property::AnimationFillMode(v) => m.anim_fill_modes = v.clone(),
        Property::AnimationPlayState(v) => m.anim_play_states = v.clone(),
        _ => {}
    }
}
