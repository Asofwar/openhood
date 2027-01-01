//! Memory photos use a separate view of the resident saved world.
use super::photo_queue::{Arrival, Shot, Try};
use super::{finish_gpu_work, photo_models, sims, wgpu, OpenLot, RenderTarget, SavedSceneRenderer};
use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};
use oh_render::preview::{ParticlePass, Vertex};
use oh_scriptcore::photo_frame::{PhotoRaysV1, TracePhotoV1, PHOTO_BYTES};
use oh_ui::lot_data::viewer::{PhotoLeases, PhotoView};

mod camera;
mod table;

/// What a try that lacked something leaves to the next one. The camera is
/// chosen once, as in the original game.
pub(super) struct Unfinished {
    view: PhotoView,
    _leases: PhotoLeases,
}

#[derive(Clone, Copy)]
struct Subject {
    guid: u64,
    bounds: [Vec3; 2],
    focus: Vec3,
    forward: Vec3,
    level: u32,
    sim: bool,
}

type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

fn bounds(points: impl Iterator<Item = Vec3>) -> Result<[Vec3; 2]> {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = -min;
    for point in points {
        ensure!(point.is_finite(), "non-finite photo geometry");
        min = min.min(point);
        max = max.max(point);
    }
    ensure!(min.is_finite() && min != max, "empty photo geometry");
    Ok([min, max])
}

/// Read the deformation already submitted by the live simulation. No animation
/// sample, time advance, or second skinning dispatch is required for a photo.
fn skinned_bounds((device, queue): Gpu<'_>, vertices: &wgpu::Buffer) -> Result<[Vec3; 2]> {
    let size = vertices.size();
    let stride = std::mem::size_of::<Vertex>();
    ensure!(
        size > 0 && size % stride as u64 == 0,
        "invalid photo vertex stream"
    );
    let copy = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Posed photo subject"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(vertices, 0, &copy, 0, size);
    let (send, receive) = std::sync::mpsc::channel();
    encoder.map_buffer_on_submit(&copy, wgpu::MapMode::Read, .., move |result| {
        let _ = send.send(result);
    });
    let submitted = queue.submit([encoder.finish()]);
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submitted),
        timeout: None,
    })?;
    receive.recv()??;
    let bytes = copy.slice(..).get_mapped_range()?;
    bounds(bytes.chunks_exact(stride).map(|vertex| {
        let component =
            |i| f32::from_ne_bytes([vertex[i], vertex[i + 1], vertex[i + 2], vertex[i + 3]]);
        Vec3::new(component(0), component(4), component(8))
    }))
}

fn subject(gpu: Gpu<'_>, lot: &OpenLot, sims: &sims::Scene, guid: u64) -> Result<Option<Subject>> {
    if let Some((id, vertices, skeleton)) = sims.photo_actor(guid) {
        let Some(frame) = lot.photo_character(id) else {
            return Ok(None);
        };
        let bounds = skinned_bounds(gpu, vertices)?;
        let placement = Mat4::from_cols_array(frame.palette.last().context("no actor placement")?);
        let mut focus = (bounds[0] + bounds[1]) * 0.5;
        if let Some(index) = skeleton
            .joints()
            .iter()
            .position(|joint| joint.name.eq_ignore_ascii_case("b__Spine1__"))
        {
            let pose = Mat4::from_cols_array(
                frame
                    .palette
                    .get(index)
                    .context("missing spine palette entry")?,
            );
            focus = (pose * skeleton.inverse_bind()[index].inverse())
                .w_axis
                .truncate();
        }
        if lot.photo_waterline().is_some_and(|height| focus.y < height) {
            focus.y += 1.;
        }
        return Ok(Some(Subject {
            guid,
            bounds,
            focus,
            forward: placement.z_axis.truncate(),
            level: frame.level,
            sim: true,
        }));
    }
    let mut found = None;
    lot.visit_photo_models(|owner, level, transform, mesh| {
        if owner == Some(guid) {
            let place = |point| Vec3::from_array(transform.transform_point(point));
            found = Some(
                bounds(mesh.vertices.iter().map(|v| place(v.position))).map(|bounds| Subject {
                    guid,
                    bounds,
                    focus: (bounds[0] + bounds[1]) * 0.5,
                    forward: place(Vec3::Z.to_array()) - place([0.; 3]),
                    level,
                    sim: false,
                }),
            );
        }
    });
    found.transpose()
}

/// Why the drawn lot has no model to frame for a photo subject.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Absence {
    /// The renderer never drew the lot.
    Lot,
    /// Neither an actor nor an object model of the lot: hidden by the scripts,
    /// not loaded, or a lot id. Only the script side can tell which.
    Model,
    /// The actor is loaded, but the last frame did not draw it on this lot.
    Hidden,
}

impl std::fmt::Display for Absence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Lot => "the lot is not resident",
            Self::Model => "nothing of it is drawn there",
            Self::Hidden => "its actor is loaded but not drawn",
        })
    }
}

/// `actor` is a loaded actor and whether the last frame drew it. Only a
/// subject that is no actor is looked up among the `object` models.
fn absence(actor: Option<bool>, object: impl FnOnce() -> bool) -> Option<Absence> {
    match actor {
        Some(true) => None,
        Some(false) => Some(Absence::Hidden),
        None if object() => None,
        None => Some(Absence::Model),
    }
}

fn absence_line(lot: u64, absent: &[(u64, Absence)]) -> String {
    let absent: Vec<_> = absent
        .iter()
        .map(|(guid, why)| format!("{guid:016X} ({why})"))
        .collect();
    format!("photo on lot {lot:016X} lacks {}", absent.join(", "))
}

