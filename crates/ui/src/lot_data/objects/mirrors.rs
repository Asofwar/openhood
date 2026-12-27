use glam::Vec3;
use oh_render::preview::{CameraView, MirrorGlass, Vertex};

use super::{ColorLod, ObjectFrame};

/// How far a corner may stand off the plane of flat glass.
const FLAT: f32 = 0.01;

impl ObjectFrame {
    /// The nearest glass that reflects the scene to this camera, and the share
    /// of the environment probe over it.
    pub(in crate::lot_data) fn mirror(&self, camera: &CameraView) -> Option<(MirrorGlass, f32)> {
        self.groups
            .iter()
            .flat_map(|group| {
                let lod = &self.models[&group.key].lods[group.lod_index];
                let state = group.surface.geometry;
                lod.mirror_parts.iter().flat_map(move |&part| {
                    let corners = glass_corners(lod, part, state);
                    (group.instances.iter())
                        .filter(|instance| instance.opacity > 0.)
                        .filter_map(move |instance| {
                            glass(corners.clone().map(|corner| {
                                let point = instance.transform.transform_point(corner.position);
                                let normal = Vec3::from_array(corner.normal);
                                let tip = Vec3::from_array(corner.position) + normal;
                                let tip = instance.transform.transform_point(tip.to_array());
                                (
                                    point.into(),
                                    Vec3::from_array(tip) - Vec3::from_array(point),
                                )
                            }))
                        })
                })
            })
            .filter(|glass| camera.sphere_visible(glass.center.to_array(), glass.radius))
            .filter_map(|glass| Some((glass, glass.probe_share(camera.eye())?)))
            .min_by(|(a, _), (b, _)| {
                let distance = |glass: &MirrorGlass| glass.center.distance(camera.eye().into());
                distance(a).total_cmp(&distance(b))
            })
    }
}

/// The corners of the triangles that a part shows in a geometry state.
fn glass_corners(
    lod: &ColorLod,
    part: usize,
    state: Option<u32>,
) -> impl Iterator<Item = &Vertex> + Clone {
    let chosen = lod
        .geometry_states
        .iter()
        .find(|(name, owner, _)| Some(*name) == state && *owner == part);
    let range = chosen.map_or(&lod.mesh.parts[part], |(_, _, range)| range);
    lod.mesh.triangles[range.start as usize..range.end as usize]
        .iter()
        .map(|&index| &lod.mesh.vertices[index as usize])
}

/// Flat glass through the corners, or nothing if they are not in one plane.
fn glass(corners: impl Iterator<Item = (Vec3, Vec3)> + Clone) -> Option<MirrorGlass> {
    let points = corners.clone().map(|(point, _)| point);
    let low = points.clone().reduce(Vec3::min)?;
    let high = points.clone().reduce(Vec3::max)?;
    let center = (low + high) / 2.;
    // The normals of the corners are rounded. Their plane would leave the back
    // of the mirror in front of a part of the glass. They only tell the side.
    let mut rest = points.clone();
    let mut area = Vec3::ZERO;
    while let (Some(a), Some(b), Some(c)) = (rest.next(), rest.next(), rest.next()) {
        let triangle = (b - a).cross(c - a);
        area += if triangle.dot(area) < 0. {
            -triangle
        } else {
            triangle
        };
    }
    let side = corners.map(|(_, normal)| normal).sum::<Vec3>().dot(area);
    let normal = (area * side.signum()).try_normalize()?;
    points
        .clone()
        .all(|point| normal.dot(point - center).abs() < FLAT)
        .then(|| MirrorGlass {
            center,
            normal,
            radius: (high - low).length() / 2.,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_corners_make_glass_and_bent_ones_do_not() {
        // The corners of an installed mirror have normals half a degree off.
        let rounded = Vec3::new(0.0078125, -0.0078125, -0.984375);
        let corners = |bend: f32| {
            let quad = [
                [1., 0., 2.],
                [3., 0., 2.],
                [3., 4., 2.],
                [1., 4., 2. + bend],
            ];
            [0, 1, 2, 0, 2, 3].map(|corner| (Vec3::from_array(quad[corner]), rounded))
        };
        let flat = glass(corners(0.).into_iter()).unwrap();
        assert_eq!(flat.center, Vec3::new(2., 2., 2.));
        assert_eq!(flat.normal, Vec3::NEG_Z);
        assert!((flat.radius - 5_f32.sqrt()).abs() < 1e-6);
        assert_eq!(glass(corners(0.5).into_iter()), None);
        assert_eq!(glass(std::iter::empty()), None);
    }
}
