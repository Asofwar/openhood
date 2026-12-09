struct SkyParameters {
    inverse_view_projection: mat4x4<f32>,
    toward_sun: vec4<f32>,
    colors: array<vec4<f32>, 4>,
    yaw_and_clip: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sky: SkyParameters;
@group(0) @binding(1) var sky_reflection: texture_cube<f32>;
@group(0) @binding(2) var sky_reflection_sampler: sampler;

struct SkyVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn sky_vertex(@builtin(vertex_index) index: u32) -> SkyVertex {
    let positions = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    let ndc = positions[index];
    return SkyVertex(vec4(ndc, 1.0, 1.0), ndc);
}

fn sky_ray(ndc: vec2<f32>) -> vec4<f32> {
    let near = sky.inverse_view_projection * vec4(ndc, 0.0, 1.0);
    let far = sky.inverse_view_projection * vec4(ndc, 1.0, 1.0);
    let direction = normalize(far.xyz * near.w - near.xyz * far.w);
    // The original vertex shader puts the dome on the far plane (clip.z = clip.w).
    let clip_distance = select(1.0, far.y - sky.yaw_and_clip.z * far.w, sky.yaw_and_clip.w != 0.0);
    return vec4(direction, clip_distance);
}

fn sky_gradient_color(ray: vec3<f32>) -> vec3<f32> {
    let heading = clamp((1.0 + dot(ray, sky.toward_sun.xyz)) * 0.5, 0.0, 1.0);
    let horizon = mix(sky.colors[0], sky.colors[1], heading);
    let zenith = mix(sky.colors[2], sky.colors[3], heading);
    return mix(horizon, zenith, clamp(3.0 * ray.y, 0.0, 1.0)).rgb;
}

@fragment
fn sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let ray = sky_ray(input.ndc);
    if ray.w < 0.0 { discard; }
    return vec4(sky_gradient_color(ray.xyz), 1.0);
}

@fragment
fn reflect_sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let camera_ray = sky_ray(input.ndc);
    let ray = camera_ray.xyz;
    let sin_cos = sky.yaw_and_clip.xy;
    let world_ray = vec3(
        sin_cos.y * ray.x + sin_cos.x * ray.z,
        ray.y,
        sin_cos.y * ray.z - sin_cos.x * ray.x,
    );
    let reflection = textureSample(sky_reflection, sky_reflection_sampler, world_ray).r;
    if camera_ray.w < 0.0 { discard; }
    // The fullscreen pass uses a unit ray in place of the original dome interpolant.
    let weight = clamp(3.5 * ray.y, 0.0, 1.0);
    let modulation = mix(1.0, 2.0 * reflection + 0.5, weight);
    return vec4(0.8 * sky_gradient_color(ray) * modulation, 1.0);
}
