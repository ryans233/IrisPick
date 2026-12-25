// Annotation mask overlay: one quad per mask, sampling the CPU-rasterized
// coverage texture and tinting it with the annotation colour.

cbuffer Mask : register(b0) {
    float4 rect;   // xy: origin (px), zw: size (px)
    float4 color;  // linear sRGB + alpha
    float4 screen; // xy: screen size (px)
};

Texture2D<float4> mask_tex : register(t0);
SamplerState samp : register(s0);

struct VOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

VOut vs(uint id : SV_VertexID) {
    static const float2 corners[6] = {
        float2(0, 0), float2(1, 0), float2(0, 1),
        float2(0, 1), float2(1, 0), float2(1, 1),
    };
    float2 c = corners[id];
    float2 px = rect.xy + c * rect.zw;
    VOut o;
    o.pos = float4(px.x / screen.x * 2.0 - 1.0,
                   1.0 - px.y / screen.y * 2.0, 0.0, 1.0);
    o.uv = c;
    return o;
}

float4 ps(VOut input) : SV_TARGET {
    float a = mask_tex.Sample(samp, input.uv).r * color.a;
    return float4(color.rgb * a, a);
}
