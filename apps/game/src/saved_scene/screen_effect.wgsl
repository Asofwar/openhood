struct Parameters {
    rotation: vec2f,
    spike: f32,
    gain: f32,
    breathe: f32,
    flash: f32,
    dimensions: vec2f,
}

@group(0) @binding(0) var<uniform> effect: Parameters;
@group(0) @binding(1) var spike_map: texture_2d<f32>;
@group(0) @binding(2) var face_map: texture_2d<f32>;
@group(0) @binding(3) var repeat_sampler: sampler;
@group(0) @binding(4) var face_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let xy = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(2.0 * xy - 1.0, 0.0, 1.0);
}

@fragment
fn overlay(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let uv = pixel.xy / effect.dimensions;
    let point = (uv * 2.0 - 1.0) * vec2f(1.0, -1.0);
    let radius = length(point);
    let unit = point / max(radius, 1e-6);
    let column = effect.rotation;
    let spun = vec2f(dot(unit, column), dot(unit, vec2f(-column.y, column.x)));
    let spike = textureSample(spike_map, repeat_sampler, spun).r;
    let falloff = (radius + effect.spike * spike + effect.breathe) * effect.gain;
    let shade = 1.0 - saturate(falloff * falloff);
    let flash = effect.flash * textureSample(face_map, face_sampler, uv).r;
    return vec4f(vec3f(shade), flash);
}
