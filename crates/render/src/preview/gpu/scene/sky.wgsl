struct SkyParameters {
    inverse_view_projection: mat4x4<f32>,
    sun_and_bloom: vec4<f32>,
    colors: array<vec4<f32>, 4>,
    yaw_and_clip: vec4<f32>,
    view_projection: mat4x4<f32>,
    dome_origin: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sky: SkyParameters;
@group(0) @binding(1) var sky_reflection: texture_cube<f32>;
@group(0) @binding(2) var sky_reflection_sampler: sampler;

struct SkyVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) clip_xyw: vec3<f32>,
    @location(1) dome_direction: vec3<f32>,
}

fn rotate_sky_y(direction: vec3<f32>, sin_cos: vec2<f32>) -> vec3<f32> {
    return vec3(
        sin_cos.y * direction.x + sin_cos.x * direction.z,
        direction.y,
        sin_cos.y * direction.z - sin_cos.x * direction.x,
    );
}

fn dome_position(index: u32) -> vec3<f32> {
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
    return 2400.0 * (normals[face] + u_axes[face] * uv.x + v_axes[face] * uv.y);
}

@vertex
fn sky_vertex(@builtin(vertex_index) index: u32) -> SkyVertex {
    if sky.dome_origin.w != 0.0 {
        let world = dome_position(index);
        let inverse_yaw = sky.yaw_and_clip.xy * vec2(-1.0, 1.0);
        let local = rotate_sky_y(world - sky.dome_origin.xyz, inverse_yaw);
        let clip = sky.view_projection * vec4(local, 1.0);
        return SkyVertex(clip.xyww, clip.xyw, normalize(world));
    }
    let positions = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    let ndc = positions[index];
    return SkyVertex(vec4(ndc, 1.0, 1.0), vec3(ndc, 1.0), vec3(0.0));
}

struct SkyRay {
    local_direction: vec3<f32>,
    world_direction: vec3<f32>,
    reflection_height: f32,
    clip_distance: f32,
}

fn sky_ray(input: SkyVertex) -> SkyRay {
    // Perspective interpolation of XYW recovers NDC without dividing at a dome vertex on w=0.
    let ndc = input.clip_xyw.xy / input.clip_xyw.z;
    let far = sky.inverse_view_projection * vec4(ndc, 1.0, 1.0);
    let clip_distance = select(1.0, far.y - sky.yaw_and_clip.z * far.w, sky.yaw_and_clip.w != 0.0);
    let yaw = sky.yaw_and_clip.xy;
    if sky.dome_origin.w != 0.0 {
        let world_direction = normalize(input.dome_direction);
        let local_direction = rotate_sky_y(world_direction, yaw * vec2(-1.0, 1.0));
        return SkyRay(local_direction, world_direction, input.dome_direction.y, clip_distance);
    }
    let near = sky.inverse_view_projection * vec4(ndc, 0.0, 1.0);
    let direction = normalize(far.xyz * near.w - near.xyz * far.w);
    let world_direction = rotate_sky_y(direction, yaw);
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

@fragment
fn reflect_sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let ray = sky_ray(input);
    let reflection = textureSample(sky_reflection, sky_reflection_sampler, ray.world_direction).r;
    if ray.clip_distance < 0.0 { discard; }
    let weight = clamp(3.5 * ray.reflection_height, 0.0, 1.0);
    let modulation = mix(1.0, 2.0 * reflection + 0.5, weight);
    return vec4(0.8 * sky_gradient_color(ray.local_direction) * modulation, 1.0);
}
