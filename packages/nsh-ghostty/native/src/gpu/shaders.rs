//! GPU shaders for instanced terminal quads, dual-channel (alpha + RGBA color emoji) glyphs,
//! Kitty Graphics inline images, and optional custom WGSL post-processing.
//!
//! Provides identical visual semantics in both:
//! - **WGSL** (`QUAD_WGSL`, `GLYPH_WGSL`, `IMAGE_WGSL`, `POST_PROCESS_CRT_WGSL`,
//!   `build_post_process_wgsl`) for `wgpu` (Metal, Vulkan, Direct3D 12, OpenGL ES, WebGPU)
//! - **GLSL ES 3.00** (`QUAD_*_GLES3`, `GLYPH_*_GLES3`, `IMAGE_*_GLES3`)
//!   for HarmonyOS `XComponent` OpenGL ES 3.0 and WeChat/Alipay Mini-Program WebGL 2.

/// WGSL vertex + fragment shader for Pass 1: instanced quads, borders, rounded pills,
/// and analytic anti-aliased single/double/curly/dotted/dashed underlines.
pub const QUAD_WGSL: &str = r#"
struct ViewportUniform {
    // xy = logical viewport size (width, height), z = device pixel ratio (scale),
    // w = 1.0 when target format is sRGB (linearize shader output), 0.0 for unorm.
    viewport: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_view: ViewportUniform;

struct QuadIn {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) kind: u32,
    @location(3) params: vec3<f32>,
};

struct QuadOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local_px: vec2<f32>,
    @location(2) size_px: vec2<f32>,
    @location(3) @interpolate(flat) kind: u32,
    @location(4) @interpolate(flat) params: vec3<f32>,
};

