// ParticleJet uses a timeline per quad. Each vertex carries four independent
// trajectories. The material selects which trajectory is alive at this time.
struct JetMaterial {
    tint: vec4<f32>,
    timeline: vec4<f32>,
    births: vec4<f32>,
    force_lifetime: vec4<f32>,
    offset_stretch: vec4<f32>,
    velocity: vec4<f32>,
    sizes: vec4<f32>,
    frames: vec4<f32>,
    atlas: vec4<f32>,
    orientation: vec4<f32>,
    authored_rate: vec4<f32>,
    options: vec4<f32>,
}
@group(3) @binding(12) var<uniform> jet: JetMaterial;
@group(3) @binding(13) var jet_ramp: texture_2d<f32>;

struct JetOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) ramp: vec2<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) fog: f32,
}

// Quantize the two anchors and elapsed time independently for each stream.
// A zero-width interval switches on the first strictly later birth.
fn jet_phase(clock: vec2<f32>, now: f32, control: vec4<f32>, dynamic: bool) -> f32 {
    let cycle = (clock.x + now * clock.y) * jet.timeline.y;
    if !dynamic {
        return fract(cycle);
    }
    let anchors = floor((clock.x + control.yw * clock.y) * jet.timeline.y * 4.0);
    let delta = floor((cycle - anchors.x * 0.25) * 4.0);
    let span = anchors.y - anchors.x;
    var t = select(0.0, 1.0, delta > 0.0);
    if span != 0.0 {
        t = clamp(delta / span, 0.0, 1.0);
    }
    let stretch = mix(control.x, control.z, t);
    let count = (cycle * 4.0) * (1.0 / stretch);
    let active_time = fract(count) * stretch;
    if stretch > 50.0 || active_time > 1.0 {
        return -1.0;
    }
    return fract((floor(count) + clamp(active_time, 0.0, 1.0)) * 0.25);
}

fn jet_uv(corner: vec2<f32>, age: f32, seed: f32) -> vec2<f32> {
    let uv = (corner - 1.0) * vec2(0.5, -0.5);
    if jet.atlas.x <= 0.0 {
        return uv;
    }
    let ticks = age * jet.atlas.x + seed * jet.atlas.y;
    let frame = fract(ticks * jet.frames.x) / jet.frames.x;
    let row = frame * jet.frames.w;
    let origin = floor(vec2(fract(row) * jet.frames.y, row));
    return (uv + origin) * jet.frames.zw;
}

struct JetInput {
    @location(0) corner_clock: vec4<f32>,
    @location(1) lifetimes: vec4<f32>,
    @location(2) speeds: vec4<f32>,
    @location(3) spins: vec4<f32>,
    @location(4) ramp: vec4<f32>,
    @location(5) ox: vec4<f32>,
    @location(6) oy: vec4<f32>,
    @location(7) oz: vec4<f32>,
    @location(8) dx: vec4<f32>,
    @location(9) dy: vec4<f32>,
    @location(10) dz: vec4<f32>,
    @location(11) placement: vec4<f32>,
    @location(12) yaw_clock: vec4<f32>,
    @location(13) rate: vec4<f32>,
    @location(14) projection_scale: vec4<f32>,
}

// A drop or quad of a stream at one phase of its timeline.
struct JetDrop {
    clip: vec4<f32>,
    uv: vec2<f32>,
    ramp: vec2<f32>,
    normal: vec3<f32>,
    fog: f32,
    world: vec3<f32>,
}

