struct SceneLight {
    projections: array<mat4x4<f32>, 3>,
    camera_depth: vec4<f32>,
    toward_light: vec4<f32>,
    splits: vec4<f32>,
    blend_starts: vec4<f32>,
    camera_eye: vec4<f32>,
    terrain_projection: mat4x4<f32>,
    terrain_fog_parameters: vec4<f32>,
    terrain_fog_color: vec4<f32>,
    terrain_water_parameters: vec4<f32>,
    terrain_water_color: vec4<f32>,
    // Presence flag, sine and cosine of the lot's yaw, glow of the night.
    diffuse_probe: vec4<f32>,
    raw_color: vec4<f32>,
    sun_color: vec4<f32>,
    // Ambient scale, parcel width/depth and local fog flag.
    probe_light: vec4<f32>,
    lot_tint: vec4<f32>,
    black_light: array<vec4<f32>, 2>,
}

@group(2) @binding(0) var<uniform> sunlight: SceneLight;
@group(2) @binding(1) var shadow_maps: texture_depth_2d_array;
@group(2) @binding(2) var shadow_sampler: sampler_comparison;
@group(2) @binding(4) var terrain_shadow_map: texture_depth_2d;
@group(2) @binding(5) var terrain_shadow_sampler: sampler_comparison;
@group(2) @binding(6) var exterior_diffuse_cube: texture_cube<f32>;
@group(2) @binding(7) var exterior_diffuse_sampler: sampler;
struct ObjectLamp {
    direction: vec4<f32>,
    color: vec4<f32>,
}
@group(2) @binding(8) var<storage, read> object_lamps: array<ObjectLamp>;
// Black until the surroundings have been captured.
@group(2) @binding(9) var exterior_specular_cube: texture_cube<f32>;
// What objects in rooms reflect. Black when the scene has none.
@group(2) @binding(10) var room_specular_cube: texture_cube<f32>;
@group(1) @binding(5) var material_bloom_sampler: sampler;

// The noise of a roof, or how much of the reflection an object shows at each place.
@group(1) @binding(12) var noise_or_shine: texture_2d<f32>;

// The Roof effect multiplies its atlas by a map laid over the lot from above. A
// face that looks down has one color, that of the corner of the map.
fn roof_color(input: VertexOutput, color: vec4<f32>, metres: f32) -> vec4<f32> {
    if metres <= 0.0 { return color; }
    let uv = select(vec2(0.0), input.world.xz / metres, input.normal.y >= 0.0);
    return vec4(color.rgb * textureSample(noise_or_shine, diffuse_sampler, uv).rgb, color.a);
}

fn authored_bloom_alpha(alpha: f32) -> f32 {
    return clamp(alpha * authored_material.bloom_and_tint.x * 0.5, 0.0, 1.0);
}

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

fn far_light_visibility(position: vec3<f32>, alpha: f32, weight: f32) -> f32 {
    let baked_delta = clamp(weight, 0.0, 1.0) * (alpha - 1.0);
    if sunlight.camera_eye.w == 0.0 {
        return 1.0 + baked_delta;
    }

    let clip = (sunlight.terrain_projection * vec4(position, 1.0)).xyz;
    let uv = clip.xy * vec2(0.5, -0.5) + vec2(0.5);
    let edge = abs(uv - vec2(0.5));
    let blend = clamp(8.0 * max(edge.x, edge.y) - 3.0, 0.0, 1.0);
    var dynamic_visibility = 1.0;
    if all(uv >= vec2(0.0)) && all(uv <= vec2(1.0)) && clip.z >= 0.0 && clip.z <= 1.0 {
        // Move the constant normalized caster bias to the comparison.
        dynamic_visibility = textureSampleCompareLevel(
            terrain_shadow_map, terrain_shadow_sampler, uv, clip.z - 1.0e-5,
        );
    }
    return min(mix(dynamic_visibility, 1.0, blend), 1.0 + blend * baked_delta);
}

fn encode_scene_lighting(color: vec3<f32>, bloom_alpha: f32) -> vec4<f32> {
    var weight = bloom_alpha;
    if sunlight.raw_color.z >= 0.0 && sunlight.raw_color.w >= 0.0 {
        let peak = max(color.r, max(color.g, color.b));
        let ramp = max(peak - sunlight.raw_color.z, 0.0) * sunlight.raw_color.w;
        weight = max(weight, min(ramp, 1.0));
    }
    let alpha = select(1.0, weight, sunlight.raw_color.y != 0.0);
    if sunlight.raw_color.x != 0.0 {
        return vec4(color, alpha);
    }
    return vec4(encode_lighting(color).rgb, alpha);
}

fn shade_scene_material(
    input: VertexOutput, color: vec4<f32>, front: bool, visibility: f32, handedness: f32,
    bloom_alpha: f32,
) -> vec4<f32> {
    let lit = shade_material_linear(
        input, color, front, sunlight.toward_light.xyz, visibility, handedness, vec3(0.0),
    );
    if input.world.y < input.waterline { discard; }
    return encode_scene_lighting(lit, bloom_alpha);
}

fn adjusted_probe(rgb: vec3<f32>) -> vec3<f32> {
    return rgb * sunlight.probe_light.x;
}

fn parcel_color(input: VertexOutput, rgb: vec3<f32>) -> vec3<f32> {
    let point = input.world.xz;
    if sunlight.lot_tint.w > 0.0 && all(point >= vec2(0.0)) && all(point <= sunlight.probe_light.yz) {
        return rgb * sunlight.lot_tint.rgb;
    }
    return rgb;
}

// A fragment below this alpha is left out.
var<private> cutout: f32 = 0.3;
// Minus one in the mirrored views of a reflection capture.
var<private> winding: f32 = 1.0;

// The lamps that the lot chose for this object. Each lights the sides that face it.
fn lamp_light(lamps: vec2<f32>, normal: vec3<f32>) -> vec3<f32> {
    var light = vec3(0.0);
    let first = u32(lamps.x);
    for (var i = 0u; i < u32(lamps.y); i++) {
        let lamp = object_lamps[first + i];
        light += lamp.color.rgb * clamp(dot(normal, lamp.direction.xyz), 0.0, 1.0);
    }
    return light;
}