fn unit_quad(vertex_idx: u32) -> vec2<f32> {
    switch vertex_idx {
        case 0u: { return vec2<f32>(0.0, 0.0); }
        case 1u: { return vec2<f32>(1.0, 0.0); }
        case 2u: { return vec2<f32>(0.0, 1.0); }
        case 3u: { return vec2<f32>(0.0, 1.0); }
        case 4u: { return vec2<f32>(1.0, 0.0); }
        default: { return vec2<f32>(1.0, 1.0); }
    }
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn maybe_linearize(rgb: vec3<f32>) -> vec3<f32> {
    if u_view.viewport.w > 0.5 {
        return vec3<f32>(
            srgb_channel_to_linear(rgb.x),
            srgb_channel_to_linear(rgb.y),
            srgb_channel_to_linear(rgb.z),
        );
    }
    return rgb;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_idx: u32, inst: QuadIn) -> QuadOut {
    let uv = unit_quad(vertex_idx);
    let pos = inst.rect.xy + uv * inst.rect.zw;
    let inv_size = vec2<f32>(1.0 / max(u_view.viewport.x, 1.0), 1.0 / max(u_view.viewport.y, 1.0));
    let ndc = vec2<f32>(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0,
    );

    var out: QuadOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.color = inst.color;
    out.local_px = uv * inst.rect.zw;
    out.size_px = inst.rect.zw;
    out.kind = inst.kind;
    out.params = inst.params;
    return out;
}

fn rounded_box_sdf(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(radius, radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - radius;
}

@fragment
fn fs_main(in: QuadOut) -> @location(0) vec4<f32> {
    let scale = max(u_view.viewport.z, 1.0);
    let aa = 0.65 / scale;
    let p = in.local_px;
    let sz = in.size_px;
    var cov = 1.0;

    switch in.kind {
        // 0: SolidRect
        case 0u: {
            cov = 1.0;
        }
        // 1: HollowBorder (crisp 1-2px cursor outline)
        case 1u: {
            let t = max(in.params.x, 1.0);
            let d_edge = min(min(p.x, sz.x - p.x), min(p.y, sz.y - p.y));
            cov = 1.0 - smoothstep(t - aa, t + aa, d_edge);
        }
        // 2: SingleUnderline
        case 2u: {
            let t = max(in.params.x, min(sz.y, 1.25));
            let cy = sz.y * 0.5;
            let dist = abs(p.y - cy);
            cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
        }
        // 3: DoubleUnderline
        case 3u: {
            let t = max(in.params.x, 1.0);
            let y1 = min(t * 0.5 + 0.15, sz.y * 0.25);
            let y2 = max(sz.y - t * 0.5 - 0.15, sz.y * 0.75);
            let d1 = abs(p.y - y1);
            let d2 = abs(p.y - y2);
            let dist = min(d1, d2);
            cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
        }
        // 4: CurlyUnderline (analytic anti-aliased sine wave)
        case 4u: {
            let t = max(in.params.x, 1.15);
            let wavelength = max(in.params.y, 6.0);
            let amp = max((sz.y - t) * 0.45, 0.75);
            let freq = 6.28318530718 / wavelength;
            let phase = p.x * freq;
            let wave_y = sz.y * 0.5 + sin(phase) * amp;
            let slope = cos(phase) * amp * freq;
            let dist = abs(p.y - wave_y) / sqrt(1.0 + slope * slope);
            cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
        }
        // 5: DottedUnderline
        case 5u: {
            let t = max(in.params.x, 1.4);
            let period = max(in.params.y, 3.0);
            let cell_x = (p.x - floor(p.x / period) * period) - period * 0.5;
            let cell_y = p.y - sz.y * 0.5;
            let dist = length(vec2<f32>(cell_x, cell_y));
            let r = min(t * 0.55, period * 0.35);
            cov = 1.0 - smoothstep(r - aa, r + aa, dist);
        }
        // 6: DashedUnderline
        case 6u: {
            let t = max(in.params.x, 1.25);
            let period = max(in.params.y, 6.0);
            let duty = select(0.58, clamp(in.params.z, 0.15, 0.9), in.params.z > 0.0);
            let dash_len = period * duty;
            let cell_x = p.x - floor(p.x / period) * period;
            let dx = max(0.0, cell_x - dash_len);
            let dy = abs(p.y - sz.y * 0.5);
            let cov_x = 1.0 - smoothstep(0.0, aa, dx);
            let cov_y = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dy);
            cov = cov_x * cov_y;
        }
        // 7: RoundedPill (scrollbar thumb / badges)
        case 7u: {
            let half_sz = sz * 0.5;
            let max_r = min(half_sz.x, half_sz.y);
            let r = select(max_r, min(in.params.x, max_r), in.params.x > 0.0);
            let sdf = rounded_box_sdf(p - half_sz, half_sz, r);
            cov = 1.0 - smoothstep(-aa, aa, sdf);
        }
        default: {
            cov = 1.0;
        }
    }

    let alpha = in.color.a * cov;
    if alpha <= 0.001 {
        discard;
    }
    return vec4<f32>(maybe_linearize(in.color.rgb), alpha);
}
"#;

/// WGSL vertex + fragment shader for Pass 2: dual-channel instanced glyphs.
///
/// - When `(flags & 1u) == 0u`: samples `t_atlas` (`R8Unorm` alpha mask) and tints with `color`.
/// - When `(flags & 1u) != 0u`: samples `t_color_atlas` (`Rgba8Unorm` Color Emoji) directly
///   without tinting (preserving true full-color emoji like 🎨🚀🔥).
pub const GLYPH_WGSL: &str = r#"
struct ViewportUniform {
    viewport: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_view: ViewportUniform;

@group(0) @binding(1)
var t_atlas: texture_2d<f32>;

@group(0) @binding(2)
var s_atlas: sampler;

@group(0) @binding(3)
var t_color_atlas: texture_2d<f32>;

struct GlyphIn {
    @location(0) rect: vec4<f32>,
    @location(1) uv_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) flags: u32,
};

struct GlyphOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) flags: u32,
};

