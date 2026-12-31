// Appended to preview.wgsl so both passes share transforms and atlas interpolation.
struct PickView {
    crop: vec4<f32>,
    eye: vec4<f32>,
    ray: vec4<f32>,
}
@group(2) @binding(0) var<uniform> pick_view: PickView;
@group(1) @binding(5) var authored_sampler: sampler;
@group(1) @binding(7) var<uniform> sea_parameters: array<vec4<f32>, 3>;

struct PickVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) secondary: vec2<f32>,
    @location(3) @interpolate(flat) blend: f32,
    @location(4) @interpolate(flat) key: u32,
}

fn pick_vertex(v: VertexOutput, key: u32) -> PickVertex {
    // Move the pointed pixel to the sole sample, keeping pixel-sized derivatives.
    let crop = pick_view.crop;
    let xy = (v.position.xy - crop.xy * v.position.w) * crop.zw;
    return PickVertex(vec4(xy, v.position.zw), v.world, v.uv, v.secondary_uv, v.billboard.x, key);
}

@vertex
fn pick_sprite(
    @location(0) position: vec4<f32>, @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>, @builtin(instance_index) slot: u32,
) -> PickVertex {
    var v: VertexOutput;
    v.position = view_projection * position;
    v.world = position.xyz;
    v.uv = uv;
    v.secondary_uv = vec2(color.a, 0.0);
    return pick_vertex(v, slot);
}

@vertex
fn pick_surface(
    @location(0) position: vec3<f32>, @location(2) uv: vec2<f32>,
    @builtin(instance_index) slot: u32,
) -> PickVertex {
    let v = transform_vertex(position, vec3(0.0), vec4(0.0, 0.0, 0.0, 1.0), vec2(0.0, 1.0),
        uv, uv, vec2(0.0));
    return pick_vertex(v, slot);
}

@vertex
fn pick_instance(
    @location(0) position: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) transform: vec4<f32>, @location(4) yaw: vec2<f32>,
    @location(14) rotation: vec4<f32>, @builtin(instance_index) index: u32,
) -> PickVertex {
    let v = transform_vertex(tilt(position, rotation), vec3(0.0), transform, yaw, uv, uv, vec2(0.0));
    return pick_vertex(v, index | 0x80000000u);
}

@vertex
fn pick_atlas(
    @location(0) position: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) transform: vec4<f32>, @location(4) yaw: vec2<f32>,
    @location(5) first: vec4<f32>, @location(6) second: vec4<f32>,
    @location(7) billboard: vec2<f32>, @location(14) rotation: vec4<f32>,
    @builtin(instance_index) index: u32,
) -> PickVertex {
    let v = transform_vertex(tilt(position, rotation), vec3(0.0), transform, yaw,
        mix(first.xy, first.zw, uv), mix(second.xy, second.zw, uv), billboard);
    return pick_vertex(v, index | 0x80000000u);
}

@vertex
fn pick_sea(
    @location(0) position: vec3<f32>, @location(1) depth: vec3<f32>,
    @builtin(instance_index) slot: u32,
) -> PickVertex {
    let alpha = (depth.x - sea_parameters[2].w) / sea_parameters[2].z;
    var v: VertexOutput;
    v.position = view_projection * vec4(position, 1.0);
    v.world = position;
    v.uv = vec2(alpha, 0.0);
    return pick_vertex(v, slot);
}

fn picked(v: PickVertex) -> vec4<u32> {
    // A coverage pass needs only the winning owner, with one ray per pixel.
    if pick_view.ray.w != 0.0 { return vec4<u32>(0u, 0u, 0u, v.key); }
    // Rasterization snaps projected vertices to a subpixel grid. Intersect the
    // unrounded camera ray with the visible triangle's plane to recover its position.
    let ray = pick_view.ray.xyz;
    let normal = cross(dpdx(v.world), dpdy(v.world));
    let eye = pick_view.eye.xyz;
    let denominator = dot(normal, ray);
    if denominator == 0.0 { discard; }
    let distance = dot(normal, v.world - eye) / denominator;
    return vec4(bitcast<vec3<u32>>(eye + ray * distance), v.key);
}

@fragment
fn pick_mask(v: PickVertex) -> @location(0) vec4<u32> {
    let alpha = textureSample(diffuse, diffuse_sampler, v.uv).a * v.secondary.x;
    let hit = picked(v);
    if alpha < 0.1 { discard; }
    return hit;
}

@fragment
fn pick_material(v: PickVertex) -> @location(0) vec4<u32> {
    var sample: VertexOutput;
    sample.uv = v.uv;
    sample.secondary_uv = v.secondary;
    sample.billboard = vec2(v.blend, 0.0);
    let alpha = authored_color(sample_diffuse(sample)).a;
    let hit = picked(v);
    if alpha < 0.3 { discard; }
    return hit;
}

@fragment
fn pick_baked(v: PickVertex) -> @location(0) vec4<u32> {
    let alpha = textureSample(diffuse, diffuse_sampler, v.uv).a;
    let hit = picked(v);
    if alpha < 0.5 { discard; }
    return hit;
}

@fragment
fn pick_fullbright(v: PickVertex) -> @location(0) vec4<u32> {
    let alpha_test = authored_material.alpha_test;
    let threshold = select(0.3, alpha_test.x, alpha_test.y != 0.0);
    let alpha = textureSample(diffuse, authored_sampler, v.uv).a;
    let hit = picked(v);
    if alpha < threshold { discard; }
    return hit;
}

@fragment
fn pick_water(v: PickVertex) -> @location(0) vec4<u32> {
    let hit = picked(v);
    if v.uv.x <= 0.0 { discard; }
    return hit;
}
