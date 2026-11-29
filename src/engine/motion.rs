use std::collections::HashMap;
use std::time::Instant;

use super::motion_interp::{
    apply_anim_value_to_override, extract_prop_value, lerp_anim_value,
    sample_keyframes_into_override, AnimProp, AnimValue,
};
use crate::engine::arena::NodeId;
use crate::engine::css::{
    AnimationDirection, AnimationFillMode, AnimationPlayState, AnimationSpec, Position, Stylesheet,
    TimingFunction, TransformOp,
};
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, PageDocument};

/// Per-node live animated paint overrides applied without triggering relayout.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeMotionOverride {
    pub transform: Option<Vec<TransformOp>>,
    pub opacity: Option<f32>,
    pub background_color: Option<Color>,
    pub color: Option<Color>,
    pub border_color: Option<Color>,
    pub border_radius: Option<f32>,
}

#[derive(Debug, Clone)]
struct ActiveTransition {
    node_id: NodeId,
    prop: AnimProp,
    from: AnimValue,
    to: AnimValue,
    elapsed_ms: f32,
    duration_ms: f32,
    delay_ms: f32,
    timing: TimingFunction,
}

impl ActiveTransition {
    #[inline]
    fn is_finished(&self) -> bool {
        self.elapsed_ms >= self.delay_ms + self.duration_ms
    }

    fn sample(&self) -> AnimValue {
        if self.duration_ms <= 0.0 || self.elapsed_ms >= self.delay_ms + self.duration_ms {
            return self.to.clone();
        }
        if self.elapsed_ms <= self.delay_ms {
            return self.from.clone();
        }
        let raw_t = ((self.elapsed_ms - self.delay_ms) / self.duration_ms).clamp(0.0, 1.0);
        let eased = self.timing.eval(raw_t);
        lerp_anim_value(&self.from, &self.to, eased)
    }
}

#[derive(Debug, Clone)]
struct ActiveAnimation {
    node_id: NodeId,
    spec: AnimationSpec,
    elapsed_ms: f32,
    finished: bool,
}

/// Manages active CSS `transition`s, `@keyframes` animations, and sticky/transform flags.
/// Allocated on `PageDocument` ONLY when a page uses motion or `position: sticky`.
#[derive(Debug, Default)]
pub(crate) struct MotionRuntime {
    transitions: Vec<ActiveTransition>,
    animations: Vec<ActiveAnimation>,
    overrides: HashMap<NodeId, NodeMotionOverride>,
    last_real_tick: Option<Instant>,
    pub(crate) has_sticky: bool,
    pub(crate) has_transforms: bool,
}

impl MotionRuntime {
    #[inline]
    pub(crate) fn from_initial_fast(
        styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
        has_inline_style: bool,
    ) -> Option<Box<Self>> {
        if !stylesheet.has_motion_or_sticky && !has_inline_style {
            return None;
        }
        Self::from_initial(styles, stylesheet)
    }

    pub(crate) fn from_initial(
        styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
    ) -> Option<Box<Self>> {
        let mut has_sticky = false;
        let mut has_transforms = false;
        let mut has_any_motion = false;
        for st in styles {
            if st.position == Position::Sticky {
                has_sticky = true;
            }
            if let Some(m) = st.motion.as_deref() {
                if m.has_transform() {
                    has_transforms = true;
                }
                if m.has_transitions() || m.has_animations() {
                    has_any_motion = true;
                }
            }
        }
        if !has_sticky && !has_transforms && !has_any_motion && stylesheet.keyframes.is_empty() {
            return None;
        }
        let mut rt = Box::new(Self {
            transitions: Vec::new(),
            animations: Vec::new(),
            overrides: HashMap::new(),
            last_real_tick: None,
            has_sticky,
            has_transforms,
        });
        for (idx, st) in styles.iter().enumerate() {
            rt.sync_node_animations(NodeId(idx), st, stylesheet);
        }
        if !rt.animations.is_empty() {
            rt.rebuild_overrides(styles, stylesheet);
        }
        rt.sync_real_clock_anchor();
        Some(rt)
    }

