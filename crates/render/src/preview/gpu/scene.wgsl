struct SceneLight {
    projections: array<mat4x4<f32>, 3>,
    camera_depth: vec4<f32>,
    toward_light: vec4<f32>,
    splits: vec4<f32>,
    blend_starts: vec4<f32>,
}

@group(2) @binding(0) var<uniform> sunlight: SceneLight;
@group(2) @binding(1) var shadow_maps: texture_depth_2d_array;
@group(2) @binding(2) var shadow_sampler: sampler_comparison;

fn sample_shadow(world: vec3<f32>, cascade: u32) -> f32 {
    let clip = (sunlight.projections[cascade] * vec4(world, 1.0)).xyz;
    let uv = clip.xy * vec2(0.5, -0.5) + vec2(0.5);
    if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) || clip.z <= 0.0 || clip.z >= 1.0 {
        return 1.0;
    }
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, i32(cascade), clip.z - 0.00025);
}

fn light_visibility(world: vec3<f32>) -> f32 {
    if sunlight.toward_light.w == 0.0 {
        return 1.0;
    }
    let depth = dot(sunlight.camera_depth, vec4(world, 1.0));
    for (var i = 0u; i < 3u; i++) {
        let end = sunlight.splits[i];
        if depth <= end {
            let visibility = sample_shadow(world, i);
            let start = sunlight.blend_starts[i];
            if depth <= start {
                return visibility;
            }
            var next = 1.0;
            if i < 2u {
                next = sample_shadow(world, i + 1u);
            }
            return mix(visibility, next, smoothstep(start, end, depth));
        }
    }
    return 1.0;
}

@fragment
fn shaded_scene(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(input, front, sunlight.toward_light.xyz, light_visibility(input.world));
}

@fragment
fn shaded_probe(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // Cubemap faces use left-handed views, which reverse winding on screen.
    return shade_oriented(input, !front, sunlight.toward_light.xyz, 1.0, -1.0);
}

@fragment
fn shadow_caster(input: VertexOutput) {
    if textureSample(diffuse, diffuse_sampler, input.uv).a < input.billboard.y {
        discard;
    }
}
