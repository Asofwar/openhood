struct Rig {
    directions: array<vec4<f32>, 8>,
    colors: array<vec4<f32>, 8>,
}

@group(0) @binding(0) var<uniform> camera: mat4x4<f32>;
@group(1) @binding(0) var diffuse: texture_2d<f32>;
@group(1) @binding(1) var surface: sampler;
@group(2) @binding(0) var<uniform> rig: Rig;

struct Head {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) distance: f32,
    @location(3) light: vec3<f32>,
}

fn illuminate(normal: vec3<f32>, first: u32, gain: f32) -> vec3<f32> {
    var lit = vec3(0.);
    for (var i = first; i < first + 4u; i++) {
        let diffuse_weight = clamp(gain * dot(rig.directions[i].xyz, normal), 0., 1.);
        lit += diffuse_weight * rig.colors[i].rgb;
    }
    return lit;
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>, @location(3) source: vec3<f32>,
    @location(4) mask: vec4<f32>,
) -> Head {
    // Interpolate one signed distance across the *posed* triangle. Measuring
    // on its projected or skinned vertices would cut through a turning head.
    let relative = source - vec3(0., mask.y, 0.);
    let human = mask.x - length(relative);
    let pet = select(relative.y, source.z - mask.z, relative.y > 0.);
    let coverage = select(select(human, pet, mask.w != 0.), 1., mask.x < 0.);
    return Head(camera * vec4(position, 1.), normal, uv, coverage,
        illuminate(normal, 4u, 1.));
}

@fragment
fn fragment(head: Head) -> @location(0) vec4<f32> {
    let color = textureSample(diffuse, surface, head.uv);
    // Skin coverage is opaque. Cutout surfaces carry coverage in the
    // assembled diffuse map and use the character half-coverage test.
    if head.distance < 0. || color.a < 0.5 {
        discard;
    }
    let light = head.light + illuminate(normalize(head.normal), 0u, 0.7);
    let tint = mix(vec3(1.12, 0.96, 0.92), vec3(1.), color.a);
    let linear = color.rgb * tint * light;
    return vec4(pow(max(linear, vec3(0.)), vec3(1. / 2.2)), 1.);
}
