struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) light: vec4<f32>,
};
@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@vertex fn vertex(@location(0) clip: vec4<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>, @location(3) light: vec4<f32>) -> Varying {
    return Varying(clip, uv, color, light);
}
@fragment fn fragment(input: Varying) -> @location(0) vec4<f32> {
    let sample = textureSample(atlas, atlas_sampler, input.uv) * input.color;
    if input.light.w > 0.0 {
        return vec4<f32>(saturate(sample.rgb * input.light.rgb), sample.a);
    }
    return sample;
}