    #[inline]
    fn sync_real_clock_anchor(&mut self) {
        if self.has_active_animations() {
            self.last_real_tick.get_or_insert_with(Instant::now);
        } else {
            self.last_real_tick = None;
        }
    }

    #[inline]
    pub(crate) fn overrides(&self) -> Option<&HashMap<NodeId, NodeMotionOverride>> {
        (!self.overrides.is_empty()).then_some(&self.overrides)
    }

    #[inline]
    pub(crate) fn has_active_animations(&self) -> bool {
        self.transitions.iter().any(|t| !t.is_finished())
            || self
                .animations
                .iter()
                .any(|a| !a.finished && a.spec.play_state == AnimationPlayState::Running)
    }

    fn active_timing_state(&self) -> (bool, f32) {
        let mut running_now = false;
        let mut min_delay_ms = f32::INFINITY;
        for t in &self.transitions {
            if !t.is_finished() {
                if t.elapsed_ms >= t.delay_ms {
                    running_now = true;
                } else {
                    min_delay_ms = min_delay_ms.min(t.delay_ms - t.elapsed_ms);
                }
            }
        }
        for a in &self.animations {
            if !a.finished && a.spec.play_state == AnimationPlayState::Running {
                if a.elapsed_ms >= a.spec.delay_ms {
                    running_now = true;
                } else {
                    min_delay_ms = min_delay_ms.min(a.spec.delay_ms - a.elapsed_ms);
                }
            }
        }
        (running_now, min_delay_ms)
    }

    pub(crate) fn next_wakeup_ms(&self) -> Option<u64> {
        if !self.has_active_animations() {
            return None;
        }
        let (running_now, min_delay_ms) = self.active_timing_state();
        if running_now {
            if let Some(last) = self.last_real_tick {
                let elapsed = last.elapsed().as_millis() as u64;
                return Some(16u64.saturating_sub(elapsed));
            }
            return Some(16);
        }
        if min_delay_ms.is_finite() {
            let since_last = self
                .last_real_tick
                .map(|t| t.elapsed().as_secs_f32() * 1000.0)
                .unwrap_or(0.0);
            let rem = (min_delay_ms - since_last).max(0.0);
            return Some(rem.ceil() as u64);
        }
        None
    }

    pub(crate) fn sync_changed_nodes(
        &mut self,
        changed: &[(NodeId, ComputedStyle)],
        new_styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
    ) {
        let mut rescan_flags = false;
        for (nid, old_st) in changed {
            let Some(new_st) = new_styles.get(nid.0) else {
                continue;
            };
            if old_st.position == Position::Sticky || new_st.position == Position::Sticky {
                rescan_flags = true;
            }
            if new_st.motion.as_deref().is_some_and(|m| m.has_transform()) {
                self.has_transforms = true;
            }
            self.sync_node_transitions(*nid, old_st, new_st);
            self.sync_node_animations(*nid, new_st, stylesheet);
        }
        if rescan_flags {
            self.refresh_static_flags(new_styles);
        }
        self.sync_real_clock_anchor();
        self.rebuild_overrides(new_styles, stylesheet);
    }

    pub(crate) fn sync_full(
        &mut self,
        old_styles: &[ComputedStyle],
        new_styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
    ) {
        self.refresh_static_flags(new_styles);
        let n = new_styles.len();
        self.transitions.retain(|t| t.node_id.0 < n);
        self.animations.retain(|a| a.node_id.0 < n);
        for (idx, new_st) in new_styles.iter().enumerate() {
            let nid = NodeId(idx);
            if let Some(old_st) = old_styles.get(idx) {
                if old_st != new_st && (old_st.motion.is_some() || new_st.motion.is_some()) {
                    self.sync_node_transitions(nid, old_st, new_st);
                }
            }
            if new_st.motion.is_some() || self.animations.iter().any(|a| a.node_id == nid) {
                self.sync_node_animations(nid, new_st, stylesheet);
            }
        }
        self.sync_real_clock_anchor();
        self.rebuild_overrides(new_styles, stylesheet);
    }

