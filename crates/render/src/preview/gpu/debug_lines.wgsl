@group(0) @binding(0) var<uniform> projection: mat4x4<f32>;

struct LineVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vertex(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> LineVertex {
    return LineVertex(projection * vec4(position, 1.0), color);
}

@fragment
fn fragment(input: LineVertex) -> @location(0) vec4<f32> {
    return input.color;
}
