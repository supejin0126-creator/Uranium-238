use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use crate::engine::{Color, DisplayCommand, Rect};
use crate::font::{FontAtlas, GlyphQuad};

pub(super) const INITIAL_INSTANCE_CAPACITY: usize = 4096;

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct QuadInstance {
    pub rect: [f32; 4],
    pub uv_rect: [f32; 4],
    pub color: [f32; 4],
    pub color2: [f32; 4],
    /// `[mode, p1, p2, p3]`
    /// - `0` = solid rounded rect: `[0.0, border_radius, 0.0, 0.0]`
    /// - `1` = border: `[1.0, 0.0, border_width, 0.0]`
    /// - `2` = glyph: `[2.0, 0.0, 0.0, 0.0]`
    /// - `3` = image / offscreen composite: `[3.0, border_radius, is_premul_layer, 0.0]`
    /// - `4` = box-shadow: `[4.0, border_radius, blur_radius, pad]`
    /// - `5` = linear-gradient: `[5.0, border_radius, angle_rad, 0.0]`
    /// - `6` = circle/ellipse: `[6.0, stroke_width, 0.0, 0.0]`
    /// - `7` = line segment: `[7.0, half_width, 0.0, 0.0]`
    pub params: [f32; 4],
    pub clip_rect: [f32; 4],
    /// `[clip_radius, has_rounded_clip, 0.0, 0.0]`
    pub clip_params: [f32; 4],
}

