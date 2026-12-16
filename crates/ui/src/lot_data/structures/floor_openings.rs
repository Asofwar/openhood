//! Subtract the transparent runs of object masks in the floor's XZ plane.
//! Vertices at new edges interpolate the original elevation and finish UV.

use glam::{Mat2, Vec2, Vec3, Vec3Swizzles};
use oh_formats::rcol::Mesh;
use oh_world::lot::Opening;
use oh_world::lot_build::Opening as Live;

pub(in crate::lot_data) struct Rectangle {
    level: u32,
    center: Vec2,
    half: Vec2,
    axes: Mat2,
    radius: Vec2,
}

impl Rectangle {
    pub(in crate::lot_data) fn new(level: u32, row: &Live, span: &Opening) -> Self {
        let size = Vec2::from_array(row.b);
        let axes = Mat2::from_angle(-row.yaw);
        let low = Vec2::new(span.along[0], 1. - span.vertical[1]);
        let high = Vec2::new(span.along[1], 1. - span.vertical[0]);
        let center = Vec2::from_array(row.a) + axes * ((low + high - Vec2::ONE) * 0.5 * size);
        let half = (high - low) * 0.5 * size;
        let radius = axes.x_axis.abs() * half.x + axes.y_axis.abs() * half.y;
        Self {
            level,
            center,
            half,
            axes,
            radius,
        }
    }

    fn overlaps(&self, level: u32, min: Vec2, max: Vec2) -> bool {
        self.level == level
            && (self.center + self.radius).cmpgt(min).all()
            && (self.center - self.radius).cmplt(max).all()
    }

    // Each split keeps a disjoint outer piece. Only the portion inside
    // every edge is the actual opening and can be dropped.
    fn subtract(&self, mut face: Vec<Vertex>, out: &mut Vec<Vec<Vertex>>) {
        for (direction, extent) in [
            (self.axes.x_axis, self.half.x),
            (-self.axes.x_axis, self.half.x),
            (self.axes.y_axis, self.half.y),
            (-self.axes.y_axis, self.half.y),
        ] {
            if face.len() < 3 {
                return;
            }
            let (inside, outside) = split(&face, direction, direction.dot(self.center) + extent);
            if outside.len() >= 3 {
                out.push(outside);
            }
            face = inside;
        }
    }
}

#[derive(Clone, Copy)]
struct Vertex {
    p: Vec3,
    uv: Vec2,
}

fn split(face: &[Vertex], axis: Vec2, limit: f32) -> (Vec<Vertex>, Vec<Vertex>) {
    let mut inner = Vec::new();
    let mut outer = Vec::new();
    let mut a = face[face.len() - 1];
    let mut d = axis.dot(a.p.xz()) - limit;
    for &b in face {
        let e = axis.dot(b.p.xz()) - limit;
        if (d < 0. && e > 0.) || (d > 0. && e < 0.) {
            let t = d / (d - e);
            let intersection = Vertex {
                p: a.p.lerp(b.p, t),
                uv: a.uv.lerp(b.uv, t),
            };
            inner.push(intersection);
            outer.push(intersection);
        }
        if e <= 0. {
            inner.push(b);
        }
        if e >= 0. {
            outer.push(b);
        }
        a = b;
        d = e;
    }
    (inner, outer)
}

pub(super) fn push(
    mesh: &mut Mesh,
    vertices: &[Vec3],
    uv: &[[f32; 2]],
    level: u32,
    holes: &[Rectangle],
) {
    if holes.is_empty() {
        super::push_face(mesh, vertices, uv);
        return;
    }
    let min = vertices
        .iter()
        .map(|v| v.xz())
        .fold(Vec2::INFINITY, Vec2::min);
    let max = vertices
        .iter()
        .map(|v| v.xz())
        .fold(Vec2::NEG_INFINITY, Vec2::max);
    let mut holes = holes
        .iter()
        .filter(|h| h.overlaps(level, min, max))
        .peekable();
    if holes.peek().is_none() {
        super::push_face(mesh, vertices, uv);
        return;
    }
    let mut faces = vec![vertices
        .iter()
        .zip(uv)
        .map(|(&p, &uv)| Vertex {
            p,
            uv: Vec2::from_array(uv),
        })
        .collect()];
    for hole in holes {
        let mut remaining = Vec::new();
        for face in faces {
            hole.subtract(face, &mut remaining);
        }
        faces = remaining;
        if faces.is_empty() {
            return;
        }
    }
    for face in faces {
        let points: Vec<_> = face.iter().map(|v| v.p).collect();
        let texture: Vec<_> = face.iter().map(|v| v.uv.to_array()).collect();
        super::push_face(mesh, &points, &texture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtracts_a_rotated_hole_only_once_and_retains_height_and_uv() {
        let mut mesh = Mesh::default();
        let row = Live {
            a: [1., 1.],
            b: [1., 1.],
            yaw: std::f32::consts::FRAC_PI_4,
            ..Live::default()
        };
        let cut = || {
            Rectangle::new(
                0,
                &row,
                &Opening {
                    along: [0., 1.],
                    vertical: [0., 1.],
                },
            )
        };
        let uv = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
        let points = uv.map(|[u, v]| Vec3::new(u * 2., u, v * 2.));
        push(&mut mesh, &points, &uv, 0, &[cut(), cut()]);
        let area = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let point = |i: usize| Vec3::from_array(mesh.positions[t[i] as usize]).xz();
                ((point(1) - point(0)).perp_dot(point(2) - point(0))).abs() * 0.5
            })
            .sum::<f32>();
        assert!((area - 3.).abs() < 1e-4);
        for (p, uv) in mesh.positions.iter().zip(mesh.uvs.iter()) {
            assert!((p[1] - uv[0]).abs() < 1e-6);
        }
    }
}
