// One-shot HDR (linear scRGB, 1.0 = 80 nits) -> SDR sRGB tone map.
// Port of crates/iris-ui/src/tonemap.wgsl; the SDR source path copies through.

cbuffer Tone : register(b0) {
    // x: 80 / paper_white_nits * exposure
    // y: captured unit -> scRGB
    // z: peak_nits / paper_white_nits
    // w: knee
    float4 p0;
    // x: shoulder softness, y: toe, z: contrast
    // w: bit 0 = HDR source, bit 1 = linear output (sRGB target)
    float4 p1;
};

Texture2D<float4> src : register(t0);
SamplerState samp : register(s0);

struct VsOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

float oetf(float c) {
    float x = max(c, 0.0);
    return (x <= 0.0031308) ? 12.92 * x : 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

float eotf(float c) {
    float x = clamp(c, 0.0, 1.0);
    return (x <= 0.04045) ? x / 12.92 : pow((x + 0.055) / 1.055, 2.4);
}

float3 shoulder(float3 n, float knee, float peak_ratio, float softness) {
    float m = max(n.r, max(n.g, n.b));
    if (m <= knee || knee >= 1.0) {
        return clamp(n, 0.0, 1.0.xxx);
    }
    float tau = max(peak_ratio - knee, 0.0) * softness;
    float mapped = 1.0;
    if (tau > 1e-6) {
        mapped = knee + (1.0 - knee) * (1.0 - exp(-(m - knee) / tau));
    }
    return clamp(n * (mapped / m), 0.0, 1.0.xxx);
}

float toe_curve(float e, float toe) {
    if (toe == 0.0 || e >= 0.25) {
        return e;
    }
    float gamma = pow(2.0, 2.0 * toe);
    float t = clamp(e / 0.25, 0.0, 1.0);
    return 0.25 * pow(t, gamma);
}

float contrast_curve(float e, float contrast) {
    if (contrast == 0.0) {
        return e;
    }
    float t = clamp(e, 0.0, 1.0);
    float s = t * t * (3.0 - 2.0 * t);
    return clamp(e + contrast * (s - e), 0.0, 1.0);
}

float4 main(VsOut input) : SV_TARGET {
    float4 c = src.Sample(samp, input.uv);
    bool hdr = (p1.w % 2.0) >= 1.0;
    bool linear_out = p1.w >= 2.0;
    if (!hdr) {
        return float4(c.rgb, 1.0);
    }
    float3 n = max(c.rgb, 0.0.xxx) * p0.y * p0.x;
    float3 m = shoulder(n, p0.w, p0.z, p1.x);
    float3 out_rgb = float3(
        contrast_curve(toe_curve(oetf(m.r), p1.y), p1.z),
        contrast_curve(toe_curve(oetf(m.g), p1.y), p1.z),
        contrast_curve(toe_curve(oetf(m.b), p1.y), p1.z));
    if (linear_out) {
        out_rgb = float3(eotf(out_rgb.r), eotf(out_rgb.g), eotf(out_rgb.b));
    }
    return float4(out_rgb, 1.0);
}