/// Logical and physical viewport dimensions passed to `BatchBuffer::build`.
#[derive(Debug, Clone, Copy)]
pub struct ViewportMetrics {
    pub logical_w: f32,
    pub logical_h: f32,
    pub phys_w: u32,
    pub phys_h: u32,
    pub scale_factor: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrawBatch {
    pub scissor: [u32; 4],
    pub start: u32,
    pub end: u32,
    pub image_slot: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ClipState {
    pub rect: Rect,
    pub rounded: Option<(Rect, f32)>,
}

impl ClipState {
    pub(super) fn clip_uniforms(&self) -> ([f32; 4], [f32; 4]) {
        match self.rounded {
            Some((r, radius)) if radius > 0.01 => {
                ([r.x, r.y, r.width, r.height], [radius, 1.0, 0.0, 0.0])
            }
            _ => ([0.0; 4], [0.0; 4]),
        }
    }
}

/// CPU-side batcher converting `DisplayCommand`s into instanced quads and scissor batches.
pub struct BatchBuffer {
    pub instances: Vec<QuadInstance>,
    pub batches: Vec<DrawBatch>,
    glyph_scratch: Vec<GlyphQuad>,
}

impl BatchBuffer {
    pub fn new() -> Self {
        Self {
            instances: Vec::with_capacity(INITIAL_INSTANCE_CAPACITY),
            batches: Vec::with_capacity(64),
            glyph_scratch: Vec::with_capacity(256),
        }
    }

    /// Flatten `commands` into GPU instances + scissor batches (without external image slots).
    pub fn build(
        &mut self,
        commands: &[DisplayCommand],
        font_atlas: &mut FontAtlas,
        viewport: ViewportMetrics,
    ) {
        self.build_with_images(commands, font_atlas, viewport, None);
    }

    /// Flatten `commands` into GPU instances + scissor batches, resolving `DisplayCommand::Image`
    /// sources via `image_slots` and applying active group opacity directly per instance.
    pub fn build_with_images(
        &mut self,
        commands: &[DisplayCommand],
        font_atlas: &mut FontAtlas,
        viewport: ViewportMetrics,
        image_slots: Option<&HashMap<String, usize>>,
    ) {
        self.instances.clear();
        self.batches.clear();

        if viewport.phys_w == 0
            || viewport.phys_h == 0
            || viewport.logical_w <= 0.0
            || viewport.logical_h <= 0.0
        {
            return;
        }

        let root_clip = ClipState {
            rect: Rect::new(0.0, 0.0, viewport.logical_w, viewport.logical_h),
            rounded: None,
        };
        let mut clip_stack = vec![root_clip];
        let mut opacity_stack = vec![1.0f32];
        let mut cur_scissor = rect_to_physical_scissor(
            root_clip.rect,
            viewport.phys_w,
            viewport.phys_h,
            viewport.scale_factor,
        );
        let mut cur_image: Option<usize> = None;
        let mut batch_start = 0u32;

        for cmd in commands {
            match cmd {
                DisplayCommand::PushFixed | DisplayCommand::PopFixed => {}
                DisplayCommand::PushClip { .. }
                | DisplayCommand::PushRoundedClip { .. }
                | DisplayCommand::PopClip => {
                    let next_scissor =
                        advance_clip_scissor(&mut clip_stack, cmd, root_clip, viewport);
                    if next_scissor != cur_scissor {
                        flush_batch(
                            &mut self.batches,
                            cur_scissor,
                            cur_image,
                            batch_start,
                            self.instances.len() as u32,
                        );
                        batch_start = self.instances.len() as u32;
                        cur_scissor = next_scissor;
                    }
                }
                DisplayCommand::PushOpacity { opacity } => {
                    let parent = *opacity_stack.last().unwrap_or(&1.0);
                    opacity_stack.push((parent * opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0));
                }
                DisplayCommand::PopOpacity => {
                    if opacity_stack.len() > 1 {
                        opacity_stack.pop();
                    }
                }
                _ => {
                    let clip = clip_stack.last().unwrap_or(&root_clip);
                    let alpha = *opacity_stack.last().unwrap_or(&1.0);
                    if alpha <= 0.001 || cur_scissor[2] == 0 || cur_scissor[3] == 0 {
                        continue;
                    }
                    let mut emitter = QuadEmitter {
                        instances: &mut self.instances,
                        font_atlas,
                        glyph_scratch: &mut self.glyph_scratch,
                        scale_factor: viewport.scale_factor,
                        clip,
                        alpha,
                        image_slots,
                    };
                    if let Some(next_slot) = emitter.emit_command(cmd) {
                        if cur_image != next_slot {
                            let cur_len = emitter.instances.len() as u32;
                            flush_batch(
                                &mut self.batches,
                                cur_scissor,
                                cur_image,
                                batch_start,
                                cur_len,
                            );
                            batch_start = cur_len;
                            cur_image = next_slot;
                        }
                        emitter.push_pending_quads(cmd);
                    }
                }
            }
        }

        flush_batch(
            &mut self.batches,
            cur_scissor,
            cur_image,
            batch_start,
            self.instances.len() as u32,
        );
    }
}

impl Default for BatchBuffer {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct QuadEmitter<'a> {
    pub instances: &'a mut Vec<QuadInstance>,
    pub font_atlas: &'a mut FontAtlas,
    pub glyph_scratch: &'a mut Vec<GlyphQuad>,
    pub scale_factor: f32,
    pub clip: &'a ClipState,
    pub alpha: f32,
    pub image_slots: Option<&'a HashMap<String, usize>>,
}

impl<'a> QuadEmitter<'a> {
    /// Returns `Some(required_image_slot)` if `cmd` produces quads (calling caller to switch batch before `push_pending_quads`).
    pub(super) fn emit_command(&self, cmd: &DisplayCommand) -> Option<Option<usize>> {
        match cmd {
            DisplayCommand::SolidRect { rect, color, .. } => {
                (color.a > 0 && rect.width > 0.0 && rect.height > 0.0).then_some(None)
            }
            DisplayCommand::Border { rect, width, color } => {
                (color.a > 0 && *width > 0.0 && rect.width > 0.0 && rect.height > 0.0)
                    .then_some(None)
            }
            DisplayCommand::BoxShadow {
                rect,
                spread_radius,
                color,
                ..
            } => {
                let sw = rect.width + 2.0 * spread_radius;
                let sh = rect.height + 2.0 * spread_radius;
                (color.a > 0 && sw > 0.0 && sh > 0.0).then_some(None)
            }
            DisplayCommand::LinearGradient {
                rect,
                start_color,
                end_color,
                ..
            } => (rect.width > 0.0
                && rect.height > 0.0
                && (start_color.a > 0 || end_color.a > 0))
                .then_some(None),
            DisplayCommand::Circle {
                rx,
                ry,
                fill,
                stroke,
                stroke_width,
                ..
            } => {
                let sw = if stroke.a > 0 && *stroke_width > 0.0 {
                    *stroke_width
                } else {
                    0.0
                };
                (*rx > 0.0 && *ry > 0.0 && (fill.a > 0 || sw > 0.0)).then_some(None)
            }
            DisplayCommand::Line { color, width, .. } => {
                (color.a > 0 && *width > 0.0).then_some(None)
            }
            DisplayCommand::Text {
                rect, text, color, ..
            } => {
                let visible = color.a > 0
                    && !text.is_empty()
                    && rect.y + rect.height >= self.clip.rect.y - 4.0
                    && rect.y <= self.clip.rect.y + self.clip.rect.height + 4.0;
                visible.then_some(None)
            }
            DisplayCommand::Image { rect, src, .. } => {
                if rect.width <= 0.0 || rect.height <= 0.0 {
                    return None;
                }
                let slot = self.image_slots.and_then(|map| map.get(src).copied());
                Some(slot)
            }
            _ => None,
        }
    }

    pub(super) fn push_pending_quads(&mut self, cmd: &DisplayCommand) {
        let (clip_rect, clip_params) = self.clip.clip_uniforms();
        let scale_a = |c: Color| -> [f32; 4] {
            let mut arr = c.to_f32_array();
            arr[3] *= self.alpha;
            arr
        };

        match cmd {
            DisplayCommand::SolidRect {
                rect,
                color,
                border_radius,
            } => {
                self.instances.push(QuadInstance {
                    rect: [rect.x, rect.y, rect.width, rect.height],
                    uv_rect: [0.0; 4],
                    color: scale_a(*color),
                    color2: [0.0; 4],
                    params: [0.0, *border_radius, 0.0, 0.0],
                    clip_rect,
                    clip_params,
                });
            }
            DisplayCommand::Border { rect, width, color } => {
                self.instances.push(QuadInstance {
                    rect: [rect.x, rect.y, rect.width, rect.height],
                    uv_rect: [0.0; 4],
                    color: scale_a(*color),
                    color2: [0.0; 4],
                    params: [1.0, 0.0, *width, 0.0],
                    clip_rect,
                    clip_params,
                });
            }
            DisplayCommand::BoxShadow {
                rect,
                offset_x,
                offset_y,
                blur_radius,
                spread_radius,
                border_radius,
                color,
            } => {
                let sx = rect.x + offset_x - spread_radius;
                let sy = rect.y + offset_y - spread_radius;
                let sw = (rect.width + 2.0 * spread_radius).max(0.0);
                let sh = (rect.height + 2.0 * spread_radius).max(0.0);
                let blur = blur_radius.max(0.0);
                let pad = (blur * 1.5).ceil().max(1.0);
                let sr = (border_radius + spread_radius).max(0.0);
                self.instances.push(QuadInstance {
                    rect: [sx - pad, sy - pad, sw + 2.0 * pad, sh + 2.0 * pad],
                    uv_rect: [0.0; 4],
                    color: scale_a(*color),
                    color2: [0.0; 4],
                    params: [4.0, sr, blur, pad],
                    clip_rect,
                    clip_params,
                });
            }
            DisplayCommand::LinearGradient {
                rect,
                angle_deg,
                start_color,
                end_color,
                border_radius,
            } => {
                self.instances.push(QuadInstance {
                    rect: [rect.x, rect.y, rect.width, rect.height],
                    uv_rect: [0.0; 4],
                    color: scale_a(*start_color),
                    color2: scale_a(*end_color),
                    params: [5.0, *border_radius, angle_deg.to_radians(), 0.0],
                    clip_rect,
                    clip_params,
                });
            }
            DisplayCommand::Circle {
                cx,
                cy,
                rx,
                ry,
                fill,
                stroke,
                stroke_width,
            } => {
                let sw = if stroke.a > 0 && *stroke_width > 0.0 {
                    *stroke_width
                } else {
                    0.0
                };
                let pad = sw * 0.5 + 1.0;
                self.instances.push(QuadInstance {
                    rect: [
                        cx - rx - pad,
                        cy - ry - pad,
                        (*rx + pad) * 2.0,
                        (*ry + pad) * 2.0,
                    ],
                    uv_rect: [*rx, *ry, sw, 0.0],
                    color: scale_a(*fill),
                    color2: scale_a(*stroke),
                    params: [6.0, sw, 0.0, 0.0],
                    clip_rect,
                    clip_params,
                });
            }
            DisplayCommand::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                width,
            } => {
                let half_w = (*width * 0.5).max(0.5);
                let pad = half_w + 1.5;
                let min_x = x1.min(*x2) - pad;
                let min_y = y1.min(*y2) - pad;
                let max_x = x1.max(*x2) + pad;
                let max_y = y1.max(*y2) + pad;
                self.instances.push(QuadInstance {
                    rect: [min_x, min_y, max_x - min_x, max_y - min_y],
                    uv_rect: [x1 - min_x, y1 - min_y, x2 - min_x, y2 - min_y],
                    color: scale_a(*color),
                    color2: [0.0; 4],
                    params: [7.0, half_w, 0.0, 0.0],
                    clip_rect,
                    clip_params,
                });
            }
            DisplayCommand::Text {
                rect,
                text,
                color,
                font_size,
                bold,
            } => {
                self.glyph_scratch.clear();
                self.font_atlas.layout_text_run(
                    text,
                    [rect.x, rect.y],
                    *font_size,
                    *bold,
                    self.scale_factor,
                    self.glyph_scratch,
                );
                let rgba = scale_a(*color);
                for g in self.glyph_scratch.iter() {
                    self.instances.push(QuadInstance {
                        rect: [g.x, g.y, g.w, g.h],
                        uv_rect: g.uv,
                        color: rgba,
                        color2: [0.0; 4],
                        params: [2.0, 0.0, 0.0, 0.0],
                        clip_rect,
                        clip_params,
                    });
                }
            }
            DisplayCommand::Image {
                rect,
                src,
                border_radius,
            } => {
                if self.image_slots.and_then(|m| m.get(src)).is_some() {
                    self.instances.push(QuadInstance {
                        rect: [rect.x, rect.y, rect.width, rect.height],
                        uv_rect: [0.0, 0.0, 1.0, 1.0],
                        color: [1.0, 1.0, 1.0, self.alpha],
                        color2: [0.0; 4],
                        params: [3.0, *border_radius, 0.0, 0.0],
                        clip_rect,
                        clip_params,
                    });
                } else {
                    self.instances.push(QuadInstance {
                        rect: [rect.x, rect.y, rect.width, rect.height],
                        uv_rect: [0.0; 4],
                        color: scale_a(Color::rgba(30, 41, 59, 180)),
                        color2: [0.0; 4],
                        params: [0.0, *border_radius, 0.0, 0.0],
                        clip_rect,
                        clip_params,
                    });
                }
            }
            _ => {}
        }
    }
}

pub(super) fn advance_clip_scissor(
    clip_stack: &mut Vec<ClipState>,
    cmd: &DisplayCommand,
    root: ClipState,
    viewport: ViewportMetrics,
) -> [u32; 4] {
    update_clip_stack(clip_stack, cmd, root);
    rect_to_physical_scissor(
        clip_stack.last().unwrap_or(&root).rect,
        viewport.phys_w,
        viewport.phys_h,
        viewport.scale_factor,
    )
}

pub(super) fn update_clip_stack(
    clip_stack: &mut Vec<ClipState>,
    cmd: &DisplayCommand,
    root: ClipState,
) {
    match cmd {
        DisplayCommand::PushClip { rect } => {
            let prev = *clip_stack.last().unwrap_or(&root);
            clip_stack.push(ClipState {
                rect: intersect_rects(prev.rect, *rect),
                rounded: prev.rounded,
            });
        }
        DisplayCommand::PushRoundedClip {
            rect,
            border_radius,
        } => {
            let prev = *clip_stack.last().unwrap_or(&root);
            let next_rect = intersect_rects(prev.rect, *rect);
            let rounded = if *border_radius > 0.5 {
                Some((*rect, *border_radius))
            } else {
                prev.rounded
            };
            clip_stack.push(ClipState {
                rect: next_rect,
                rounded,
            });
        }
        DisplayCommand::PopClip if clip_stack.len() > 1 => {
            clip_stack.pop();
        }
        _ => {}
    }
}

fn flush_batch(
    batches: &mut Vec<DrawBatch>,
    scissor: [u32; 4],
    image_slot: Option<usize>,
    start: u32,
    end: u32,
) {
    if end > start && scissor[2] > 0 && scissor[3] > 0 {
        batches.push(DrawBatch {
            scissor,
            start,
            end,
            image_slot,
        });
    }
}

pub(super) fn intersect_rects(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

pub(super) fn rect_to_physical_scissor(
    rect: Rect,
    phys_w: u32,
    phys_h: u32,
    scale_factor: f32,
) -> [u32; 4] {
    let scale = scale_factor.max(1.0);
    let x0 = (rect.x * scale).floor().max(0.0) as u32;
    let y0 = (rect.y * scale).floor().max(0.0) as u32;
    let x1 = ((rect.x + rect.width) * scale).ceil().max(0.0) as u32;
    let y1 = ((rect.y + rect.height) * scale).ceil().max(0.0) as u32;

    let cx0 = x0.min(phys_w);
    let cy0 = y0.min(phys_h);
    let cx1 = x1.min(phys_w);
    let cy1 = y1.min(phys_h);
    [cx0, cy0, cx1.saturating_sub(cx0), cy1.saturating_sub(cy0)]
}
