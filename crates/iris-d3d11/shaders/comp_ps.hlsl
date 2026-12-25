// Final present: linear-light premultiplied blend of the 8-bit canvas and the
// egui target, encoded back to the UNORM swapchain.

Texture2D<float4> canvas : register(t0);
Texture2D<float4> ui : register(t1);
SamplerState samp : register(s0);

struct VsOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

float3 srgb_to_linear(float3 c) {
    float3 lo = c / 12.92;
    float3 hi = pow((c + 0.055.xxx) / 1.055.xxx, 2.4.xxx);
    return (c <= 0.04045.xxx) ? lo : hi;
}

float3 linear_to_srgb(float3 c) {
    float3 v = clamp(c, 0.0.xxx, 1.0.xxx);
    float3 lo = v * 12.92;
    float3 hi = 1.055.xxx * pow(v, (1.0 / 2.4).xxx) - 0.055.xxx;
    return (v <= 0.0031308.xxx) ? lo : hi;
}

float4 main(VsOut input) : SV_TARGET {
    // Canvas samples through an sRGB view and is already linear.
    float3 base = canvas.Sample(samp, input.uv).rgb;
    float4 overlay = ui.Sample(samp, input.uv);
    float3 premul = srgb_to_linear(overlay.rgb);
    float a = overlay.a;
    return float4(linear_to_srgb(premul + base * (1.0 - a)), 1.0);
}
