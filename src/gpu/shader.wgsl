struct FrameUniforms {
    screen_size: vec2<f32>,
    is_srgb: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> u_frame: FrameUniforms;
@group(0) @binding(1) var u_atlas: texture_2d<f32>;
@group(0) @binding(2) var u_sampler: sampler;

@group(1) @binding(0) var u_image: texture_2d<f32>;
@group(1) @binding(1) var u_image_sampler: sampler;

struct InstanceInput {
    @location(0) rect: vec4<f32>,
    @location(1) uv_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) params: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) params: vec4<f32>,
};

fn srgb_to_linear_ch(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn maybe_linearize(col: vec4<f32>) -> vec4<f32> {
    if (u_frame.is_srgb > 0.5) {
        return vec4<f32>(
            srgb_to_linear_ch(col.r),
            srgb_to_linear_ch(col.g),
            srgb_to_linear_ch(col.b),
            col.a
        );
    }
    return col;
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: InstanceInput) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0)
    );
    let corner = corners[vid];
    let px = inst.rect.xy + corner * inst.rect.zw;
    let ndc_x = (px.x / u_frame.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / u_frame.screen_size.y) * 2.0;

    var out: VsOut;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.local_pos = corner * inst.rect.zw;
    out.size = inst.rect.zw;
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, corner);
    out.color = maybe_linearize(inst.color);
    out.params = inst.params;
    return out;
}

fn sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - r;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let mode = i32(round(in.params.x));
    if (mode == 2) {
        let cov = textureSample(u_atlas, u_sampler, in.uv).r;
        let alpha = in.color.a * cov;
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(in.color.rgb, alpha);
    }

    let half_size = in.size * 0.5;
    let p = in.local_pos - half_size;
    if (mode == 3) {
        let texel = textureSample(u_image, u_image_sampler, in.uv);
        let radius = in.params.y;
        var mask = 1.0;
        if (radius > 0.01) {
            let d = sd_rounded_box(p, half_size, radius);
            mask = 1.0 - smoothstep(-0.75, 0.75, d);
        }
        let alpha = texel.a * in.color.a * mask;
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(texel.rgb, alpha);
    }

    if (mode == 1) {
        let bw = in.params.z;
        let outer = max(abs(p.x) - half_size.x, abs(p.y) - half_size.y);
        let inner = max(abs(p.x) - max(half_size.x - bw, 0.0), abs(p.y) - max(half_size.y - bw, 0.0));
        let alpha = in.color.a * (1.0 - smoothstep(-0.5, 0.5, outer)) * smoothstep(-0.5, 0.5, inner);
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(in.color.rgb, alpha);
    }

    let radius = in.params.y;
    if (radius <= 0.01) {
        return in.color;
    }
    let d = sd_rounded_box(p, half_size, radius);
    let alpha = in.color.a * (1.0 - smoothstep(-0.75, 0.75, d));
    if (alpha <= 0.002) {
        discard;
    }
    return vec4<f32>(in.color.rgb, alpha);
}
