struct SkyParameters {
    inverse_view_projection: mat4x4<f32>,
    toward_sun: vec4<f32>,
    colors: array<vec4<f32>, 4>,
}

@group(0) @binding(0) var<uniform> sky: SkyParameters;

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

@fragment
fn sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let near = sky.inverse_view_projection * vec4(input.ndc, 0.0, 1.0);
    let far = sky.inverse_view_projection * vec4(input.ndc, 1.0, 1.0);
    let ray = normalize(far.xyz * near.w - near.xyz * far.w);
    let heading = clamp((1.0 + dot(ray, sky.toward_sun.xyz)) * 0.5, 0.0, 1.0);
    let horizon = mix(sky.colors[0], sky.colors[1], heading);
    let zenith = mix(sky.colors[2], sky.colors[3], heading);
    return vec4(mix(horizon, zenith, clamp(3.0 * ray.y, 0.0, 1.0)).rgb, 1.0);
}
