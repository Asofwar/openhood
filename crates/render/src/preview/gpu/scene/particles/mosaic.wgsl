@group(0) @binding(0) var scene: texture_2d<f32>;

struct Coverage {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) rect: vec4f,
};

@vertex
fn vertex(@builtin(vertex_index) id: u32, @location(0) rect: vec4f) -> Coverage {
    let corner = vec2f(f32(id & 1u), f32(id >> 1u));
    return Coverage(vec4f(mix(rect.xy, rect.zw, corner), 0.0, 1.0), rect);
}

@fragment
fn fragment(input: Coverage) -> @location(0) vec4f {
    let dims = vec2f(textureDimensions(scene));
    let origin = vec2f(1.0 + input.rect.x, 1.0 - input.rect.w) * dims * 0.5;
    let span = (input.rect.zw - input.rect.xy) * dims * 0.5;
    let step_px = max(12.0, ceil(max(span.x, span.y) / 9.0));
    let cell = floor((input.clip.xy - origin) / step_px);
    let start = origin + step_px * cell;
    var sum = vec3f(0.0);
    for (var i = 0u; i < 16u; i++) {
        let offset = (vec2f(f32(i & 3u), f32(i >> 2u)) + 0.5) * (step_px * 0.25);
        let coord = vec2i(clamp(start + offset, vec2f(0.0), dims - 1.0));
        sum += textureLoad(scene, coord, 0).rgb;
    }
    // Replace the whole cell. Never blend the source pixel back in.
    return vec4f(round(sum) / 16.0, 1.0);
}