impl SavedSceneRenderer {
    /// Names every subject [`Self::has_photo_subject`] rejects, with the reason.
    pub(super) fn absent_photo_subjects(&self, lot: u64, subjects: &[u64]) -> String {
        let absent: Vec<_> = subjects
            .iter()
            .filter_map(|&guid| Some((guid, self.photo_absence(lot, guid)?)))
            .collect();
        absence_line(lot, &absent)
    }

    /// Whether the lot holds a drawn model of any photo subject. The test
    /// follows the choice [`subject`] makes, without touching the GPU.
    pub(super) fn has_photo_subject(&self, lot: u64, subjects: &[u64]) -> bool {
        subjects
            .iter()
            .any(|&guid| self.photo_absence(lot, guid).is_none())
    }

    /// What the last frame of the lot knows of the subjects of a photo.
    pub(super) fn photo_subject(&self, lot: u64, subjects: &[u64]) -> Arrival {
        let coming = |(_, _, sims): &(_, _, sims::Scene)| sims.awaits(subjects);
        if self.has_photo_subject(lot, subjects) {
            Arrival::Ready
        } else if self.lots.get(&lot).is_some_and(coming) {
            Arrival::Coming
        } else {
            Arrival::Absent
        }
    }

    fn photo_absence(&self, lot: u64, guid: u64) -> Option<Absence> {
        let Some((_, lot, sims)) = self.lots.get(&lot) else {
            return Some(Absence::Lot);
        };
        let actor = sims
            .photo_actor(guid)
            .map(|(id, ..)| lot.photo_character(id).is_some());
        absence(actor, || {
            let mut found = false;
            lot.visit_photo_models(|owner, _, _, _| found |= owner == Some(guid));
            found
        })
    }

    pub(super) fn capture_photo(
        &mut self,
        lot_id: u64,
        style: u32,
        subjects: &[u64],
        trace: Option<TracePhotoV1>,
        tried: (Option<&Unfinished>, Try),
    ) -> Result<Shot<Unfinished>> {
        ensure!(style == 0, "unsupported camera effect {style}");
        ensure!(!subjects.is_empty(), "a memory photo requires a subject");
        let trace = trace.context("photo camera requires the active world")?;
        let table = table::installed()?;
        self.capture_with_table(lot_id, subjects, table, tried, |rays| {
            // SAFETY: the worker holds the library for the whole request.
            // IDs and the ray batch are disjoint and live through the return.
            let status = unsafe { trace(lot_id, subjects.as_ptr(), subjects.len(), rays) };
            ensure!(
                status == 1,
                "could not trace photo obstacles (status {status})"
            );
            Ok(())
        })
    }

    pub(super) fn capture_with_table(
        &mut self,
        lot_id: u64,
        subjects: &[u64],
        table: &table::Table,
        (begun, this): (Option<&Unfinished>, Try),
        trace: impl FnOnce(&mut PhotoRaysV1) -> Result<()>,
    ) -> Result<Shot<Unfinished>> {
        let (_, lot, sims) = self
            .lots
            .get_mut(&lot_id)
            .context("photo lot is not resident")?;
        let gpu = (&self.device, &self.queue);
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let frame = |lot: &OpenLot| {
            let (mut actors, mut absent) = (Vec::new(), Vec::new());
            for &guid in subjects {
                match subject(gpu, lot, sims, guid)? {
                    Some(actor) => actors.push(actor),
                    None => absent.push(guid),
                }
            }
            ensure!(
                !actors.is_empty(),
                "no resident model for photo subjects {subjects:X?}"
            );
            if !absent.is_empty() {
                use std::io::Write;
                // A lot id never has a model; a Sim without one is left out.
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "Photo frames {} of {} subjects, no model of {absent:X?}",
                    actors.len(),
                    subjects.len()
                );
            }
            camera::frame(lot, &actors, table, trace)
        };
        let result = (|| {
            let view = match begun {
                Some(begun) => begun.view.clone(),
                None => frame(lot)?,
            };
            let target = RenderTarget::new(&self.device, [512; 2]);
            let (status, leases) =
                lot.draw_photo(gpu, &self.preview, &self.renderer, &target, &view)?;
            // The light is that of the window, which the photo does not wait for.
            let models = photo_models(false, u32::from(status.object_nodes_pending), &status);
            if !this.takes(models) {
                return Ok(Shot::Again(Unfinished {
                    view,
                    _leases: leases,
                }));
            }
            let mosaics = self.particles.photo_mosaics(sims);
            if !mosaics.is_empty() {
                ParticlePass::cover_photo(gpu, &target.color, &lot.photo_camera(&view)?, mosaics);
            }
            let pixels = sims::portrait::readback(gpu, &target)?;
            ensure!(pixels.len() == PHOTO_BYTES, "invalid photo dimensions");
            Ok(Shot::Taken(pixels))
        })();
        finish_gpu_work(&self.device, scope)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{absence, absence_line, Absence};

    #[test]
    fn a_hidden_actor_is_not_mistaken_for_a_missing_model() {
        assert_eq!(absence(Some(true), || unreachable!()), None);
        assert_eq!(
            absence(Some(false), || unreachable!()),
            Some(Absence::Hidden)
        );
        assert_eq!(absence(None, || true), None);
        assert_eq!(absence(None, || false), Some(Absence::Model));
    }

    #[test]
    fn an_ended_wait_names_each_absent_subject_and_the_reason() {
        assert_eq!(
            absence_line(0x20, &[(7, Absence::Hidden), (0x20, Absence::Model)]),
            "photo on lot 0000000000000020 lacks \
             0000000000000007 (its actor is loaded but not drawn), \
             0000000000000020 (nothing of it is drawn there)"
        );
    }
}
