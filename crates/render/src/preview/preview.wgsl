struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
}

@group(0) @binding(0) var<uniform> view_projection: mat4x4<f32>;
@group(1) @binding(0) var diffuse: texture_2d<f32>;
@group(1) @binding(1) var diffuse_sampler: sampler;

@vertex
fn vertex(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>) -> VertexOutput {
    return VertexOutput(view_projection * vec4<f32>(position, 1.0), normal, uv, position);
}

@fragment
fn surface(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let color = textureSample(diffuse, diffuse_sampler, input.uv);
    let face_normal = cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let visible_normal = select(-normal, normal, front);
    let light = normalize(vec3<f32>(0.45, 0.82, 0.55));
    let illumination = 0.42 + 0.58 * max(0.0, dot(visible_normal, light));
    if color.a < 0.3 { discard; }
    return vec4<f32>(pow(max(color.rgb * illumination, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)), 1.0);
}

@fragment
fn wire() -> @location(0) vec4<f32> {
    return vec4<f32>(0.45, 0.80, 0.94, 1.0);
}