// Lights a main-pass surface with the exterior rig once the diffuse probe exists:
// probe ambient plus the authored sun color times the cosine term.
fn shade_exterior_material(
    input: VertexOutput, color: vec4<f32>, front: bool, visibility: f32,
    direct_subtraction: vec3<f32>,
) -> vec3<f32> {
    let face_normal = winding * cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let lot_normal = select(-normal, normal, front);
    if color.a < cutout { discard; }
    let cosine = max(dot(lot_normal, sunlight.toward_light.xyz), 0.0);
    let lamps = lamp_light(input.lamps, lot_normal);
    if sunlight.diffuse_probe.x <= 0.0 {
        let fallback = 0.58 * cosine * sunlight.sun_color.w;
        return color.rgb * (0.42 * sunlight.probe_light.x + fallback * visibility + lamps)
            - direct_subtraction * fallback;
    }
    let direct = cosine * sunlight.sun_color.rgb;
    let ambient = textureSampleLevel(
        exterior_diffuse_cube, exterior_diffuse_sampler,
        rotate_y(lot_normal, sunlight.diffuse_probe.yz), 0.0,
    ).rgb * sunlight.diffuse_probe.x;
    return color.rgb * (adjusted_probe(ambient) + direct * visibility + lamps)
        - direct_subtraction * direct;
}

// Zero to the power zero is one in the game, and not a number on a modern card.
fn highlight(cosine: f32, power: f32) -> f32 {
    return pow(clamp(cosine, 1e-30, 1.0), power);
}

// A cube of surroundings in a direction, no sharper than the level `sharpest`.
fn surroundings(cube: texture_cube<f32>, mirrored: vec3<f32>, sharpest: f32) -> vec3<f32> {
    let ray = rotate_y(mirrored, sunlight.diffuse_probe.yz);
    // A face of the cube spans two units at the distance one.
    let texels = 0.5 * f32(textureDimensions(cube).x)
        / max(abs(ray.x), max(abs(ray.y), abs(ray.z)));
    let step = texels * max(length(dpdx(ray)), length(dpdy(ray)));
    let level = max(log2(max(step, 1.0)), sharpest);
    return textureSampleLevel(cube, diffuse_sampler, ray, level).rgb;
}

struct Reflection {
    normal: vec3<f32>,
    mirrored: vec3<f32>,
    // The share of the surroundings, more at a low angle.
    share: f32,
}

fn phong_reflection(input: VertexOutput, front: bool) -> Reflection {
    let face_normal = cross(dpdy(input.world), dpdx(input.world));
    let outward = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let normal = select(-outward, outward, front);
    let to_eye = normalize(sunlight.camera_eye.xyz - input.world);
    let facing = dot(normal, to_eye);
    let away = 1.0 - facing;
    let share = clamp(away * away * away + authored_material.shine_probe.x, 0.0, 1.0);
    return Reflection(normal, 2.0 * facing * normal - to_eye, share);
}

// What a Phong surface in a room reflects: one fixed cube, whatever the light of
// the room and the hour. The highlights of the lamps in the room are missing.
fn room_shine(input: VertexOutput, front: bool) -> vec3<f32> {
    let gloss = authored_material.shine;
    if gloss.w < 1.0 { return vec3(0.0); }
    let seen = phong_reflection(input, front);
    let around = surroundings(room_specular_cube, seen.mirrored, authored_material.shine_probe.y);
    return around * seen.share
        * textureSample(noise_or_shine, diffuse_sampler, input.uv).rgb * gloss.rgb;
}

// What a Phong surface outdoors reflects: a highlight of the sun and of each lamp,
// and the captured surroundings, more of them at a low angle. Sun and lamps
// count on their side only, the sun also by its shadow.
fn shine(input: VertexOutput, front: bool, visibility: f32) -> vec3<f32> {
    let gloss = authored_material.shine;
    if gloss.w < 1.0 || sunlight.diffuse_probe.x <= 0.0 { return vec3(0.0); }
    let seen = phong_reflection(input, front);
    let normal = seen.normal;
    let mirrored = seen.mirrored;
    let power = gloss.w - 1.0;
    let sun = sunlight.toward_light.xyz;
    var light = sunlight.sun_color.rgb * clamp(100.0 * dot(normal, sun) * visibility, 0.0, 1.0)
        * highlight(dot(mirrored, sun), power);
    let first = u32(input.lamps.x);
    for (var i = 0u; i < u32(input.lamps.y); i++) {
        let lamp = object_lamps[first + i];
        light += lamp.color.rgb * clamp(100.0 * dot(normal, lamp.direction.xyz), 0.0, 1.0)
            * highlight(dot(mirrored, lamp.direction.xyz), power);
    }
    light += surroundings(exterior_specular_cube, mirrored, authored_material.shine_probe.y)
        * seen.share;
    return light * textureSample(noise_or_shine, diffuse_sampler, input.uv).rgb * gloss.rgb;
}

// Lights a wall top cap like the game's WallTop effect: the exterior light of an
// upward-facing surface (probe sampled along +Y plus the sun color times the
// cosine to +Y), without shadows, then blended with the horizon color by fog.
fn shade_wall_top(input: VertexOutput, color: vec4<f32>) -> vec3<f32> {
    if color.a < 0.3 { discard; }
    let up = vec3(0.0, 1.0, 0.0);
    let light = exterior_lighting(up, up, 1.0);
    let fog = terrain_fog_weight(distance(sunlight.camera_eye.xyz, input.world));
    return mix(color.rgb * light, sunlight.terrain_fog_color.rgb, fog);
}

