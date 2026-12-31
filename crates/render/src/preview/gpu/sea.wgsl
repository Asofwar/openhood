struct SeaParameters {
    // The color vectors also carry sin/cos of the mesh's authored lot heading.
    water_tint: vec4<f32>,
    // Away from the sun and towards it.
    horizon_dark: vec4<f32>,
    horizon_light: vec4<f32>,
    toward_sun: vec4<f32>,
    wave_and_depth: vec4<f32>,
    // Repeats per metre and steepness of the two wave layers of a pond.
    lot_wave_scales: vec4<f32>,
    lot_wave_slopes: vec4<f32>,
}

@group(1) @binding(7) var<uniform> sea: SeaParameters;
@group(1) @binding(8) var rain_rings: texture_2d<f32>;

struct SeaVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) wave_uv: vec2<f32>,
    @location(1) toward_eye: vec3<f32>,
    @location(2) reflection_tint: vec3<f32>,
    @location(3) alpha_fog: vec2<f32>,
    @location(4) world_xz: vec2<f32>,
}

fn sea_horizon(ray: vec3<f32>) -> vec3<f32> {
    let toward_sun = clamp(dot(sea.toward_sun.xyz, ray), 0.0, 1.0);
    return mix(sea.horizon_dark.rgb, sea.horizon_light.rgb, toward_sun);
}

struct OpenSeaVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) wave_uv: vec2<f32>,
    @location(1) eye_delta: vec3<f32>,
    @location(2) alpha: f32,
    @location(3) world_xz: vec2<f32>,
}

// The tiles of the sea reach from 1 m to over 500 m. Whatever bends with the
// distance or the direction of the eye waits for the pixel: between the corners
// of a large tile it would differ from the small tile beside it.
@vertex
fn sea_vertex(
    @location(0) position: vec3<f32>, @location(1) depth: vec3<f32>, @location(2) world_xz: vec2<f32>,
) -> OpenSeaVertex {
    return OpenSeaVertex(
        view_projection * vec4(position, 1.0),
        0.075 * (world_xz + sea.wave_and_depth.xy),
        sunlight.camera_eye.xyz - position,
        (depth.x - sea.wave_and_depth.w) / sea.wave_and_depth.z,
        world_xz,
    );
}

// Rings of raindrops lean the water. Without rain the map is flat.
fn with_rings(normal: vec3<f32>, world_xz: vec2<f32>) -> vec3<f32> {
    let rings = textureSample(rain_rings, diffuse_sampler, 0.25 * world_xz).xzy;
    return normalize(normalize(normal) + 2.0 * rings - 1.0);
}

// Water of a lot. Its texture coordinates carry world XZ, scaled per wave layer.
@vertex
fn lot_water_vertex(
    @location(0) position: vec3<f32>, @location(1) depth: vec3<f32>, @location(2) world_xz: vec2<f32>,
) -> SeaVertex {
    let eye_delta = sunlight.camera_eye.xyz - position;
    let lot_sin_cos = vec2(sea.water_tint.w, sea.horizon_dark.w);
    return SeaVertex(
        view_projection * vec4(position, 1.0),
        world_xz + sea.wave_and_depth.xy,
        rotate_y(eye_delta, lot_sin_cos),
        1.5625 * sea_horizon(normalize(eye_delta) * vec3(-1.0, 1.0, -1.0)),
        vec2(2.0 * depth.x, terrain_fog_weight(length(eye_delta))),
        world_xz,
    );
}

// The surface only reflects. What the eye sees through it is the scene itself,
// so the share of the reflection is the opacity.
@fragment
fn shaded_lot_water(input: SeaVertex) -> @location(0) vec4<f32> {
    let slopes = vec3(sea.lot_wave_slopes.x, 1.0, sea.lot_wave_slopes.y);
    let broad = textureSample(diffuse, diffuse_sampler, input.wave_uv * sea.lot_wave_scales.xy).xyz;
    let fine = textureSample(diffuse, diffuse_sampler, input.wave_uv * sea.lot_wave_scales.zw).xyz;
    let normal = with_rings(broad.xzy * slopes.xyx + fine.xzy * slopes.zyz, input.world_xz);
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
fn shaded_sea(input: OpenSeaVertex) -> @location(0) vec4<f32> {
    let view = normalize(input.eye_delta);
    let toward_eye = rotate_y(view, vec2(sea.water_tint.w, sea.horizon_dark.w));
    let horizon = sea_horizon(vec3(-view.x, 1.0, -view.z));
    let grazing = 1.0 - toward_eye.y;
    let reflection_tint = 0.625 * mix(sea.water_tint.rgb, horizon, min(grazing * grazing, 1.0));
    let waves = textureSample(diffuse, diffuse_sampler, input.wave_uv);
    let normal = with_rings(waves.rbg * vec3(1.0, 5.0, 1.0), input.world_xz);
    let reflection_ray = 2.0 * normal * dot(normal, toward_eye) - dot(normal, normal) * toward_eye;
    let sky = textureSample(mirror_probe, mirror_sampler, reflection_ray).rgb;
    let reflected = 2.0 * sky * reflection_tint;
    let fog = terrain_fog_weight(length(input.eye_delta));
    let color = mix(reflected, sunlight.terrain_fog_color.rgb, fog);
    let rgb = select(encode_lighting(color).rgb, color, sunlight.raw_color.x != 0.0);
    return vec4(rgb, clamp(input.alpha, 0.0, 1.0));
}
