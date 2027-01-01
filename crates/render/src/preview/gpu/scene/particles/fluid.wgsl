// A Swarm sprite that bends the scene behind it. All directions are in the
// axes of the world, and so is the normal map: the sprite has no tangents.
struct FluidView {
    // The sine and cosine of the lot's heading, then the brightness above
    // which the picture blooms, then 1 for a target whose alpha is the bloom mask.
    yaw_bloom: vec4<f32>,
    // 1 for a target that holds linear colors.
    linear: vec4<f32>,
}

@group(0) @binding(0) var diffuse_map: texture_2d<f32>;
@group(0) @binding(1) var repeat_sampler: sampler;
@group(0) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(2) var environment: texture_cube<f32>;
@group(1) @binding(3) var edge_sampler: sampler;
@group(2) @binding(0) var snapshot: texture_2d<f32>;
@group(3) @binding(0) var<uniform> view: FluidView;

struct FluidVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) toward_eye: vec3<f32>,
    // Alpha cutoff, opacity, distortion, strength of the highlight.
    @location(3) @interpolate(flat) bend: vec4<f32>,
    // Edge darkening, factor, addend.
    @location(4) @interpolate(flat) tone: vec4<f32>,
    @location(5) @interpolate(flat) toward_light: vec3<f32>,
    @location(6) @interpolate(flat) light_color: vec3<f32>,
}

fn to_world(v: vec3<f32>) -> vec3<f32> {
    let yaw = view.yaw_bloom.xy;
    return vec3(yaw.y * v.x + yaw.x * v.z, v.y, yaw.y * v.z - yaw.x * v.x);
}

@vertex
fn vertex(
    @location(0) clip: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) toward_eye: vec4<f32>,
    @location(4) bend: vec4<f32>,
    @location(5) tone: vec4<f32>,
    @location(6) toward_light: vec4<f32>,
    @location(7) light_color: vec4<f32>,
) -> FluidVertex {
    return FluidVertex(clip, uv, color, normalize(to_world(toward_eye.xyz)), bend, tone,
        to_world(toward_light.xyz), light_color.rgb);
}

// No installed material sets these three, so they keep the values of the shader.
const SPECULAR: vec3<f32> = vec3(1.0);
const SHININESS: f32 = 10.0;
const FRESNEL_OFFSET: f32 = 0.2;

@fragment
fn fragment(input: FluidVertex) -> @location(0) vec4<f32> {
    let diffuse = textureSample(diffuse_map, repeat_sampler, input.uv);
    let normal = 2.0 * textureSample(normal_map, repeat_sampler, input.uv).xyz - 1.0;
    let eye = normalize(input.toward_eye);
    let facing = dot(normal, eye);
    let mirrored = 2.0 * facing * normal - eye;
    let reflection = textureSample(environment, edge_sampler, mirrored).rgb;
    if diffuse.a * input.color.a < input.bend.x {
        discard;
    }
    let screen = input.clip.xy / vec2<f32>(textureDimensions(snapshot));
    let offset = normal.xy * (input.bend.z * input.bend.y * input.color.a * 0.1);
    var behind = textureSampleLevel(snapshot, edge_sampler, screen + offset, 0.0).rgb;
    if view.linear.x == 0.0 {
        behind = pow(behind, vec3(2.2));
    }

    let lit = saturate(100.0 * dot(normal, input.toward_light));
    let glint = lit * pow(saturate(dot(mirrored, input.toward_light)), SHININESS);
    let away = 1.0 - facing;
    let fresnel = saturate(away * away * away + FRESNEL_OFFSET);
    let highlight = (reflection + glint * input.light_color) * SPECULAR * fresnel;

    let base = diffuse.rgb * input.color.rgb;
    let center = saturate(facing);
    let tint = mix(base, base * center * center, input.tone.x);
    let color = behind * tint * input.tone.y + input.tone.z + highlight * input.bend.w;

    // The sprite replaces the picture. Its alpha only says what blooms.
    let bright = saturate(dot(color, vec3(0.21, 0.67, 0.12)) - view.yaw_bloom.z);
    let alpha = select(1.0, bright, view.yaw_bloom.w != 0.0);
    if view.linear.x != 0.0 {
        return vec4(color, alpha);
    }
    return vec4(pow(max(color, vec3(0.0)), vec3(1.0 / 2.2)), alpha);
}
