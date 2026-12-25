// One-shot HDR (linear scRGB, 1.0 = 80 nits) -> SDR sRGB tone map.
// Mirrors `iris_core::color::ToneMapSettings`: knee/shoulder in linear light,
// then toe + contrast in the encoded domain. `target_srgb` selects whether the
// fragment returns linear values (Bgra8UnormSrgb hardware encodes them) or the
// encoded values themselves (Rgba8Unorm target used by the preview panel).

struct ToneUniform {
    scale: f32,        // 80 / paper_white_nits * exposure
    source_scale: f32, // captured unit -> scRGB (Windows 1.0, macOS EDR 1.25)
    peak_ratio: f32,   // peak_nits / paper_white_nits
    knee: f32,       // 0.3 ..= 1.0 (1.0 disables the shoulder)
    shoulder: f32,   // 0.05 ..= 2.0 softness
    toe: f32,        // -0.5 ..= 1.0, encoded-domain shadow gamma
    contrast: f32,   // -1.0 ..= 1.0, encoded-domain S-curve
    target_srgb: u32,
    _pad: u32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var<uniform> tone: ToneUniform;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

fn oetf(c: f32) -> f32 {
    let x = max(c, 0.0);
    return select(1.055 * pow(x, 1.0 / 2.4) - 0.055, 12.92 * x, x <= 0.0031308);
}

fn eotf(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    return select(pow((x + 0.055) / 1.055, 2.4), x / 12.92, x <= 0.04045);
}

fn shoulder(n: vec3<f32>, knee: f32, peak_ratio: f32, softness: f32) -> vec3<f32> {
    let m = max(n.r, max(n.g, n.b));
    if (m <= knee || knee >= 1.0) {
        return clamp(n, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let tau = max(peak_ratio - knee, 0.0) * softness;
    var mapped = 1.0;
    if (tau > 1e-6) {
        mapped = knee + (1.0 - knee) * (1.0 - exp(-(m - knee) / tau));
    }
    return clamp(n * (mapped / m), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn toe_curve(e: f32, toe: f32) -> f32 {
    if (toe == 0.0 || e >= 0.25) {
        return e;
    }
    let gamma = pow(2.0, 2.0 * toe);
    let t = clamp(e / 0.25, 0.0, 1.0);
    return 0.25 * pow(t, gamma);
}

fn contrast_curve(e: f32, contrast: f32) -> f32 {
    if (contrast == 0.0) {
        return e;
    }
    let t = clamp(e, 0.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    return clamp(e + contrast * (s - e), 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src_tex, vec2<i32>(i32(pos.x), i32(pos.y)), 0);
    let n = max(c.rgb, vec3<f32>(0.0)) * tone.source_scale * tone.scale;
    let m = shoulder(n, tone.knee, tone.peak_ratio, tone.shoulder);
    var out: vec3<f32>;
    out.r = contrast_curve(toe_curve(oetf(m.r), tone.toe), tone.contrast);
    out.g = contrast_curve(toe_curve(oetf(m.g), tone.toe), tone.contrast);
    out.b = contrast_curve(toe_curve(oetf(m.b), tone.toe), tone.contrast);
    let srgb = tone.target_srgb == 1u;
    return vec4<f32>(
        select(out.r, eotf(out.r), srgb),
        select(out.g, eotf(out.g), srgb),
        select(out.b, eotf(out.b), srgb),
        1.0,
    );
}
