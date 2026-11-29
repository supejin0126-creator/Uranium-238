mod batch;
mod batch_parallel;
mod layers;
mod textures;
mod transform;
#[cfg(test)]
mod tests;

pub use batch::{BatchBuffer, DrawBatch, QuadInstance, ViewportMetrics};

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

use crate::engine::DisplayCommand;
use crate::font::{ATLAS_SIZE, FontAtlas};
use crate::net::DecodedImage;

use batch::INITIAL_INSTANCE_CAPACITY;
use layers::{BatchTextureSource, LayerFramePlan, LayerTarget, OpacityLayerPool};
use textures::ImageTextureCache;

const QUAD_SHADER_WGSL: &str = include_str!("shader.wgsl");

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct FrameUniforms {
    screen_size: [f32; 2],
    is_srgb: f32,
    _pad: f32,
}

/// GPU-accelerated instanced `wgpu` renderer for rounded rects, borders, clips, glyphs, and images.
pub struct GpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    atlas_texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    image_cache: ImageTextureCache,
    batch_buffer: BatchBuffer,
    layer_pool: OpacityLayerPool,
    layer_plan: LayerFramePlan,
    scale_factor: f32,
}

impl GpuRenderer {
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale_factor = window.scale_factor() as f32;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("Failed to create wgpu surface: {e}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "No compatible GPU adapter found".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("uranium-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
            },
            None,
        ))
        .map_err(|e| format!("Failed to request GPU device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let fallback_format = caps
            .formats
            .first()
            .copied()
            .ok_or_else(|| "Surface reported no supported texture formats".to_string())?;
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                *f == wgpu::TextureFormat::Bgra8UnormSrgb
                    || *f == wgpu::TextureFormat::Rgba8UnormSrgb
            })
            .unwrap_or(fallback_format);

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes
                .first()
                .copied()
                .ok_or_else(|| "Surface reported no supported present modes".to_string())?
        };

        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .ok_or_else(|| "Surface reported no supported alpha modes".to_string())?;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uranium-uniforms"),
            size: std::mem::size_of::<FrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uranium-instances"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uranium-font-atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("uranium-atlas-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uranium-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uranium-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&atlas_sampler),
                },
            ],
        });

        let image_cache = ImageTextureCache::new(&device, &queue, format.is_srgb());

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("uranium-quad-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(QUAD_SHADER_WGSL)),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("uranium-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout, image_cache.bind_group_layout()],
            push_constant_ranges: &[],
        });

        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<QuadInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 80,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 96,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 112,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 128,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("uranium-quad-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[instance_layout],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            uniform_buffer,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            atlas_texture,
            bind_group,
            image_cache,
            batch_buffer: BatchBuffer::new(),
            layer_pool: OpacityLayerPool::new(format),
            layer_plan: LayerFramePlan::new(),
            scale_factor,
        })
    }

    pub fn has_image(&self, key: &str) -> bool {
        self.image_cache.has_image(key)
    }

    /// Drain resolved image keys evicted from the GPU texture cache so the shell can re-request if needed.
    pub fn drain_evicted_images(&mut self) -> Vec<String> {
        self.image_cache.drain_evicted()
    }

    /// Upload a decoded RGBA8 image into the GPU texture cache under `key`.
    pub fn upload_image(&mut self, key: &str, decoded: &DecodedImage) {
        self.image_cache.upload(
            &self.device,
            &self.queue,
            self.config.format.is_srgb(),
            key,
            decoded,
        );
    }

    pub fn resize(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.scale_factor = scale_factor.max(1.0) as f32;
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn logical_size(&self) -> (f32, f32) {
        let s = self.scale_factor.max(1.0);
        (self.config.width as f32 / s, self.config.height as f32 / s)
    }

    /// Render a frame of `DisplayCommand`s and return GPU submission latency in microseconds.
    pub fn render(
        &mut self,
        commands: &[DisplayCommand],
        font_atlas: &mut FontAtlas,
    ) -> Result<u64, String> {
        if self.config.width == 0 || self.config.height == 0 {
            return Ok(0);
        }
        let start = Instant::now();
        let (logical_w, logical_h) = self.logical_size();
        let viewport = ViewportMetrics {
            logical_w,
            logical_h,
            phys_w: self.config.width,
            phys_h: self.config.height,
            scale_factor: self.scale_factor,
        };
        let has_opacity = commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushOpacity { .. }));

        if has_opacity {
            self.layer_plan.build(
                commands,
                font_atlas,
                viewport,
                Some(self.image_cache.slots()),
            );
            self.layer_pool.ensure(
                &self.device,
                self.image_cache.bind_group_layout(),
                self.image_cache.sampler(),
                self.config.width,
                self.config.height,
                self.layer_plan.needed_layers,
            );
            Self::upload_instances(
                &self.device,
                &self.queue,
                &mut self.instance_buffer,
                &mut self.instance_capacity,
                &self.layer_plan.instances,
            );
        } else {
            self.batch_buffer.build_with_images(
                commands,
                font_atlas,
                viewport,
                Some(self.image_cache.slots()),
            );
            Self::upload_instances(
                &self.device,
                &self.queue,
                &mut self.instance_buffer,
                &mut self.instance_capacity,
                &self.batch_buffer.instances,
            );
        }

        self.upload_font_and_uniforms(font_atlas, logical_w, logical_h);

        let output = match self.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                return Ok(start.elapsed().as_micros() as u64);
            }
            Err(wgpu::SurfaceError::Timeout) => {
                return Ok(start.elapsed().as_micros() as u64);
            }
            Err(e) => return Err(format!("Surface acquire error: {e}")),
        };

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("uranium-encoder"),
            });

        if has_opacity {
            self.record_layered_passes(&mut encoder, &view);
        } else {
            self.record_fast_pass(&mut encoder, &view);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        output.present();
        Ok(start.elapsed().as_micros() as u64)
    }

    fn upload_font_and_uniforms(
        &self,
        font_atlas: &mut FontAtlas,
        logical_w: f32,
        logical_h: f32,
    ) {
        if let Some((min_y, max_y)) = font_atlas.take_dirty_rows() {
            let row_count = max_y - min_y;
            let start_byte = (min_y * ATLAS_SIZE) as usize;
            let end_byte = (max_y * ATLAS_SIZE) as usize;
            self.queue.write_texture(
                wgpu::ImageCopyTexture {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: min_y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &font_atlas.atlas_data()[start_byte..end_byte],
                wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_SIZE),
                    rows_per_image: Some(row_count),
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: row_count,
                    depth_or_array_layers: 1,
                },
            );
        }

        let uniforms = FrameUniforms {
            screen_size: [logical_w, logical_h],
            is_srgb: if self.config.format.is_srgb() { 1.0 } else { 0.0 },
            _pad: 0.0,
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    }

    fn upload_instances(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &mut wgpu::Buffer,
        capacity: &mut usize,
        instances: &[QuadInstance],
    ) {
        let needed = instances.len();
        if needed > *capacity {
            let new_cap = needed.next_power_of_two();
            *buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("uranium-instances"),
                size: (new_cap * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *capacity = new_cap;
        }
        if needed > 0 {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(instances));
        }
    }

    fn record_fast_pass(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("uranium-main-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.043,
                        g: 0.067,
                        b: 0.125,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if !self.batch_buffer.batches.is_empty() {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
            for batch in &self.batch_buffer.batches {
                let img_bg = self.image_cache.bind_group_for_slot(batch.image_slot);
                pass.set_bind_group(1, img_bg, &[]);
                pass.set_scissor_rect(
                    batch.scissor[0],
                    batch.scissor[1],
                    batch.scissor[2],
                    batch.scissor[3],
                );
                pass.draw(0..6, batch.start..batch.end);
            }
        }
    }

    fn record_layered_passes(&self, encoder: &mut wgpu::CommandEncoder, main_view: &wgpu::TextureView) {
        for layer_pass in &self.layer_plan.passes {
            let target_view = match layer_pass.target {
                LayerTarget::Main => main_view,
                LayerTarget::Offscreen(idx) => &self.layer_pool.layers[idx].view,
            };
            let load = if !layer_pass.clear_existing {
                wgpu::LoadOp::Load
            } else if layer_pass.target == LayerTarget::Main {
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.043,
                    g: 0.067,
                    b: 0.125,
                    a: 1.0,
                })
            } else {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            };

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("uranium-layer-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            if !layer_pass.batches.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
                for batch in &layer_pass.batches {
                    let bg = match batch.source {
                        BatchTextureSource::SolidOrAtlas => {
                            self.image_cache.bind_group_for_slot(None)
                        }
                        BatchTextureSource::ImageSlot(slot) => {
                            self.image_cache.bind_group_for_slot(Some(slot))
                        }
                        BatchTextureSource::OffscreenLayer(idx) => {
                            &self.layer_pool.layers[idx].bind_group
                        }
                    };
                    pass.set_bind_group(1, bg, &[]);
                    pass.set_scissor_rect(
                        batch.scissor[0],
                        batch.scissor[1],
                        batch.scissor[2],
                        batch.scissor[3],
                    );
                    pass.draw(0..6, batch.start..batch.end);
                }
            }
        }
    }
}
