//! Which mirrors of a lot are behind walls and other things. They show only the
//! environment probe, which nobody sees, and cost no second drawing.
use oh_render::preview::{GlassSight, MirrorGlass};

use super::*;

/// The building view, the roofs and whether the room of Create a Sim is shown.
type Shown = (BuildingView, RoofVisibility, bool);

/// What the GPU has told about the glass that faces the camera. An answer is a
/// picture or two old. Glass without one counts as seen.
#[derive(Default)]
pub(super) struct GlassWatch {
    shown: Option<Shown>,
    hidden: Vec<MirrorGlass>,
    /// The question on its way, and the camera that it was asked for.
    asked: Option<(GlassSight, Pose)>,
    answered: Option<Pose>,
}

/// The eye and the direction of a camera.
type Pose = [[f32; 3]; 2];

fn pose(camera: &CameraView) -> Pose {
    [camera.eye(), camera.direction()]
}

impl GlassWatch {
    /// The glass that the last answer has not found in the picture.
    pub fn hidden(&mut self, device: &wgpu::Device, shown: Shown) -> &[MirrorGlass] {
        // The walls or the whole room have changed at once.
        if self.shown != Some(shown) {
            *self = Self {
                shown: Some(shown),
                ..Self::default()
            };
        }
        if let Some((sight, pose)) = self.asked.take() {
            // A lost device is found by the next drawing.
            let _ = device.poll(wgpu::PollType::Poll);
            match sight.hidden() {
                Some(hidden) => {
                    self.hidden = hidden;
                    self.answered = Some(pose);
                }
                None => self.asked = Some((sight, pose)),
            }
        }
        &self.hidden
    }

    /// The question for a picture with this glass, unless one is on its way.
    /// Glass that has left the picture is forgotten.
    pub fn ask(&mut self, device: &wgpu::Device, glass: Vec<MirrorGlass>) -> Option<GlassSight> {
        self.hidden.retain(|hidden| glass.contains(hidden));
        if glass.is_empty() {
            self.answered = None;
        }
        (self.asked.is_none())
            .then(|| GlassSight::new(device, glass))
            .flatten()
    }

    /// Keeps the question of a picture that has been drawn.
    pub fn asked(&mut self, sight: Option<GlassSight>, camera: &CameraView) {
        if let Some(sight) = sight.filter(GlassSight::is_asked) {
            self.asked = Some((sight, pose(camera)));
        }
    }

    /// When to draw again for an answer that this camera still waits for.
    pub fn redraw(&self, camera: &CameraView) -> Option<Duration> {
        (self.asked.is_some() && self.answered != Some(pose(camera)))
            .then_some(Duration::from_millis(16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mirror hangs in a room whose wall stands between it and the garden. It
    /// costs a second drawing only while the camera sees its glass.
    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_mirror_behind_a_wall_costs_no_second_drawing() -> Result<()> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, Default::default())?;
        let target = RenderTarget::new(&device, [96, 64]);
        let gpu = (&device, &queue);
        let mut lot = open_lot(demo::PRESET, &[], 0, 32 << 20, gpu, &preview)?;

        // The glass looks along positive X at the solid end of the eastern wall.
        let mut spec = demo::courtyard();
        spec.objects.truncate(1);
        let mirror = &mut spec.objects[0];
        mirror.position = [8., 1., 12.3];
        mirror.yaw = std::f32::consts::FRAC_PI_2;
        mirror.scale = 1.;
        mirror.room = Some(1);
        let mut assets = AssetServer::new(Vfs::new(Vec::new())?, 1, 1 << 20)?;
        assets.register(|_, key| {
            let mut lods = demo::model(key)?.context("the demo has this model")?;
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
                let quad = [[-0.4, 0.], [0.4, 0.], [0.4, 1.], [-0.4, 1.]];
                lod.mesh.vertices = quad
                    .map(|[x, y]| oh_render::preview::Vertex {
                        position: [x, y, 0.],
                        normal: [0., 0., 1.],
                        uv: [0.; 2],
                    })
                    .to_vec();
                lod.mesh.triangles = vec![0, 1, 2, 0, 2, 3];
                lod.mesh.parts.fill(0..0);
                lod.mesh.parts[0] = 0..6;
                lod.mirror_parts = vec![0];
            }
            Ok(oh_assets::LoadedAsset::new(
                objects::ObjectModel {
                    lods,
                    radius: 1.,
                    fade: None,
                },
                1,
            ))
        })?;
        lot.assets = assets;
        lot.objects = LotObjects::new(&spec, 32.)?;

        let from = |x| CameraView::look_at([x, 1.6, 12.3], [8., 1.6, 12.3], 1.5, [0.1, 60.]);
        let (garden, room) = (from(20.)?, from(14.)?);
        // The answer of the GPU comes a picture or two later.
        let mut draw = |camera: &CameraView, view, times| -> Result<usize> {
            let options = LotFrameOptions {
                view,
                roofs: RoofVisibility::Always,
                light: SceneLight::default(),
            };
            let mut drawn = 0;
            for _ in 0..times {
                let (status, _) = lot.draw(gpu, &preview, &renderer, &target, camera, &options)?;
                device.poll(wgpu::PollType::wait_indefinitely())?;
                drawn = status.reflections_drawn;
            }
            Ok(drawn)
        };
        let closed = BuildingView::Exterior;
        let start = Instant::now();
        // Nothing is known about glass that has just come into the picture.
        while draw(&garden, closed, 1)? == 0 {
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "the mirror never loaded"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(draw(&garden, closed, 4)?, 0, "behind the wall");
        assert_eq!(draw(&room, closed, 4)?, 1, "in the room");
        assert_eq!(draw(&garden, closed, 4)?, 0, "behind the wall again");
        // The wall goes down, and the very next picture has the mirror.
        let opened = BuildingView::WallsDown(1);
        assert_eq!(draw(&garden, opened, 1)?, 1, "over the lowered wall");
        assert_eq!(draw(&garden, opened, 4)?, 1, "over the lowered wall");
        if let Some(error) = pollster::block_on(check.pop()) {
            anyhow::bail!("{error}");
        }
        Ok(())
    }
}
