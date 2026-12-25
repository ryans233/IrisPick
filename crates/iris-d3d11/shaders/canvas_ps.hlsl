// Selection dim. Base/composite textures use sRGB views, so sampling yields
// linear light; the sRGB render target encodes on write (mirrors
// Bgra8UnormSrgb in the wgpu backend).

cbuffer Canvas : register(b0) {
    float4 p0; // xy: screen size (px), z: dim factor, w: unused
    float4 p1; // xy: selection min, zw: selection max (px, exclusive)
};

Texture2D<float4> src : register(t0);
SamplerState samp : register(s0);

struct VsOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

float4 main(VsOut input) : SV_TARGET {
    float3 rgb = src.Sample(samp, input.uv).rgb;
    float2 pix = input.uv * p0.xy;
    bool inside = all(pix >= p1.xy) && all(pix < p1.zw);
    float dim = inside ? 1.0 : p0.z;
    return float4(rgb * dim, 1.0);
}
