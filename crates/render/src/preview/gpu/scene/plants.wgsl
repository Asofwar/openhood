// Grown plants. Branches, fronds and leaf models are ordinary triangles. All
// corners of a leaf card share one position and spread in the plane of the view.
struct PlantVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) color: vec3<f32>,
    @location(4) light: vec3<f32>,
    // Snow, leaf loss, foliage color and the texture alpha that is cut away.
    @location(5) @interpolate(flat) weather: vec4<f32>,
    @location(6) @interpolate(flat) interior_flag: f32,
}

// Direction of a row of the view projection. The first row points to the right
// of the view and the second one up, for a camera and for a light.
fn view_axis(row: u32) -> vec3<f32> {
    return normalize(vec3(view_projection[0][row], view_projection[1][row], view_projection[2][row]));
}

@vertex
fn plant_vertex(
    @location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>,
    @location(3) position_scale: vec4<f32>, @location(4) sin_cos: vec2<f32>,
    @location(7) billboard: vec2<f32>, @location(8) corner: vec2<f32>,
    @location(9) color: vec3<f32>, @location(10) interior_light: vec4<f32>,
    @location(11) direct: vec3<f32>, @location(12) direction: vec3<f32>,
    @location(14) rotation: vec4<f32>,
) -> PlantVarying {
    let placed = transform_vertex(
        tilt(position, rotation), tilt(normal, rotation), position_scale, sin_cos, uv, uv, billboard,
    );
    let spread = view_axis(0u) * corner.x + view_axis(1u) * corner.y;
    let world = placed.world + position_scale.w * spread;
    var light = interior_light.rgb;
    var weather = direct;
    if interior_light.w != 0.0 {
        light = object_light(placed.normal, interior_light.rgb, direct, direction);
        weather = vec3(0.0);
    }
    return PlantVarying(
        view_projection * vec4(world, 1.0),
        placed.normal,
        uv,
        world,
        // The game multiplies stored values, this program linear ones.
        pow(max(color, vec3(0.0)), vec3(2.2)),
        light,
        vec4(weather, billboard.y),
        interior_light.w,
    );
}

@fragment
fn shaded_plant(plant: PlantVarying) -> @location(0) vec4<f32> {
    let texel = textureSample(diffuse, diffuse_sampler, plant.uv);
    if texel.a < plant.weather.w { discard; }
    let input = VertexOutput(
        plant.position, plant.normal, plant.uv, plant.world, plant.uv, vec2(0.0), 0.0, 0.0, 0.0,
        plant.light, plant.interior_flag, -3.4028234e38, plant.weather.xyz, 1.0,
        vec2(0.0),
    );
    // Both sides of a leaf take the light of its one normal.
    let color = seasonal_color(vec4(texel.rgb * plant.color, texel.a), input, true);
    if color.a < 0.3 { discard; }
    var lit: vec3<f32>;
    if plant.interior_flag != 0.0 {
        lit = room_fog(color.rgb * (2.0 * plant.light), plant.world);
    } else {
        lit = shade_exterior(input, color, true, light_visibility(plant.world), vec3(0.0));
    }
    return encode_scene_lighting(parcel_color(input, lit), 0.0);
}

@fragment
fn plant_shadow(plant: PlantVarying) {
    if textureSample(diffuse, diffuse_sampler, plant.uv).a < plant.weather.w { discard; }
}
