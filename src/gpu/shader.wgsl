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
    @location(3) color2: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) clip_rect: vec4<f32>,
    @location(6) clip_params: vec4<f32>,
    @location(7) xform_mat: vec4<f32>,
    @location(8) xform_trans: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) color2: vec4<f32>,
    @location(5) params: vec4<f32>,
    @location(6) seg: vec4<f32>,
    @location(7) screen_pos: vec2<f32>,
    @location(8) clip_rect: vec4<f32>,
    @location(9) clip_params: vec4<f32>,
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
    let raw_px = inst.rect.xy + corner * inst.rect.zw;
    let px = vec2<f32>(
        inst.xform_mat.x * raw_px.x + inst.xform_mat.y * raw_px.y + inst.xform_trans.x,
        inst.xform_mat.z * raw_px.x + inst.xform_mat.w * raw_px.y + inst.xform_trans.y
    );
    let ndc_x = (px.x / u_frame.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / u_frame.screen_size.y) * 2.0;

    var out: VsOut;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.local_pos = corner * inst.rect.zw;
    out.size = inst.rect.zw;
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, corner);
    out.color = maybe_linearize(inst.color);
    out.color2 = maybe_linearize(inst.color2);
    out.params = inst.params;
    out.seg = inst.uv_rect;
    out.screen_pos = px;
    out.clip_rect = inst.clip_rect;
    out.clip_params = inst.clip_params;
    return out;
}

fn sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - r;
}

fn shade_fragment(in: VsOut) -> vec4<f32> {
    let mode = i32(round(in.params.x));

    // Mode 2: Font glyph coverage from R8 atlas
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

    // Mode 3: RGBA image texture (or premultiplied offscreen layer when params.z > 0.5)
    if (mode == 3) {
        let texel = textureSample(u_image, u_image_sampler, in.uv);
        var rgb = texel.rgb;
        if (in.params.z > 0.5 && texel.a > 0.001) {
            rgb = texel.rgb / texel.a;
        }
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
        return vec4<f32>(rgb, alpha);
    }

    // Mode 1: Rectangular border frame
    if (mode == 1) {
        let bw = in.params.z;
        let outer = max(abs(p.x) - half_size.x, abs(p.y) - half_size.y);
        let inner = max(
            abs(p.x) - max(half_size.x - bw, 0.0),
            abs(p.y) - max(half_size.y - bw, 0.0)
        );
        let alpha = in.color.a * (1.0 - smoothstep(-0.5, 0.5, outer)) * smoothstep(-0.5, 0.5, inner);
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(in.color.rgb, alpha);
    }

    // Mode 4: Soft SDF rounded box-shadow
    if (mode == 4) {
        let pad = in.params.w;
        let core_half = max(half_size - vec2<f32>(pad, pad), vec2<f32>(0.0, 0.0));
        let d = sd_rounded_box(p, core_half, in.params.y);
        let blur = in.params.z;
        var falloff = 0.0;
        if (blur <= 0.5) {
            falloff = 1.0 - smoothstep(-0.75, 0.75, d);
        } else {
            let s = 1.0 - smoothstep(-blur * 0.35, blur * 1.35, d);
            falloff = s * s;
        }
        let alpha = in.color.a * falloff;
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(in.color.rgb, alpha);
    }

    // Mode 5: Directional SDF rounded linear-gradient
    if (mode == 5) {
        let angle = in.params.z;
        let dir = vec2<f32>(sin(angle), -cos(angle));
        let extent = abs(dir.x) * half_size.x + abs(dir.y) * half_size.y;
        let t = clamp(dot(p, dir) / max(2.0 * extent, 0.001) + 0.5, 0.0, 1.0);
        let grad = mix(in.color, in.color2, t);
        let radius = in.params.y;
        var mask = 1.0;
        if (radius > 0.01) {
            let d = sd_rounded_box(p, half_size, radius);
            mask = 1.0 - smoothstep(-0.75, 0.75, d);
        }
        let alpha = grad.a * mask;
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(grad.rgb, alpha);
    }

    // Mode 6: SDF filled and/or stroked circle & ellipse
    if (mode == 6) {
        let radii = max(in.seg.xy, vec2<f32>(0.5, 0.5));
        let q = p / radii;
        let k0 = length(q);
        let k1 = length(p / (radii * radii));
        let d = select(-min(radii.x, radii.y), k0 * (k0 - 1.0) / max(k1, 0.0001), k0 > 0.0001);
        let fill_cov = 1.0 - smoothstep(-0.75, 0.75, d);
        let f_a = in.color.a * fill_cov;

        let sw = in.params.y;
        var s_a = 0.0;
        if (sw > 0.0 && in.color2.a > 0.001) {
            let stroke_d = abs(d) - sw * 0.5;
            let stroke_cov = 1.0 - smoothstep(-0.75, 0.75, stroke_d);
            s_a = in.color2.a * stroke_cov;
        }

        let out_a = s_a + f_a * (1.0 - s_a);
        if (out_a <= 0.002) {
            discard;
        }
        let out_rgb = (in.color2.rgb * s_a + in.color.rgb * f_a * (1.0 - s_a)) / out_a;
        return vec4<f32>(out_rgb, out_a);
    }

    // Mode 7: Anti-aliased SDF line segment
    if (mode == 7) {
        let a = in.seg.xy;
        let b = in.seg.zw;
        let pa = in.local_pos - a;
        let ba = b - a;
        let denom = dot(ba, ba);
        let h = select(0.0, clamp(dot(pa, ba) / denom, 0.0, 1.0), denom > 0.0001);
        let dist = length(pa - ba * h) - in.params.y;
        let alpha = in.color.a * (1.0 - smoothstep(-0.75, 0.75, dist));
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(in.color.rgb, alpha);
    }

    // Mode 0: Solid rounded rectangle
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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var clip_alpha = 1.0;
    if (in.clip_params.y > 0.5) {
        let clip_half = in.clip_rect.zw * 0.5;
        let clip_p = in.screen_pos - (in.clip_rect.xy + clip_half);
        let clip_d = sd_rounded_box(clip_p, clip_half, in.clip_params.x);
        clip_alpha = 1.0 - smoothstep(-0.75, 0.75, clip_d);
        if (clip_alpha <= 0.002) {
            discard;
        }
    }
    let col = shade_fragment(in);
    let out_a = col.a * clip_alpha;
    if (out_a <= 0.002) {
        discard;
    }
    return vec4<f32>(col.rgb, out_a);
}
