// The skin and eyes of occult Sims in the light of the scene.
@group(3) @binding(0) var garment: texture_2d<f32>;

const OCCULT_LUMA: vec3<f32> = vec3(0.21, 0.67, 0.12);

// The unposed position goes where only terrain has something to say.
@vertex
fn posed_eye_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(5) rest: vec3<f32>, @location(10) interior_light: vec4<f32>,
    @location(11) direct: vec3<f32>, @location(12) direction: vec3<f32>,
    @location(13) waterline: f32, @location(14) rotation: vec4<f32>,
    @location(15) opacity: f32,
) -> VertexOutput {
    var output = instance_vertex(
        position, normal, uv, position_scale, sin_cos, interior_light, direct, direction,
        waterline, rotation, opacity,
    );
    output.far_light_weight = rest.x;
    output.terrain_fog = rest.y;
    output.terrain_water_depth = rest.z;
    return output;
}

// Where the front of the unposed model points in the pose of this triangle.
fn posed_forward(input: VertexOutput) -> vec3<f32> {
    let rest = vec3(input.far_light_weight, input.terrain_fog, input.terrain_water_depth);
    let a = dpdx(rest);
    let b = dpdy(rest);
    let c = cross(a, b);
    let posed_a = dpdx(input.world);
    let posed_b = dpdy(input.world);
    let posed_c = cross(posed_a, posed_b);
    // Forward is +Z, here in terms of the three edges.
    let forward = posed_a * cross(b, c).z + posed_b * cross(c, a).z + posed_c * c.z;
    if dot(forward, forward) <= 0.0 {
        return normalize(input.normal);
    }
    return normalize(forward);
}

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
    // The original names this place on a map of the whole Sim, two by one,
    // whose third quarter has the face in its upper half.
    let spot = input.uv - vec2(0.086, 0.91);
    let iris = saturate(1.5 - 37.5 * length(spot)) * saturate(100.0 * dot(color.rgb, vec3(1.0)));
    let leaning = 0.6 * forward + 0.4 * normalize(input.normal);
    let mirrored = normalize(2.0 * dot(forward, leaning) * forward - leaning);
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