    fn refresh_static_flags(&mut self, styles: &[ComputedStyle]) {
        self.has_sticky = styles.iter().any(|s| s.position == Position::Sticky);
        self.has_transforms = styles
            .iter()
            .any(|s| s.motion.as_deref().is_some_and(|m| m.has_transform()));
    }

    fn sync_node_transitions(
        &mut self,
        node_id: NodeId,
        old_st: &ComputedStyle,
        new_st: &ComputedStyle,
    ) {
        let specs = new_st
            .motion
            .as_deref()
            .map(|m| m.resolve_transitions())
            .unwrap_or_default();

        for prop in AnimProp::ALL {
            let matched = specs
                .iter()
                .rev()
                .find(|s| prop.matches_spec(s.property))
                .copied();
            let Some(spec) = matched.filter(|s| s.duration_ms > 0.0) else {
                self.transitions
                    .retain(|t| !(t.node_id == node_id && t.prop == prop));
                continue;
            };
            let old_val = extract_prop_value(old_st, prop);
            let new_val = extract_prop_value(new_st, prop);
            if old_val == new_val {
                continue;
            }
            if let Some(existing) = self
                .transitions
                .iter_mut()
                .find(|t| t.node_id == node_id && t.prop == prop)
            {
                if existing.to == new_val {
                    continue;
                }
                existing.from = existing.sample();
                existing.to = new_val;
                existing.elapsed_ms = 0.0;
                existing.duration_ms = spec.duration_ms;
                existing.delay_ms = spec.delay_ms;
                existing.timing = spec.timing;
            } else {
                self.transitions.push(ActiveTransition {
                    node_id,
                    prop,
                    from: old_val,
                    to: new_val,
                    elapsed_ms: 0.0,
                    duration_ms: spec.duration_ms,
                    delay_ms: spec.delay_ms,
                    timing: spec.timing,
                });
            }
        }
    }

    fn sync_node_animations(
        &mut self,
        node_id: NodeId,
        style: &ComputedStyle,
        stylesheet: &Stylesheet,
    ) {
        let desired = style
            .motion
            .as_deref()
            .map(|m| m.resolve_animations())
            .unwrap_or_default();
        if desired.is_empty() {
            self.animations.retain(|a| a.node_id != node_id);
            return;
        }
        let mut next_for_node = Vec::with_capacity(desired.len());
        for spec in desired {
            if !stylesheet.keyframes.iter().any(|k| k.name == spec.name) {
                continue;
            }
            if let Some(pos) = self
                .animations
                .iter()
                .position(|a| a.node_id == node_id && a.spec.name == spec.name)
            {
                let mut existing = self.animations.swap_remove(pos);
                existing.spec = spec;
                if existing.spec.iteration_count.is_none() {
                    existing.finished = false;
                }
                next_for_node.push(existing);
            } else {
                let finished = spec.duration_ms <= 0.0 || spec.iteration_count == Some(0.0);
                next_for_node.push(ActiveAnimation {
                    node_id,
                    spec,
                    elapsed_ms: 0.0,
                    finished,
                });
            }
        }
        self.animations.retain(|a| a.node_id != node_id);
        self.animations.extend(next_for_node);
    }

    pub(crate) fn advance_real(
        &mut self,
        styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
    ) -> bool {
        if !self.has_active_animations() {
            self.last_real_tick = None;
            return false;
        }
        let now = Instant::now();
        let Some(prev) = self.last_real_tick else {
            self.last_real_tick = Some(now);
            return false;
        };
        let dt_ms = now.saturating_duration_since(prev).as_secs_f32() * 1000.0;
        let (running_now, min_delay_ms) = self.active_timing_state();
        if running_now {
            // Pace real-clock continuous animations to ~60fps without busy-spinning under Mailbox.
            if dt_ms < 15.0 {
                return false;
            }
        } else if min_delay_ms.is_finite() && dt_ms < min_delay_ms {
            return false;
        }
        self.last_real_tick = Some(now);
        self.advance_ms(dt_ms, styles, stylesheet)
    }