// The model exported by a capture has normals and UVs but does not
// retain tangents. Derive a frame from the actual deformed triangle.
fn sculpture_lighting(
    input: VertexOutput, front: bool, color: vec3<f32>, visibility: f32, ice: bool,
) -> vec3<f32> {
    let px = dpdx(input.world);
    let py = dpdy(input.world);
    let ux = dpdx(input.uv);
    let uy = dpdy(input.uv);
    let det = ux.x * uy.y - ux.y * uy.x;
    let face = cross(py, px);
    let side = select(-1.0, 1.0, front);
    var normal = side * normalize(select(face, input.normal, dot(input.normal,input.normal) > 0.0001));
    let params = authored_material.bloom_and_tint.yzw;
    if authored_material.alpha_test.w > 0.0 {
        let encoded = textureSample(material_aux, diffuse_sampler, input.uv);
        var bump = encoded.ab * params.x + vec2(params.y);
        if ice || params.x == 0.0 {
            bump = 2.0 * encoded.ab - vec2(1.0);
        }
        let along = (px * uy.y - py * ux.y) * sign(det);
        let tangent = along - normal * dot(normal, along);
        if abs(det) > 1e-10 && dot(tangent, tangent) > 1e-12 {
            let t = normalize(tangent);
            let b = cross(normal, t) * side * sign(det);
            let z = sqrt(max(0.0, 1.0 - dot(bump,bump)));
            normal = normalize(t * bump.x - b * bump.y + normal * z);
        }
    }
    let ambient = exterior_lighting(normal, rotate_y(normal,sunlight.diffuse_probe.yz), visibility);
    let light = select(ambient, 2.0 * input.interior_light, input.interior_flag != 0.0);
    let toward_eye = normalize(sunlight.camera_eye.xyz - input.world);
    let reflected = reflect(-toward_eye,normal);
    let fresnel = 1.0 - clamp(dot(toward_eye, normal), 0.0, 1.0);
    let probe = textureSampleLevel(
        exterior_diffuse_cube, exterior_diffuse_sampler,
        rotate_y(reflected,sunlight.diffuse_probe.yz), 0.0,
    ).rgb * sunlight.diffuse_probe.x;
    if ice {
        let tint = select(vec3(1.0), params, any(params != vec3(0.0)));
        let detail = authored_material.alpha_test.x * (color.r - 0.5);
        return mix(tint * light, probe, clamp(fresnel + detail,0.0,1.0));
    }
    return color * light + probe * (fresnel * fresnel * fresnel);
}

// Changes a tree with the season: leaf color, bare branches and snow.
fn seasonal_color(source: vec4<f32>, input: VertexOutput, front: bool) -> vec4<f32> {
    var color = source;
    // Only tree instances carry a leaf/color blend. Preserve trunk pixels
    // by weighting the green component of the installed diffuse atlas.
    let foliage = clamp((color.g - min(color.r, color.b)) / max(color.g, 0.0001), 0.0, 1.0);
    color = vec4(mix(color.rgb, color.grb, foliage * input.weather.z),
        color.a * (1.0 - foliage * input.weather.y));
    if input.weather.x > 0.0 {
        let upward = clamp(select(-input.normal.y, input.normal.y, front), 0.0, 1.0);
        color = vec4(mix(color.rgb, vec3(1.0), upward * input.weather.x), color.a);
    }
    return color;
}

// Sun, probe, highlight and local fog of an outdoor object.
fn shade_exterior(
    input: VertexOutput, color: vec4<f32>, front: bool, visibility: f32, glow: vec3<f32>,
) -> vec3<f32> {
    return outside_air(
        input,
        shade_exterior_material(input, color, front, visibility, vec3(0.0)) + input.interior_light
            + color.rgb * glow + shine(input, front, visibility),
    );
}

fn outside_air(input: VertexOutput, lit: vec3<f32>) -> vec3<f32> {
    if sunlight.probe_light.w > 0.0 {
        let fog = terrain_fog_weight(distance(sunlight.camera_eye.xyz, input.world));
        return mix(lit, sunlight.terrain_fog_color.rgb, fog);
    }
    return lit;
}

fn scene_color(input: VertexOutput, front: bool) -> vec4<f32> {
    return scene_color_with_glow(input, front, vec3(0.0));
}

// `glow` is the light of the lamps at night from the light map of the world.
fn scene_color_with_glow(input: VertexOutput, front: bool, glow: vec3<f32>) -> vec4<f32> {
    var bloom_alpha = 0.0;
    if sunlight.raw_color.y != 0.0 && authored_material.bloom_and_tint.x > 0.0 {
        let alpha = textureSample(diffuse, material_bloom_sampler, input.uv).a;
        bloom_alpha = authored_bloom_alpha(alpha);
    }
    var color = sample_object_color(input);
    color = seasonal_color(color, input, front);
    let visibility = light_visibility(input.world);
    let lighting = authored_material.alpha_test.z;
    color = roof_color(input, color, -lighting);
    if lighting == 3.0 {
        return encode_scene_lighting(color.rgb, bloom_alpha);
    }
    if lighting == 4.0 || lighting == 5.0 {
        let result = sculpture_lighting(input, front, color.rgb, visibility, lighting == 5.0);
        return encode_scene_lighting(result, bloom_alpha);
    }
    if lighting == 2.0 {
        return encode_scene_lighting(parcel_color(input, shade_wall_top(input, color)), bloom_alpha);
    }
    var lit: vec3<f32>;
    if input.interior_flag != 0.0 {
        // An object inside a room on the minimum shader level (Phong with OPT_INTERIOR):
        // the vertex light is the room's directional term plus its ambient, without the sun
        // or the exterior probe, and the pixel shader doubles the clamped half-scaled light.
        if color.a < cutout { discard; }
        lit = color.rgb * (2.0 * input.interior_light) + room_shine(input, front);
        lit = room_fog(lit, input.world);
    } else if lighting > 0.0 {
        // Room floors and wall sides without a light map (see `shaded_interior`) keep the
        // probe-free model instead of exterior light.
        lit = shade_material_linear(
            input, color, front, sunlight.toward_light.xyz, visibility, 1.0, vec3(0.0),
        );
        lit = room_fog(lit, input.world);
    } else {
        lit = shade_exterior(input, color, front, visibility, glow);
    }
    if input.world.y < input.waterline { discard; }
    return encode_scene_lighting(parcel_color(input, lit), bloom_alpha);
}

@fragment
fn shaded_scene(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return scene_color(input, front);
}

// The original draws the hair of Sims twice: what is dense like any solid surface, then
// the soft edges blended over the scene.
const DENSE_HAIR: f32 = 254.0 / 255.0;

@fragment
fn shaded_hair(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    cutout = DENSE_HAIR - 0.001;
    return scene_color(input, front);
}