fn unit_quad(vertex_idx: u32) -> vec2<f32> {
    switch vertex_idx {
        case 0u: { return vec2<f32>(0.0, 0.0); }
        case 1u: { return vec2<f32>(1.0, 0.0); }
        case 2u: { return vec2<f32>(0.0, 1.0); }
        case 3u: { return vec2<f32>(0.0, 1.0); }
        case 4u: { return vec2<f32>(1.0, 0.0); }
        default: { return vec2<f32>(1.0, 1.0); }
    }
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn maybe_linearize(rgb: vec3<f32>) -> vec3<f32> {
    if u_view.viewport.w > 0.5 {
        return vec3<f32>(
            srgb_channel_to_linear(rgb.x),
            srgb_channel_to_linear(rgb.y),
            srgb_channel_to_linear(rgb.z),
        );
    }
    return rgb;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_idx: u32, inst: GlyphIn) -> GlyphOut {
    let unit = unit_quad(vertex_idx);
    let pos = inst.rect.xy + unit * inst.rect.zw;
    let inv_size = vec2<f32>(1.0 / max(u_view.viewport.x, 1.0), 1.0 / max(u_view.viewport.y, 1.0));
    let ndc = vec2<f32>(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0,
    );

    var out: GlyphOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, unit);
    out.color = inst.color;
    out.flags = inst.flags;
    return out;
}

@fragment
fn fs_main(in: GlyphOut) -> @location(0) vec4<f32> {
    if (in.flags & 1u) != 0u {
        let sample_rgba = textureSample(t_color_atlas, s_atlas, in.uv);
        let alpha = sample_rgba.a * in.color.a;
        if alpha <= 0.001 {
            discard;
        }
        return vec4<f32>(maybe_linearize(sample_rgba.rgb), alpha);
    }

    let mask = textureSample(t_atlas, s_atlas, in.uv).r;
    let alpha = in.color.a * mask;
    if alpha <= 0.001 {
        discard;
    }
    return vec4<f32>(maybe_linearize(in.color.rgb), alpha);
}
"#;

