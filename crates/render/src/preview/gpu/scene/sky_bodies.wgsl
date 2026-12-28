// The stars, the sun, the moon and the clouds before the dome of sky.wgsl.
@group(2) @binding(0) var star_noise: texture_cube<f32>;
@group(2) @binding(1) var star_field: texture_2d<f32>;
@group(2) @binding(2) var moon_surface: texture_2d<f32>;
@group(2) @binding(3) var moon_normals: texture_2d<f32>;
@group(2) @binding(4) var sun_glow: texture_2d<f32>;
@group(2) @binding(5) var moon_glow: texture_2d<f32>;
@group(2) @binding(6) var cloud_noise: texture_2d<f32>;
@group(2) @binding(7) var clamped: sampler;
@group(2) @binding(8) var repeated: sampler;
@group(2) @binding(9) var smooth_mips: sampler;

const MOON_GLOW: vec3<f32> = vec3(0.2, 0.25, 0.33);
const CLOUD_RINGS: u32 = 8u;
const CLOUD_SIDES: u32 = 32u;

// Stars only show where the sky is darker than they are. `dimming` is what the
// sky takes from them.
fn starlight(input: SkyVertex, ray: SkyRay, dimming: f32) -> f32 {
    let noise = textureSample(star_noise, clamped, turned(ray.world_direction)).r;
    let field = textureSample(star_field, repeated, input.face_uv * 1.3).r;
    return clamp(field * noise + sky.sun_and_stars.w - dimming, 0.0, 1.0);
}

@fragment
fn starry_sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let ray = sky_ray(input);
    let color = sky_gradient_color(ray.local_direction);
    let stars = starlight(input, ray, 1.0 + color.r + color.g + color.b);
    if ray.clip_distance < 0.0 { discard; }
    return vec4(color + stars, sky.sun_and_bloom.w);
}

@fragment
fn reflect_starry_sky_color(input: SkyVertex) -> @location(0) vec4<f32> {
    let ray = sky_ray(input);
    let color = reflected_sky(ray);
    let stars = starlight(input, ray, 1.3 + color.r + color.g + color.b);
    if ray.clip_distance < 0.0 { discard; }
    return vec4(color + stars, 1.0);
}

struct BodyVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) clip_xyw: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
}

// A square that faces the middle of the dome from the given direction.
fn body(index: u32, toward: vec3<f32>, size: f32) -> BodyVertex {
    let corners = array(
        vec2(-1.0, 1.0), vec2(1.0, 1.0), vec2(-1.0, -1.0),
        vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(1.0, -1.0),
    );
    let corner = corners[index];
    let facing = -toward;
    let side = normalize(cross(vec3(0.0, 1.0, 0.0), facing));
    let up = cross(facing, side);
    let offset = 48000.0 * (toward + size * (corner.x * side + corner.y * up));
    let clip = sky_clip(offset);
    let uv = vec2(corner.x, -corner.y) * 0.5 + 0.5;
    return BodyVertex(clip.xyww, clip.xyw, uv, sky_world(offset));
}

fn toward_sun() -> vec3<f32> {
    return to_world(sky.sun_and_bloom.xyz);
}

@vertex
fn sun_vertex(@builtin(vertex_index) index: u32) -> BodyVertex {
    return body(index, toward_sun(), sky.sizes.x);
}

@vertex
fn sun_halo_vertex(@builtin(vertex_index) index: u32) -> BodyVertex {
    return body(index, toward_sun(), sky.sizes.y);
}

@vertex
fn moon_vertex(@builtin(vertex_index) index: u32) -> BodyVertex {
    return body(index, -toward_sun(), sky.sizes.z);
}

@vertex
fn moon_halo_vertex(@builtin(vertex_index) index: u32) -> BodyVertex {
    return body(index, -toward_sun(), sky.sizes.w);
}

@fragment
fn sun_color(input: BodyVertex) -> @location(0) vec4<f32> {
    if sea_distance(sky_far(input.clip_xyw)) < 0.0 { discard; }
    let disc = clamp(1.0 - 2.0 * length(input.uv - 0.5), 0.0, 1.0);
    return vec4(disc * sky.sun_and_stars.rgb, disc);
}

@fragment
fn sun_halo_color(input: BodyVertex) -> @location(0) vec4<f32> {
    let glow = textureSample(sun_glow, clamped, input.uv).r;
    if sea_distance(sky_far(input.clip_xyw)) < 0.0 { discard; }
    return vec4(sky.halo_and_moon.rgb, glow);
}

