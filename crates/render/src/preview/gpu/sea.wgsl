struct SeaParameters {
    // The color vectors also carry sin/cos of the mesh's authored lot heading.
    water_tint: vec4<f32>,
    horizon: vec4<f32>,
    wave_and_depth: vec4<f32>,
}

@group(1) @binding(7) var<uniform> sea: SeaParameters;

struct SeaVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) wave_uv: vec2<f32>,
    @location(1) toward_eye: vec3<f32>,
    @location(2) reflection_tint: vec3<f32>,
    @location(3) alpha_fog: vec2<f32>,
}

@vertex
fn sea_vertex(
    @location(0) position: vec3<f32>, @location(1) depth: vec3<f32>, @location(2) world_xz: vec2<f32>,
) -> SeaVertex {
    let eye_delta = sunlight.camera_eye.xyz - position;
    let eye_distance = length(eye_delta);
    let lot_sin_cos = vec2(sea.water_tint.w, sea.horizon.w);
    let toward_eye = rotate_y(normalize(eye_delta), lot_sin_cos);
    let grazing = 1.0 - toward_eye.y;
    let reflection_tint = 0.625 * mix(sea.water_tint.rgb, sea.horizon.rgb, min(grazing * grazing, 1.0));
    let alpha = (depth.x - sea.wave_and_depth.w) / sea.wave_and_depth.z;
    return SeaVertex(
        view_projection * vec4(position, 1.0),
        0.075 * (world_xz + sea.wave_and_depth.xy),
        toward_eye,
        reflection_tint,
        vec2(alpha, terrain_fog_weight(eye_distance)),
    );
}

// Water of a lot. Its texture coordinates carry world XZ, scaled per wave layer.
@vertex
fn lot_water_vertex(
    @location(0) position: vec3<f32>, @location(1) depth: vec3<f32>, @location(2) world_xz: vec2<f32>,
) -> SeaVertex {
    let eye_delta = sunlight.camera_eye.xyz - position;
    let lot_sin_cos = vec2(sea.water_tint.w, sea.horizon.w);
    return SeaVertex(
        view_projection * vec4(position, 1.0),
        world_xz + sea.wave_and_depth.xy,
        rotate_y(eye_delta, lot_sin_cos),
        1.5625 * sea.horizon.rgb,
        vec2(2.0 * depth.x, terrain_fog_weight(length(eye_delta))),
    );
}

// The surface only reflects. What the eye sees through it is the scene itself,
// so the share of the reflection is the opacity.
@fragment
fn shaded_lot_water(input: SeaVertex) -> @location(0) vec4<f32> {
    let broad = textureSample(diffuse, diffuse_sampler, input.wave_uv * vec2(0.1, 0.2)).xyz;
    let fine = textureSample(diffuse, diffuse_sampler, input.wave_uv * vec2(0.3, 0.4)).xyz;
    let normal = normalize(broad.xzy * vec3(1.5, 1.0, 1.5) + fine.xzy * vec3(0.15, 1.0, 0.15));
    let eye = normalize(input.toward_eye);
    let facing = dot(normal, eye);
    let sky = textureSample(mirror_probe, mirror_sampler, 2.0 * facing * normal - eye).rgb;
    let color = mix(
        sky * input.reflection_tint,
        sunlight.terrain_fog_color.rgb,
        input.alpha_fog.y,
    );
    let rgb = select(encode_lighting(color).rgb, color, sunlight.raw_color.x != 0.0);
    let grazing = 1.0 - facing;
    let share = clamp(grazing * grazing, 0.0, 1.0) * clamp(5.0 * input.alpha_fog.x, 0.0, 1.0);
    return vec4(rgb, share);
}

@fragment
fn shaded_sea(input: SeaVertex) -> @location(0) vec4<f32> {
    let waves = textureSample(diffuse, diffuse_sampler, input.wave_uv);
    let normal = waves.rbg * vec3(1.0, 5.0, 1.0);
    let reflection_ray =
        2.0 * normal * dot(normal, input.toward_eye) - dot(normal, normal) * input.toward_eye;
    let sky = textureSample(mirror_probe, mirror_sampler, reflection_ray).rgb;
    let reflected = 2.0 * sky * input.reflection_tint;
    let color = mix(reflected, sunlight.terrain_fog_color.rgb, input.alpha_fog.y);
    let rgb = select(encode_lighting(color).rgb, color, sunlight.raw_color.x != 0.0);
    return vec4(rgb, clamp(input.alpha_fog.x, 0.0, 1.0));
}
