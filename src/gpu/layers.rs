use std::collections::HashMap;

use crate::engine::{DisplayCommand, Rect};
use crate::font::{FontAtlas, GlyphQuad};

use super::batch::{
    advance_clip_scissor, rect_to_physical_scissor, ClipState, QuadEmitter, QuadInstance,
    ViewportMetrics,
};
use super::transform::{advance_transform_stack, make_quad, quad_screen_bounds, IDENTITY_XFORM};

pub(super) const MAX_OPACITY_LAYERS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayerTarget {
    Main,
    Offscreen(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BatchTextureSource {
    SolidOrAtlas,
    ImageSlot(usize),
    OffscreenLayer(usize),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LayerDrawBatch {
    pub scissor: [u32; 4],
    pub start: u32,
    pub end: u32,
    pub source: BatchTextureSource,
}

pub(super) struct LayerRenderPass {
    pub target: LayerTarget,
    pub clear_existing: bool,
    pub batches: Vec<LayerDrawBatch>,
}

/// Multi-pass frame plan separating nested `PushOpacity..PopOpacity` groups into offscreen layers.
pub(super) struct LayerFramePlan {
    pub instances: Vec<QuadInstance>,
    pub passes: Vec<LayerRenderPass>,
    pub needed_layers: usize,
    glyph_scratch: Vec<GlyphQuad>,
}

pub(super) struct OffscreenLayer {
    _texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
}

pub(super) struct OpacityLayerPool {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    pub layers: Vec<OffscreenLayer>,
}

impl OpacityLayerPool {
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self {
            width: 0,
            height: 0,
            format,
            layers: Vec::new(),
        }
    }

    pub fn ensure(
        &mut self,
        device: &wgpu::Device,
        image_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        needed: usize,
    ) {
        let count = needed.min(MAX_OPACITY_LAYERS);
        if count == 0 || width == 0 || height == 0 {
            return;
        }
        if self.width != width || self.height != height {
            self.layers.clear();
            self.width = width;
            self.height = height;
        }
        while self.layers.len() < count {
            let idx = self.layers.len();
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("uranium-opacity-layer-{idx}")),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("uranium-opacity-bg-{idx}")),
                layout: image_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            });
            self.layers.push(OffscreenLayer {
                _texture: texture,
                view,
                bind_group,
            });
        }
    }
}

struct ActiveGroup {
    opacity: f32,
    pool_idx: Option<usize>,
    entered: bool,
    bounds: Option<[f32; 4]>,
}

struct PassRecorder {
    passes: Vec<LayerRenderPass>,
    cur_target: LayerTarget,
    main_cleared: bool,
    offscreen_needs_clear: [bool; MAX_OPACITY_LAYERS],
    cur_batches: Vec<LayerDrawBatch>,
    cur_scissor: [u32; 4],
    cur_src: BatchTextureSource,
    batch_start: u32,
}

impl PassRecorder {
    fn new(cur_scissor: [u32; 4]) -> Self {
        Self {
            passes: Vec::with_capacity(8),
            cur_target: LayerTarget::Main,
            main_cleared: true,
            offscreen_needs_clear: [false; MAX_OPACITY_LAYERS],
            cur_batches: Vec::new(),
            cur_scissor,
            cur_src: BatchTextureSource::SolidOrAtlas,
            batch_start: 0,
        }
    }

    fn flush_batch(&mut self, cur_end: u32) {
        if cur_end > self.batch_start && self.cur_scissor[2] > 0 && self.cur_scissor[3] > 0 {
            self.cur_batches.push(LayerDrawBatch {
                scissor: self.cur_scissor,
                start: self.batch_start,
                end: cur_end,
                source: self.cur_src,
            });
        }
        self.batch_start = cur_end;
    }

    fn push_pass(&mut self, cur_end: u32) {
        self.flush_batch(cur_end);
        let clear_existing = match self.cur_target {
            LayerTarget::Main => std::mem::take(&mut self.main_cleared),
            LayerTarget::Offscreen(idx) => std::mem::take(&mut self.offscreen_needs_clear[idx]),
        };
        self.passes.push(LayerRenderPass {
            target: self.cur_target,
            clear_existing,
            batches: std::mem::take(&mut self.cur_batches),
        });
    }
}

