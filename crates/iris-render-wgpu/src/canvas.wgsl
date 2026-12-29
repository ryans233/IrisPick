// SDR canvas: the frozen frame is already 8-bit sRGB (tone-mapped at upload),
// so every pass here just moves linear light around and lets the sRGB target
// formats do the encoding.

struct CanvasUniform {
    screen_size: vec2<f32>,
    selection_min: vec2<f32>,
    selection_max: vec2<f32>,
    dim_factor: f32,
    _pad: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var<uniform> uni: CanvasUniform;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) index: u32) -> VsOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let xy = corners[index];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>((xy.x + 1.0) * 0.5, (1.0 - xy.y) * 0.5);
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    var rgb = textureSample(src_tex, src_sampler, in.uv).rgb;

    let pix = in.uv * uni.screen_size;
    let inside = all(pix >= uni.selection_min) && all(pix < uni.selection_max);
    let dim = select(uni.dim_factor, 1.0, inside);
    rgb = clamp(rgb * dim, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb, 1.0);
}

// Pre-show cover preview: bilinear five-tap downsample of the composite so
// the downscaled image stays smooth instead of skipping scanlines.
@group(0) @binding(0) var preview_tex: texture_2d<f32>;
@group(0) @binding(1) var preview_sampler: sampler;

@fragment
fn preview_fs(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(preview_tex));
    let step = 1.0 / dims;
    let center = textureSample(preview_tex, preview_sampler, in.uv).rgb;
    let north = textureSample(preview_tex, preview_sampler, in.uv + vec2<f32>(0.0, -step.y)).rgb;
    let south = textureSample(preview_tex, preview_sampler, in.uv + vec2<f32>(0.0, step.y)).rgb;
    let east = textureSample(preview_tex, preview_sampler, in.uv + vec2<f32>(step.x, 0.0)).rgb;
    let west = textureSample(preview_tex, preview_sampler, in.uv + vec2<f32>(-step.x, 0.0)).rgb;
    return vec4<f32>(center * 0.4 + (north + south + east + west) * 0.15, 1.0);
}

@group(0) @binding(0) var egui_tex: texture_2d<f32>;
@group(0) @binding(1) var egui_sampler: sampler;

@vertex
fn comp_vs(@builtin(vertex_index) index: u32) -> VsOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let xy = corners[index];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>((xy.x + 1.0) * 0.5, (1.0 - xy.y) * 0.5);
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@fragment
fn comp_fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(egui_tex, egui_sampler, in.uv);
    // egui writes sRGB-encoded premultiplied values into a non-sRGB target.
    return vec4<f32>(srgb_to_linear(c.rgb), c.a);
}

struct MaskUniform {
    rect: vec4<f32>,
    color: vec4<f32>,
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var mask_tex: texture_2d<f32>;
@group(0) @binding(1) var mask_sampler: sampler;
@group(0) @binding(2) var<uniform> mask_uni: MaskUniform;

struct MaskOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn mask_vs(@builtin(vertex_index) index: u32) -> MaskOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = corners[index];
    let px = mask_uni.rect.xy + c * mask_uni.rect.zw;
    var out: MaskOut;
    let ndc_x = px.x / mask_uni.screen.x * 2.0 - 1.0;
    let ndc_y = 1.0 - px.y / mask_uni.screen.y * 2.0;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = c;
    return out;
}

@fragment
fn mask_fs(in: MaskOut) -> @location(0) vec4<f32> {
    let alpha = textureSample(mask_tex, mask_sampler, in.uv).r * mask_uni.color.a;
    return vec4<f32>(mask_uni.color.rgb * alpha, alpha);
}

// Masked blit: copy `src` into the composite through a coverage mask.
// Used by the eraser (src = base frame) and by brush-shaped mosaic/blur
// (src = the effect scratch texture).
struct BlitUniform {
    rect: vec4<f32>,      // destination rect in px
    src_offset: vec2<f32>,
    mask_size: vec2<f32>,
    opacity: f32,
    _pad: f32,
    screen: vec2<f32>,
};

@group(0) @binding(0) var blit_src: texture_2d<f32>;
@group(0) @binding(1) var blit_mask: texture_2d<f32>;
@group(0) @binding(2) var<uniform> blit_uni: BlitUniform;

struct BlitOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn blit_vs(@builtin(vertex_index) index: u32) -> BlitOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = corners[index];
    let px = blit_uni.rect.xy + c * blit_uni.rect.zw;
    var out: BlitOut;
    out.pos = vec4<f32>(
        px.x / blit_uni.screen.x * 2.0 - 1.0,
        1.0 - px.y / blit_uni.screen.y * 2.0,
        0.0,
        1.0,
    );
    out.uv = c;
    return out;
}

@fragment
fn blit_fs(in: BlitOut) -> @location(0) vec4<f32> {
    let dst = vec2<i32>(in.pos.xy);
    let sp = vec2<i32>(vec2<f32>(dst) + blit_uni.src_offset);
    let s = textureLoad(blit_src, sp, 0);
    let mp = vec2<i32>(in.uv * blit_uni.mask_size);
    let m = textureLoad(
        blit_mask,
        clamp(mp, vec2<i32>(0, 0), vec2<i32>(blit_uni.mask_size) - vec2<i32>(1, 1)),
        0,
    ).r;
    let a = m * blit_uni.opacity;
    return vec4<f32>(s.rgb * a, a);
}
