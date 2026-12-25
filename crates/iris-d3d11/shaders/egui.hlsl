// Minimal D3D11 backend for egui's tessellated meshes. Mirrors the gamma
// framebuffer path of egui-wgpu's shader (premultiplied sRGBA output).

cbuffer Locals : register(b0) {
    float4 locals; // xy: screen size (points), z: dithering, w: alpha-only texture
};

Texture2D<float4> tex : register(t0);
SamplerState samp : register(s0);

struct VOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
    float4 color : COLOR0;
};

VOut vs(float2 position : POSITION, float2 uv : TEXCOORD0, uint color : COLOR0) {
    VOut o;
    o.pos = float4(2.0 * position.x / locals.x - 1.0,
                   1.0 - 2.0 * position.y / locals.y, 0.0, 1.0);
    o.uv = uv;
    o.color = float4(float(color & 255u), float((color >> 8u) & 255u),
                     float((color >> 16u) & 255u), float((color >> 24u) & 255u)) / 255.0;
    return o;
}

float4 ps(VOut input) : SV_TARGET {
    float4 sampled = tex.Sample(samp, input.uv);
    if (locals.w >= 0.5) {
        sampled = float4(sampled.r, sampled.r, sampled.r, sampled.r);
    }
    float4 c = input.color * sampled;
    if (locals.z >= 0.5) {
        float f = frac(52.9829189 * frac(0.06711056 * input.pos.x + 0.00583715 * input.pos.y));
        c.rgb += ((f - 0.5) * 0.95) / 255.0;
    }
    return c;
}