impl LayerFramePlan {
    pub fn new() -> Self {
        Self {
            instances: Vec::with_capacity(2048),
            passes: Vec::with_capacity(8),
            needed_layers: 0,
            glyph_scratch: Vec::with_capacity(256),
        }
    }

    pub fn build(
        &mut self,
        commands: &[DisplayCommand],
        font_atlas: &mut FontAtlas,
        viewport: ViewportMetrics,
        image_slots: Option<&HashMap<String, usize>>,
    ) {
        self.instances.clear();
        self.passes.clear();
        self.needed_layers = 0;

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
        let mut group_stack: Vec<ActiveGroup> = Vec::new();
        let mut transform_stack = vec![IDENTITY_XFORM];
        let mut hidden_depth = 0usize;
        let initial_scissor = rect_to_physical_scissor(
            root_clip.rect,
            viewport.phys_w,
            viewport.phys_h,
            viewport.scale_factor,
        );
        let mut rec = PassRecorder::new(initial_scissor);

        for cmd in commands {
            match cmd {
                DisplayCommand::PushFixed | DisplayCommand::PopFixed => {}
                DisplayCommand::PushTransform { .. } | DisplayCommand::PopTransform => {
                    advance_transform_stack(&mut transform_stack, cmd);
                }
                DisplayCommand::PushClip { .. }
                | DisplayCommand::PushRoundedClip { .. }
                | DisplayCommand::PopClip => {
                    let xform = *transform_stack.last().unwrap_or(&IDENTITY_XFORM);
                    let next_scissor =
                        advance_clip_scissor(&mut clip_stack, cmd, root_clip, viewport, xform);
                    if next_scissor != rec.cur_scissor {
                        rec.flush_batch(self.instances.len() as u32);
                        rec.cur_scissor = next_scissor;
                    }
                }
                DisplayCommand::PushOpacity { opacity } => {
                    let op = opacity.clamp(0.0, 1.0);
                    if hidden_depth > 0 || op <= 0.001 {
                        hidden_depth += 1;
                        continue;
                    }
                    let used_pool = group_stack.iter().filter(|g| g.pool_idx.is_some()).count();
                    let pool_idx = (used_pool < MAX_OPACITY_LAYERS).then_some(used_pool);
                    // Defer creating an offscreen pass until an unculled quad is actually emitted.
                    group_stack.push(ActiveGroup {
                        opacity: op,
                        pool_idx,
                        entered: false,
                        bounds: None,
                    });
                }
                DisplayCommand::PopOpacity => {
                    if hidden_depth > 0 {
                        hidden_depth -= 1;
                        continue;
                    }
                    let Some(group) = group_stack.pop() else {
                        continue;
                    };
                    if let (Some(pidx), true) = (group.pool_idx, group.entered) {
                        rec.push_pass(self.instances.len() as u32);
                        let parent_target = group_stack
                            .iter()
                            .rev()
                            .find_map(|g| g.pool_idx)
                            .map(LayerTarget::Offscreen)
                            .unwrap_or(LayerTarget::Main);
                        rec.cur_target = parent_target;

                        if let Some([x0, y0, x1, y1]) = clamp_composite_bounds(
                            group.bounds,
                            viewport.logical_w,
                            viewport.logical_h,
                        ) {
                            let clip = clip_stack.last().unwrap_or(&root_clip);
                            self.instances.push(make_quad(
                                [x0, y0, x1 - x0, y1 - y0],
                                [
                                    x0 / viewport.logical_w,
                                    y0 / viewport.logical_h,
                                    x1 / viewport.logical_w,
                                    y1 / viewport.logical_h,
                                ],
                                [1.0, 1.0, 1.0, group.opacity],
                                [0.0; 4],
                                [3.0, 0.0, 1.0, 0.0],
                                clip,
                                IDENTITY_XFORM,
                            ));
                            rec.cur_src = BatchTextureSource::OffscreenLayer(pidx);
                            rec.flush_batch(self.instances.len() as u32);
                            if let Some(parent) = group_stack.last_mut() {
                                union_bounds(&mut parent.bounds, [x0, y0, x1, y1]);
                            }
                        }
                    } else if let (Some(b), Some(parent)) = (group.bounds, group_stack.last_mut()) {
                        union_bounds(&mut parent.bounds, b);
                    }
                }
                _ => {
                    if hidden_depth > 0 || rec.cur_scissor[2] == 0 || rec.cur_scissor[3] == 0 {
                        continue;
                    }
                    let inline_alpha: f32 = group_stack
                        .iter()
                        .filter(|g| g.pool_idx.is_none())
                        .map(|g| g.opacity)
                        .product();
                    let clip = clip_stack.last().unwrap_or(&root_clip);
                    let xform = *transform_stack.last().unwrap_or(&IDENTITY_XFORM);
                    let next_src = {
                        let emitter = QuadEmitter {
                            instances: &mut self.instances,
                            font_atlas,
                            glyph_scratch: &mut self.glyph_scratch,
                            scale_factor: viewport.scale_factor,
                            clip,
                            alpha: inline_alpha,
                            xform,
                            image_slots,
                        };
                        match emitter.emit_command(cmd) {
                            Some(Some(slot)) => BatchTextureSource::ImageSlot(slot),
                            Some(None) => BatchTextureSource::SolidOrAtlas,
                            None => continue,
                        }
                    };

                    // Materialize any lazy offscreen groups bottom-to-top before emitting this draw.
                    for grp in &mut group_stack {
                        if let Some(pidx) = grp.pool_idx {
                            if !grp.entered {
                                grp.entered = true;
                                self.needed_layers = self.needed_layers.max(pidx + 1);
                                rec.push_pass(self.instances.len() as u32);
                                rec.offscreen_needs_clear[pidx] = true;
                                rec.cur_target = LayerTarget::Offscreen(pidx);
                            }
                        }
                    }

                    if rec.cur_src != next_src {
                        rec.flush_batch(self.instances.len() as u32);
                        rec.cur_src = next_src;
                    }

                    let before = self.instances.len();
                    let mut emitter = QuadEmitter {
                        instances: &mut self.instances,
                        font_atlas,
                        glyph_scratch: &mut self.glyph_scratch,
                        scale_factor: viewport.scale_factor,
                        clip,
                        alpha: inline_alpha,
                        xform,
                        image_slots,
                    };
                    emitter.push_pending_quads(cmd);

                    if let Some(grp) = group_stack.last_mut() {
                        for inst in &self.instances[before..] {
                            union_bounds(&mut grp.bounds, quad_screen_bounds(inst));
                        }
                    }
                }
            }
        }

        rec.push_pass(self.instances.len() as u32);
        self.passes = rec.passes;
    }
}

fn union_bounds(slot: &mut Option<[f32; 4]>, b: [f32; 4]) {
    if b[2] <= b[0] || b[3] <= b[1] {
        return;
    }
    match slot {
        Some(existing) => {
            existing[0] = existing[0].min(b[0]);
            existing[1] = existing[1].min(b[1]);
            existing[2] = existing[2].max(b[2]);
            existing[3] = existing[3].max(b[3]);
        }
        None => *slot = Some(b),
    }
}

fn clamp_composite_bounds(bounds: Option<[f32; 4]>, vw: f32, vh: f32) -> Option<[f32; 4]> {
    let [x0, y0, x1, y1] = bounds?;
    let cx0 = x0.clamp(0.0, vw);
    let cy0 = y0.clamp(0.0, vh);
    let cx1 = x1.clamp(0.0, vw);
    let cy1 = y1.clamp(0.0, vh);
    (cx1 > cx0 && cy1 > cy0).then_some([cx0, cy0, cx1, cy1])
}