/// WGSL vertex + fragment shader for Pass 3: Kitty Graphics inline RGBA textures across 3 Z-layers.
pub const IMAGE_WGSL: &str = r#"
struct ViewportUniform {
    viewport: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_view: ViewportUniform;

@group(0) @binding(1)
var t_image: texture_2d<f32>;

@group(0) @binding(2)
var s_image: sampler;

struct ImageIn {
    @location(0) rect: vec4<f32>,
    @location(1) uv_rect: vec4<f32>,
};

struct ImageOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

fn unit_quad(vertex_idx: u32) -> vec2<f32> {
    switch vertex_idx {
        case 0u: { return vec2<f32>(0.0, 0.0); }
        case 1u: { return vec2<f32>(1.0, 0.0); }
        case 2u: { return vec2<f32>(0.0, 1.0); }
        case 3u: { return vec2<f32>(0.0, 1.0); }
        case 4u: { return vec2<f32>(1.0, 0.0); }
        default: { return vec2<f32>(1.0, 1.0); }
    }
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn maybe_linearize(rgb: vec3<f32>) -> vec3<f32> {
    if u_view.viewport.w > 0.5 {
        return vec3<f32>(
            srgb_channel_to_linear(rgb.x),
            srgb_channel_to_linear(rgb.y),
            srgb_channel_to_linear(rgb.z),
        );
    }
    return rgb;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_idx: u32, inst: ImageIn) -> ImageOut {
    let unit = unit_quad(vertex_idx);
    let pos = inst.rect.xy + unit * inst.rect.zw;
    let inv_size = vec2<f32>(1.0 / max(u_view.viewport.x, 1.0), 1.0 / max(u_view.viewport.y, 1.0));
    let ndc = vec2<f32>(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0,
    );

    var out: ImageOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, unit);
    return out;
}

@fragment
fn fs_main(in: ImageOut) -> @location(0) vec4<f32> {
    let tex = textureSample(t_image, s_image, in.uv);
    if tex.a <= 0.001 {
        discard;
    }
    return vec4<f32>(maybe_linearize(tex.rgb), tex.a);
}
"#;

/// Built-in WGSL post-process shader preset: subtle CRT scanlines, phosphor warmth, and vignette.
///
/// Pass directly to [`WgpuTerminalRenderer::set_post_process_wgsl`](super::wgpu_renderer::WgpuTerminalRenderer::set_post_process_wgsl)
/// or `<GhosttyTerminal postProcessShader={...} />`.
pub const POST_PROCESS_CRT_WGSL: &str = r#"
fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32> {
    let luma = dot(color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let light_mix = smoothstep(0.45, 0.85, luma);
    let damp = mix(1.0, 0.22, light_mix);
    let scan = 1.0 - (0.08 * damp) * (0.5 - 0.5 * sin(uv.y * 960.0 + time * 1.5));
    let centered = uv * 2.0 - vec2<f32>(1.0, 1.0);
    let vig = clamp(1.0 - dot(centered, centered) * (0.14 * damp), 1.0 - 0.28 * damp, 1.0);
    let tint = mix(vec3<f32>(1.02, 1.0, 0.97), vec3<f32>(1.0, 0.996, 0.99), light_mix);
    let rgb = clamp(color.rgb * scan * vig * tint, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb, color.a);
}
"#;

/// Wrap a user WGSL snippet defining `fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32>`
/// into a complete fullscreen-triangle WGSL shader module.
pub fn build_post_process_wgsl(user_fn_wgsl: &str) -> String {
    format!(
        r#"
struct PostUniform {{
    // xy = physical target size, z = elapsed seconds, w = 1.0 if target is sRGB
    params: vec4<f32>,
}};

@group(0) @binding(0)
var<uniform> u_post: PostUniform;

@group(0) @binding(1)
var t_scene: texture_2d<f32>;

@group(0) @binding(2)
var s_scene: sampler;

struct PostOut {{
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}};

fn pp_srgb_to_linear(c: f32) -> f32 {{
    let clamped = clamp(c, 0.0, 1.0);
    if clamped <= 0.04045 {{
        return clamped / 12.92;
    }}
    return pow((clamped + 0.055) / 1.055, 2.4);
}}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> PostOut {{
    var pos = vec2<f32>(-1.0, -1.0);
    var uv = vec2<f32>(0.0, 1.0);
    if vid == 1u {{
        pos = vec2<f32>(3.0, -1.0);
        uv = vec2<f32>(2.0, 1.0);
    }} else if vid == 2u {{
        pos = vec2<f32>(-1.0, 3.0);
        uv = vec2<f32>(0.0, -1.0);
    }}
    var out: PostOut;
    out.clip_pos = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    return out;
}}

{user_fn_wgsl}

@fragment
fn fs_main(in: PostOut) -> @location(0) vec4<f32> {{
    // t_scene is Rgba8Unorm storing perceptual sRGB directly for crisp sRGB glyph blending.
    let sampled = textureSample(t_scene, s_scene, in.uv);
    let processed = post_process(in.uv, sampled, u_post.params.z);
    if u_post.params.w > 0.5 {{
        return vec4<f32>(
            pp_srgb_to_linear(processed.r),
            pp_srgb_to_linear(processed.g),
            pp_srgb_to_linear(processed.b),
            processed.a,
        );
    }}
    return processed;
}}
"#
    )
}

/// GLSL ES 3.00 vertex shader for Pass 1 (instanced quads) — HarmonyOS OpenGL ES 3.0 & WebGL 2.
pub const QUAD_VERT_GLES3: &str = r#"#version 300 es
precision highp float;
precision highp int;

uniform vec4 u_viewport; // xy = logical size, z = scale, w = reserved

layout(location = 0) in vec4 a_rect;
layout(location = 1) in vec4 a_color;
layout(location = 2) in uint a_kind;
layout(location = 3) in vec3 a_params;

out vec4 v_color;
out vec2 v_local_px;
out vec2 v_size_px;
flat out uint v_kind;
flat out vec3 v_params;

vec2 unit_quad(int idx) {
    if (idx == 0) return vec2(0.0, 0.0);
    if (idx == 1) return vec2(1.0, 0.0);
    if (idx == 2) return vec2(0.0, 1.0);
    if (idx == 3) return vec2(0.0, 1.0);
    if (idx == 4) return vec2(1.0, 0.0);
    return vec2(1.0, 1.0);
}

void main() {
    vec2 uv = unit_quad(gl_VertexID);
    vec2 pos = a_rect.xy + uv * a_rect.zw;
    vec2 inv_size = vec2(1.0 / max(u_viewport.x, 1.0), 1.0 / max(u_viewport.y, 1.0));
    vec2 ndc = vec2(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_color = a_color;
    v_local_px = uv * a_rect.zw;
    v_size_px = a_rect.zw;
    v_kind = a_kind;
    v_params = a_params;
}
"#;

/// GLSL ES 3.00 fragment shader for Pass 1 (instanced quads) — HarmonyOS OpenGL ES 3.0 & WebGL 2.
pub const QUAD_FRAG_GLES3: &str = r#"#version 300 es
precision highp float;
precision highp int;

uniform vec4 u_viewport;

in vec4 v_color;
in vec2 v_local_px;
in vec2 v_size_px;
flat in uint v_kind;
flat in vec3 v_params;

out vec4 frag_color;

float rounded_box_sdf(vec2 p, vec2 half_size, float radius) {
    vec2 q = abs(p) - half_size + vec2(radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - radius;
}

void main() {
    float scale = max(u_viewport.z, 1.0);
    float aa = 0.65 / scale;
    vec2 p = v_local_px;
    vec2 sz = v_size_px;
    float cov = 1.0;

    if (v_kind == 1u) {
        // HollowBorder
        float t = max(v_params.x, 1.0);
        float d_edge = min(min(p.x, sz.x - p.x), min(p.y, sz.y - p.y));
        cov = 1.0 - smoothstep(t - aa, t + aa, d_edge);
    } else if (v_kind == 2u) {
        // SingleUnderline
        float t = max(v_params.x, min(sz.y, 1.25));
        float dist = abs(p.y - sz.y * 0.5);
        cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
    } else if (v_kind == 3u) {
        // DoubleUnderline
        float t = max(v_params.x, 1.0);
        float y1 = min(t * 0.5 + 0.15, sz.y * 0.25);
        float y2 = max(sz.y - t * 0.5 - 0.15, sz.y * 0.75);
        float dist = min(abs(p.y - y1), abs(p.y - y2));
        cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
    } else if (v_kind == 4u) {
        // CurlyUnderline (analytic anti-aliased sine wave)
        float t = max(v_params.x, 1.15);
        float wavelength = max(v_params.y, 6.0);
        float amp = max((sz.y - t) * 0.45, 0.75);
        float freq = 6.28318530718 / wavelength;
        float phase = p.x * freq;
        float wave_y = sz.y * 0.5 + sin(phase) * amp;
        float slope = cos(phase) * amp * freq;
        float dist = abs(p.y - wave_y) / sqrt(1.0 + slope * slope);
        cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
    } else if (v_kind == 5u) {
        // DottedUnderline
        float t = max(v_params.x, 1.4);
        float period = max(v_params.y, 3.0);
        float cell_x = mod(p.x, period) - period * 0.5;
        float cell_y = p.y - sz.y * 0.5;
        float dist = length(vec2(cell_x, cell_y));
        float r = min(t * 0.55, period * 0.35);
        cov = 1.0 - smoothstep(r - aa, r + aa, dist);
    } else if (v_kind == 6u) {
        // DashedUnderline
        float t = max(v_params.x, 1.25);
        float period = max(v_params.y, 6.0);
        float duty = (v_params.z > 0.0) ? clamp(v_params.z, 0.15, 0.9) : 0.58;
        float dash_len = period * duty;
        float cell_x = mod(p.x, period);
        float dx = max(0.0, cell_x - dash_len);
        float dy = abs(p.y - sz.y * 0.5);
        float cov_x = 1.0 - smoothstep(0.0, aa, dx);
        float cov_y = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dy);
        cov = cov_x * cov_y;
    } else if (v_kind == 7u) {
        // RoundedPill
        vec2 half_sz = sz * 0.5;
        float max_r = min(half_sz.x, half_sz.y);
        float r = (v_params.x > 0.0) ? min(v_params.x, max_r) : max_r;
        float sdf = rounded_box_sdf(p - half_sz, half_sz, r);
        cov = 1.0 - smoothstep(-aa, aa, sdf);
    }

    float alpha = v_color.a * cov;
    if (alpha <= 0.001) discard;
    frag_color = vec4(v_color.rgb, alpha);
}
"#;

/// GLSL ES 3.00 vertex shader for Pass 2 (instanced glyph atlas quads, supporting Color Emoji).
pub const GLYPH_VERT_GLES3: &str = r#"#version 300 es
precision highp float;

uniform vec4 u_viewport;

layout(location = 0) in vec4 a_rect;
layout(location = 1) in vec4 a_uv_rect;
layout(location = 2) in vec4 a_color;
layout(location = 3) in float a_is_color;

out vec2 v_uv;
out vec4 v_color;
flat out float v_is_color;

vec2 unit_quad(int idx) {
    if (idx == 0) return vec2(0.0, 0.0);
    if (idx == 1) return vec2(1.0, 0.0);
    if (idx == 2) return vec2(0.0, 1.0);
    if (idx == 3) return vec2(0.0, 1.0);
    if (idx == 4) return vec2(1.0, 0.0);
    return vec2(1.0, 1.0);
}

void main() {
    vec2 unit = unit_quad(gl_VertexID);
    vec2 pos = a_rect.xy + unit * a_rect.zw;
    vec2 inv_size = vec2(1.0 / max(u_viewport.x, 1.0), 1.0 / max(u_viewport.y, 1.0));
    vec2 ndc = vec2(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_uv = mix(a_uv_rect.xy, a_uv_rect.zw, unit);
    v_color = a_color;
    v_is_color = a_is_color;
}
"#;

/// GLSL ES 3.00 fragment shader for Pass 2 (alpha-tinted glyphs + untinted RGBA Color Emoji).
pub const GLYPH_FRAG_GLES3: &str = r#"#version 300 es
precision highp float;

uniform sampler2D u_atlas;

in vec2 v_uv;
in vec4 v_color;
flat in float v_is_color;

out vec4 frag_color;

void main() {
    vec4 tex = texture(u_atlas, v_uv);
    float alpha = v_color.a * tex.a;
    if (alpha <= 0.001) discard;
    vec3 rgb = (v_is_color > 0.5) ? tex.rgb : v_color.rgb;
    frag_color = vec4(rgb, alpha);
}
"#;

/// GLSL ES 3.00 vertex shader for Pass 3 (Kitty Graphics inline images).
pub const IMAGE_VERT_GLES3: &str = r#"#version 300 es
precision highp float;

uniform vec4 u_viewport;

layout(location = 0) in vec4 a_rect;
layout(location = 1) in vec4 a_uv_rect;

out vec2 v_uv;

vec2 unit_quad(int idx) {
    if (idx == 0) return vec2(0.0, 0.0);
    if (idx == 1) return vec2(1.0, 0.0);
    if (idx == 2) return vec2(0.0, 1.0);
    if (idx == 3) return vec2(0.0, 1.0);
    if (idx == 4) return vec2(1.0, 0.0);
    return vec2(1.0, 1.0);
}

void main() {
    vec2 unit = unit_quad(gl_VertexID);
    vec2 pos = a_rect.xy + unit * a_rect.zw;
    vec2 inv_size = vec2(1.0 / max(u_viewport.x, 1.0), 1.0 / max(u_viewport.y, 1.0));
    vec2 ndc = vec2(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_uv = mix(a_uv_rect.xy, a_uv_rect.zw, unit);
}
"#;

/// GLSL ES 3.00 fragment shader for Pass 3 (Kitty Graphics inline RGBA textures).
pub const IMAGE_FRAG_GLES3: &str = r#"#version 300 es
precision highp float;

uniform sampler2D u_image;

in vec2 v_uv;

out vec4 frag_color;

void main() {
    vec4 tex = texture(u_image, v_uv);
    if (tex.a <= 0.001) discard;
    frag_color = tex;
}
"#;