    pub(crate) fn advance_virtual(
        &mut self,
        delta_ms: u64,
        styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
    ) -> bool {
        if delta_ms == 0 {
            return false;
        }
        self.last_real_tick = Some(Instant::now());
        self.advance_ms(delta_ms as f32, styles, stylesheet)
    }

    fn advance_ms(
        &mut self,
        dt_ms: f32,
        styles: &[ComputedStyle],
        stylesheet: &Stylesheet,
    ) -> bool {
        if !self.has_active_animations() {
            return false;
        }
        for t in &mut self.transitions {
            t.elapsed_ms += dt_ms;
        }
        for a in &mut self.animations {
            if !a.finished && a.spec.play_state == AnimationPlayState::Running {
                a.elapsed_ms += dt_ms;
                if let Some(iters) = a.spec.iteration_count {
                    let total = a.spec.delay_ms + iters * a.spec.duration_ms;
                    if a.elapsed_ms >= total {
                        a.finished = true;
                    }
                }
            }
        }
        let prev_overrides = self.overrides.clone();
        self.transitions.retain(|t| !t.is_finished());
        self.rebuild_overrides(styles, stylesheet);
        if !self.has_active_animations() {
            self.last_real_tick = None;
        }
        self.overrides != prev_overrides
    }

    fn rebuild_overrides(&mut self, styles: &[ComputedStyle], stylesheet: &Stylesheet) {
        self.overrides.clear();
        for t in &self.transitions {
            let val = t.sample();
            let ov = self.overrides.entry(t.node_id).or_default();
            apply_anim_value_to_override(ov, t.prop, val);
        }
        for a in &self.animations {
            let Some(base_st) = styles.get(a.node_id.0) else {
                continue;
            };
            let Some(kf) = stylesheet.keyframes.iter().find(|k| k.name == a.spec.name) else {
                continue;
            };
            if let Some(progress) = compute_animation_progress(a) {
                sample_keyframes_into_override(
                    kf,
                    base_st,
                    progress,
                    a.spec.timing,
                    self.overrides.entry(a.node_id).or_default(),
                );
            }
        }
    }
}

fn compute_animation_progress(a: &ActiveAnimation) -> Option<f32> {
    let dur = a.spec.duration_ms;
    if dur <= 0.0 || a.spec.iteration_count == Some(0.0) {
        return None;
    }
    let local = a.elapsed_ms - a.spec.delay_ms;
    if local < 0.0 {
        return match a.spec.fill_mode {
            AnimationFillMode::Backwards | AnimationFillMode::Both => {
                Some(apply_direction(0.0, 0, a.spec.direction))
            }
            _ => None,
        };
    }
    if let Some(iters) = a.spec.iteration_count {
        let total = iters * dur;
        if local >= total {
            return match a.spec.fill_mode {
                AnimationFillMode::Forwards | AnimationFillMode::Both => {
                    let completed = iters.ceil().max(1.0) as u32 - 1;
                    let frac = iters - iters.floor();
                    let end_t = if frac.abs() < 1e-4 { 1.0 } else { frac };
                    Some(apply_direction(end_t, completed, a.spec.direction))
                }
                _ => None,
            };
        }
    }
    let iter_idx = (local / dur).floor().max(0.0) as u32;
    let raw_t = ((local % dur) / dur).clamp(0.0, 1.0);
    Some(apply_direction(raw_t, iter_idx, a.spec.direction))
}

#[inline]
fn apply_direction(raw_t: f32, iter_idx: u32, dir: AnimationDirection) -> f32 {
    match dir {
        AnimationDirection::Normal => raw_t,
        AnimationDirection::Reverse => 1.0 - raw_t,
        AnimationDirection::Alternate => {
            if iter_idx % 2 == 1 {
                1.0 - raw_t
            } else {
                raw_t
            }
        }
        AnimationDirection::AlternateReverse => {
            if iter_idx.is_multiple_of(2) {
                1.0 - raw_t
            } else {
                raw_t
            }
        }
    }
}

