@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> curve: vec4<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let positions = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(positions[index], 0.0, 1.0);
}

@fragment
fn gamma_blit(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let value = textureLoad(source, vec2<i32>(position.xy), 0);
    let g = curve.rgb;
    return vec4(value.rgb * (1.0 + g) / (value.rgb + g), max(value.a, curve.a));
}
