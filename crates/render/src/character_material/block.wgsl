// One BC3 block for each pixel of the target: interpolated alpha first, then a
// color block that always has four colors.

@group(0) @binding(0) var color: texture_2d<f32>;

var<private> texels: array<vec4<f32>, 16>;

// A color line: its quantized ends, the index of each texel and their error.
struct Line {
    ends: vec2<u32>,
    indices: u32,
    error: f32,
}

const DEPTH = vec3(31.0, 63.0, 31.0);

@vertex
fn triangle(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(points[index], 0.0, 1.0);
}

fn pack(steps: vec3<f32>) -> u32 {
    let value = vec3<u32>(clamp(steps, vec3(0.0), DEPTH));
    return (value.r << 11u) | (value.g << 5u) | value.b;
}

fn unpack(value: u32) -> vec3<f32> {
    return vec3<f32>(vec3(value >> 11u, (value >> 5u) & 63u, value & 31u)) / DEPTH;
}

fn line(a: u32, b: u32) -> Line {
    let ends = vec2(max(a, b), min(a, b));
    let first = unpack(ends.x);
    let last = unpack(ends.y);
    let palette = array(first, last, mix(first, last, 1.0 / 3.0), mix(first, last, 2.0 / 3.0));
    var result = Line(ends, 0u, 0.0);
    if ends.x == ends.y {
        for (var i = 0u; i < 16u; i++) {
            let apart = texels[i].rgb - first;
            result.error += dot(apart, apart) * texels[i].a;
        }
        return result;
    }
    for (var i = 0u; i < 16u; i++) {
        var best = 0u;
        var least = 1e9;
        for (var j = 0u; j < 4u; j++) {
            let apart = texels[i].rgb - palette[j];
            let error = dot(apart, apart);
            if error < least {
                least = error;
                best = j;
            }
        }
        result.indices |= best << (2u * i);
        result.error += least * texels[i].a;
    }
    return result;
}

// The ends that fit the texels best while each keeps its index.
fn refined(old: Line) -> Line {
    let shares = array(1.0, 0.0, 2.0 / 3.0, 1.0 / 3.0);
    var squares = vec3(0.0);
    var first = vec3(0.0);
    var last = vec3(0.0);
    for (var i = 0u; i < 16u; i++) {
        let share = shares[(old.indices >> (2u * i)) & 3u];
        let rest = 1.0 - share;
        squares += vec3(share * share, share * rest, rest * rest) * texels[i].a;
        first += texels[i].rgb * share * texels[i].a;
        last += texels[i].rgb * rest * texels[i].a;
    }
    let scale = squares.x * squares.z - squares.y * squares.y;
    if scale < 1e-4 {
        return old;
    }
    let a = (first * squares.z - last * squares.y) / scale;
    let b = (last * squares.x - first * squares.y) / scale;
    return better(old, line(pack(round(a * DEPTH)), pack(round(b * DEPTH))));
}

fn better(a: Line, b: Line) -> Line {
    if b.error < a.error {
        return b;
    }
    return a;
}

// Texels count by their coverage: nobody sees the color of a clear one.
fn color_block() -> vec2<u32> {
    var weight = 0.0;
    var mean = vec3(0.0);
    for (var i = 0u; i < 16u; i++) {
        weight += texels[i].a;
        mean += texels[i].rgb * texels[i].a;
    }
    if weight <= 0.0 {
        return vec2(0u);
    }
    mean /= weight;
    var rows = mat3x3<f32>();
    for (var i = 0u; i < 16u; i++) {
        let apart = texels[i].rgb - mean;
        let part = apart * texels[i].a;
        rows[0] += part * apart.r;
        rows[1] += part * apart.g;
        rows[2] += part * apart.b;
    }
    var axis = rows[0];
    if rows[1].g > axis.r {
        axis = rows[1];
    }
    if rows[2].b > max(rows[0].r, rows[1].g) {
        axis = rows[2];
    }
    for (var i = 0; i < 8; i++) {
        let size = length(axis);
        if size < 1e-12 {
            break;
        }
        axis = rows * (axis / size);
    }
    let size = length(axis);
    axis = select(vec3(0.0), axis / size, size >= 1e-12);
    var reach = vec2(0.0);
    for (var i = 0u; i < 16u; i++) {
        if texels[i].a > 0.0 {
            let along = dot(texels[i].rgb - mean, axis);
            reach = vec2(min(reach.x, along), max(reach.y, along));
        }
    }
    let low = (mean + axis * reach.x) * DEPTH;
    let high = (mean + axis * reach.y) * DEPTH;
    let near = line(pack(round(low)), pack(round(high)));
    // Ends around the texels keep the steps of a soft gradient apart.
    let rising = axis >= vec3(0.0);
    let around = line(
        pack(select(ceil(low), floor(low), rising)),
        pack(select(floor(high), ceil(high), rising)),
    );
    let best = better(refined(near), refined(around));
    return vec2(best.ends.x | (best.ends.y << 16u), best.indices);
}

fn alpha_block() -> vec2<u32> {
    var low = 1.0;
    var high = 0.0;
    for (var i = 0u; i < 16u; i++) {
        low = min(low, texels[i].a);
        high = max(high, texels[i].a);
    }
    var words = vec2(u32(round(high * 255.0)) | (u32(round(low * 255.0)) << 8u), 0u);
    if high <= low {
        return words;
    }
    for (var i = 0u; i < 16u; i++) {
        let step = u32(round((high - texels[i].a) / (high - low) * 7.0));
        var index = step + 1u;
        if step == 0u {
            index = 0u;
        } else if step == 7u {
            index = 1u;
        }
        let shift = 16u + 3u * i;
        if shift < 32u {
            words.x |= index << shift;
            if shift > 29u {
                words.y |= index >> (32u - shift);
            }
        } else {
            words.y |= index << (shift - 32u);
        }
    }
    return words;
}

@fragment
fn block(@builtin(position) position: vec4<f32>) -> @location(0) vec4<u32> {
    let last = vec2<i32>(textureDimensions(color, 0)) - vec2(1);
    let start = vec2<i32>(position.xy) * 4;
    for (var i = 0; i < 16; i++) {
        texels[i] = textureLoad(color, min(start + vec2(i % 4, i / 4), last), 0);
    }
    return vec4(alpha_block(), color_block());
}
