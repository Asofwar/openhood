struct Surface {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

struct Parameters {
    opacity: f32,
    mask_mode: u32,
    padding: vec2<u32>,
}

@group(0) @binding(0) var color: texture_2d<f32>;
@group(0) @binding(1) var mask: texture_2d<f32>;
@group(0) @binding(2) var<uniform> parameters: Parameters;

@vertex
fn triangle(@builtin(vertex_index) index: u32) -> Surface {
    let points = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    let point = points[index];
    return Surface(vec4(point, 0.0, 1.0), point * vec2(0.5, -0.5) + vec2(0.5));
}

fn texel(image: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let size = textureDimensions(image, 0);
    let pixel = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), vec2<i32>(size) - vec2(1));
    return textureLoad(image, pixel, 0);
}

fn vertex_coverage(uv: vec2<f32>) -> f32 {
    let last = vec2<i32>(textureDimensions(mask, 0)) - vec2(1);
    let sample_pos = clamp(uv, vec2(0.0), vec2(1.0)) * vec2<f32>(last);
    let start = vec2<i32>(sample_pos);
    let end = min(start + vec2(1), last);
    let weight = fract(sample_pos);
    let front = mix(textureLoad(mask, start, 0).r,
        textureLoad(mask, vec2(end.x, start.y), 0).r, weight.x);
    let back = mix(textureLoad(mask, vec2(start.x, end.y), 0).r,
        textureLoad(mask, end, 0).r, weight.x);
    return mix(front, back, weight.y);
}

@fragment
fn layer(input: Surface) -> @location(0) vec4<f32> {
    let source = texel(color, input.uv);
    var coverage = source.a * parameters.opacity;
    if parameters.mask_mode == 1u {
        coverage *= texel(mask, input.uv).r;
    } else if parameters.mask_mode == 2u {
        coverage *= vertex_coverage(input.uv);
    }
    return vec4(source.rgb * coverage, coverage);
}

@fragment
fn resolve(input: Surface) -> @location(0) vec4<f32> {
    let source = texel(color, input.uv);
    if source.a <= 0.0 {
        return vec4(0.0);
    }
    return vec4(source.rgb / source.a, source.a);
}

@fragment
fn reduce(input: Surface) -> @location(0) vec4<f32> {
    let last = vec2<i32>(textureDimensions(color, 0)) - vec2(1);
    let start = vec2<i32>(input.position.xy) * 2;
    var sum = vec4(0.0);
    for (var i = 0; i < 4; i++) {
        let point = min(start + vec2(i % 2, i / 2), last);
        let tex = textureLoad(color, point, 0);
        sum += vec4(tex.rgb * tex.a, tex.a);
    }
    if sum.a <= 0.0 {
        return vec4(0.0);
    }
    return vec4(sum.rgb / sum.a, sum.a * 0.25);
}
