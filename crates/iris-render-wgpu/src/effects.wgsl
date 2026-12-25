struct FxUniform {
    src_offset: vec2<f32>,
    dest_size: vec2<f32>,
    limit: vec2<f32>,
    radius: f32,
    block: f32,
    mode: u32,
    _pad: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var<uniform> fx: FxUniform;

@vertex
fn fx_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

/// One separable box-blur pass. `mode`: 0 = horizontal, 1 = vertical.
@fragment
fn fx_blur(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    var p = pos.xy + fx.src_offset;
    let r = i32(fx.radius);
    var sum = vec4<f32>(0.0);
    var count = 0.0;
    for (var i = -r; i <= r; i = i + 1) {
        var q = p;
        if (fx.mode == 0u) {
            q.x = q.x + f32(i);
        } else {
            q.y = q.y + f32(i);
        }
        q = clamp(q, vec2<f32>(0.0), fx.limit);
        sum += textureLoad(src_tex, vec2<i32>(q), 0);
        count += 1.0;
    }
    return vec4<f32>(sum.rgb / max(count, 1.0), 1.0);
}

/// One fragment per LUT block: mean of the block, clipped to the frame.
@fragment
fn mosaic_down(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let base = vec2<i32>(pos.xy) * i32(fx.block);
    let bs = i32(fx.block);
    let frame = vec2<i32>(fx.limit);
    var sum = vec3<f32>(0.0);
    var count = 0.0;
    for (var y = 0; y < bs; y = y + 1) {
        for (var x = 0; x < bs; x = x + 1) {
            let p = base + vec2<i32>(x, y);
            if (p.x < frame.x && p.y < frame.y) {
                sum += textureLoad(src_tex, p, 0).rgb;
                count += 1.0;
            }
        }
    }
    return vec4<f32>(sum / max(count, 1.0), 1.0);
}

/// Nearest upsample from the block LUT.
@fragment
fn mosaic_up(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let block = vec2<i32>(pos.xy / fx.block);
    let c = textureLoad(src_tex, block, 0);
    return vec4<f32>(c.rgb, 1.0);
}
