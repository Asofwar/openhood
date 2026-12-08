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

@group(3) @binding(0) var terrain_colors: texture_2d_array<f32>;
@group(3) @binding(1) var terrain_color_sampler: sampler;
@group(3) @binding(2) var terrain_masks: texture_2d<f32>;
@group(3) @binding(3) var terrain_mask_sampler: sampler;
@group(3) @binding(4) var<uniform> terrain_params: vec4<f32>;

fn sample_terrain_paint(input: VertexOutput) -> vec4<f32> {
    let meters = input.world.xz;
    let color_uv = meters * 0.125;
    let dx = dpdx(color_uv);
    let dy = dpdy(color_uv);
    let weights = textureSample(terrain_masks, terrain_mask_sampler, meters * terrain_params.xy);
    let base = textureSample(diffuse, diffuse_sampler, input.uv);
    var weighted_color = vec3<f32>(0.0);
    for (var layer = 0u; layer < u32(terrain_params.z); layer += 1u) {
        let weight = weights[layer];
        if weight > 0.0 {
            let color = textureSampleGrad(
                terrain_colors, terrain_color_sampler, color_uv, layer, dx, dy,
            );
            weighted_color += color.rgb * weight;
        }
    }
    let coverage = clamp(dot(weights, vec4<f32>(1.0)), 0.0, 1.0);
    return vec4(min(weighted_color + base.rgb * (1.0 - coverage), vec3(1.0)), base.a);
}

@fragment
fn shaded_terrain_scene(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade_material(
        input, sample_terrain_paint(input), front, sunlight.toward_light.xyz,
        light_visibility(input.world), 1.0,
    );
}

@fragment
fn shaded_terrain_probe(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade_material(input, sample_terrain_paint(input), !front, sunlight.toward_light.xyz, 1.0, -1.0);
}

@fragment
fn shadow_caster(input: VertexOutput) {
    if textureSample(diffuse, diffuse_sampler, input.uv).a < input.billboard.y {
        discard;
    }
}
