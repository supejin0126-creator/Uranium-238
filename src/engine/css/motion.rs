use super::Length;

/// A single CSS 2D transform operation in declaration order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransformOp {
    Translate(Length, Length),
    Scale(f32, f32),
    /// Rotation angle in radians (clockwise in screen space).
    Rotate(f32),
    /// Skew angles `(ax, ay)` in radians.
    Skew(f32, f32),
    /// Row-major 2D affine `[a, b, c, d, tx, ty]` mapping `(x, y) -> (a*x + b*y + tx, c*x + d*y + ty)`.
    Matrix([f32; 6]),
}

/// CSS `transform-origin` relative to the element's border box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformOrigin {
    pub x: Length,
    pub y: Length,
}

impl Default for TransformOrigin {
    fn default() -> Self {
        Self {
            x: Length::Percent(50.0),
            y: Length::Percent(50.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepPosition {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TimingFunction {
    Linear,
    #[default]
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
    Steps(u32, StepPosition),
}

impl TimingFunction {
    /// Evaluates the easing curve for normalized input progress `t` in `[0.0, 1.0]`.
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Self::Linear => t,
            Self::Ease => eval_cubic_bezier(0.25, 0.1, 0.25, 1.0, t),
            Self::EaseIn => eval_cubic_bezier(0.42, 0.0, 1.0, 1.0, t),
            Self::EaseOut => eval_cubic_bezier(0.0, 0.0, 0.58, 1.0, t),
            Self::EaseInOut => eval_cubic_bezier(0.42, 0.0, 0.58, 1.0, t),
            Self::CubicBezier(x1, y1, x2, y2) => eval_cubic_bezier(x1, y1, x2, y2, t),
            Self::Steps(count, pos) => {
                let n = count.max(1) as f32;
                let step = match pos {
                    StepPosition::Start => (t * n).ceil(),
                    StepPosition::End => (t * n).floor(),
                };
                (step / n).clamp(0.0, 1.0)
            }
        }
    }
}

fn eval_cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x1 = x1.clamp(0.0, 1.0);
    let x2 = x2.clamp(0.0, 1.0);
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;

    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;

    let sample_x = |u: f32| ((ax * u + bx) * u + cx) * u;
    let sample_dx = |u: f32| (3.0 * ax * u + 2.0 * bx) * u + cx;
    let sample_y = |u: f32| ((ay * u + by) * u + cy) * u;

    let mut u = x;
    for _ in 0..6 {
        let err = sample_x(u) - x;
        if err.abs() < 1e-5 {
            return sample_y(u);
        }
        let d = sample_dx(u);
        if d.abs() < 1e-6 {
            break;
        }
        u = (u - err / d).clamp(0.0, 1.0);
    }

    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    u = x;
    for _ in 0..16 {
        let sx = sample_x(u);
        if (sx - x).abs() < 1e-5 {
            break;
        }
        if sx < x {
            lo = u;
        } else {
            hi = u;
        }
        u = 0.5 * (lo + hi);
    }
    sample_y(u)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransitionProperty {
    All,
    None,
    Transform,
    Opacity,
    BackgroundColor,
    Color,
    BorderColor,
    BorderRadius,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionSpec {
    pub property: TransitionProperty,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing: TimingFunction,
}

impl Default for TransitionSpec {
    fn default() -> Self {
        Self {
            property: TransitionProperty::All,
            duration_ms: 0.0,
            delay_ms: 0.0,
            timing: TimingFunction::Ease,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationDirection {
    #[default]
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationFillMode {
    #[default]
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationPlayState {
    #[default]
    Running,
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationSpec {
    pub name: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing: TimingFunction,
    /// `None` represents `infinite`; `Some(n)` represents a finite iteration count.
    pub iteration_count: Option<f32>,
    pub direction: AnimationDirection,
    pub fill_mode: AnimationFillMode,
    pub play_state: AnimationPlayState,
}

impl Default for AnimationSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            duration_ms: 0.0,
            delay_ms: 0.0,
            timing: TimingFunction::Ease,
            iteration_count: Some(1.0),
            direction: AnimationDirection::Normal,
            fill_mode: AnimationFillMode::None,
            play_state: AnimationPlayState::Running,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeStop {
    pub offset: f32,
    pub declarations: Vec<super::Declaration>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyframesRule {
    pub name: String,
    pub stops: Vec<KeyframeStop>,
}
