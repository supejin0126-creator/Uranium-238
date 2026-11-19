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
    /// `[mode (0=solid, 1=border, 2=glyph, 3=image), border_radius, border_width, 0.0]`
    pub params: [f32; 4],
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
    /// sources via `image_slots`.
    pub fn build_with_images(
        &mut self,
        commands: &[DisplayCommand],
        font_atlas: &mut FontAtlas,
        viewport: ViewportMetrics,
        image_slots: Option<&HashMap<String, usize>>,
    ) {
        self.instances.clear();
        self.batches.clear();

        let ViewportMetrics {
            logical_w,
            logical_h,
            phys_w,
            phys_h,
            scale_factor,
        } = viewport;

        if phys_w == 0 || phys_h == 0 || logical_w <= 0.0 || logical_h <= 0.0 {
            return;
        }

        let root_clip = Rect::new(0.0, 0.0, logical_w, logical_h);
        let mut clip_stack = vec![root_clip];
        let mut current_scissor = rect_to_physical_scissor(root_clip, phys_w, phys_h, scale_factor);
        let mut current_image_slot: Option<usize> = None;
        let mut batch_start = 0u32;

        for cmd in commands {
            match cmd {
                DisplayCommand::PushFixed | DisplayCommand::PopFixed => {
                    // Fixed-position viewport pinning is applied by `BrowserShell::build_frame_commands`.
                }
                DisplayCommand::PushClip { rect } => {
                    let prev = *clip_stack.last().unwrap_or(&root_clip);
                    let next_clip = intersect_rects(prev, *rect);
                    clip_stack.push(next_clip);
                    let next_scissor =
                        rect_to_physical_scissor(next_clip, phys_w, phys_h, scale_factor);
                    if next_scissor != current_scissor {
                        Self::flush_batch(
                            &mut self.batches,
                            current_scissor,
                            current_image_slot,
                            batch_start,
                            self.instances.len() as u32,
                        );
                        batch_start = self.instances.len() as u32;
                        current_scissor = next_scissor;
                    }
                }
                DisplayCommand::PopClip => {
                    if clip_stack.len() > 1 {
                        clip_stack.pop();
                    }
                    let active = *clip_stack.last().unwrap_or(&root_clip);
                    let next_scissor =
                        rect_to_physical_scissor(active, phys_w, phys_h, scale_factor);
                    if next_scissor != current_scissor {
                        Self::flush_batch(
                            &mut self.batches,
                            current_scissor,
                            current_image_slot,
                            batch_start,
                            self.instances.len() as u32,
                        );
                        batch_start = self.instances.len() as u32;
                        current_scissor = next_scissor;
                    }
                }
                DisplayCommand::SolidRect {
                    rect,
                    color,
                    border_radius,
                } => {
                    if current_scissor[2] == 0 || current_scissor[3] == 0 {
                        continue;
                    }
                    if color.a == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
                        continue;
                    }
                    if current_image_slot.is_some() {
                        Self::flush_batch(
                            &mut self.batches,
                            current_scissor,
                            current_image_slot,
                            batch_start,
                            self.instances.len() as u32,
                        );
                        batch_start = self.instances.len() as u32;
                        current_image_slot = None;
                    }
                    self.instances.push(QuadInstance {
                        rect: [rect.x, rect.y, rect.width, rect.height],
                        uv_rect: [0.0; 4],
                        color: color.to_f32_array(),
                        params: [0.0, *border_radius, 0.0, 0.0],
                    });
                }
                DisplayCommand::Border { rect, width, color } => {
                    if current_scissor[2] == 0 || current_scissor[3] == 0 {
                        continue;
                    }
                    if color.a == 0 || *width <= 0.0 || rect.width <= 0.0 || rect.height <= 0.0 {
                        continue;
                    }
                    if current_image_slot.is_some() {
                        Self::flush_batch(
                            &mut self.batches,
                            current_scissor,
                            current_image_slot,
                            batch_start,
                            self.instances.len() as u32,
                        );
                        batch_start = self.instances.len() as u32;
                        current_image_slot = None;
                    }
                    self.instances.push(QuadInstance {
                        rect: [rect.x, rect.y, rect.width, rect.height],
                        uv_rect: [0.0; 4],
                        color: color.to_f32_array(),
                        params: [1.0, 0.0, *width, 0.0],
                    });
                }
                DisplayCommand::Text {
                    rect,
                    text,
                    color,
                    font_size,
                    bold,
                } => {
                    if current_scissor[2] == 0 || current_scissor[3] == 0 {
                        continue;
                    }
                    if color.a == 0 || text.is_empty() {
                        continue;
                    }
                    let active_clip = *clip_stack.last().unwrap_or(&root_clip);
                    if rect.y + rect.height < active_clip.y - 4.0
                        || rect.y > active_clip.y + active_clip.height + 4.0
                    {
                        continue;
                    }
                    if current_image_slot.is_some() {
                        Self::flush_batch(
                            &mut self.batches,
                            current_scissor,
                            current_image_slot,
                            batch_start,
                            self.instances.len() as u32,
                        );
                        batch_start = self.instances.len() as u32;
                        current_image_slot = None;
                    }

                    self.glyph_scratch.clear();
                    font_atlas.layout_text_run(
                        text,
                        [rect.x, rect.y],
                        *font_size,
                        *bold,
                        scale_factor,
                        &mut self.glyph_scratch,
                    );
                    let rgba = color.to_f32_array();
                    for g in &self.glyph_scratch {
                        self.instances.push(QuadInstance {
                            rect: [g.x, g.y, g.w, g.h],
                            uv_rect: g.uv,
                            color: rgba,
                            params: [2.0, 0.0, 0.0, 0.0],
                        });
                    }
                }
                DisplayCommand::Image {
                    rect,
                    src,
                    border_radius,
                } => {
                    if current_scissor[2] == 0
                        || current_scissor[3] == 0
                        || rect.width <= 0.0
                        || rect.height <= 0.0
                    {
                        continue;
                    }
                    let slot = image_slots.and_then(|map| map.get(src).copied());
                    if let Some(slot_id) = slot {
                        if current_image_slot != Some(slot_id) {
                            Self::flush_batch(
                                &mut self.batches,
                                current_scissor,
                                current_image_slot,
                                batch_start,
                                self.instances.len() as u32,
                            );
                            batch_start = self.instances.len() as u32;
                            current_image_slot = Some(slot_id);
                        }
                        self.instances.push(QuadInstance {
                            rect: [rect.x, rect.y, rect.width, rect.height],
                            uv_rect: [0.0, 0.0, 1.0, 1.0],
                            color: [1.0, 1.0, 1.0, 1.0],
                            params: [3.0, *border_radius, 0.0, 0.0],
                        });
                    } else {
                        // Subtle placeholder card until async image decode completes.
                        if current_image_slot.is_some() {
                            Self::flush_batch(
                                &mut self.batches,
                                current_scissor,
                                current_image_slot,
                                batch_start,
                                self.instances.len() as u32,
                            );
                            batch_start = self.instances.len() as u32;
                            current_image_slot = None;
                        }
                        self.instances.push(QuadInstance {
                            rect: [rect.x, rect.y, rect.width, rect.height],
                            uv_rect: [0.0; 4],
                            color: Color::rgba(30, 41, 59, 180).to_f32_array(),
                            params: [0.0, *border_radius, 0.0, 0.0],
                        });
                    }
                }
            }
        }

        Self::flush_batch(
            &mut self.batches,
            current_scissor,
            current_image_slot,
            batch_start,
            self.instances.len() as u32,
        );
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
}

impl Default for BatchBuffer {
    fn default() -> Self {
        Self::new()
    }
}

fn intersect_rects(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

fn rect_to_physical_scissor(rect: Rect, phys_w: u32, phys_h: u32, scale_factor: f32) -> [u32; 4] {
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
