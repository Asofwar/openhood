// The water of a pool over a snapshot of the lit scene. All directions are in
// the axes of the world.
struct PoolView {
    // The camera in the lot, then the seconds the ripples have run.
    eye: vec4<f32>,
    // Toward the sun, then 1 for a target that holds linear colors.
    toward_sun: vec4<f32>,
    sun_color: vec4<f32>,
    // The sine and cosine of the lot's heading, then 1 for a target whose
    // alpha is the bloom mask, then 1 while it rains.
    yaw_bloom: vec4<f32>,
}

@group(3) @binding(0) var coarse_ripples: texture_2d<f32>;
@group(3) @binding(1) var fine_ripples: texture_2d<f32>;
@group(3) @binding(2) var ripple_sampler: sampler;
@group(3) @binding(3) var sky_strength: texture_cube<f32>;
@group(3) @binding(4) var edge_sampler: sampler;
@group(3) @binding(5) var<uniform> pool: PoolView;
@group(3) @binding(6) var rain_rings: texture_2d<f32>;
@group(2) @binding(0) var snapshot: texture_2d<f32>;

struct PoolVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) coarse_uv: vec2<f32>,
    @location(1) fine_uv: vec2<f32>,
    @location(2) toward_eye: vec3<f32>,
    @location(3) @interpolate(flat) indoors: f32,
}

@vertex
fn pool_vertex(
    @location(0) position: vec3<f32>, @location(1) room: vec3<f32>, @location(2) world_xz: vec2<f32>,
) -> PoolVertex {
    let seconds = pool.eye.w;
    return PoolVertex(
        view_projection * vec4(position, 1.0),
        world_xz * vec2(1.0, 1.2) + seconds * vec2(0.02, 0.03),
        world_xz * vec2(0.6, 0.8) + seconds * vec2(0.043, 0.03),
        rotate_y(pool.eye.xyz - position, pool.yaw_bloom.xy),
        room.x,
    );
}

fn scene_below(uv: vec2<f32>) -> vec3<f32> {
    let color = textureSampleLevel(snapshot, edge_sampler, uv, 0.0).rgb;
    if pool.toward_sun.w != 0.0 {
        return color;
    }
    return pow(color, vec3(2.2));
}

// The glint of the sun is wider along the horizon than up and down.
fn flattened(direction: vec3<f32>) -> vec3<f32> {
    return normalize(direction * vec3(1.0, 0.5, 1.0));
}

@fragment
fn shaded_pool(input: PoolVertex) -> @location(0) vec4<f32> {
    let away = length(input.toward_eye);
    let eye = input.toward_eye / away;
    let ripples = 2.0 * textureSample(coarse_ripples, ripple_sampler, input.coarse_uv).xzy
        + 2.0 * textureSample(fine_ripples, ripple_sampler, input.fine_uv).xzy - 2.0;
    // The farther the water, the flatter it looks.
    let wave = ripples + vec3(0.0, 4.2 + 0.2 * away, 0.0);
    let mirror = reflect(-eye, normalize(wave));
    let sky = textureSample(sky_strength, edge_sampler, mirror).x
        * textureSample(mirror_probe, mirror_sampler, mirror).rgb;
    // In the rain the rings of the drops take the place of these ripples outdoors.
    let waves = normalize(wave + vec3(0.0, 2.0, 0.0));
    let rings = 2.0 * textureSample(rain_rings, ripple_sampler, 0.25 * input.coarse_uv).xzy
        - vec3(1.0, 0.0, 1.0);
    let ringed = pool.yaw_bloom.w != 0.0 && input.indoors == 0.0;
    let bend = select(waves, normalize(rings), ringed);

    let screen = input.position.xy / vec2<f32>(textureDimensions(snapshot));
    let below = scene_below(screen + 0.06 * bend.xz);
    let along_sun = saturate(dot(flattened(reflect(-eye, bend)), flattened(pool.toward_sun.xyz)));
    let glint = saturate((along_sun - 0.997 - 0.00005 * away) * 400.0);
    let color = below + glint * pool.sun_color.rgb + sky * saturate(0.8 - dot(bend, eye));

    let alpha = select(1.0, glint, pool.yaw_bloom.z != 0.0);
    if pool.toward_sun.w != 0.0 {
        return vec4(color, alpha);
    }
    return vec4(encode_lighting(color).rgb, alpha);
}
