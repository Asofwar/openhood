// The dome of the sky. What stands in it is in sky_bodies.wgsl.
struct SkyClouds {
    // How far the noise has drifted, then the threshold and the sharpness.
    numbers: vec4<f32>,
    // Away from the sun and towards it, the same at the horizon, the shadow.
    tints: array<vec4<f32>, 5>,
}

struct SkyParameters {
    inverse_view_projection: mat4x4<f32>,
    sun_and_bloom: vec4<f32>,
    colors: array<vec4<f32>, 4>,
    yaw_and_clip: vec4<f32>,
    view_projection: mat4x4<f32>,
    // The world position of the lot. W is 0 without a dome.
    dome_origin: vec4<f32>,
    // The middle of the dome in the axes of the lot.
    dome_eye: vec4<f32>,
    // The sine and cosine of the turn round Z, then of that round X.
    dome_turn: vec4<f32>,
    // Half the widths of the sun, its halo, the moon and its halo at distance 1.
    sizes: vec4<f32>,
    // The colors of the sun and its halo. W is how bright the stars and the moon are.
    sun_and_stars: vec4<f32>,
    halo_and_moon: vec4<f32>,
    clouds: array<SkyClouds, 2>,
}

@group(0) @binding(0) var<uniform> sky: SkyParameters;
@group(1) @binding(0) var sky_reflection: texture_cube<f32>;
@group(1) @binding(1) var sky_reflection_sampler: sampler;

struct SkyVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) clip_xyw: vec3<f32>,
    @location(1) dome_direction: vec3<f32>,
    @location(2) face_uv: vec2<f32>,
}

fn rotate_sky_y(direction: vec3<f32>, sin_cos: vec2<f32>) -> vec3<f32> {
    return vec3(
        sin_cos.y * direction.x + sin_cos.x * direction.z,
        direction.y,
        sin_cos.y * direction.z - sin_cos.x * direction.x,
    );
}

fn to_world(local: vec3<f32>) -> vec3<f32> {
    return rotate_sky_y(local, sky.yaw_and_clip.xy);
}

fn to_scene(world: vec3<f32>) -> vec3<f32> {
    return rotate_sky_y(world, sky.yaw_and_clip.xy * vec2(-1.0, 1.0));
}

// The turn of the dome and its stars through the day.
fn turned(v: vec3<f32>) -> vec3<f32> {
    let turn = sky.dome_turn;
    let z = vec3(turn.y * v.x - turn.x * v.y, turn.x * v.x + turn.y * v.y, v.z);
    return vec3(z.x, turn.w * z.y - turn.z * z.z, turn.z * z.y + turn.w * z.z);
}

// Where a point beside the middle of the dome stands in the world.
fn sky_world(offset: vec3<f32>) -> vec3<f32> {
    return offset + sky.dome_origin.xyz + to_world(sky.dome_eye.xyz);
}

fn sky_clip(offset: vec3<f32>) -> vec4<f32> {
    return sky.view_projection * vec4(sky.dome_eye.xyz + to_scene(offset), 1.0);
}

struct DomePoint {
    position: vec3<f32>,
    uv: vec2<f32>,
}

fn dome_point(index: u32) -> DomePoint {
    let normals = array(
        vec3(0.0, 0.0, 1.0), vec3(-1.0, 0.0, 0.0), vec3(0.0, 0.0, -1.0),
        vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), vec3(0.0, -1.0, 0.0),
    );
    let u_axes = array(
        vec3(-1.0, 0.0, 0.0), vec3(0.0, 0.0, -1.0), vec3(1.0, 0.0, 0.0),
        vec3(0.0, 0.0, 1.0), vec3(-1.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0),
    );
    let v_axes = array(
        vec3(0.0, 1.0, 0.0), vec3(0.0, -1.0, 0.0), vec3(0.0, -1.0, 0.0),
        vec3(0.0, 1.0, 0.0), vec3(0.0, 0.0, -1.0), vec3(0.0, 0.0, 1.0),
    );
    let corners = array(
        vec2(1.0, 1.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
    );
    let triangle_cell = index / 6u;
    let face = triangle_cell / 16u;
    let cell = triangle_cell % 16u;
    let uv = (vec2(f32(cell % 4u), f32(cell / 4u)) + corners[index % 6u]) * 0.5 - vec2(1.0);
    return DomePoint(
        2400.0 * (normals[face] + u_axes[face] * uv.x + v_axes[face] * uv.y),
        uv * 0.5 + 0.5,
    );
}

