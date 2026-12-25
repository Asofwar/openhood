// Ghosts and holograms over a snapshot of the lit scene.
struct Ghost {
    colors: array<vec4<f32>, 2>,
    filter_by: vec4<f32>,
    noise: vec4<f32>,
    // RGB, then the opacity.
    filter_color: vec4<f32>,
    // The base of the model, then the lift.
    origin: vec4<f32>,
    // The side axes, then the scale of the height over fur.
    across: vec4<f32>,
    // The upward axis, then the scaled game time.
    up: vec4<f32>,
    // The camera, then 1 for a target that holds linear colors.
    eye: vec4<f32>,
    // The sine and cosine of the lot's heading, then the jitter.
    yaw_jitter: vec4<f32>,
    // The first is 1 for a target whose alpha is the bloom mask.
    bloom: vec4<f32>,
}

@group(2) @binding(0) var snapshot: texture_2d<f32>;
@group(3) @binding(0) var<uniform> ghost: Ghost;
@group(3) @binding(1) var ghost_noise: texture_2d<f32>;
@group(3) @binding(2) var noise_sampler: sampler;
@group(3) @binding(3) var snapshot_sampler: sampler;

const LUMA: vec3<f32> = vec3(0.3, 0.59, 0.11);

@vertex
fn ghost_eye_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(5) rest_normal: vec3<f32>,
    @location(13) waterline: f32, @location(14) rotation: vec4<f32>,
) -> VertexOutput {
    var output = transform_vertex(
        tilt(position, rotation), tilt(normal, rotation), position_scale, sin_cos, uv, uv,
        vec2(0.0, 0.3),
    );
    output.waterline = waterline;
    // The lit surfaces are done, so the light carries the unposed normal.
    output.interior_light = rest_normal;
    return output;
}

fn ghost_output(color: vec3<f32>, glow: f32) -> vec4<f32> {
    let alpha = select(1.0, saturate(glow), ghost.bloom.x != 0.0);
    if ghost.eye.w != 0.0 {
        return vec4(color, alpha);
    }
    return vec4(encode_lighting(color).rgb, alpha);
}

fn scene_behind(uv: vec2<f32>) -> vec4<f32> {
    let color = textureSampleLevel(snapshot, snapshot_sampler, uv, 0.0);
    if ghost.eye.w != 0.0 {
        return color;
    }
    return vec4(pow(color.rgb, vec3(2.2)), color.a);
}

fn screen_uv(input: VertexOutput) -> vec2<f32> {
    return input.position.xy / vec2<f32>(textureDimensions(snapshot));
}

fn world_axes(v: vec3<f32>) -> vec3<f32> {
    return rotate_y(v, ghost.yaw_jitter.xy);
}

struct Facing {
    normal: vec3<f32>,
    view: vec3<f32>,
    // The cosine between them, not below zero.
    cosine: f32,
}

fn facing(input: VertexOutput) -> Facing {
    let normal = normalize(input.normal);
    let view = normalize(ghost.eye.xyz - input.world);
    return Facing(world_axes(normal), world_axes(view), saturate(dot(normal, view)));
}

// Skin, clothes and coats. The height above the ground fades the ghost in, so
// its feet are only the scene behind them.
fn ghost_surface(input: VertexOutput, height: f32, jitter: vec2<f32>) -> vec4<f32> {
    let color = textureSample(diffuse, diffuse_sampler, input.uv);
    let offset = input.world - ghost.origin.xyz;
    let climb = dot(offset, ghost.up.xyz) + ghost.up.w * ghost.noise.z;
    let noise_uv = vec2(dot(offset, ghost.across.xyz), climb) * ghost.noise.xy
        + ghost.noise.w * jitter;
    let noise = 2.0 * textureSample(ghost_noise, noise_sampler, noise_uv).xy - 1.0;
    if input.world.y < input.waterline { discard; }

    let f = facing(input);
    let n = f.normal;
    let v = f.view;
    let bend = vec2(n.x * v.z - n.z * v.x, n.z * v.y - n.y * v.z) * f.cosine;
    let uv = screen_uv(input) + bend * ghost.filter_by.y + noise * ghost.filter_by.z;
    let step = vec2(1.0 / 512.0, 1.0 / 384.0);
    var behind = 0.25 * (
        scene_behind(uv).rgb + scene_behind(uv + vec2(step.x, 0.0)).rgb
        + scene_behind(uv + vec2(0.0, step.y)).rgb + scene_behind(uv + step).rgb
    );
    let opacity = ghost.filter_color.w;
    let gray = dot(behind, LUMA) * ghost.filter_color.rgb;
    behind = mix(behind, gray, height * ghost.filter_by.x * opacity);

    let rim = opacity * height * saturate(noise.x * ghost.filter_by.w + 1.0 - f.cosine);
    let glow = rim * rim;
    let tint = mix(ghost.colors[0].rgb, ghost.colors[1].rgb,
        saturate(glow + 0.2 - 0.4 * color.a));
    let shade = 1.0 + height * color.a * (dot(color.rgb, LUMA) - 0.75);
    return ghost_output(mix(behind * shade, tint, rim), glow);
}

fn height_above_ground(input: VertexOutput) -> f32 {
    return input.world.y - ghost.origin.y + ghost.origin.w;
}

@fragment
fn ghost_body(input: VertexOutput) -> @location(0) vec4<f32> {
    return ghost_surface(input, saturate(height_above_ground(input)), ghost.yaw_jitter.zw);
}

@fragment
fn ghost_horse(input: VertexOutput) -> @location(0) vec4<f32> {
    return ghost_surface(input, saturate(height_above_ground(input)), vec2(0.0));
}

@fragment
fn ghost_fur(input: VertexOutput) -> @location(0) vec4<f32> {
    let height = saturate(height_above_ground(input) * ghost.across.w);
    return ghost_surface(input, height, ghost.yaw_jitter.zw);
}

@fragment
fn ghost_hair(input: VertexOutput) -> @location(0) vec4<f32> {
    let coverage = textureSample(diffuse, diffuse_sampler, input.uv).a;
    if coverage < 0.25 || input.world.y < input.waterline { discard; }
    let cosine = facing(input).cosine;
    let opacity = ghost.filter_color.w;
    let behind = scene_behind(screen_uv(input)).rgb;
    let rim = opacity * (1.0 - cosine);
    let color = mix(behind, ghost.colors[1].rgb, opacity * saturate(1.25 - cosine));
    return ghost_output(color, 0.5 * rim * rim);
}

@fragment
fn ghost_eyes(input: VertexOutput) -> @location(0) vec4<f32> {
    if input.world.y < input.waterline { discard; }
    // The middle of an eye looks forward in the unposed model.
    let forward = 0.5 + 0.5 * input.interior_light.z;
    let light = 0.5 + 0.5 * saturate(5.0 * forward - 4.35);
    let behind = scene_behind(screen_uv(input));
    let color = mix(behind, vec4(vec3(light), 1.0), ghost.filter_color.w);
    return ghost_output(color.rgb, color.a);
}