// The alpha is the coverage here, the bloom mask of the target stays.
@fragment
fn shaded_hair_edge(
    input: VertexOutput, @builtin(front_facing) front: bool,
) -> @location(0) vec4<f32> {
    let coverage = sample_object_color(input).a;
    // Dense and empty pixels are most of the hair, so they go before the lighting.
    if coverage >= DENSE_HAIR - 0.001 || coverage < 0.002 { discard; }
    cutout = 0.0;
    let color = scene_color(input, front);
    return vec4(color.rgb, coverage);
}

// A part that blends by the alpha of its material.
@fragment
fn shaded_overlay(
    input: VertexOutput, @builtin(front_facing) front: bool,
) -> @location(0) vec4<f32> {
    let coverage = sample_object_color(input).a * input.opacity;
    if coverage < 0.002 { discard; }
    cutout = 0.0;
    let color = scene_color(input, front);
    return vec4(color.rgb, coverage);
}

// GlassForObjects takes no light: its Diffuse colour lies over the scene by its alpha.
// The reflection that the original adds to it is not drawn.
@fragment
fn shaded_glass(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = sample_diffuse(input) * authored_material.bloom_and_tint;
    let coverage = color.a * input.opacity;
    if coverage < 0.002 || input.world.y < input.waterline { discard; }
    return vec4(encode_scene_lighting(color.rgb, 0.0).rgb, coverage);
}

// GlassForRabbitHoles adds the surroundings, half without their colour, and a highlight
// of the sun that no shadow hides. It is clear where it faces the camera.
@fragment
fn shaded_pane(input: VertexOutput) -> @location(0) vec4<f32> {
    if sunlight.diffuse_probe.x <= 0.0 || input.world.y < input.waterline { discard; }
    let face_normal = cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let to_eye = normalize(sunlight.camera_eye.xyz - input.world);
    let facing = dot(normal, to_eye);
    let mirrored = 2.0 * facing * normal - to_eye;
    let around = surroundings(exterior_specular_cube, mirrored, 1.0);
    let sky = mix(around, vec3(dot(around, vec3(0.21, 0.67, 0.12))), 0.5);
    let sun = sunlight.sun_color.rgb * highlight(dot(mirrored, sunlight.toward_light.xyz), 90.0);
    let away = 1.0 - facing;
    let share = clamp(1.5 * away * away * away, 0.0, 1.0) * input.opacity;
    return vec4(encode_scene_lighting((sky + sun) * share, 0.0).rgb, 0.0);
}

// Additive: strongest where the surface faces the camera, weaker beyond a distance.
@fragment
fn shaded_glow(input: VertexOutput) -> @location(0) vec4<f32> {
    if input.world.y < input.waterline { discard; }
    let to_eye = sunlight.camera_eye.xyz - input.world;
    let facing = clamp(dot(normalize(input.normal), normalize(to_eye)), 0.0, 1.0);
    let strength = pow(facing, authored_material.alpha_test.x)
        * min(authored_material.alpha_test.y / max(length(to_eye), 0.0001), 1.0)
        * input.opacity;
    let color = sample_diffuse(input).rgb * authored_material.bloom_and_tint.rgb * strength;
    return vec4(encode_scene_lighting(color, 0.0).rgb, 0.0);
}

@vertex
fn emission_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(9) emission_uv: vec2<f32>, @location(10) interior_light: vec4<f32>,
    @location(11) direct: vec3<f32>, @location(12) direction: vec3<f32>,
    @location(13) waterline: f32, @location(14) rotation: vec4<f32>,
    @location(15) opacity: f32,
) -> VertexOutput {
    var output = instance_vertex(
        position, normal, uv, position_scale, sin_cos, interior_light, direct, direction,
        waterline, rotation, opacity,
    );
    output.secondary_uv = emission_uv;
    return output;
}

// A map lights the surface besides sun and probe: the lit windows of a building.
@fragment
fn shaded_emission(
    input: VertexOutput, @builtin(front_facing) front: bool,
) -> @location(0) vec4<f32> {
    let material = authored_material.bloom_and_tint;
    let emission = textureSample(material_aux, diffuse_sampler, input.secondary_uv).rgb * material.y;
    if input.interior_flag != 0.0 { return scene_color(input, front); }
    let color = seasonal_color(sample_object_color(input), input, front);
    let light = shade_exterior_material(
        input, vec4(vec3(1.0), color.a), front, light_visibility(input.world), vec3(0.0),
    );
    let lit = outside_air(input, color.rgb * (light + emission) + input.interior_light);
    if input.world.y < input.waterline { discard; }
    // The bloom takes the light itself, not the lit colour.
    let brightness = dot(light + emission * (1.0 + material.z), vec3(0.21, 0.67, 0.12));
    let threshold = sunlight.raw_color.z;
    let bloom = select(0.0, clamp(brightness - threshold, 0.0, 1.0), threshold >= 0.0);
    return encode_scene_lighting(parcel_color(input, lit), bloom);
}

@vertex
fn interior_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(9) lightmap_uv: vec2<f32>, @location(14) rotation: vec4<f32>,
) -> VertexOutput {
    return transform_vertex(
        tilt(position, rotation), tilt(normal, rotation), position_scale, sin_cos, uv,
        lightmap_uv, vec2(0.0, 0.3),
    );
}

