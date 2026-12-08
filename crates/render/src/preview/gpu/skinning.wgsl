// The same packed vertex layout is used by the static and skinned draw paths.
struct Vertex {
    packed: array<f32, 8>,
}

struct Influence {
    joints: vec4<u32>,
    weights: vec4<f32>,
}

struct JointMatrices {
    position: mat4x4<f32>,
    normal: mat4x4<f32>,
}

@group(0) @binding(0) var<storage, read> source: array<Vertex>;
@group(0) @binding(1) var<storage, read> influences: array<Influence>;
@group(0) @binding(2) var<storage, read> palette: array<JointMatrices>;
@group(0) @binding(3) var<storage, read_write> output: array<Vertex>;

@compute @workgroup_size(64)
fn skin(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let index = invocation.x;
    if index >= arrayLength(&source) {
        return;
    }
    let influence = influences[index];
    var vertex = source[index];
    if any(influence.weights > vec4(0.0)) {
        let position = vec4(vertex.packed[0], vertex.packed[1], vertex.packed[2], 1.0);
        let normal = vec4(vertex.packed[3], vertex.packed[4], vertex.packed[5], 0.0);
        var point = vec3(0.0);
        var direction = vec3(0.0);
        for (var lane = 0u; lane < 4u; lane += 1u) {
            let weight = influence.weights[lane];
            if weight > 0.0 {
                let joint = palette[influence.joints[lane]];
                point += (joint.position * position).xyz * weight;
                direction += (joint.normal * normal).xyz * weight;
            }
        }
        vertex.packed[0] = point.x;
        vertex.packed[1] = point.y;
        vertex.packed[2] = point.z;
        let magnitude = max(abs(direction.x), max(abs(direction.y), abs(direction.z)));
        if magnitude > 0.0 {
            let unit = normalize(direction / magnitude);
            vertex.packed[3] = unit.x;
            vertex.packed[4] = unit.y;
            vertex.packed[5] = unit.z;
        }
    }
    output[index] = vertex;
}
