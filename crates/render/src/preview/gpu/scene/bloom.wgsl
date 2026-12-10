@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> output_size: vec4<f32>;

const BLUR_OFFSETS = array<f32, 12>(
    -22.666666 * 0.5, -18.75 * 0.5, -14.8 * 0.5, -10.854701 * 0.5,
    -6.9404764 * 0.5, -2.97959185 * 0.5, 0.97959185 * 0.5,
    2.4702382, 4.4273505, 6.4, 8.375, 10.333333,
);
const BLUR_WEIGHTS = array<f32, 12>(
    0.002720, 0.01454545, 0.04545455, 0.10636364, 0.15272728, 0.17818181,
    0.17818181, 0.15272728, 0.10636364, 0.04545455, 0.01454545, 0.002727273,
);

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let positions = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(positions[index], 0.0, 1.0);
}

@fragment
fn fs_copy(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureSampleLevel(source, source_sampler, position.xy / output_size.xy, 0.0);
}

// D3D9 puts the first fragment at integer coordinates for the shader passes.
fn d3d9_uv(position: vec2<f32>) -> vec2<f32> {
    return (position - vec2(0.5)) / output_size.xy;
}

fn weighted_sample(uv: vec2<f32>) -> vec3<f32> {
    let value = textureSampleLevel(source, source_sampler, uv, 0.0);
    return value.rgb * value.a;
}

@fragment
fn fs_extract(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = d3d9_uv(position.xy);
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let bloom = weighted_sample(uv + vec2(1.0, 1.0) * texel)
        + weighted_sample(uv + vec2(3.0, 1.0) * texel)
        + weighted_sample(uv + vec2(1.0, 3.0) * texel)
        + weighted_sample(uv + vec2(3.0, 3.0) * texel);
    return vec4(bloom * 0.25, 1.0);
}

fn blur(position: vec2<f32>, axis: vec2<f32>) -> vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = d3d9_uv(position) + 0.5 * texel;
    var bloom = vec3(0.0);
    for (var tap = 0u; tap < 12u; tap++) {
        let offset = BLUR_OFFSETS[tap] * axis * texel;
        bloom += textureSampleLevel(source, source_sampler, uv + offset, 0.0).rgb
            * BLUR_WEIGHTS[tap];
    }
    return vec4(bloom, 1.0);
}

@fragment
fn fs_horizontal(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return blur(position.xy, vec2(1.0, 0.0));
}

@fragment
fn fs_vertical(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return blur(position.xy, vec2(0.0, 1.0));
}
