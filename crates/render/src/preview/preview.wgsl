// Several programs draw one surface twice and compare its depth with itself. So
// the place is invariant here and in the outputs of what lies on such surfaces.
struct VertexOutput {
    @builtin(position) @invariant position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) secondary_uv: vec2<f32>,
    @location(4) @interpolate(flat) billboard: vec2<f32>,
    @location(5) far_light_weight: f32,
    @location(6) terrain_fog: f32,
    @location(7) terrain_water_depth: f32,
    // Per-vertex Phong light and the instance's room membership.
    @location(8) interior_light: vec3<f32>,
    @location(9) @interpolate(flat) interior_flag: f32,
    @location(10) @interpolate(flat) waterline: f32,
    @location(11) @interpolate(flat) weather: vec3<f32>,
    // Of the whole object, for the parts that mix with the scene.
    @location(12) @interpolate(flat) opacity: f32,
    // Outdoors: the first lamp of the object in the list of the scene and their number.
    @location(13) @interpolate(flat) lamps: vec2<f32>,
}

@group(0) @binding(0) var<uniform> view_projection: mat4x4<f32>;
@group(1) @binding(0) var diffuse: texture_2d<f32>;
@group(1) @binding(1) var diffuse_sampler: sampler;
struct AuthoredMaterial {
    bloom_and_tint: vec4<f32>,
    alpha_test: vec4<f32>,
    // Factor of the diffuse map, and one plus the alpha of the map below which the
    // surface has holes. Zero for a material without either.
    diffuse_use: vec4<f32>,
    // Factor of the reflection and one plus the exponent of the highlight. Zero without.
    shine: vec4<f32>,
    // Share of the surroundings seen straight on, and the sharpest level of their cube.
    shine_probe: vec4<f32>,
}
@group(1) @binding(4) var<uniform> authored_material: AuthoredMaterial;
@group(1) @binding(6) var material_aux: texture_2d<f32>;

// How much nearer to the camera than its place a surface is drawn, in clip
// space. A pipeline for the rugs sets it: the step of one layer.
override nearer: f32 = 0.0;

// The rugs under this one, from the waterline of its instance, which cuts
// nothing at these heights. A world without layers has the lowest number.
fn rug_steps(waterline: f32) -> f32 {
    let under = waterline / -1000000.0;
    return 1.0 + select(0.0, under, under >= 1.0 && under < 1000.0);
}

fn rotate_y(v: vec3<f32>, sin_cos: vec2<f32>) -> vec3<f32> {
    return vec3(sin_cos.y * v.x + sin_cos.x * v.z, v.y, sin_cos.y * v.z - sin_cos.x * v.x);
}

// Rotates by a unit quaternion (x, y, z, w). The identity returns v unchanged.
fn tilt(v: vec3<f32>, q: vec4<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn transform_vertex(
    position: vec3<f32>, normal: vec3<f32>, position_scale: vec4<f32>, sin_cos: vec2<f32>,
    uv: vec2<f32>, secondary_uv: vec2<f32>, billboard: vec2<f32>,
) -> VertexOutput {
    let world = position_scale.xyz + position_scale.w * rotate_y(position, sin_cos);
    var world_normal = rotate_y(normal, sin_cos);
    let horizontal_squared = dot(sin_cos, sin_cos);
    // A vertically scaled post uses reciprocal horizontal coefficients.
    // Apply the inverse transpose for its normals, preserving zero vectors.
    if abs(horizontal_squared - 1.0) > 0.00001 && dot(normal, normal) > 0.0 {
        world_normal.y *= horizontal_squared;
        world_normal = normalize(world_normal);
    }
    return VertexOutput(
        view_projection * vec4<f32>(world, 1.0),
        world_normal,
        uv,
        world,
        secondary_uv,
        billboard,
        0.0,
        0.0,
        0.0,
        vec3(0.0),
        0.0,
        -3.4028234e38,
        vec3(0.0),
        1.0,
        vec2(0.0),
    );
}

// A single atlas user selects billboard_vertex for the entire instance stream,
// including regular meshes. Both entry points must preserve their Phong light.
fn object_light(
    normal: vec3<f32>, ambient: vec3<f32>, direct: vec3<f32>, direction: vec3<f32>,
) -> vec3<f32> {
    let light = ambient + direct * dot(normal, direction);
    return clamp(0.5 * light, vec3(0.0), vec3(1.0));
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(10) interior_light: vec4<f32>,
    @location(11) direct: vec3<f32>, @location(12) direction: vec3<f32>,
    @location(13) waterline: f32, @location(14) rotation: vec4<f32>,
    @location(15) opacity: f32,
) -> VertexOutput {
    return instance_vertex(
        position, normal, uv, position_scale, sin_cos, interior_light, direct, direction,
        waterline, rotation, opacity,
    );
}

fn instance_vertex(
    position: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, position_scale: vec4<f32>,
    sin_cos: vec2<f32>, interior_light: vec4<f32>, direct: vec3<f32>, direction: vec3<f32>,
    waterline: f32, rotation: vec4<f32>, opacity: f32,
) -> VertexOutput {
    var output = transform_vertex(
        tilt(position, rotation), tilt(normal, rotation), position_scale, sin_cos, uv, uv,
        vec2(0.0, 0.3),
    );
    output.waterline = waterline;
    output.opacity = opacity;
    if interior_light.w == 0.0 {
        output.interior_light = interior_light.rgb;
        output.weather = direct;
        output.lamps = direction.xy;
    } else {
        output.interior_light = object_light(output.normal, interior_light.rgb, direct, direction);
    }
    output.interior_flag = interior_light.w;
    output.position.z -= nearer * rug_steps(waterline);
    return output;
}

@vertex
fn billboard_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(5) primary_uv: vec4<f32>, @location(6) secondary_uv: vec4<f32>,
    @location(7) billboard: vec2<f32>, @location(10) interior_light: vec4<f32>,
    @location(11) direct: vec3<f32>, @location(12) direction: vec3<f32>,
    @location(13) waterline: f32, @location(14) rotation: vec4<f32>,
) -> VertexOutput {
    var output = transform_vertex(
        tilt(position, rotation),
        tilt(normal, rotation),
        position_scale,
        sin_cos,
        mix(primary_uv.xy, primary_uv.zw, uv),
        mix(secondary_uv.xy, secondary_uv.zw, uv),
        billboard,
    );
    if interior_light.w == 0.0 {
        output.interior_light = interior_light.rgb;
        output.weather = direct;
        output.lamps = direction.xy;
    } else {
        output.interior_light = object_light(output.normal, interior_light.rgb, direct, direction);
    }
    output.interior_flag = interior_light.w;
    output.position.z -= nearer * rug_steps(waterline);
    return output;
}

