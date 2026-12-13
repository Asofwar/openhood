//! Compose a group photograph independently of the live camera.
use super::{table::Table, Subject};
use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_render::preview::PreparedMesh;
use oh_scriptcore::photo_frame::{PhotoRaysV1, PHOTO_VIEWS};
use oh_ui::lot_data::viewer::{OpenLot, PhotoView};
use oh_world::lot::LevelSpec;

#[derive(Clone, Copy)]
struct Candidate {
    angle: f32,
    preference: f32,
    outward: Vec3,
    limit: f32,
    obstruction: Option<f32>,
}

impl Candidate {
    fn consider(&mut self, origin: Vec3, a: Vec3, b: Vec3, c: Vec3) {
        // Two-sided segment intersection. Walls can face either side of the room.
        let e = b - a;
        let f = c - a;
        let p = self.outward.cross(f);
        let det = e.dot(p);
        if det.abs() < f32::EPSILON {
            return;
        }
        let offset = origin - a;
        let u = offset.dot(p) / det;
        if !(0.0..=1.0).contains(&u) {
            return;
        }
        let q = offset.cross(e);
        let v = self.outward.dot(q) / det;
        if v < 0. || u + v > 1. {
            return;
        }
        let distance = f.dot(q) / det;
        if distance > 0. && distance < self.obstruction.unwrap_or(self.limit) {
            self.obstruction = Some(distance);
        }
    }

    fn compose(&self, target: Vec3, subjects: &[Subject], large: bool) -> Result<(f32, Vec3, f32)> {
        let distance = self
            .obstruction
            .map_or(self.limit, |hit| (hit - 0.2).max(1.));
        let eye = target + self.outward * distance;
        let mut cosine = 1_f32;
        for subject in subjects {
            let [min, max] = subject.bounds;
            for x in [min.x, max.x] {
                for y in [min.y, max.y] {
                    for z in [min.z, max.z] {
                        if let Some(ray) = (Vec3::new(x, y, z) - eye).try_normalize() {
                            cosine = cosine.min(-ray.dot(self.outward));
                        }
                    }
                }
            }
        }
        let fov = (2. * cosine.clamp(-1., 1.).acos()).min(75_f32.to_radians());
        ensure!(fov.is_finite() && fov > 0., "empty photo viewing cone");
        let mut score = self.preference;
        if self.angle <= 90. && distance > 2. {
            score += 20.;
        }
        if !large {
            score += distance.min(6.);
        }
        score += 50_f32.to_radians() / fov;
        Ok((score, eye, fov))
    }
}

fn trace(
    candidates: &mut [Candidate],
    target: Vec3,
    mesh: &PreparedMesh,
    indices: &[u32],
    transform: impl Fn([f32; 3]) -> Vec3,
) {
    let vertex = |i: u32| transform(mesh.vertices[i as usize].position);
    for triangle in indices.chunks_exact(3) {
        let a = vertex(triangle[0]);
        let b = vertex(triangle[1]);
        let c = vertex(triangle[2]);
        if a.y.max(b.y).max(c.y) < target.y {
            continue;
        }
        for ray in candidates.iter_mut() {
            ray.consider(target, a, b, c);
        }
    }
}

fn clip(lot: &OpenLot, subjects: &[Subject], target: Vec3, rays: &mut [Candidate]) {
    if let Some(building) = lot.structures() {
        let mesh = building.mesh();
        for (part, range) in building.parts().iter().zip(&mesh.parts) {
            if !part.lowered() {
                trace(
                    rays,
                    target,
                    mesh,
                    &mesh.triangles[range.start as usize..range.end as usize],
                    Vec3::from_array,
                );
            }
        }
    }
    lot.visit_photo_models(|owner, _, instance, mesh| {
        if owner.is_some_and(|id| subjects.iter().any(|s| s.guid == id)) {
            return;
        }
        let transform = |position| Vec3::from_array(instance.transform_point(position));
        let scale = transform([1., 0., 0.]).distance(transform([0.; 3]));
        let center = transform(mesh.center);
        let radius = mesh.radius * scale;
        let offset = center - target;
        if !rays.iter().any(|ray| {
            let t = offset.dot(ray.outward).clamp(0., ray.limit);
            (offset - ray.outward * t).length_squared() <= radius * radius
        }) {
            return;
        }
        trace(rays, target, mesh, &mesh.triangles, transform);
    });
}

fn clip_world(
    target: Vec3,
    rays: &mut [Candidate; PHOTO_VIEWS],
    trace: impl FnOnce(&mut PhotoRaysV1) -> Result<()>,
) -> Result<()> {
    let mut batch = PhotoRaysV1 {
        focus: target.to_array(),
        eyes: rays.map(|ray| (target + ray.outward * ray.limit).to_array()),
        ..Default::default()
    };
    trace(&mut batch)?;
    for (ray, fraction) in rays.iter_mut().zip(batch.fractions) {
        ensure!(
            (0.0..1.0).contains(&fraction),
            "invalid photo obstacle fraction"
        );
        if fraction > 0. {
            let distance = fraction * ray.limit;
            ray.obstruction = Some(distance.min(ray.obstruction.unwrap_or(ray.limit)));
        }
    }
    Ok(())
}

pub(super) fn frame(
    lot: &OpenLot,
    subjects: &[Subject],
    table: &Table,
    trace: impl FnOnce(&mut PhotoRaysV1) -> Result<()>,
) -> Result<PhotoView> {
    select(subjects, table, &lot.levels, |target, rays| {
        clip(lot, subjects, target, rays);
        clip_world(target, rays, trace)
    })
}

