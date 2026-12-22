//! Bound a posed mesh with its actual GPU palette. Every skinned vertex is
//! a convex combination of the transformed points of its nonzero joints.
use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat4, Vec3};
use oh_render::preview::{Influence, Vertex};

use super::Scene;

#[derive(Default)]
pub(super) struct Coverage {
    joints: Vec<(usize, Vec3, Vec3)>,
    posed: Option<[[f32; 3]; 2]>,
}

impl Coverage {
    pub(super) fn new(vertices: &[Vertex], influences: &[Influence]) -> Self {
        let mut boxes = BTreeMap::new();
        for (vertex, weights) in vertices.iter().zip(influences) {
            let point = Vec3::from_array(vertex.position);
            for joint in weights.active_joints() {
                let (min, max) = boxes.entry(joint).or_insert((point, point));
                *min = min.min(point);
                *max = max.max(point);
            }
        }
        let joints = boxes
            .into_iter()
            .map(|(joint, (a, b))| (joint, (a + b) * 0.5, (b - a) * 0.5))
            .collect();
        Self {
            joints,
            posed: None,
        }
    }

    pub(super) fn update(&mut self, palette: &[Mat4]) {
        self.posed = None;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for &(slot, center, extent) in &self.joints {
            let Some(matrix) = palette.get(slot) else {
                return;
            };
            let center = matrix.transform_point3(center);
            let radius = matrix.x_axis.truncate().abs() * extent.x
                + matrix.y_axis.truncate().abs() * extent.y
                + matrix.z_axis.truncate().abs() * extent.z;
            if !center.is_finite() || !radius.is_finite() {
                return;
            }
            min = min.min(center - radius);
            max = max.max(center + radius);
        }
        if min.is_finite() && max.is_finite() {
            self.posed = Some([min.to_array(), max.to_array()]);
        }
    }
}

impl Scene {
    /// Missing or malformed target words use zero and cover every placed actor
    /// until the binding arrives. An absent palette requests full-frame cover.
    pub(in crate::saved_scene) fn mosaic_bounds(
        &self,
        targets: &BTreeSet<u64>,
    ) -> Vec<Option<[[f32; 3]; 2]>> {
        if targets.is_empty() {
            return Vec::new();
        }
        self.actors
            .values()
            .filter(|actor| {
                actor.shown
                    && self.particle_anchors.contains_key(&actor.guid)
                    && (targets.contains(&0) || targets.contains(&actor.guid))
            })
            .map(|actor| actor.coverage.posed)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_and_rigid_vertices_stay_inside_the_animated_box() -> anyhow::Result<()> {
        let vertices = [[0., 0., 0.], [1., 2., 0.], [3., 0., 0.]].map(|position| Vertex {
            position,
            normal: [0.; 3],
            uv: [0.; 2],
        });
        let mixed = Influence::new([0, 1, 0, 0], [0.5, 0.5, 0., 0.], 2)?;
        let rigid = Influence::new([1; 4], [1., 0., 0., 0.], 2)?;
        let mut cover = Coverage::new(&vertices, &[mixed, mixed, rigid]);
        let palette = [
            Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Mat4::from_translation(Vec3::new(5., 2., -4.)),
        ];
        cover.update(&palette);
        let [lo, hi] = cover.posed.unwrap().map(Vec3::from_array);
        for point in [
            Vec3::new(2.5, 1., -2.),
            Vec3::new(2., 2.5, -2.),
            Vec3::new(8., 2., -4.),
        ] {
            assert!(point.cmpge(lo).all() && point.cmple(hi).all());
        }
        cover.update(&[]);
        assert!(cover.posed.is_none());
        Ok(())
    }
}
