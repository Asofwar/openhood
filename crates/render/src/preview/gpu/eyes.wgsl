// Where the bright eyes of occult Sims look, in the scene and in portraits.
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

// The programs of the original name places on a map of the whole Sim, two by
// one, whose third quarter has the face in its upper half.
fn sim_map(face: vec2<f32>) -> vec2<f32> {
    return vec2(0.5 + 0.25 * face.x, 0.5 * face.y);
}

// The direction from which an eye shines the most.
fn mirrored_gaze(forward: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let leaning = 0.6 * forward + 0.4 * normal;
    return normalize(2.0 * dot(forward, leaning) * forward - leaning);
}
