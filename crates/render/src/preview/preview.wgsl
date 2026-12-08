struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
}

@group(0) @binding(0) var<uniform> view_projection: mat4x4<f32>;
@group(1) @binding(0) var diffuse: texture_2d<f32>;
@group(1) @binding(1) var diffuse_sampler: sampler;

fn rotate_y(v: vec3<f32>, sin_cos: vec2<f32>) -> vec3<f32> {
    return vec3(sin_cos.y * v.x + sin_cos.x * v.z, v.y, sin_cos.y * v.z - sin_cos.x * v.x);
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
) -> VertexOutput {
    let world = position_scale.xyz + position_scale.w * rotate_y(position, sin_cos);
    return VertexOutput(view_projection * vec4<f32>(world, 1.0), rotate_y(normal, sin_cos), uv, world);
}

@fragment
fn surface(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(input, front, normalize(vec3(0.45, 0.82, 0.55)), 1.0);
}

fn shade(input: VertexOutput, front: bool, light: vec3<f32>, visibility: f32) -> vec4<f32> {
    return shade_oriented(input, front, light, visibility, 1.0);
}

fn shade_oriented(
    input: VertexOutput, front: bool, light: vec3<f32>, visibility: f32, handedness: f32,
) -> vec4<f32> {
    let color = textureSample(diffuse, diffuse_sampler, input.uv);
    let face_normal = handedness * cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let visible_normal = select(-normal, normal, front);
    let illumination = 0.42 + 0.58 * max(0.0, dot(visible_normal, light)) * visibility;
    if color.a < 0.3 { discard; }
    return vec4<f32>(pow(max(color.rgb * illumination, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)), 1.0);
}

@fragment
fn wire() -> @location(0) vec4<f32> {
    return vec4<f32>(0.45, 0.80, 0.94, 1.0);
}

@group(1) @binding(2) var mirror_probe: texture_cube<f32>;
@group(1) @binding(3) var mirror_sampler: sampler;
@group(2) @binding(3) var<uniform> mirror_eye_and_yaw: vec4<f32>;

@fragment
fn mirror_surface(input: VertexOutput) -> @location(0) vec4<f32> {
    let face_normal = cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let direction = reflect(normalize(input.world - mirror_eye_and_yaw.xyz), normal);
    let yaw = mirror_eye_and_yaw.w;
    let probe_direction = rotate_y(direction, vec2(sin(yaw), cos(yaw)));
    // The installed fallback probe stores RGB directly, without an sRGB sampler decode.
    return vec4(textureSample(mirror_probe, mirror_sampler, probe_direction).rgb, 1.0);
}