// A negative phase has no visible birth.
fn jet_place(input: JetInput, phase: f32) -> JetDrop {
    let time = vec4(phase * jet.timeline.x);
    let lifetime = select(input.lifetimes, vec4(jet.force_lifetime.w), jet.force_lifetime.w > 0.0);
    let live = step(jet.births, time) * (1.0 - step(jet.births + lifetime, time));
    let duration = dot(live, lifetime);
    var out: JetDrop;
    // This scene uses the installed clear-noon profile.
    if phase < 0.0 || duration <= 0.0 || jet.tint.a <= 0.003 || jet.orientation.z > 0.0 {
        out.clip = vec4(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    let age = dot(time - jet.births, live);
    let progress = age / duration;
    let seed = dot(input.ramp, live);
    let origin = vec3(dot(input.ox, live), dot(input.oy, live), dot(input.oz, live));
    let direction = vec3(dot(input.dx, live), dot(input.dy, live), dot(input.dz, live));
    let initial = direction * dot(input.speeds, live);
    let motion = mix(initial * age, jet.velocity.xyz * age, jet.velocity.w);
    let local = origin + jet.offset_stretch.xyz + motion + 0.5 * jet.force_lifetime.xyz * age * age;
    let yaw = input.yaw_clock.xy;
    let center = input.placement.xyz + input.placement.w * rotate_y(local, yaw);
    let corner = input.corner_clock.xy;
    let size = mix(jet.sizes.xy, jet.sizes.zw, progress);
    let axis = direction + jet.velocity.xyz * jet.velocity.w + jet.force_lifetime.xyz * age;
    var world = center;
    var offset = vec2(0.0);
    if jet.orientation.x != 0.0 {
        let along = rotate_y(axis, yaw) * input.placement.w;
        let side = normalize(cross(center - sunlight.camera_eye.xyz, along));
        let span = size * input.projection_scale.xy;
        world += side * corner.x * span.x
            + along * jet.offset_stretch.w * (corner.y + 1.0) * span.y * 0.5;
    } else if jet.orientation.y != 0.0 {
        let n = normalize(axis);
        let u = vec3(0.0, -n.z, n.y);
        let v = cross(u, n);
        world += u * corner.x * size.x + v * corner.y * size.y;
    } else {
        offset = corner * size * input.projection_scale.xy;
        if jet.atlas.w != 0.0 {
            let angle = age * dot(input.spins, live);
            offset = offset.yx * cos(angle) + vec2(-offset.x, offset.y) * sin(angle);
        }
    }
    out.clip = view_projection * vec4(world, 1.0) + vec4(offset, 0.0, 0.0);
    out.uv = jet_uv(corner, age, seed);
    out.ramp = vec2(progress, seed);
    out.normal = normalize(local - origin + normalize(direction) * 0.05);
    out.fog = terrain_fog_weight(distance(world, sunlight.camera_eye.xyz));
    out.world = world;
    return out;
}

@vertex
fn jet_vertex(input: JetInput) -> JetOutput {
    let dynamic = input.yaw_clock.w != 0.0;
    let phase = jet_phase(input.corner_clock.zw, input.yaw_clock.z,
        select(jet.authored_rate, input.rate, dynamic), dynamic || jet.options.x != 0.0);
    let drop = jet_place(input, phase);
    return JetOutput(drop.clip, drop.uv, drop.ramp, drop.normal, drop.fog);
}

fn jet_color(input: JetOutput) -> vec4<f32> {
    let atlas = textureSample(diffuse, diffuse_sampler, input.uv);
    var color = atlas.rgb * jet.tint.rgb;
    var alpha = atlas.a * jet.tint.a * (1.0 - input.ramp.x);
    if jet.atlas.z != 0.0 {
        let tint = textureSample(jet_ramp, material_bloom_sampler, input.ramp);
        color *= tint.rgb;
        alpha = atlas.a * tint.a;
    }
    if jet.options.y != 0.0 && sunlight.diffuse_probe.x > 0.0 {
        let ambient = textureSampleLevel(exterior_diffuse_cube, exterior_diffuse_sampler,
            rotate_y(input.normal, sunlight.diffuse_probe.yz), 0.0).rgb;
        let direct = max(0.0, dot(input.normal, sunlight.toward_light.xyz)) * sunlight.sun_color.rgb;
        color *= ambient + jet.options.z * direct;
    }
    let fogged = mix(color, sunlight.terrain_fog_color.rgb, input.fog);
    return vec4(encode_scene_lighting(fogged, 0.0).rgb, alpha);
}

@fragment
fn jet_fragment(input: JetOutput) -> @location(0) vec4<f32> {
    return jet_color(input);
}
