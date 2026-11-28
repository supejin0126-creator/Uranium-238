use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub fn to_f32_array(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DisplayCommand {
    SolidRect {
        rect: Rect,
        color: Color,
        border_radius: f32,
    },
    Border {
        rect: Rect,
        width: f32,
        color: Color,
    },
    Text {
        rect: Rect,
        text: String,
        color: Color,
        font_size: f32,
        bold: bool,
    },
    Image {
        rect: Rect,
        src: String,
        border_radius: f32,
    },
    BoxShadow {
        rect: Rect,
        offset_x: f32,
        offset_y: f32,
        blur_radius: f32,
        spread_radius: f32,
        border_radius: f32,
        color: Color,
    },
    LinearGradient {
        rect: Rect,
        angle_deg: f32,
        start_color: Color,
        end_color: Color,
        border_radius: f32,
    },
    Circle {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        fill: Color,
        stroke: Color,
        stroke_width: f32,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: Color,
        width: f32,
    },
    PushClip {
        rect: Rect,
    },
    PushRoundedClip {
        rect: Rect,
        border_radius: f32,
    },
    PopClip,
    PushOpacity {
        opacity: f32,
    },
    PopOpacity,
    PushTransform {
        /// Row-major 2D affine `[a, b, c, d, tx, ty]` mapping `(x, y)` -> `(a*x + b*y + tx, c*x + d*y + ty)`.
        matrix: [f32; 6],
    },
    PopTransform,
    PushFontFamily {
        family: Arc<str>,
    },
    PopFontFamily,
    PushFixed,
    PopFixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKey {
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Enter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormSubmission {
    pub action: String,
    pub method: String,
    pub params: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextMatch {
    pub rect: Rect,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PipelineMetrics {
    pub html_parse_us: u64,
    pub css_parse_us: u64,
    pub style_us: u64,
    pub layout_us: u64,
    pub display_list_us: u64,
    pub total_us: u64,
    pub dom_nodes: usize,
    pub layout_boxes: usize,
    pub display_commands: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HitTestResult {
    pub node_id: usize,
    pub tag: String,
    pub href: Option<String>,
    pub text: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomInspectNode {
    pub node_id: usize,
    pub depth: usize,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeInspection {
    pub node_id: usize,
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub rect: Rect,
    pub content_rect: Rect,
    pub margin: [f32; 4],
    pub padding: [f32; 4],
    pub border: [f32; 4],
    pub computed_styles: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleLevel {
    Log,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleEntry {
    pub level: ConsoleLevel,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JsEventResult {
    pub handled: bool,
    pub prevent_default: bool,
    pub mutated: bool,
}

/// Thread-safe text width measurement hook backed by `FontAtlas` or a custom font backend.
pub trait TextMeasurer: Send + Sync {
    fn char_advance(&self, ch: char, font_size: f32, bold: bool) -> f32;
    fn measure_text(&self, text: &str, font_size: f32, bold: bool) -> f32;

    #[inline]
    fn char_advance_family(
        &self,
        ch: char,
        font_size: f32,
        bold: bool,
        _family: Option<&str>,
    ) -> f32 {
        self.char_advance(ch, font_size, bold)
    }

    #[inline]
    fn measure_text_family(
        &self,
        text: &str,
        font_size: f32,
        bold: bool,
        _family: Option<&str>,
    ) -> f32 {
        self.measure_text(text, font_size, bold)
    }
}

/// Outbound network request queued by JavaScript `fetch(url, options?)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsFetchRequest {
    pub request_id: u64,
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Network response delivered back to JavaScript via `PageDocument::complete_js_fetch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsFetchResponse {
    pub ok: bool,
    pub status: u16,
    pub status_text: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Result<String, String>,
}