// ============================================================================
// PageDocument 60fps Motion & Sticky Public API
// ============================================================================

impl PageDocument {
    /// Returns `true` if any CSS `transition` or running `@keyframes` animation is active.
    #[inline]
    pub fn has_active_animations(&self) -> bool {
        self.motion
            .as_deref()
            .is_some_and(MotionRuntime::has_active_animations)
    }

    /// Returns `true` if the document contains any `position: sticky` elements.
    #[inline]
    pub fn has_sticky_elements(&self) -> bool {
        self.motion.as_deref().is_some_and(|m| m.has_sticky)
    }

    /// Unified wakeup deadline (in ms) combining JS timers/`rAF` and 60fps CSS animations.
    /// Returns `None` when idle (zero background wakeups on static pages).
    pub fn next_frame_wakeup_ms(&self) -> Option<u64> {
        let js_ms = self.next_js_wakeup_ms();
        let css_ms = self
            .motion
            .as_deref()
            .and_then(MotionRuntime::next_wakeup_ms);
        match (js_ms, css_ms) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Advances wall-clock JS tasks and active CSS animations/transitions, updating the
    /// DisplayList without triggering full layout. Returns `true` if visuals or scroll changed.
    pub fn tick_frame(&mut self) -> bool {
        let motion_changed = if let Some(m) = self.motion.as_deref_mut() {
            m.advance_real(&self.styles, &self.stylesheet)
        } else {
            false
        };
        let js_changed = self.tick_js();
        if motion_changed && !js_changed {
            self.rebuild_display_list_only();
        }
        js_changed || motion_changed
    }

    /// Deterministic virtual-clock step for JS tasks and CSS animations/transitions.
    pub fn tick_frame_advance(&mut self, delta_ms: u64) -> bool {
        let motion_changed = if let Some(m) = self.motion.as_deref_mut() {
            m.advance_virtual(delta_ms, &self.styles, &self.stylesheet)
        } else {
            false
        };
        let js_changed = self.tick_js_advance(delta_ms);
        if motion_changed && !js_changed {
            self.rebuild_display_list_only();
        }
        js_changed || motion_changed
    }

    #[inline]
    pub(crate) fn motion_overrides(&self) -> Option<&HashMap<NodeId, NodeMotionOverride>> {
        self.motion.as_deref().and_then(MotionRuntime::overrides)
    }

    pub(crate) fn sync_motion_incremental(&mut self, changed: &[(NodeId, ComputedStyle)]) {
        if changed.is_empty() {
            return;
        }
        if self.motion.is_none() {
            self.motion = Some(Box::new(MotionRuntime::default()));
        }
        if let Some(m) = self.motion.as_deref_mut() {
            m.sync_changed_nodes(changed, &self.styles, &self.stylesheet);
        }
        let mut tf_nodes = Vec::new();
        let mut st_nodes = Vec::new();
        for (nid, _) in changed {
            if let Some(st) = self.styles.get(nid.0) {
                if st.motion.as_deref().is_some_and(|m| {
                    m.has_transform() || m.has_animations() || m.has_transitions()
                }) {
                    tf_nodes.push(*nid);
                }
                if st.position == Position::Sticky {
                    st_nodes.push(*nid);
                }
            }
        }
        if !tf_nodes.is_empty() || !st_nodes.is_empty() {
            crate::engine::layout::sticky::mark_motion_cull_ancestors(
                &mut self.layout_root,
                &self.dom,
                &tf_nodes,
                &st_nodes,
            );
        }
    }

    pub(crate) fn sync_motion_full(&mut self, old_styles: &[ComputedStyle]) {
        if self.motion.is_none() {
            let needs = self
                .styles
                .iter()
                .any(|s| s.position == Position::Sticky || s.motion.is_some())
                || !self.stylesheet.keyframes.is_empty();
            if !needs {
                return;
            }
            self.motion = Some(Box::new(MotionRuntime::default()));
        }
        if let Some(m) = self.motion.as_deref_mut() {
            m.sync_full(old_styles, &self.styles, &self.stylesheet);
        }
    }
}
