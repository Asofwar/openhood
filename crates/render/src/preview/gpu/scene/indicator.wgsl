// Refractive actor indicator, drawn between the main scene and Swarm.
@group(0) @binding(0) var<uniform> projection: mat4x4<f32>;
@group(1) @binding(2) var environment: texture_cube<f32>;
@group(1) @binding(3) var linear_clamp: sampler;
@group(2) @binding(0) var background: texture_2d<f32>;

struct Interpolants {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) view: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) diffuse_fresnel: vec4<f32>,
    @location(4) @interpolate(flat) specular_refraction: vec4<f32>,
    @location(5) @interpolate(flat) light: vec3<f32>,
    @location(6) @interpolate(flat) intensity: vec3<f32>,
    @location(7) @interpolate(flat) yaw: vec2<f32>,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(3) right: vec3<f32>,
    @location(4) up: vec3<f32>,
    @location(5) forward: vec3<f32>,
    @location(6) offset: vec3<f32>,
    @location(7) diffuse_fresnel: vec4<f32>,
    @location(8) specular_refraction: vec4<f32>,
    @location(9) eye: vec3<f32>,
    @location(10) light: vec3<f32>,
    @location(11) intensity: vec3<f32>,
    @location(12) yaw: vec2<f32>,
) -> Interpolants {
    let basis = mat3x3(right, up, forward);
    let point = basis * position + offset;
    let clip = projection * vec4(point, 1.);
    let uv = clip.xy / clip.w * vec2(0.5, -0.5) + 0.5;
    return Interpolants(clip, basis * normal, normalize(eye - point), uv,
        diffuse_fresnel, specular_refraction, light, intensity, yaw);
}

@fragment
fn fragment(input: Interpolants) -> @location(0) vec4<f32> {
    let n = normalize(input.normal);
    let v = normalize(input.view);
    let reflected = reflect(-v, n);
    let world = vec3(input.yaw.y * reflected.x + input.yaw.x * reflected.z,
        reflected.y, input.yaw.y * reflected.z - input.yaw.x * reflected.x);
    let distortion = world.xy * (0.06 * input.specular_refraction.w);
    let scene = textureSample(background, linear_clamp, input.uv + distortion).rgb;
    let cube = textureSample(environment, linear_clamp, world).rgb;
    let facing = saturate(dot(n, input.light) * 100.);
    let highlight = input.intensity * facing * pow(max(dot(reflected, input.light), 0.), 20.);
    let edge = 1. - dot(n, v);
    let fresnel = saturate(input.diffuse_fresnel.w + edge * edge * edge);
    let specular = (cube * 0.4 + highlight * 20.) * input.specular_refraction.rgb * fresnel;
    let diffuse = input.diffuse_fresnel.rgb * (scene * 0.8 + 0.2);
    return vec4(specular + diffuse, 0.4);
}
