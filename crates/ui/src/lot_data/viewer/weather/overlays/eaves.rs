//! Trace the exposed edges of the actual roof slopes. A shared interior
//! edge is not a trim line, even if its two faces have different UVs.
use std::collections::BTreeMap;

use glam::Vec3;
use oh_render::preview::BurntVertex;
use oh_world::lot_weather::HouseLights;

use super::Structures;
use crate::lot_data::structures::StructureKind;

type Node = [u32; 3];
type Outline = BTreeMap<(Node, Node), Option<[Vec3; 2]>>;

fn node(v: Vec3) -> Node {
    v.to_array().map(|f| if f == 0. { 0 } else { f.to_bits() })
}

fn collect(outline: &mut Outline, [a, b, c]: [Vec3; 3]) {
    if (b - a).cross(c - a).y <= 0. {
        return;
    }
    for [from, to] in [[a, b], [b, c], [c, a]] {
        let (i, j) = (node(from), node(to));
        outline
            .entry((i.min(j), i.max(j)))
            .and_modify(|edge| *edge = None)
            .or_insert(Some([from, to]));
    }
}

fn strip([a, b]: [Vec3; 2], room: [f32; 4], out: &mut Vec<BurntVertex>) {
    let axis = b - a;
    let Some(normal) = axis.cross(Vec3::Y).try_normalize() else {
        return;
    };
    // Use a metre of the original square texture per metre of trim.
    // Projecting the start keeps the UV continuous on subdivided eaves.
    let start = a.dot(axis.normalize());
    let end = start + axis.length();
    let points = [a, b, b - Vec3::Y, a - Vec3::Y];
    let uv = [[start, 0.], [end, 0.], [end, 1.], [start, 1.]];
    out.extend([0, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0].map(|i| BurntVertex {
        position: (points[i] + 0.01 * normal).to_array(),
        light_uv: uv[i],
        room,
    }));
}

pub(super) fn triangles(structures: &Structures, lights: HouseLights) -> Vec<BurntVertex> {
    let mut outline = Outline::new();
    let mesh = structures.mesh();
    for (part, range) in structures.parts().iter().zip(&mesh.parts) {
        if part.kind != StructureKind::Roof {
            continue;
        }
        let indices = &mesh.triangles[range.start as usize..range.end as usize];
        for face in indices.as_chunks::<3>().0 {
            collect(
                &mut outline,
                std::array::from_fn(|i| Vec3::from_array(mesh.vertices[face[i] as usize].position)),
            );
        }
    }
    let [r, g, b] = if lights.multicolored != 0 {
        [1.; 3]
    } else {
        lights.rgb.map(|v| f32::from(v) / 255.)
    };
    let mut vertices = Vec::new();
    let mode = if lights.multicolored != 0 { -3. } else { -4. };
    for edge in outline.into_values().flatten() {
        strip(edge, [r, g, b, mode], &mut vertices);
    }
    vertices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_the_diagonal_and_underside_of_a_roof() {
        let [a, b, c, d] = [Vec3::ZERO, Vec3::Z, Vec3::Z + Vec3::X, Vec3::X];
        let mut outline = Outline::new();
        collect(&mut outline, [a, b, c]);
        collect(&mut outline, [a, c, d]);
        collect(&mut outline, [c, b, a].map(|point| point - Vec3::Y));
        collect(&mut outline, [a, b, b - Vec3::Y]);
        let mut vertices = Vec::new();
        for edge in outline.into_values().flatten() {
            strip(edge, [1., 0., 0., -3.], &mut vertices);
        }
        assert_eq!(vertices.len(), 4 * 12);
        assert!(vertices.iter().all(|v| v.room == [1., 0., 0., -3.]));
    }
}
