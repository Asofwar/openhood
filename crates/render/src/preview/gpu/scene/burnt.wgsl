// The dynamic floor mask clamps to the lot. Both detail maps repeat every two metres.
@group(1) @binding(8) var burn_noise: texture_2d<f32>;
@group(1) @binding(9) var burn_mask: texture_2d<f32>;
@group(1) @binding(10) var middle_leaves: texture_2d<f32>;
@group(1) @binding(11) var dense_leaves: texture_2d<f32>;

struct BurntVarying {
    @builtin(position) @invariant position: vec4<f32>,
    @location(0) cell: vec2<f32>,
    @location(1) light_uv: vec2<f32>,
    @location(2) @interpolate(flat) room: vec4<f32>,
    @location(3) fog: f32,
}

@vertex
fn burnt_vertex(
    @location(0) position: vec3<f32>,
    @location(1) light_uv: vec2<f32>,
    @location(2) room: vec4<f32>,
) -> BurntVarying {
    // The game keeps snow in the material of the ground, which fades into the horizon.
    // Leaves and burn marks have programs of their own, without any fog.
    var fog = 0.0;
    if room.w == -2.0 {
        fog = terrain_fog_weight(distance(sunlight.camera_eye.xyz, position));
    }
    return BurntVarying(view_projection * vec4(position, 1.0), position.xz, light_uv, room, fog);
}

@fragment
fn shade_burnt(input: BurntVarying) -> @location(0) vec4<f32> {
    let uv = select(input.cell * 0.5, input.light_uv, input.room.w <= -3.0);
    let sampled = textureSample(diffuse, diffuse_sampler, uv);
    let noise = textureSample(burn_noise, diffuse_sampler, uv).g;
    if input.room.w == -5.0 {
        return vec4(encode_scene_lighting(sampled.rgb, 0.0).rgb, sampled.a);
    }
    if input.room.w <= -3.0 {
        let brightness = max(sampled.r, max(sampled.g, sampled.b));
        let color = select(sampled.rgb, brightness * input.room.rgb, input.room.w == -4.0);
        return vec4(encode_scene_lighting(color, sampled.a).rgb, sampled.a);
    }
    var stain = sampled.rgb;
    let coverage = textureSampleLevel(burn_mask, material_bloom_sampler, input.cell / 64.0, 0.0).r;
    var alpha = noise * clamp((coverage - 0.15) * 3.3, 0.0, 1.0);
    if input.room.w == -1.0 {
        let stage = coverage * 3.0;
        let middle = textureSampleLevel(middle_leaves, diffuse_sampler, uv, 0.0);
        let dense = textureSampleLevel(dense_leaves, diffuse_sampler, uv, 0.0);
        let first = mix(sampled, middle, clamp(stage - 1.0, 0.0, 1.0));
        let leaves = mix(first, dense, clamp(stage - 2.0, 0.0, 1.0));
        stain = leaves.rgb;
        alpha = leaves.a * smoothstep(0.0, 1.0, stage * 2.0 - noise);
    } else if input.room.w == -2.0 {
        // Keep the snow texture at full strength after accumulation,
        // letting its installed melting noise break up partial cover.
        alpha = smoothstep(0.0, 1.0, coverage * 2.0 - noise);
    }
    var light: vec3<f32>;
    if input.room.w > 0.0 {
        let map = textureSampleLevel(material_aux, diffuse_sampler, input.light_uv, 0.0);
        light = map.rgb + map.a * input.room.rgb;
    } else {
        let up = vec3(0.0, 1.0, 0.0);
        light = exterior_lighting(up, up, 1.0);
    }
    let seen = mix(stain * light, sunlight.terrain_fog_color.rgb, input.fog);
    return vec4(encode_scene_lighting(seen, 0.0).rgb, alpha);
}
