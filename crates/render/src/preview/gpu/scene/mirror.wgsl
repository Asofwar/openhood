struct Glass {
    plane: vec4<f32>,
    center_and_radius: vec4<f32>,
    probe_share: vec4<f32>,
}
@group(3) @binding(0) var mirror_picture: texture_2d<f32>;
@group(3) @binding(1) var<uniform> glass: Glass;

fn is_other_glass(input: VertexOutput) -> bool {
    let around = distance(input.world, glass.center_and_radius.xyz) - glass.center_and_radius.w;
    return max(abs(dot(glass.plane.xyz, input.world) + glass.plane.w), around) > 0.02;
}

fn seen_in_glass(input: VertexOutput, probe: vec3<f32>) -> vec4<f32> {
    // Other glass keeps what was drawn before.
    if is_other_glass(input) { discard; }
    // The picture is drawn with its sides swapped, which keeps the winding.
    let width = i32(textureDimensions(mirror_picture).x);
    let pixel = vec2<i32>(input.position.xy);
    let scene = textureLoad(mirror_picture, vec2(width - 1 - pixel.x, pixel.y), 0).rgb;
    return vec4(mix(scene, probe, glass.probe_share.x), 1.0);
}

// Draws nothing. The query around it counts the pixels.
@fragment
fn glass_sight(input: VertexOutput) -> @location(0) vec4<f32> {
    if is_other_glass(input) { discard; }
    return vec4(0.0);
}

@fragment
fn scene_mirror(input: VertexOutput) -> @location(0) vec4<f32> {
    return seen_in_glass(input, sample_mirror(input));
}

@fragment
fn scene_mirror_exterior(input: VertexOutput) -> @location(0) vec4<f32> {
    return seen_in_glass(input, vec3(dot(sample_mirror(input), vec3(0.21, 0.67, 0.12))));
}
