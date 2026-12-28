use glam::Vec3;
use oh_render::preview::{mirror_view, CameraView, MirrorGlass, Vertex};

use super::{ColorLod, ObjectFrame, Placement};

/// How far a corner may stand off the plane of flat glass.
const FLAT: f32 = 0.01;
/// How far behind the glass a mirror of a room shows the scene, in metres,
const ROOM_REACH: f32 = 15.;
/// and one that hangs outdoors.
const OUTDOOR_REACH: f32 = 100.;

/// The seen mirrors of one plane, for which the scene is drawn once more.
pub(in crate::lot_data) struct Reflection {
    /// Every piece of glass with the share of the environment probe over it.
    pub glass: Vec<(MirrorGlass, f32)>,
    /// Mirrors of a room leave out the land around the lot.
    pub outdoors: bool,
    pub view: CameraView,
    pub frame: ObjectFrame,
}

/// The glass of one plane before its view is known.
pub(super) struct Plane {
    glass: Vec<(MirrorGlass, f32)>,
    outdoors: bool,
}

impl Plane {
    fn holds(&self, (glass, outdoors): (&MirrorGlass, bool)) -> bool {
        let (first, _) = self.glass[0];
        self.outdoors == outdoors
            && first.normal.dot(glass.normal) > 0.99999
            && first.normal.dot(glass.center - first.center).abs() < FLAT
    }

    /// What this glass shows to the camera, or none if it is not in the picture.
    pub fn seen_by(&self, camera: &CameraView) -> Option<CameraView> {
        let glass: Vec<_> = self.glass.iter().map(|(glass, _)| *glass).collect();
        let reach = if self.outdoors {
            OUTDOOR_REACH
        } else {
            ROOM_REACH
        };
        mirror_view(camera, &glass, reach)
    }

    pub fn showing(self, view: CameraView, frame: ObjectFrame) -> Reflection {
        Reflection {
            glass: self.glass,
            outdoors: self.outdoors,
            view,
            frame,
        }
    }
}

impl ObjectFrame {
    /// The glass that can reflect the scene to this camera, and the planes of
    /// what is not known to be `hidden` behind other things.
    pub(super) fn mirrors(
        &self,
        placements: &[Placement],
        camera: &CameraView,
        hidden: &[MirrorGlass],
    ) -> (Vec<MirrorGlass>, Vec<Plane>) {
        let mut faced = Vec::new();
        let mut planes = Vec::<Plane>::new();
        for (glass, placement) in self.glass() {
            if !camera.sphere_visible(glass.center.to_array(), glass.radius) {
                continue;
            }
            let Some(share) = glass.probe_share(camera.eye()) else {
                continue;
            };
            faced.push(glass);
            if hidden.contains(&glass) {
                continue;
            }
            let outdoors = !placements[placement].in_room;
            let plane = planes
                .iter_mut()
                .find(|plane| plane.holds((&glass, outdoors)));
            match plane {
                Some(plane) => plane.glass.push((glass, share)),
                None => planes.push(Plane {
                    glass: vec![(glass, share)],
                    outdoors,
                }),
            }
        }
        (faced, planes)
    }

    /// The flat glass of the frame, each with the index of its placement.
    fn glass(&self) -> impl Iterator<Item = (MirrorGlass, usize)> + '_ {
        self.groups.iter().flat_map(|group| {
            let lod = &self.models[&group.key].lods[group.lod_index];
            let state = group.surface.geometry;
            lod.mirror_parts.iter().flat_map(move |&part| {
                let corners = glass_corners(lod, part, state);
                (group.instances.iter())
                    .filter(|instance| instance.opacity > 0.)
                    .filter_map(move |instance| {
                        let glass = glass(corners.clone().map(|corner| {
                            let point = instance.transform.transform_point(corner.position);
                            let normal = Vec3::from_array(corner.normal);
                            let tip = Vec3::from_array(corner.position) + normal;
                            let tip = instance.transform.transform_point(tip.to_array());
                            (
                                point.into(),
                                Vec3::from_array(tip) - Vec3::from_array(point),
                            )
                        }));
                        Some((glass?, instance.placement_index))
                    })
            })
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
