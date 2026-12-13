// The dynamic floor mask clamps to the lot. Both detail maps repeat every two metres.
@group(1) @binding(8) var burn_noise: texture_2d<f32>;
@group(1) @binding(9) var burn_mask: texture_2d<f32>;

struct BurntVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) cell: vec2<f32>,
    @location(1) light_uv: vec2<f32>,
    @location(2) @interpolate(flat) room: vec4<f32>,
}

@vertex
fn burnt_vertex(
    @location(0) position: vec3<f32>,
    @location(1) light_uv: vec2<f32>,
    @location(2) room: vec4<f32>,
) -> BurntVarying {
    return BurntVarying(view_projection * vec4(position, 1.0), position.xz, light_uv, room);
}

@fragment
fn shade_burnt(input: BurntVarying) -> @location(0) vec4<f32> {
    let uv = input.cell * 0.5;
    let stain = textureSample(diffuse, diffuse_sampler, uv).rgb;
    let noise = textureSample(burn_noise, diffuse_sampler, uv).g;
    let coverage = textureSampleLevel(burn_mask, material_bloom_sampler, input.cell / 64.0, 0.0).r;
    let alpha = noise * clamp((coverage - 0.15) * 3.3, 0.0, 1.0);
    var light: vec3<f32>;
    if input.room.w != 0.0 {
        let map = textureSampleLevel(baked_lot_ao, diffuse_sampler, input.light_uv, 0.0);
        light = map.rgb + map.a * input.room.rgb;
    } else {
        let up = vec3(0.0, 1.0, 0.0);
        light = exterior_lighting(up, up, 1.0);
    }
    return vec4(encode_scene_lighting(stain * light, 0.0).rgb, alpha);
}