// Room floors and wall sides on the minimum shader level (InteriorFloor and InteriorWall):
// diffuse times the light map plus its alpha times the room's InteriorBuildingAmbientColor.
// Neither the sun nor the exterior probe reaches these surfaces. The wall-only constant
// factors (material diffuse, highlightMultiplier, vertex factor) are 1 for lot walls here.
@fragment
fn shaded_interior(
    input: VertexOutput, @builtin(front_facing) front: bool,
) -> @location(0) vec4<f32> {
    let color = textureSample(diffuse, diffuse_sampler, input.uv);
    let light = textureSampleLevel(
        material_aux, material_bloom_sampler, input.secondary_uv * authored_material.alpha_test.w, 0.0,
    );
    let ambient = authored_material.bloom_and_tint.yzw;
    // CASRoom has no alpha test, no fog and no bloom of its own.
    if authored_material.alpha_test.z == 0.0 {
        return encode_scene_lighting(color.rgb * (0.25 + light.rgb * ambient), 0.0);
    }
    if authored_material.alpha_test.z >= 2.0 {
        // Roof, ExteriorWall and ExteriorFloors, which stand in daylight. The original
        // draws a floor outdoors with three quarters of its color.
        var share = light.a;
        if authored_material.alpha_test.z == 3.0 { share = 0.5 + 0.5 * light.a; }
        if authored_material.alpha_test.z == 4.0 { share = 0.75; }
        let metres = select(0.0, authored_material.alpha_test.y, authored_material.alpha_test.z == 2.0);
        let base = roof_color(input, color, metres);
        let shaded = vec4(base.rgb * share, color.a);
        let lamps = shaded.rgb * light.rgb * sunlight.diffuse_probe.w;
        let day = shade_exterior_material(
            input, shaded, front, light_visibility(input.world), vec3(0.0),
        );
        return encode_scene_lighting(parcel_color(input, outside_air(input, day + lamps)), 0.0);
    }
    if color.a < 0.3 { discard; }
    var incident = light.rgb + light.a * ambient;
    let flash = authored_material.alpha_test.y;
    var bloom = 0.5 * flash;
    let response = sunlight.black_light[0];
    if authored_material.alpha_test.x > 0.0 && response.x > 0.0 {
        let emission = sunlight.black_light[1];
        let reflectance = clamp(dot(color.rgb, vec3(response.x)) + response.y, 0.0, 1.0);
        let strength = reflectance * dot(incident, vec3(response.z));
        incident = incident * response.w + strength * (emission.yyz - incident * emission.x);
        bloom += strength;
    }
    let rgb = room_fog(mix(color.rgb * incident, color.rgb, flash), input.world);
    return encode_scene_lighting(parcel_color(input, rgb), clamp(bloom, 0.0, 1.0));
}

struct FullBrightOutput {
    @builtin(position) @invariant position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec3<f32>,
}

@vertex
fn fullbright_vertex(
    @location(0) position: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(8) tint: vec3<f32>, @location(14) rotation: vec4<f32>,
) -> FullBrightOutput {
    let vertex = transform_vertex(
        tilt(position, rotation), vec3(0.0), position_scale, sin_cos, uv, uv, vec2(0.0, 0.3),
    );
    return FullBrightOutput(vertex.position, vertex.uv, tint);
}

@fragment
fn shaded_fullbright(input: FullBrightOutput) -> @location(0) vec4<f32> {
    let color = textureSample(diffuse, material_bloom_sampler, input.uv);
    let use_cutout = authored_material.alpha_test.y != 0.0;
    let threshold = select(0.3, authored_material.alpha_test.x, use_cutout);
    if color.a < threshold { discard; }
    let diffuse_rgb = clamp(color.rgb, vec3(0.0), vec3(1.0));
    let lit = diffuse_rgb * input.tint * authored_material.bloom_and_tint.yzw;
    let bloom = select(
        authored_bloom_alpha(color.a),
        clamp(authored_material.bloom_and_tint.x, 0.0, 1.0),
        use_cutout,
    );
    return encode_scene_lighting(lit, bloom);
}

@fragment
fn shaded_probe(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if authored_material.alpha_test.z == 3.0 {
        return encode_scene_lighting(sample_object_color(input).rgb, 0.0);
    }
    let color = roof_color(input, sample_object_color(input), -authored_material.alpha_test.z);
    return shade_capture(input, color, front);
}

// A capture for an hour of the day has its light, any other one that of a model.
fn shade_capture(input: VertexOutput, color: vec4<f32>, front: bool) -> vec4<f32> {
    // Cubemap faces use left-handed views, which reverse winding on screen.
    if sunlight.diffuse_probe.x <= 0.0 {
        return shade_scene_material(input, color, !front, 1.0, -1.0, 0.0);
    }
    winding = -1.0;
    let lit = shade_exterior_material(input, color, !front, 1.0, vec3(0.0));
    if input.world.y < input.waterline { discard; }
    return encode_scene_lighting(lit, 0.0);
}

fn exterior_lighting(lot_normal: vec3<f32>, world_normal: vec3<f32>, visibility: f32) -> vec3<f32> {
    let direct = max(dot(lot_normal, sunlight.toward_light.xyz), 0.0) * visibility;
    let ambient_scale = sunlight.diffuse_probe.x;
    if ambient_scale > 0.0 {
        let ambient = textureSampleLevel(
            exterior_diffuse_cube, exterior_diffuse_sampler, world_normal, 0.0,
        ).rgb * ambient_scale;
        return adjusted_probe(ambient) + direct * sunlight.sun_color.rgb;
    }
    return vec3(0.42 * sunlight.probe_light.x + 0.58 * direct * sunlight.sun_color.w);
}

@fragment
fn shaded_baked_lot(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let albedo = textureSample(diffuse, diffuse_sampler, input.uv);
    // The color of this map is the light of windows and lamps at night.
    let baked = textureSample(material_aux, diffuse_sampler, input.uv);
    let face_normal = select(-1.0, 1.0, front) * cross(dpdy(input.world), dpdx(input.world));
    let lot_normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    if albedo.a < 0.5 { discard; }
    let world_normal = rotate_y(lot_normal, sunlight.diffuse_probe.yz);
    let light = baked.rgb * sunlight.diffuse_probe.w + exterior_lighting(lot_normal, world_normal, 1.0);
    let lit = albedo.rgb * (0.5 + 0.5 * baked.a) * light;
    return encode_scene_lighting(mix(parcel_color(input, lit), sunlight.terrain_fog_color.rgb, input.terrain_fog), 0.0);
}

// What falls dims at most a quarter of the light, over 64 m from 10 m on.
const FALLING_SHARE: f32 = 0.25;
const FALLING_START: f32 = 10.0;
const FALLING_FADE: f32 = 64.0;
// Rooms stay clear up to 40 m and join the fog over the next 32 m.
const ROOM_FOG: vec2<f32> = vec2(40.0, 32.0);

fn air_fog(eye_distance: f32) -> f32 {
    let fog = sunlight.terrain_fog_parameters;
    let falling = clamp((eye_distance - FALLING_START) / FALLING_FADE, 0.0, 1.0)
        * FALLING_SHARE * sunlight.terrain_fog_color.w;
    let air = clamp((eye_distance - fog.x) / (fog.y - fog.x), 0.0, 1.0);
    return clamp(air + falling, 0.0, 1.0);
}