@vertex
fn sky_vertex(@builtin(vertex_index) index: u32) -> SkyVertex {
    if sky.dome_origin.w != 0.0 {
        let point = dome_point(index);
        let offset = turned(point.position);
        let clip = sky_clip(offset);
        // The colors go by the direction from the middle of the world.
        return SkyVertex(clip.xyww, clip.xyw, normalize(sky_world(offset)), point.uv);
    }
    let positions = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    let ndc = positions[index];
    return SkyVertex(vec4(ndc, 1.0, 1.0), vec3(ndc, 1.0), vec3(0.0), vec2(0.0));
}

struct SkyRay {
    local_direction: vec3<f32>,
    world_direction: vec3<f32>,
    reflection_height: f32,
    clip_distance: f32,
}

// Below 0 the sea is in front of the sky.
fn sea_distance(far: vec4<f32>) -> f32 {
    return select(1.0, far.y - sky.yaw_and_clip.z * far.w, sky.yaw_and_clip.w != 0.0);
}

fn sky_far(clip_xyw: vec3<f32>) -> vec4<f32> {
    // Perspective interpolation of XYW recovers NDC without dividing at a dome vertex on w=0.
    return sky.inverse_view_projection * vec4(clip_xyw.xy / clip_xyw.z, 1.0, 1.0);
}

fn sky_ray(input: SkyVertex) -> SkyRay {
    let ndc = input.clip_xyw.xy / input.clip_xyw.z;
    let far = sky_far(input.clip_xyw);
    let clip_distance = sea_distance(far);
    if sky.dome_origin.w != 0.0 {
        let world_direction = normalize(input.dome_direction);
        let local_direction = to_scene(world_direction);
        return SkyRay(local_direction, world_direction, input.dome_direction.y, clip_distance);
    }
    let near = sky.inverse_view_projection * vec4(ndc, 0.0, 1.0);
    let direction = normalize(far.xyz * near.w - near.xyz * far.w);
    let world_direction = to_world(direction);
    return SkyRay(direction, world_direction, direction.y, clip_distance);
}

fn sky_gradient_color(ray: vec3<f32>) -> vec3<f32> {
    let heading = clamp((1.0 + dot(ray, sky.sun_and_bloom.xyz)) * 0.5, 0.0, 1.0);
    let horizon = mix(sky.colors[0], sky.colors[1], heading);
    let zenith = mix(sky.colors[2], sky.colors[3], heading);
    return mix(horizon, zenith, clamp(3.0 * ray.y, 0.0, 1.0)).rgb;
}

@fragment
fn sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let ray = sky_ray(input);
    if ray.clip_distance < 0.0 { discard; }
    return vec4(sky_gradient_color(ray.local_direction), sky.sun_and_bloom.w);
}

fn reflected_sky(ray: SkyRay) -> vec3<f32> {
    let reflection = textureSample(sky_reflection, sky_reflection_sampler, ray.world_direction).r;
    let weight = clamp(3.5 * ray.reflection_height, 0.0, 1.0);
    let modulation = mix(1.0, 2.0 * reflection + 0.5, weight);
    return 0.8 * sky_gradient_color(ray.local_direction) * modulation;
}

@fragment
fn reflect_sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let ray = sky_ray(input);
    let color = reflected_sky(ray);
    if ray.clip_distance < 0.0 { discard; }
    return vec4(color, 1.0);
}
