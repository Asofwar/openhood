use std::{collections::BTreeMap, ops::Range};

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_render::preview::{
    wgpu, CameraView, PickedGeometry, PreviewRenderer, SceneBatches, ScenePicker, SceneProbe,
    StaticBatch,
};

use super::{installed::roads, objects::UNCLICKABLE, OpenLot, StructureKind};

/// Geometry submitted to the active lot view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneHitKind {
    Terrain,
    Floor,
    Wall,
    Roof,
    Object,
    Sim,
    Street,
    Sidewalk,
    Water,
    Exterior,
}

/// The first surface along the cursor ray, in Y-up world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneHit {
    pub world_pos: [f32; 3],
    pub guid: u64,
    pub kind: SceneHitKind,
    pub cas_id: i32,
    pub distance: f32,
    pub level: Option<i32>,
}

impl SceneHit {
    fn from_lot(
        origin: [f32; 3],
        heading: f32,
        eye: [f32; 3],
        point: [f32; 3],
        (kind, guid, level): (SceneHitKind, u64, Option<i32>),
    ) -> Self {
        let point = Vec3::from_array(point);
        let world = Vec3::from_array(origin) + Quat::from_rotation_y(heading) * point;
        Self {
            world_pos: world.to_array(),
            distance: Vec3::from_array(eye).distance(point),
            kind,
            guid,
            level,
            cas_id: -1,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Surface {
    LotTerrain,
    Shell,
    Structure,
    Actor(u32),
    WorldTerrain,
    Neighbor(Option<u64>),
    Street,
    Sea,
}

#[derive(Default)]
pub(super) struct ScenePicking {
    lot: Option<u64>,
    pub(super) actors: BTreeMap<u32, (u64, i32)>,
    cursor: Option<[f32; 2]>,
    submitted_eye: Option<[f32; 3]>,
    surfaces: Vec<Surface>,
    placements: Vec<usize>,
    held: Option<usize>,
    picker: Option<ScenePicker>,
    /// The ground that the view leaves out, and whether this view does.
    ground: (Option<ScenePicker>, bool),
    coverage: Option<ScenePicker>,
    collect_coverage: bool,
}

impl ScenePicking {
    pub(super) fn new(lot: Option<u64>) -> Self {
        Self {
            lot,
            ..Default::default()
        }
    }

    fn request(&mut self, cursor: Option<[f32; 2]>) {
        self.cursor =
            cursor.filter(|uv| self.lot.is_some() && uv.iter().all(|x| (0.0..1.0).contains(x)));
        self.begin_frame();
    }

    pub(super) fn begin_frame(&mut self) {
        self.submitted_eye = None;
        self.surfaces.clear();
        self.placements.clear();
        self.ground.1 = false;
    }

    pub(super) fn surface(&mut self, surface: Surface) {
        if self.cursor.is_some() || self.collect_coverage {
            self.surfaces.push(surface);
        }
    }

    pub(super) fn world_terrain(&mut self, count: usize) {
        if self.cursor.is_some() || self.collect_coverage {
            self.surfaces.resize(count, Surface::WorldTerrain);
        }
    }

    /// Takes the lot terrain, which comes first, and the world terrain behind the first
    /// `count` other surfaces out of the view.
    pub(super) fn hide_ground(&mut self, count: usize) {
        if !self.surfaces.is_empty() {
            self.surfaces.remove(0);
            self.surfaces.truncate(count);
        }
        self.ground.1 = true;
    }

    pub(super) fn placements(&mut self) -> Option<&mut Vec<usize>> {
        (self.cursor.is_some() || self.collect_coverage).then_some(&mut self.placements)
    }

    pub(super) fn submit(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        view: (&CameraView, [u32; 2], Option<&SceneProbe>),
        batches: &SceneBatches<'_>,
        ground: &[StaticBatch<'_>],
        particles: Option<&oh_render::preview::ParticlePass>,
    ) -> Result<()> {
        if self.cursor.is_none() && !self.collect_coverage {
            return Ok(());
        }
        ensure!(
            self.surfaces.len() == batches.surfaces.len()
                && self.placements.len()
                    == batches.objects.as_ref().map_or(0, |o| o.transforms.len()),
            "pick metadata does not match visible geometry"
        );
        if self.collect_coverage {
            self.coverage
                .get_or_insert_with(|| ScenePicker::for_coverage(gpu.0, preview))
                .submit_with_particles(gpu, preview, view, batches, [0.5; 2], particles)?;
        }
        let Some(cursor) = self.cursor.take() else {
            return Ok(());
        };
        let picker = self
            .picker
            .get_or_insert_with(|| ScenePicker::new(gpu.0, preview));
        let mut draws = Vec::new();
        let visible;
        let skip = |index: u32| {
            let placement = self.placements.get(index as usize).copied();
            placement == Some(UNCLICKABLE) || (placement.is_some() && placement == self.held)
        };
        let instances = 0..self.placements.len() as u32;
        let batches = if let Some(objects) = batches
            .objects
            .as_ref()
            .filter(|_| instances.into_iter().any(skip))
        {
            use oh_render::preview::{InstanceBatch, SceneInstances};
            // Split affected draws without compacting the transform stream.
            // All remaining instance keys still index the original placements.
            for batch in objects.batches {
                draws.extend(
                    ranges_without(batch.instances.clone(), skip).map(|instances| InstanceBatch {
                        mesh: batch.mesh,
                        instances,
                        opacity: batch.opacity,
                    }),
                );
            }
            visible = SceneBatches {
                surfaces: batches.surfaces,
                objects: Some(SceneInstances {
                    buffer: objects.buffer,
                    transforms: objects.transforms,
                    batches: &draws,
                    individual_draws: objects.individual_draws,
                }),
            };
            &visible
        } else {
            batches
        };
        picker.submit_with_particles(gpu, preview, view, batches, cursor, particles)?;
        if self.ground.1 {
            let hidden = SceneBatches {
                surfaces: ground,
                objects: None,
            };
            (self.ground.0)
                .get_or_insert_with(|| ScenePicker::new(gpu.0, preview))
                .submit_with_particles(gpu, preview, view, &hidden, cursor, None)?;
        }
        self.submitted_eye = Some(view.0.eye());
        Ok(())
    }
}

/// The parts of a range between the skipped indices.
fn ranges_without(
    mut range: Range<u32>,
    skip: impl Fn(u32) -> bool,
) -> impl Iterator<Item = Range<u32>> {
    std::iter::from_fn(move || {
        let start = range.find(|&index| !skip(index))?;
        let end = range.find(|&index| skip(index)).unwrap_or(range.end);
        Some(start..end)
    })
}

impl OpenLot {
    /// Collect visible object and actor extents independently of the cursor.
    pub fn set_capture_coverage(&mut self, enabled: bool) {
        self.picking.collect_coverage = enabled;
        if !enabled {
            self.picking.coverage = None;
        }
    }

    /// Alternating simulation GUIDs and packed XYWH values for the completed view.
    pub fn object_coverage(&self) -> Result<Vec<u64>> {
        let mut owners = BTreeMap::<u64, [u8; 4]>::new();
        let Some(picker) = &self.picking.coverage else {
            return Ok(Vec::new());
        };
        picker.visit_coverage(|geometry, rect| {
            let Some((SceneHitKind::Object | SceneHitKind::Sim, id, _)) =
                self.picked_owner(geometry)
            else {
                return;
            };
            if id == 0 {
                return;
            }
            let target = owners.entry(id).or_insert(rect);
            target[0] = target[0].min(rect[0]);
            target[1] = target[1].min(rect[1]);
            target[2] = target[2].max(rect[2]);
            target[3] = target[3].max(rect[3]);
        })?;
        Ok(owners
            .into_iter()
            .flat_map(|(id, [x, y, r, b])| {
                let packed = u32::from_be_bytes([
                    x,
                    y,
                    (r - x).saturating_add(1),
                    (b - y).saturating_add(1),
                ]);
                [id, u64::from(packed)]
            })
            .collect())
    }

    /// The hand preview draws in the main view, also with walls down, but never occludes
    /// its drop target.
    pub fn set_tool_model(&mut self, guid: u64) {
        self.picking.held = self.objects.index_of_guid(guid);
        self.objects.set_held(guid);
    }

    /// Build mode keeps doors and windows in sight when their walls are lowered.
    pub fn set_build_mode(&mut self, build: bool) {
        self.objects.set_build_mode(build);
    }

    /// Which doors stay in sight in live mode while their walls are down. `rule` names the
    /// answers of the next frame of the window and is zero when every door hides. Without
    /// one the next frame is another view, which leaves the doors as they are.
    ///
    /// `answers` are those to [`Self::waiting_doors`] under the same rule. The viewer
    /// never asks: the scripts must not run while it draws.
    pub fn set_live_doors(&mut self, rule: Option<u64>, answers: &[(u64, bool)]) {
        self.objects.set_live_doors(rule, answers);
    }

    /// The doors whose walls went down, or whose rule changed, since their last answer.
    pub fn waiting_doors(&self) -> Vec<u64> {
        self.objects.waiting_doors().collect()
    }

    /// Arm the next visible view. Coordinates start at the upper left.
    pub fn set_pick_cursor(&mut self, cursor: Option<[f32; 2]>) {
        self.picking.request(cursor);
    }

    /// Connect the short-lived character stream to its simulation identity.
    pub fn set_actor_pick_owner(&mut self, id: u32, guid: u64, level: i32) {
        self.picking.actors.insert(id, (guid, level));
    }

    /// Read the last submitted view after its GPU work has completed.
    pub fn picked(&self) -> Result<Option<SceneHit>> {
        let state = &self.picking;
        let Some(eye) = state.submitted_eye else {
            return Ok(None);
        };
        let seen = state.picker.as_ref().context("missing scene picker")?;
        let (sample, owner) = if let Some(sample) = seen.sample()? {
            let owner = self.picked_owner(sample.geometry);
            (sample, owner.context("missing picked geometry owner")?)
        } else {
            // A tool under the ground goes on along the ray that meets the ground.
            let ground = state.ground.0.as_ref().filter(|_| state.ground.1);
            let Some(sample) = ground.map(ScenePicker::sample).transpose()?.flatten() else {
                return Ok(None);
            };
            let lot = matches!(sample.geometry, PickedGeometry::Surface { index: 0, .. });
            let lot = state.lot.filter(|_| lot).unwrap_or_default();
            (sample, (SceneHitKind::Terrain, lot, None))
        };
        let origin = self.world_origin.context("missing pick world transform")?;
        Ok(Some(SceneHit::from_lot(
            origin,
            self.probe_yaw,
            eye,
            sample.position,
            owner,
        )))
    }

    fn picked_owner(&self, geometry: PickedGeometry) -> Option<(SceneHitKind, u64, Option<i32>)> {
        use SceneHitKind as Kind;
        let state = &self.picking;
        let signed = |level| self.lot_lighting_lowest_level.checked_add_unsigned(level);
        Some(match geometry {
            PickedGeometry::Particle(owner) => (Kind::Object, owner, None),
            PickedGeometry::Instance(index) => {
                let (owner, level) = self.objects.pick_owner(*state.placements.get(index)?)?;
                (Kind::Object, owner, signed(level))
            }
            PickedGeometry::Surface { index, part } => match *state.surfaces.get(index)? {
                Surface::LotTerrain => (Kind::Terrain, state.lot?, None),
                Surface::WorldTerrain => (Kind::Terrain, 0, None),
                Surface::Shell => (Kind::Exterior, state.lot?, None),
                Surface::Neighbor(id) => (Kind::Exterior, id.unwrap_or_default(), None),
                Surface::Sea => (Kind::Water, 0, None),
                Surface::Street if roads::is_sidewalk(part) => (Kind::Sidewalk, 0, None),
                Surface::Street => (Kind::Street, 0, None),
                Surface::Actor(id) => {
                    let &(guid, level) = state.actors.get(&id)?;
                    (Kind::Sim, guid, Some(level))
                }
                Surface::Structure => {
                    let structure = self.structures()?.parts().get(part)?;
                    let kind = match structure.kind {
                        StructureKind::Floor => Kind::Floor,
                        StructureKind::Wall | StructureKind::Gable => Kind::Wall,
                        StructureKind::Roof => Kind::Roof,
                    };
                    // Wall graph edges and floor ranges are local indices, not GUIDs.
                    (kind, 0, signed(structure.level))
                }
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_live_actor_uses_its_guid_and_one_cursor_request_cannot_leak_to_the_next_frame(
    ) -> Result<()> {
        use super::super::{demo, open_courtyard, BuildingView, LotFrameOptions, RoofVisibility};
        use oh_render::preview::{
            prepare_mesh, CascadeSettings, RenderTarget, SceneLight, SceneRenderer,
        };

        let api = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(api.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let gpu = (&device, &queue);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(
            &device,
            &preview,
            CascadeSettings {
                resolution: 64,
                ..Default::default()
            },
        )?;
        let target = RenderTarget::new(&device, [65, 65]);
        let mut lot = open_courtyard(demo::courtyard(), gpu, &preview)?;
        lot.world_origin = Some([100., 8., 200.]);
        lot.picking = ScenePicking::new(Some(1));
        let triangle = prepare_mesh(&oh_formats::rcol::Mesh {
            positions: vec![[-1., 19., 0.], [1., 19., 0.], [0., 21., 0.]],
            normals: vec![[0., 0., 1.]; 3],
            uvs: vec![[0.5; 2]; 3],
            indices: vec![0, 1, 2],
            ..Default::default()
        })?;
        let materials = preview.bind_images(std::iter::empty());
        lot.set_actor_mesh(7, preview.upload(&device, &triangle, &materials, &[None])?);
        lot.set_actor_pick_owner(7, 1 << 43, -1);
        let camera = CameraView::look_at([0., 20., 2.], [0., 20., 0.], 1., [0.1, 4.])?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::Hidden,
            light: SceneLight {
                shadows: false,
                ..Default::default()
            },
        };
        let draw = |lot: &mut OpenLot| -> Result<_> {
            lot.draw(gpu, &preview, &renderer, &target, &camera, &options)?;
            device.poll(wgpu::PollType::wait_indefinitely())?;
            lot.picked()
        };
        assert_eq!(draw(&mut lot)?, None);
        assert!(lot.picking.picker.is_none());
        lot.set_pick_cursor(Some([0.5; 2]));
        let hit = draw(&mut lot)?.context("missing actor pick")?;
        assert_eq!(
            (hit.kind, hit.guid, hit.level),
            (SceneHitKind::Sim, 1 << 43, Some(-1))
        );
        assert_eq!(hit.world_pos, [100., 28., 200.]);
        assert_eq!(draw(&mut lot)?, None);
        lot.set_actor_visible(7, false);
        lot.set_pick_cursor(Some([0.5; 2]));
        assert_eq!(draw(&mut lot)?, None);
        Ok(())
    }

    #[test]
    fn picking_splits_a_batch_around_the_instances_it_skips() {
        let placements = [UNCLICKABLE, 4, 5, UNCLICKABLE, UNCLICKABLE, 6, UNCLICKABLE];
        let kept = |range| -> Vec<_> {
            ranges_without(range, |index| placements[index as usize] == UNCLICKABLE).collect()
        };
        assert_eq!(kept(0..7), [1..3, 5..6]);
        assert_eq!(kept(1..3), vec![1..3]);
        assert_eq!(kept(3..5), []);
    }

    #[test]
    fn only_a_cursor_inside_a_world_view_records_owners() {
        let mut state = ScenePicking::new(None);
        state.request(Some([0.25, 0.25]));
        assert!(state.placements().is_none());
        let mut state = ScenePicking::new(Some(3));
        for cursor in [
            None,
            Some([-0.01, 0.]),
            Some([0., 1.]),
            Some([f32::NAN, 0.5]),
        ] {
            state.request(cursor);
            state.surface(Surface::Street);
            assert!(state.surfaces.is_empty());
            assert!(state.placements().is_none());
        }
        state.request(Some([0., 0.]));
        state.surface(Surface::Street);
        assert!(state.placements().is_some());
        assert_eq!(state.surfaces.len(), 1);
        state.request(None);
        assert!(state.surfaces.is_empty());
        assert!(state.picker.is_none());
    }

    #[test]
    fn world_point_inverts_the_displayed_lot_heading_and_preserves_signed_level() {
        let hit = SceneHit::from_lot(
            [11., 3., 9.],
            std::f32::consts::FRAC_PI_2,
            [0., 3., 4.],
            [2., 3., 4.],
            (SceneHitKind::Object, 1 << 43, Some(-2)),
        );
        assert_eq!(hit.guid, 1 << 43);
        assert_eq!(hit.cas_id, -1);
        assert_eq!(hit.level, Some(-2));
        assert_eq!(hit.distance, 2.);
        for (actual, expected) in hit.world_pos.into_iter().zip([15., 6., 7.]) {
            assert!((actual - expected).abs() < 1e-5);
        }
    }
}
