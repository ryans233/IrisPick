// Masked blit: `src` replaces the composite through a coverage mask.
// Used by the eraser (src = base frame) and brush mosaic/blur (src = scratch).
// Colour textures use sRGB views; the target encodes on write.

cbuffer Blit : register(b0) {
    float4 rect;       // xy: destination origin (px), zw: size (px)
    float4 color;      // a: opacity
    float4 screen;     // xy: screen size (px)
    float4 src_offset; // xy: source offset (px)
    float4 mask_size;  // xy: coverage texture size (px)
};

Texture2D<float4> src_tex : register(t0);
Texture2D<float4> mask_tex : register(t1);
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
    float2 sp = input.pos.xy + src_offset.xy;
    float4 s = src_tex.Load(int3((int2)sp, 0));
    float2 mp = input.uv * mask_size.xy;
    int2 max_mp = int2(mask_size.xy) - 1;
    float m = mask_tex.Load(int3(clamp((int2)mp, int2(0, 0), max_mp), 0)).r;
    float a = m * color.a;
    return float4(s.rgb * a, a);
}
