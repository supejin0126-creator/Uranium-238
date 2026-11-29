use std::collections::{HashMap, VecDeque};

use crate::net::DecodedImage;

const MAX_CACHED_IMAGES: usize = 128;

struct CachedGpuImage {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// GPU-side 128-slot LRU RGBA8 texture cache with eviction reporting.
pub(super) struct ImageTextureCache {
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    placeholder_bg: wgpu::BindGroup,
    slots: HashMap<String, usize>,
    entries: Vec<Option<CachedGpuImage>>,
    lru: VecDeque<String>,
    evicted_keys: Vec<String>,
}

impl ImageTextureCache {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, srgb: bool) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uranium-image-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("uranium-image-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let placeholder_tex =
            create_rgba_texture(device, queue, 1, 1, &[255, 255, 255, 255], srgb);
        let placeholder_view = placeholder_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let placeholder_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uranium-placeholder-img-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&placeholder_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Self {
            bind_group_layout,
            sampler,
            placeholder_bg,
            slots: HashMap::new(),
            entries: Vec::new(),
            lru: VecDeque::new(),
            evicted_keys: Vec::new(),
        }
    }

    pub(super) fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.bind_group_layout
    }

    pub(super) fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    pub(super) fn slots(&self) -> &HashMap<String, usize> {
        &self.slots
    }

    pub(super) fn has_image(&self, key: &str) -> bool {
        self.slots.contains_key(key)
    }

    pub(super) fn drain_evicted(&mut self) -> Vec<String> {
        std::mem::take(&mut self.evicted_keys)
    }

    pub(super) fn bind_group_for_slot(&self, slot: Option<usize>) -> &wgpu::BindGroup {
        slot.and_then(|idx| self.entries.get(idx))
            .and_then(|opt| opt.as_ref())
            .map(|entry| &entry.bind_group)
            .unwrap_or(&self.placeholder_bg)
    }

    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        srgb: bool,
        key: &str,
        decoded: &DecodedImage,
    ) {
        if decoded.width == 0 || decoded.height == 0 {
            return;
        }
        let tex = create_rgba_texture(
            device,
            queue,
            decoded.width,
            decoded.height,
            &decoded.rgba,
            srgb,
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uranium-img-bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let entry = CachedGpuImage {
            _texture: tex,
            bind_group: bg,
        };

        if let Some(&slot) = self.slots.get(key) {
            self.entries[slot] = Some(entry);
            return;
        }

        if self.slots.len() >= MAX_CACHED_IMAGES {
            if let Some(evict_key) = self.lru.pop_front() {
                if let Some(slot) = self.slots.remove(&evict_key) {
                    self.evicted_keys.push(evict_key);
                    self.entries[slot] = Some(entry);
                    self.slots.insert(key.to_string(), slot);
                    self.lru.push_back(key.to_string());
                    return;
                }
            }
        }

        let slot = self.entries.len();
        self.entries.push(Some(entry));
        self.slots.insert(key.to_string(), slot);
        self.lru.push_back(key.to_string());
    }
}

fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    rgba: &[u8],
    srgb: bool,
) -> wgpu::Texture {
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uranium-image-tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        size,
    );
    tex
}