fn terrain_fog_weight(eye_distance: f32) -> f32 {
    let fog = sunlight.terrain_fog_parameters;
    if fog.w == 0.0 {
        return 0.0;
    }
    return pow(air_fog(eye_distance), fog.z);
}

// Only what falls outside brings the fog of the air into a room.
fn room_fog(rgb: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let fog = sunlight.terrain_fog_parameters;
    if fog.w == 0.0 || sunlight.terrain_fog_color.w <= 0.0 {
        return rgb;
    }
    let eye_distance = distance(sunlight.camera_eye.xyz, world);
    let reach = clamp((eye_distance - ROOM_FOG.x) / ROOM_FOG.y, 0.0, 1.0);
    let weight = pow(air_fog(eye_distance) * reach, fog.z);
    return mix(rgb, sunlight.terrain_fog_color.rgb, weight);
}

fn terrain_water_depth(world_y: f32) -> f32 {
    let water = sunlight.terrain_water_parameters;
    if water.w == 0.0 {
        return 0.0;
    }
    // Retain the sign through interpolation so shorelines cross a triangle at sea level.
    return (water.x - world_y) * water.y;
}

fn encode_terrain_fog(lit: vec3<f32>, weight: f32, water_depth: f32, bloom_alpha: f32) -> vec4<f32> {
    let horizon = sunlight.terrain_fog_color.rgb;
    if water_depth > 0.0 {
        if sunlight.terrain_water_parameters.w < 0.0 {
            return encode_scene_lighting(lit, bloom_alpha);
        }
        let tint = mix(horizon, sunlight.terrain_water_color.rgb, clamp(water_depth, 0.0, 1.0));
        let murk = clamp(water_depth * sunlight.terrain_water_parameters.z, 0.0, 1.0);
        return encode_scene_lighting(mix(lit, tint, mix(weight, 1.0, murk)), bloom_alpha);
    }
    if weight > 0.0 {
        return encode_scene_lighting(mix(lit, horizon, weight), bloom_alpha);
    }
    return encode_scene_lighting(lit, bloom_alpha);
}

@vertex
fn terrain_fog_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(14) rotation: vec4<f32>,
) -> VertexOutput {
    var output = transform_vertex(
        tilt(position, rotation), tilt(normal, rotation), position_scale, sin_cos, uv, uv,
        vec2(0.0, 0.3),
    );
    output.terrain_fog = terrain_fog_weight(distance(sunlight.camera_eye.xyz, output.world));
    output.terrain_water_depth = terrain_water_depth(output.world.y);
    return output;
}

@fragment
fn shaded_baked_terrain_fog(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let lit = shade_exterior_material(
        input, sample_diffuse(input), front, light_visibility(input.world), vec3(0.0),
    );
    return encode_terrain_fog(parcel_color(input, lit), input.terrain_fog, input.terrain_water_depth, 1.0);
}

@group(3) @binding(0) var terrain_colors: texture_2d_array<f32>;
@group(3) @binding(1) var terrain_color_sampler: sampler;
@group(3) @binding(2) var terrain_masks: texture_2d_array<f32>;
@group(3) @binding(3) var terrain_mask_sampler: sampler;
// The mask scale, the number of local layers, and the far tile mode.
// A negative scale marks the land beyond the lots.
@group(3) @binding(4) var<uniform> terrain_params: vec4<f32>;

struct WorldPaintChunk {
    // World origin, source layer count, and first mask array layer.
    info: vec4<u32>,
    colors: array<vec4<u32>, 3>,
}

struct WorldPaint {
    transform: vec4<f32>,
    shape: vec4<f32>,
    chunks: array<WorldPaintChunk, 4>,
    far_layers: vec4<u32>,
    light_layers: vec4<u32>,
    light_params: vec4<f32>,
    normal_layers: vec4<u32>,
}

@group(3) @binding(5) var world_paint_colors: texture_2d_array<f32>;
@group(3) @binding(6) var world_paint_masks: texture_2d_array<f32>;
@group(3) @binding(7) var<uniform> world_paint: WorldPaint;
@group(3) @binding(8) var world_composite_sampler: sampler;
@group(3) @binding(9) var world_far_colors: texture_2d_array<f32>;
@group(3) @binding(10) var world_far_lights: texture_2d_array<f32>;
@group(3) @binding(11) var world_far_normals: texture_2d_array<f32>;

@vertex
fn terrain_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(14) rotation: vec4<f32>,
) -> VertexOutput {
    var output = transform_vertex(
        tilt(position, rotation), tilt(normal, rotation), position_scale, sin_cos, uv, uv,
        vec2(0.0, 0.3),
    );
    let eye_distance = distance(sunlight.camera_eye.xyz, output.world);
    output.far_light_weight = world_paint.light_params.x - eye_distance;
    output.terrain_fog = terrain_fog_weight(eye_distance);
    output.terrain_water_depth = terrain_water_depth(output.world.y);
    return output;
}

// LAMP_TILE_COLUMNS of the instances.
const lamp_tile_columns = 1024u;

struct WorldPaintSample {
    color: vec3<f32>,
    visibility_subtraction: f32,
    // Lighting multiplier for the mapped world color, with an enable flag in W.
    mapped_lighting: vec4<f32>,
    far_world: bool,
    // Light of the lamps at night.
    glow: vec3<f32>,
}

// The color of the light map is the light of the lamps at night.
fn lamp_glow(light: vec3<f32>) -> vec3<f32> {
    return light * sunlight.diffuse_probe.w;
}

fn far_terrain_normal(sampled: vec4<f32>) -> vec3<f32> {
    let world_xz = 2.0 * sampled.ag - vec2(256.0 / 255.0);
    let up = sqrt(clamp(1.0 - dot(world_xz, world_xz), 0.0, 1.0));
    return vec3(world_xz.x, up, world_xz.y);
}

fn far_terrain_lighting(world_normal: vec3<f32>, visibility: f32) -> vec3<f32> {
    let lot_normal = vec3(
        dot(world_normal.xz, world_paint.transform.zw),
        world_normal.y,
        dot(world_normal.xz, world_paint.shape.xy),
    );
    return exterior_lighting(lot_normal, world_normal, visibility);
}

