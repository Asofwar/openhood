// Falling rain, hail and snow. The models use the ParticleJet stream and motion. A thinner
// rain leaves out whole births, and a depth map seen from above hides drops
// below a cover.
@group(3) @binding(14) var<uniform> rain_cover_projection: mat4x4<f32>;
@group(3) @binding(15) var rain_cover: texture_depth_2d;

struct RainOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) ramp: vec2<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) world: vec3<f32>,
}

// Births count in groups of fifty, and only the first of them fall.
fn rain_phase(clock: vec2<f32>, seed: f32, now: f32, thinning: f32) -> f32 {
    let cycle = (clock.x + now * clock.y) * jet.timeline.y + seed * 100.0;
    let birth = floor(cycle * 4.0);
    if thinning > 1.0 && birth - 50.0 * floor(birth / 50.0) > 50.0 / thinning {
        return -1.0;
    }
    return fract(cycle);
}

@vertex
fn rain_vertex(input: JetInput) -> RainOutput {
    let phase = rain_phase(input.corner_clock.zw, input.ramp.x, input.yaw_clock.z, input.rate.x);
    let drop = jet_place(input, phase);
    // Drops do not fade into the fog that they make.
    return RainOutput(drop.clip, drop.uv, drop.ramp, drop.normal, drop.world);
}

// Any covered texel round the point hides it, so no drop comes through a seam.
fn rain_covered(world: vec3<f32>) -> bool {
    let clip = (rain_cover_projection * vec4(world, 1.0)).xyz;
    let size = vec2<i32>(textureDimensions(rain_cover));
    let corner = vec2<i32>(floor((clip.xy * vec2(0.5, -0.5) + 0.5) * vec2<f32>(size) - 0.5));
    if any(corner < vec2(0)) || any(corner >= size - 1) {
        return false;
    }
    for (var i = 0; i < 4; i++) {
        if textureLoad(rain_cover, corner + vec2(i & 1, i >> 1u), 0) < clip.z {
            return true;
        }
    }
    return false;
}

@fragment
fn rain_fragment(input: RainOutput) -> @location(0) vec4<f32> {
    let color = jet_color(JetOutput(input.clip, input.uv, input.ramp, input.normal, 0.0));
    if rain_covered(input.world) {
        discard;
    }
    return color;
}

// A building or a sheet seen from above.
@vertex
fn rain_cover_vertex(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return view_projection * vec4(position, 1.0);
}
