// ParticleAnim uses the emitter's RGB as phase, amplitude and angular speed.
// The authored turn multiplier and the sine range reduction are distinct.
struct SwarmModelVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fog: f32,
}

@vertex
fn swarm_model_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>, @location(3) motion: vec2<f32>,
    @location(4) x: vec4<f32>, @location(5) y: vec4<f32>, @location(6) z: vec4<f32>,
    @location(7) controls: vec4<f32>, @location(8) direction_speed: vec4<f32>,
) -> SwarmModelVarying {
    let elapsed = controls.w + 6.28 * motion.y;
    let speed = 6.28 * direction_speed.w + 100.0 * controls.b;
    let phase = elapsed * speed + 6.28 * controls.r;
    let angle = (fract(phase * 0.15915494309 + 0.5) - 0.5) * 6.28318530718;
    let amplitude = motion.x * controls.g * sin(angle);
    let p = vec4(position + direction_speed.xyz * amplitude, 1.0);
    let world = vec3(dot(x, p), dot(y, p), dot(z, p));
    let n = normalize(vec3(dot(x.xyz, normal), dot(y.xyz, normal), dot(z.xyz, normal)));
    let fog = terrain_fog_weight(distance(world, sunlight.camera_eye.xyz));
    return SwarmModelVarying(view_projection * vec4(world, 1.0), n, uv, fog);
}

@fragment
fn swarm_model_color(v: SwarmModelVarying) -> @location(0) vec4<f32> {
    let texel = textureSample(diffuse, diffuse_sampler, v.uv);
    if texel.a < 0.5 { discard; }
    let n = normalize(v.normal);
    let light = exterior_lighting(n, rotate_y(n, sunlight.diffuse_probe.yz), 1.0);
    return encode_scene_lighting(mix(texel.rgb * light, sunlight.terrain_fog_color.rgb, v.fog), 0.0);
}