fn select(
    subjects: &[Subject],
    table: &Table,
    levels: &[LevelSpec],
    obstacles: impl FnOnce(Vec3, &mut [Candidate; PHOTO_VIEWS]) -> Result<()>,
) -> Result<PhotoView> {
    let first = subjects.first().context("no live photo subject")?;
    let target = subjects.iter().map(|s| s.focus).sum::<Vec3>() / subjects.len() as f32;
    let heading = (first.forward * Vec3::new(1., 0., 1.))
        .try_normalize()
        .context("invalid photo heading")?;
    let diagonal = |s: &Subject| s.bounds[0].distance(s.bounds[1]);
    let largest = subjects.iter().map(diagonal).fold(0., f32::max);
    let large = subjects.iter().any(|s| !s.sim && diagonal(s) > 6.);
    let mut rays = table.map(|(angle, preference)| Candidate {
        angle,
        preference,
        outward: (Quat::from_rotation_y(angle.to_radians()) * heading + Vec3::Y * 0.55).normalize(),
        limit: (2. * largest).max(10.),
        obstruction: None,
    });
    obstacles(target, &mut rays)?;
    let mut best = None;
    for ray in rays {
        let candidate = ray.compose(target, subjects, large)?;
        if best
            .as_ref()
            .map_or(true, |&(score, _, _)| candidate.0 > score)
        {
            best = Some(candidate);
        }
    }
    let (_, eye, horizontal_fov) = best.context("photo camera has no usable direction")?;
    Ok(PhotoView {
        eye,
        target,
        horizontal_fov,
        level: levels
            .iter()
            .filter(|level| subjects.iter().any(|s| s.level == level.id))
            .max_by(|a, b| a.elevation.total_cmp(&b.elevation))
            .map(|level| level.id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(center: Vec3, level: u32) -> Subject {
        Subject {
            guid: 1,
            bounds: [center - Vec3::ONE, center + Vec3::ONE],
            focus: center,
            forward: Vec3::Z,
            level,
            sim: true,
        }
    }

    #[test]
    fn a_two_sided_wall_limits_distance_to_the_nearest_intersection() -> Result<()> {
        let mut ray = Candidate {
            angle: 0.,
            preference: 1.,
            outward: Vec3::Z,
            limit: 10.,
            obstruction: None,
        };
        for (z, sign) in [(-1., 1.), (11., -1.), (5., -1.), (3., 1.), (6., 1.)] {
            ray.consider(
                Vec3::ZERO,
                Vec3::new(-sign, -1., z),
                Vec3::new(sign, -1., z),
                Vec3::new(0., 1., z),
            );
        }
        let actors = [actor(Vec3::ZERO, 2)];
        assert_eq!(ray.obstruction, Some(3.));
        let (_, eye, fov) = ray.compose(Vec3::ZERO, &actors, false)?;
        assert_eq!(eye, Vec3::Z * 2.8);
        assert_eq!(fov, 75_f32.to_radians());
        ray.obstruction = Some(0.5);
        assert_eq!(ray.compose(Vec3::ZERO, &actors, false)?.1, Vec3::Z);
        Ok(())
    }

    #[test]
    fn the_complete_group_controls_focus_level_and_the_field_of_view() -> Result<()> {
        let center = Vec3::new(10., 5., -3.);
        let group = [
            actor(center - 2. * Vec3::X, 3),
            actor(center + 2. * Vec3::X, 1),
        ];
        let mut directions = [(0., 1.); 12];
        directions[11] = (90., 0.5);
        let levels = [
            LevelSpec {
                id: 3,
                elevation: 0.,
            },
            LevelSpec {
                id: 1,
                elevation: 3.,
            },
        ];
        let view = select(&group, &directions, &levels, |target, rays| {
            assert_eq!(target, center);
            clip_world(target, rays, |batch| {
                batch.fractions[..11].fill(0.1);
                Ok(())
            })
        })?;
        assert_eq!(view.target, center);
        assert_eq!(view.level, Some(1));
        assert!(view.eye.x > center.x && view.eye.y > center.y);
        assert!((view.eye.z - center.z).abs() < 1e-5);
        assert!((view.eye.distance(center) - 10.).abs() < 1e-5);
        let single = select(&[actor(center, 3)], &[(90., 0.5); 12], &levels, |_, _| {
            Ok(())
        })?;
        assert!(view.horizontal_fov > single.horizontal_fov);
        Ok(())
    }

    #[test]
    fn world_hits_only_shorten_the_camera_ray_and_invalid_replies_fail() -> Result<()> {
        let mut rays = [Candidate {
            angle: 0.,
            preference: 1.,
            outward: Vec3::Z,
            limit: 10.,
            obstruction: Some(4.),
        }; PHOTO_VIEWS];
        clip_world(Vec3::Y, &mut rays, |batch| {
            assert_eq!(batch.eyes[0], [0., 1., 10.]);
            batch.fractions[0] = 0.25;
            batch.fractions[1] = 0.75;
            Ok(())
        })?;
        assert_eq!(rays[0].obstruction, Some(2.5));
        assert_eq!(rays[1].obstruction, Some(4.));
        assert_eq!(rays[2].obstruction, Some(4.));
        for bad in [1., -1., f32::NAN] {
            assert!(clip_world(Vec3::Y, &mut rays, |batch| {
                batch.fractions[0] = bad;
                Ok(())
            })
            .is_err());
        }
        Ok(())
    }
}
