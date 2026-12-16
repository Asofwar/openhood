struct PortraitInputs {
    header: vec4<u32>,
    eye: vec4<f32>,
    noise: vec4<f32>,
    directions: array<vec4<f32>, 8>,
    colors: array<vec4<f32>, 8>,
    constants: array<vec4<f32>, 16>,
    ops: array<vec4<u32>, 128>,
}

@group(2) @binding(0) var<uniform> portrait: PortraitInputs;
@group(2) @binding(1) var portrait_pattern: texture_2d<f32>;

fn portrait_class(token: u32) -> u32 {
    return ((token >> 28u) & 7u) | ((token >> 8u) & 24u);
}

fn portrait_source(token: u32, temp: vec4<f32>, coord: vec4<f32>) -> vec4<f32> {
    var input = temp;
    switch portrait_class(token) {
        case 1u, 3u: { input = coord; }
        case 2u: { input = portrait.constants[token & 15u]; }
        default: {}
    }
    let s = (token >> 16u);
    let reordered = vec4(input[s & 3u], input[(s >> 2u) & 3u],
        input[(s >> 4u) & 3u], input[(s >> 6u) & 3u]);
    return select(reordered, -reordered, (token & 0x01000000u) != 0u);
}

// The thumbnail scene has no resident room probe. Reconstruct its diffuse
// value in the requested direction from the vertex bank of the chosen rig.
fn portrait_probe(n: vec3<f32>) -> vec4<f32> {
    var rgb = vec3(0.);
    for (var i = 4u; i < 8u; i++) {
        rgb += saturate(dot(n, portrait.directions[i].xyz)) * portrait.colors[i].rgb;
    }
    return vec4(rgb, 1.);
}

@fragment
fn portrait_surface(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let base = sample_diffuse(input);
    let face = cross(dpdy(input.world), dpdx(input.world));
    let n = normalize(select(face, input.normal, dot(input.normal, input.normal) > 0.0001));
    let normal = vec4(select(-n, n, front), 0.);
    let view = vec4(normalize(portrait.eye.xyz - input.world), 0.);
    let uv = vec4(input.uv, 0., 1.);
    let style = portrait.header.y;
    var t: array<vec4<f32>, 8>;
    t[0] = normal;
    t[1] = uv;
    t[3] = view;
    switch style {
        case 1u: {
            t[0] = uv;
            t[1] = normal;
            t[2] = view;
            t[6] = view;
        }
        case 3u: {
            t[2] = vec4(input.uv * portrait.noise.xy + portrait.noise.zw, 0., 1.);
            t[5] = uv;
        }
        case 4u: { t[1] = vec4(n.z); }
        case 5u: { t[4] = uv; }
        case 6u: { t[1] = vec4(base.a); }
        default: {}
    }
    if style != 3u && base.a < 0.3 { discard; }

    var r: array<vec4<f32>, 8>;
    var color = vec4(0., 0., 0., 1.);
    for (var i = 0u; i < min(portrait.header.x, 64u); i++) {
        let ins = portrait.ops[2u * i];
        let extra = portrait.ops[2u * i + 1u];
        let dst = ins.y;
        let a = portrait_source(ins.z, r[ins.z & 7u], t[ins.z & 7u]);
        let b = portrait_source(ins.w, r[ins.w & 7u], t[ins.w & 7u]);
        let c = portrait_source(extra.x, r[extra.x & 7u], t[extra.x & 7u]);
        var v = a;
        switch ins.x {
            case 2u: { v = a + b; }
            case 4u: { v = a * b + c; }
            case 5u: { v = a * b; }
            case 6u: { v = vec4(1. / a.x); }
            case 7u: { v = vec4(inverseSqrt(max(abs(a.x), 1e-20))); }
            case 8u: { v = vec4(dot(a.xyz, b.xyz)); }
            case 18u: { v = mix(c, b, a); }
            case 36u: { v = vec4(normalize(a.xyz), 1.); }
            case 65u: {
                if any(r[dst & 7u].xyz < vec3(0.)) { discard; }
                continue;
            }
            case 66u: {
                if (ins.w & 1u) == 0u && portrait.header.w == 3u {
                    v = portrait_probe(a.xyz);
                } else if (ins.w & 1u) == 0u && style == 3u {
                    v = textureSampleLevel(portrait_pattern, diffuse_sampler, a.xy, 0.);
                } else {
                    v = textureSampleLevel(diffuse, diffuse_sampler, a.xy, 0.);
                }
            }
            case 88u: { v = select(c, b, a >= vec4(0.)); }
            case 90u: { v = vec4(dot(a.xy, b.xy) + c.x); }
            default: {}
        }
        if (dst & 0x00100000u) != 0u { v = saturate(v); }
        let mask = (vec4(dst >> 16u) & vec4(1u, 2u, 4u, 8u)) != vec4(0u);
        if portrait_class(dst) == 8u {
            color = select(color, v, mask);
        } else {
            r[dst & 7u] = select(r[dst & 7u], v, mask);
        }
    }
    return vec4(encode_lighting(color.rgb).rgb, saturate(color.a));
}
