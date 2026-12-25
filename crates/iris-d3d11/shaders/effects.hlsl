// Mosaic / blur effects. Port of crates/iris-ui/src/effects.wgsl.
// Source textures use sRGB views, so all math runs in linear light.

cbuffer Fx : register(b0) {
    float4 f0; // xy: source offset (px), zw: textured limit (px)
    float4 f1; // x: radius, y: block, z: mode (0 horizontal, 1 vertical)
};

Texture2D<float4> src : register(t0);

struct VsOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

float3 load_linear(int2 p) {
    return src.Load(int3(clamp(p, int2(0, 0), int2(f0.zw) - 1), 0)).rgb;
}

float4 blur_ps(VsOut input) : SV_TARGET {
    int2 p = int2(input.pos.xy + f0.xy);
    int r = int(f1.x);
    float3 sum = 0.0.xxx;
    int count = 0;
    for (int i = -r; i <= r; ++i) {
        int2 q = p;
        if (f1.z < 0.5) {
            q.x += i;
        } else {
            q.y += i;
        }
        sum += load_linear(q);
        ++count;
    }
    return float4(sum / max(count, 1), 1.0);
}

float4 mosaic_down_ps(VsOut input) : SV_TARGET {
    int bs = int(f1.y);
    int2 base = int2(input.pos.xy) * bs;
    float3 sum = 0.0.xxx;
    int count = 0;
    for (int y = 0; y < bs; ++y) {
        for (int x = 0; x < bs; ++x) {
            int2 p = base + int2(x, y);
            if (all(p < int2(f0.zw))) {
                sum += load_linear(p);
                ++count;
            }
        }
    }
    return float4(sum / max(count, 1), 1.0);
}

float4 mosaic_up_ps(VsOut input) : SV_TARGET {
    int2 block = int2(input.pos.xy / f1.y);
    return float4(load_linear(block), 1.0);
}
