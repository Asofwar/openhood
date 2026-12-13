// The common vertex buffer stores the shadow's extra atlas component in
// the slot that lit materials use for the normal.
struct ProjectedShadow {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) attenuation: f32,
}

@group(0) @binding(0) var<uniform> view_projection: mat4x4<f32>;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;
@group(2) @binding(3) var<uniform> camera: vec4<f32>;

@vertex
fn project(
    @location(0) local: vec3<f32>, @location(1) extra: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) offset_scale: vec4<f32>, @location(4) angle: vec2<f32>,
) -> ProjectedShadow {
    let rotated = vec3<f32>(angle.y * local.x + angle.x * local.z, local.y,
                            angle.y * local.z - angle.x * local.x);
    let position = offset_scale.xyz + offset_scale.w * rotated;
    let attenuation = extra.x + distance(position, camera.xyz) * 0.01;
    return ProjectedShadow(view_projection * vec4<f32>(position, 1.0), uv, attenuation);
}

@fragment
fn modulate(input: ProjectedShadow) -> @location(0) vec4<f32> {
    let factor = textureSample(atlas, atlas_sampler, input.uv).r + input.attenuation;
    return vec4<f32>(saturate(factor));
}