@fragment
fn moon_halo_color(input: BodyVertex) -> @location(0) vec4<f32> {
    let glow = textureSample(moon_glow, clamped, input.uv).r;
    if sea_distance(sky_far(input.clip_xyw)) < 0.0 { discard; }
    return vec4(MOON_GLOW, glow);
}

@fragment
fn moon_color(input: BodyVertex) -> @location(0) vec4<f32> {
    let surface = textureSample(moon_surface, smooth_mips, input.uv);
    let normal = 2.0 * textureSample(moon_normals, clamped, input.uv).b - 1.0;
    if sea_distance(sky_far(input.clip_xyw)) < 0.0 { discard; }
    // The rim fades into the sky behind it, and the picture is clear round it.
    let light = clamp(2.0 * normal, 0.0, 1.0) * sky.halo_and_moon.w;
    let behind = sky_gradient_color(to_scene(normalize(input.world)));
    return vec4(mix(behind, surface.rgb, light), surface.a);
}

struct CloudVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) lower_uv: vec2<f32>,
    @location(1) upper_uv: vec2<f32>,
    @location(2) shadow_uv: vec2<f32>,
    // Then how much of the clouds shows, and how low they stand.
    @location(3) lower: vec4<f32>,
    @location(4) upper: vec4<f32>,
}

@vertex
fn cloud_vertex(@builtin(vertex_index) index: u32) -> CloudVertex {
    let fades = array(1.0, 1.0, 1.0, 1.0, 220.0 / 255.0, 160.0 / 255.0, 64.0 / 255.0, 0.0);
    let corners = array(
        vec2(0u, 0u), vec2(1u, 0u), vec2(0u, 1u),
        vec2(0u, 1u), vec2(1u, 0u), vec2(1u, 1u),
    );
    let cell = index / 6u;
    let place = corners[index % 6u] + vec2(cell / CLOUD_SIDES, cell % CLOUD_SIDES);
    let slope = 1.5707964 - 0.137445 * f32(place.x);
    let around = 0.19634955 * f32(place.y % CLOUD_SIDES);
    let radius = 12000.0 * cos(slope);
    let shell = vec3(radius * cos(around), 2500.0 * sin(slope) - 140.0, radius * sin(around));
    let uv = shell.xz / 12000.0;
    let view = normalize(shell * vec3(1.0, 1.75, 1.0));
    let sunward = clamp(dot(view, toward_sun()), 0.0, 1.0);
    let low = 1.0 - clamp(view.y, 0.0, 1.0);
    var colors: array<vec3<f32>, 2>;
    for (var layer = 0; layer < 2; layer += 1) {
        let tints = sky.clouds[layer].tints;
        let above = mix(tints[0], tints[1], sunward);
        let horizon = mix(tints[2], tints[3], sunward);
        colors[layer] = mix(above, horizon, low).rgb;
    }
    let upper_uv = uv + sky.clouds[1].numbers.xy;
    let clip = sky_clip(shell - vec3(0.0, 1300.0, 0.0));
    return CloudVertex(
        clip.xyww,
        2.0 * uv + sky.clouds[0].numbers.xy,
        upper_uv,
        upper_uv - uv / 8.0,
        // The colours of a vertex end at one, that of the shadow does not.
        vec4(clamp(colors[0], vec3(0.0), vec3(1.0)), fades[place.x]),
        vec4(clamp(colors[1], vec3(0.0), vec3(1.0)), low),
    );
}

fn cloud_cover(noise: f32, layer: i32) -> f32 {
    let numbers = sky.clouds[layer].numbers;
    let above = 255.0 * clamp(noise - numbers.z, 0.0, 1.0);
    return 1.0 - pow(max(numbers.w, 1e-6), above);
}

fn clouds(input: CloudVertex) -> vec4<f32> {
    let lower = cloud_cover(textureSample(cloud_noise, repeated, input.lower_uv).r, 0);
    let upper = cloud_cover(textureSample(cloud_noise, repeated, input.upper_uv).r, 1);
    let depth = textureSample(cloud_noise, repeated, input.shadow_uv).r;
    let low = input.upper.w;
    let shadow = mix(0.35 * upper * upper, 0.65 * depth * depth, low);
    let upper_color = mix(input.upper.rgb, sky.clouds[1].tints[4].rgb, shadow);
    let cover = lower * (1.0 - upper) + upper;
    return vec4(mix(input.lower.rgb, upper_color, upper), cover * input.lower.w);
}

@fragment
fn cloud_color(input: CloudVertex) -> @location(0) vec4<f32> {
    return clouds(input);
}

// Thick clouds do not bloom.
@fragment
fn cloud_shade(input: CloudVertex) -> @location(0) vec4<f32> {
    if clouds(input).a <= 0.3 { discard; }
    return vec4(0.0);
}