// The light along the normal map of a chunk, or zeros without a map.
fn mapped_terrain_lighting(
    normal_layer: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, visibility: f32,
    glow: vec3<f32>,
) -> vec4<f32> {
    if normal_layer == 0xffffffffu { return vec4(0.0); }
    let encoded = textureSampleGrad(
        world_far_normals, world_composite_sampler, uv, normal_layer, dx, dy,
    );
    return vec4(far_terrain_lighting(far_terrain_normal(encoded), visibility) + glow, 1.0);
}

fn sample_far_world(
    input: VertexOutput, index: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>,
    use_far_light: bool, ordinary_visibility: f32, use_far_normals: bool,
) -> WorldPaintSample {
    let far_layer = world_paint.far_layers[index];
    let light_layer = world_paint.light_layers[index];
    var world_visibility = ordinary_visibility;
    var glow = vec3(0.0);
    if light_layer != 0xffffffffu && (use_far_light || sunlight.diffuse_probe.w > 0.0) {
        let light = textureSampleGrad(
            world_far_lights, world_composite_sampler, uv, light_layer, dx, dy,
        );
        glow = lamp_glow(light.rgb);
        if use_far_light {
            world_visibility = far_light_visibility(input.world, light.a, input.far_light_weight);
        }
    }
    var color: vec3<f32>;
    if far_layer != 0xffffffffu {
        color = textureSampleGrad(
            world_far_colors, world_composite_sampler, uv, far_layer, dx, dy,
        ).rgb;
    } else {
        color = textureSampleGrad(
            world_paint_colors, world_composite_sampler, uv, world_paint.chunks[index].colors[0].x, dx, dy,
        ).rgb;
    }
    var mapped_lighting = vec4(0.0);
    if use_far_normals {
        mapped_lighting = mapped_terrain_lighting(
            world_paint.normal_layers[index], uv, dx, dy, world_visibility, glow,
        );
    }
    return WorldPaintSample(
        color, ordinary_visibility - world_visibility, mapped_lighting, true, glow,
    );
}

fn min_footprint(gradient: vec2<f32>, minimum: f32) -> vec2<f32> {
    let length = length(gradient);
    if minimum <= 0.0 || length >= minimum {
        return gradient;
    }
    if length == 0.0 {
        return vec2(minimum, 0.0);
    }
    return gradient * (minimum / length);
}

fn sample_world_paint(
    input: VertexOutput, base: vec3<f32>, use_far_light: bool, ordinary_visibility: f32,
    use_far_normals: bool,
) -> WorldPaintSample {
    let lot = input.world.xz;
    let world = world_paint.transform.xy
        + lot.x * world_paint.transform.zw + lot.y * world_paint.shape.xy;
    let uv = world * 0.125;
    // Low-detail chunks bake their color layers, so the footprint never drops below a baked texel.
    let baked = world_paint.light_params.y * 0.125;
    let dx = min_footprint(dpdx(uv), baked);
    let dy = min_footprint(dpdy(uv), baked);
    let composite_dx = dpdx(world / 256.0);
    let composite_dy = dpdy(world / 256.0);
    for (var index = 0u; index < u32(world_paint.shape.w); index += 1u) {
        let chunk = world_paint.chunks[index];
        let local = world - vec2<f32>(chunk.info.xy);
        if all(local >= vec2<f32>(0.0)) && all(local < vec2<f32>(256.0)) {
            let chunk_uv = local / 256.0;
            if chunk.info.z == 0u {
                return sample_far_world(
                    input, index, chunk_uv, composite_dx, composite_dy, use_far_light,
                    ordinary_visibility, use_far_normals,
                );
            }
            var color = vec3<f32>(0.0);
            for (var layer = 0u; layer < chunk.info.z; layer += 1u) {
                let slot = layer % 4u;
                let mask = textureSampleLevel(
                    world_paint_masks, terrain_mask_sampler, chunk_uv, chunk.info.w + layer / 4u, 0.0,
                )[slot];
                if mask > -1.0 {
                    let color_index = world_paint.chunks[index].colors[layer / 4u][slot];
                    let source = textureSampleGrad(
                        world_paint_colors, terrain_color_sampler, uv, color_index, dx, dy,
                    );
                    color = mix(color, source.rgb, clamp(4.0 * (source.a + mask), 0.0, 1.0));
                }
            }
            let light_layer = world_paint.light_layers[index];
            var glow = vec3(0.0);
            if light_layer != 0xffffffffu && sunlight.diffuse_probe.w > 0.0 {
                glow = lamp_glow(textureSampleGrad(
                    world_far_lights, world_composite_sampler, chunk_uv, light_layer,
                    composite_dx, composite_dy,
                ).rgb);
            }
            // The ground of a lot keeps the normals of its vertices.
            var mapped_lighting = vec4(0.0);
            if use_far_normals && terrain_params.x < 0.0 {
                mapped_lighting = mapped_terrain_lighting(
                    world_paint.normal_layers[index], chunk_uv, composite_dx, composite_dy,
                    ordinary_visibility, glow,
                );
            }
            return WorldPaintSample(
                color * world_paint.shape.z, 0.0, mapped_lighting, false, glow,
            );
        }
    }
    return WorldPaintSample(base, 0.0, vec4(0.0), false, vec3(0.0));
}

struct TerrainPaintSample {
    color: vec4<f32>,
    direct_subtraction: vec3<f32>,
    mapped_light: vec3<f32>,
    far_world: bool,
}