@fragment
fn surface(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(input, front, normalize(vec3(0.45, 0.82, 0.55)), 1.0);
}

fn shade(input: VertexOutput, front: bool, light: vec3<f32>, visibility: f32) -> vec4<f32> {
    return shade_oriented(input, front, light, visibility, 1.0);
}

fn sample_diffuse(input: VertexOutput) -> vec4<f32> {
    let primary = textureSample(diffuse, diffuse_sampler, input.uv);
    let dx = dpdx(input.secondary_uv);
    let dy = dpdy(input.secondary_uv);
    if input.billboard.x > 0.0 {
        let secondary = textureSampleGrad(diffuse, diffuse_sampler, input.secondary_uv, dx, dy);
        return mix(primary, secondary, input.billboard.x);
    }
    return primary;
}

// The tests for coverage that follow see one or zero where the material has a rule.
fn authored_color(color: vec4<f32>) -> vec4<f32> {
    let diffuse_use = authored_material.diffuse_use;
    if diffuse_use.w == 0.0 { return color; }
    return vec4(color.rgb * diffuse_use.rgb, select(0.0, 1.0, 1.0 + color.a >= diffuse_use.w));
}

// An object overlay shares the diffuse UVs. Its alpha interpolates all
// four channels before the existing lighting and cutout tests.
fn sample_object_color(input: VertexOutput) -> vec4<f32> {
    let base = authored_color(sample_diffuse(input));
    if authored_material.alpha_test.w < 0.0 {
        let layer = textureSample(material_aux, diffuse_sampler, input.uv);
        let color = mix(base, layer, layer.a);
        // The holes of the material stay under the dirt.
        return vec4(color.rgb, select(color.a, base.a, authored_material.diffuse_use.w != 0.0));
    }
    return base;
}

fn shade_oriented(
    input: VertexOutput, front: bool, light: vec3<f32>, visibility: f32, handedness: f32,
) -> vec4<f32> {
    return shade_material(input, sample_object_color(input), front, light, visibility, handedness);
}

fn shade_material(
    input: VertexOutput, color: vec4<f32>, front: bool, light: vec3<f32>,
    visibility: f32, handedness: f32,
) -> vec4<f32> {
    return encode_lighting(
        shade_material_linear(input, color, front, light, visibility, handedness, vec3(0.0)),
    );
}

fn shade_material_linear(
    input: VertexOutput, color: vec4<f32>, front: bool, light: vec3<f32>,
    visibility: f32, handedness: f32, direct_subtraction: vec3<f32>,
) -> vec3<f32> {
    let face_normal = handedness * cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let visible_normal = select(-normal, normal, front);
    let direct = 0.58 * max(0.0, dot(visible_normal, light));
    if color.a < 0.3 { discard; }
    return color.rgb * (0.42 + direct * visibility) - direct_subtraction * direct;
}

fn encode_lighting(color: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)), 1.0);
}

@fragment
fn wire() -> @location(0) vec4<f32> {
    return vec4<f32>(0.45, 0.80, 0.94, 1.0);
}

@group(1) @binding(2) var mirror_probe: texture_cube<f32>;
@group(1) @binding(3) var mirror_sampler: sampler;
@group(2) @binding(3) var<uniform> mirror_eye_and_yaw: vec4<f32>;

fn sample_mirror(input: VertexOutput) -> vec3<f32> {
    let face_normal = cross(dpdy(input.world), dpdx(input.world));
    let normal = normalize(select(face_normal, input.normal, dot(input.normal, input.normal) > 0.0001));
    let direction = reflect(normalize(input.world - mirror_eye_and_yaw.xyz), normal);
    let yaw = mirror_eye_and_yaw.w;
    let probe_direction = rotate_y(direction, vec2(sin(yaw), cos(yaw)));
    // The installed fallback probe stores RGB directly, without an sRGB sampler decode.
    return textureSample(mirror_probe, mirror_sampler, probe_direction).rgb;
}

@fragment
fn mirror_surface(input: VertexOutput) -> @location(0) vec4<f32> {
    return vec4(sample_mirror(input), 1.0);
}

@fragment
fn mirror_surface_exterior(input: VertexOutput) -> @location(0) vec4<f32> {
    let luma = dot(sample_mirror(input), vec3(0.21, 0.67, 0.12));
    return vec4(vec3(luma), 1.0);
}
