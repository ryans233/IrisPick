@group(0) @binding(0) var plane: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> pq: array<f32, 1024>;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corners = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(corners[index], 0.0, 1.0);
}

@fragment
fn opaque_sdr(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return vec4f(textureLoad(plane, vec2i(pos.xy), 0).rgb, 1.0);
}

@fragment
fn pq_to_scrgb(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let code = vec3u(round(textureLoad(plane, vec2i(pos.xy), 0).rgb * 1023.0));
    let rgb = vec3f(pq[code.r], pq[code.g], pq[code.b]);
    // BT.2020 to BT.709 with D65 white. Preserve negative and extended values.
    let linear = vec3f(
        1.660491 * rgb.r - 0.587641 * rgb.g - 0.072850 * rgb.b,
        -0.124550 * rgb.r + 1.132900 * rgb.g - 0.008349 * rgb.b,
        -0.018151 * rgb.r - 0.100579 * rgb.g + 1.118730 * rgb.b,
    );
    // Some render targets truncate on FP16 store. Round the bounded scRGB
    // values to nearest-even first, including subnormals spaced 2^-24 apart.
    let sc = linear * (10000.0 / 80.0);
    let bits = bitcast<vec3u>(sc);
    let odd = (bits >> vec3u(13u)) & vec3u(1u);
    let rounded = bitcast<vec3f>((bits + vec3u(0xfffu) + odd) & vec3u(0xffffe000u));
    let tiny = round(sc * 0x1p24) * 0x1p-24;
    return vec4f(select(rounded, tiny, abs(sc) < vec3f(0x1p-14)), 1.0);
}