fn sample_terrain_paint(
    input: VertexOutput, use_far_light: bool, ordinary_visibility: f32, use_far_normals: bool,
) -> TerrainPaintSample {
    if terrain_params.w != 0.0 {
        // The authored mesh has exact tile UVs and a single atlas layer.
        let world = sample_far_world(
            input, 0u, input.uv, dpdx(input.uv), dpdy(input.uv), use_far_light,
            ordinary_visibility, use_far_normals,
        );
        if world.mapped_lighting.w != 0.0 {
            let mapped_light = world.color * world.mapped_lighting.rgb;
            return TerrainPaintSample(vec4(0.0, 0.0, 0.0, 1.0), vec3(0.0), mapped_light, true);
        }
        return TerrainPaintSample(
            vec4(world.color, 1.0), world.color * world.visibility_subtraction,
            world.color * world.glow, true,
        );
    }
    let meters = input.world.xz;
    let color_uv = meters * 0.125;
    let dx = dpdx(color_uv);
    let dy = dpdy(color_uv);
    let base = textureSample(diffuse, diffuse_sampler, input.uv);
    let world = sample_world_paint(input, base.rgb, use_far_light, ordinary_visibility, use_far_normals);
    var world_color = world.color;
    var weighted_color = vec3<f32>(0.0);
    let count = u32(terrain_params.z);
    for (var first = 0u; first < count; first += 4u) {
        let weights = textureSampleLevel(
            terrain_masks, terrain_mask_sampler, meters * terrain_params.xy, first / 4u, 0.0,
        );
        var added = vec3<f32>(0.0);
        for (var channel = 0u; channel < min(4u, count - first); channel += 1u) {
            let weight = weights[channel];
            if weight > 0.0 {
                let color = textureSampleGrad(
                    terrain_colors, terrain_color_sampler, color_uv, first + channel, dx, dy,
                );
                added += color.rgb * weight;
            }
        }
        // Each group blends over the previous result, including any surviving world color.
        let remaining = 1.0 - clamp(dot(weights, vec4<f32>(1.0)), 0.0, 1.0);
        weighted_color = min(added + weighted_color * remaining, vec3(1.0));
        world_color = min(world_color * remaining, vec3(1.0) - weighted_color);
    }
    let color = vec4(min(weighted_color + world_color, vec3(1.0)), base.a);
    // Replace cascade visibility only for the world contribution that survives the paint blend.
    let visible_world = min(world_color, max(vec3(1.0) - weighted_color, vec3(0.0)));
    if world.mapped_lighting.w != 0.0 {
        // Light the mapped world contribution separately from the local paint.
        let painted_color = vec4(color.rgb - visible_world, color.a);
        let mapped_light = visible_world * world.mapped_lighting.rgb + painted_color.rgb * world.glow;
        return TerrainPaintSample(painted_color, vec3(0.0), mapped_light, world.far_world);
    }
    return TerrainPaintSample(
        color, visible_world * world.visibility_subtraction, color.rgb * world.glow, world.far_world,
    );
}

@fragment
fn shaded_terrain_scene(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let visibility = light_visibility(input.world);
    // An atlas tile still uses its baked visibility when no terrain projection was prepared.
    let use_far_light = terrain_params.w != 0.0
        || sunlight.toward_light.w == 0.0 || sunlight.camera_eye.w != 0.0;
    let terrain = sample_terrain_paint(input, use_far_light, visibility, true);
    let lit = shade_exterior_material(
        input, terrain.color, front, visibility, terrain.direct_subtraction,
    );
    // The terrain bloom pipeline multiplies destination alpha by this factor.
    let bloom_alpha = select(1.0, 0.0, terrain.far_world);
    return encode_terrain_fog(
        parcel_color(input, lit + terrain.mapped_light), input.terrain_fog, input.terrain_water_depth, bloom_alpha,
    );
}

// The light of the lamps at a place of the world, from the map of its chunk.
fn street_glow(input: VertexOutput) -> vec3<f32> {
    let lot = input.world.xz;
    let world = world_paint.transform.xy
        + lot.x * world_paint.transform.zw + lot.y * world_paint.shape.xy;
    let dx = dpdx(world / 256.0);
    let dy = dpdy(world / 256.0);
    if sunlight.diffuse_probe.w <= 0.0 { return vec3(0.0); }
    for (var index = 0u; index < u32(world_paint.shape.w); index += 1u) {
        let local = world - vec2<f32>(world_paint.chunks[index].info.xy);
        // A street ends at the edge of its chunk, up to the rounding of its place.
        if all(local >= vec2(-0.5)) && all(local < vec2(256.5)) {
            let layer = world_paint.light_layers[index];
            if layer == 0xffffffffu { return vec3(0.0); }
            return lamp_glow(textureSampleGrad(
                world_far_lights, world_composite_sampler, local / 256.0, layer, dx, dy,
            ).rgb);
        }
    }
    return vec3(0.0);
}

@fragment
fn shaded_street(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return scene_color_with_glow(input, front, street_glow(input));
}

// The same light on the picture of a tree. All chunks share the array of maps, so the
// instance names its layer and the chunk under its root.
fn billboard_glow(input: VertexOutput) -> vec3<f32> {
    let lot = input.world.xz;
    let world = (world_paint.transform.xy
        + lot.x * world_paint.transform.zw + lot.y * world_paint.shape.xy) / 256.0;
    let dx = dpdx(world);
    let dy = dpdy(world);
    if input.lamps.y >= 0.0 || sunlight.diffuse_probe.w <= 0.0 { return vec3(0.0); }
    let chunk = u32(-input.lamps.y) - 1u;
    let origin = vec2(f32(chunk % lamp_tile_columns), f32(chunk / lamp_tile_columns));
    return lamp_glow(textureSampleGrad(
        world_far_lights, world_composite_sampler,
        clamp(world - origin, vec2(0.0), vec2(1.0)), u32(input.lamps.x), dx, dy,
    ).rgb);
}

@fragment
fn shaded_billboard(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return scene_color_with_glow(input, front, billboard_glow(input));
}

@fragment
fn shaded_terrain_probe(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade_capture(input, sample_terrain_paint(input, false, 1.0, false).color, front);
}

// MeteorShadow uses the animated silhouette in light space at a fixed
// normalized depth. The model's ordinary diffuse and alpha are irrelevant.
@vertex
fn meteor_shadow(
    @location(0) position: vec3<f32>, @location(3) position_scale: vec4<f32>,
    @location(10) x: vec4<f32>, @location(11) y: vec3<f32>, @location(12) z: vec3<f32>,
) -> @builtin(position) vec4<f32> {
    let basis = mat3x3<f32>(x.xyz, y, z);
    let world = position_scale.xyz + position_scale.w * (basis * position);
    let projected = view_projection * vec4(world, 1.0);
    return vec4(projected.xy, 0.001 * projected.w, projected.w);
}

@fragment
fn shadow_caster(input: VertexOutput) {
    let color = authored_color(textureSample(diffuse, diffuse_sampler, input.uv));
    if color.a < input.billboard.y {
        discard;
    }
}
