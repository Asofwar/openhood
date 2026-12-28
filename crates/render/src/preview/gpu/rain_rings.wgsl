// The surface raindrops leave on the water: red is its height, green the speed
// of the height, both around a half. The normals have X in red, Z in green and
// the upward axis in blue, five times as steep, around a half.
struct Fall {
    // Where the drops of this frame land, then the seconds of one step.
    offset_seconds: vec4<f32>,
}

@group(0) @binding(0) var surface: texture_2d<f32>;
@group(0) @binding(1) var drops: texture_2d<f32>;
@group(0) @binding(2) var wrapping: sampler;
@group(0) @binding(3) var<uniform> fall: Fall;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn whole(@builtin(vertex_index) index: u32) -> Corner {
    let uv = vec2(f32((index << 1u) & 2u), f32(index & 2u));
    return Corner(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn height(uv: vec2<f32>) -> f32 {
    return textureSampleLevel(surface, wrapping, uv, 0.0).x;
}

@fragment
fn drop(input: Corner) -> @location(0) vec4<f32> {
    let now = textureSampleLevel(surface, wrapping, input.uv, 0.0);
    let dent = textureSampleLevel(drops, wrapping, input.uv + fall.offset_seconds.xy, 0.0).x;
    return vec4(now.x * dent, now.y, 1.0, 1.0);
}

@fragment
fn spread(input: Corner) -> @location(0) vec4<f32> {
    let now = textureSampleLevel(surface, wrapping, input.uv, 0.0);
    let side = 1.0 / 512.0;
    let around = height(input.uv + vec2(side, 0.0)) + height(input.uv - vec2(side, 0.0))
        + height(input.uv + vec2(0.0, side)) + height(input.uv - vec2(0.0, side));
    let seconds = min(fall.offset_seconds.z, 0.033);
    let push = 100.0 * (around - 4.0 * now.x) + 0.05 * (0.5 - now.x);
    let speed = now.y - 0.5 + seconds * push;
    return vec4(now.x + seconds * speed, 0.5 + 0.995 * speed, 0.5, 1.0);
}

@fragment
fn steepness(input: Corner) -> @location(0) vec4<f32> {
    let half_texel = 0.5 / 512.0;
    let here = height(input.uv);
    let slope = vec2(
        height(input.uv - vec2(half_texel, 0.0)) - here,
        height(input.uv - vec2(0.0, half_texel)) - here,
    );
    let normal = normalize(vec3(slope, 1.0));
    return vec4(5.0 * (normal - vec3(0.0, 0.0, 1.0)) + 0.5, 1.0);
}
