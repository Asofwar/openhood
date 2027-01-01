// The skin and eyes of occult Sims in the light of the scene.
@group(3) @binding(0) var garment: texture_2d<f32>;

const OCCULT_LUMA: vec3<f32> = vec3(0.21, 0.67, 0.12);

// The light on a surface before its color.
fn light_on(input: VertexOutput, alpha: f32, front: bool) -> vec3<f32> {
    if input.interior_flag != 0.0 {
        if alpha < cutout { discard; }
        return 2.0 * input.interior_light;
    }
    let white = vec4(vec3(1.0), alpha);
    return shade_exterior_material(
        input, white, front, light_visibility(input.world), vec3(0.0),
    );
}

fn occult_output(input: VertexOutput, color: vec3<f32>, glow: f32) -> vec4<f32> {
    if input.world.y < input.waterline { discard; }
    var lit: vec3<f32>;
    if input.interior_flag != 0.0 {
        lit = room_fog(color, input.world);
    } else {
        lit = outside_air(input, color + input.interior_light);
    }
    return encode_scene_lighting(parcel_color(input, lit), saturate(glow));
}

// Vampires and genies. Clothes, hair and all else over the skin stay as they are.
@fragment
fn shaded_occult_skin(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let color = sample_object_color(input);
    let bare = 1.0 - textureSample(garment, diffuse_sampler, input.uv).r;
    let light = light_on(input, color.a, front);
    let tint = mix(vec3(1.0), vec3(0.92, 1.04, 1.04), bare);
    // Without a threshold of the bloom only the constant share is known.
    let ramp = select(0.0, saturate(dot(light, OCCULT_LUMA) - sunlight.raw_color.z),
        sunlight.raw_color.z >= 0.0);
    return occult_output(input, color.rgb * tint * tint * light, bare * (0.3 + ramp));
}

// Vampires and werewolves. The iris is brighter than its picture and shines at
// whoever the eye looks at.
@fragment
fn shaded_bright_eyes(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let forward = posed_forward(input);
    let color = sample_object_color(input);
    let light = light_on(input, color.a, front);
    let spot = sim_map(input.uv) * vec2(1.0, 0.5) - vec2(0.5215, 0.2275);
    let iris = saturate(1.5 - 150.0 * length(spot)) * saturate(100.0 * dot(color.rgb, vec3(1.0)));
    let mirrored = mirrored_gaze(forward, normalize(input.normal));
    let view = normalize(sunlight.camera_eye.xyz - input.world);
    let shine = pow(saturate(dot(view, mirrored)), 8.0);
    let picture = color.rgb + iris * (color.rgb + 0.05);
    return occult_output(input, picture * (light + shine * saturate(4.0 * iris)), shine);
}

// Aliens. The picture of the eye does not show, and nothing glows.
@fragment
fn shaded_black_eyes(input: VertexOutput) -> @location(0) vec4<f32> {
    return occult_output(input, vec3(0.0), 0.0);
}
