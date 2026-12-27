//! A photo reuses the published lot without advancing its simulation.
use super::*;
use oh_render::preview::Instance;

pub struct PhotoView {
    pub eye: Vec3,
    pub target: Vec3,
    pub horizontal_fov: f32,
    pub level: Option<u32>,
}

impl OpenLot {
    /// Fit a saved-lot thumbnail without moving the interactive camera. The
    /// script supplies a world-space heading, the installed camera its tilt.
    pub fn thumbnail_camera(
        &self,
        size: [u32; 2],
        heading: [f32; 3],
        direction: [f32; 3],
        horizontal_fov: f32,
        scale: f32,
    ) -> Result<CameraView> {
        let [width, depth] = self.lot_extent;
        let mut minimum = f32::INFINITY;
        let mut maximum = f32::NEG_INFINITY;
        for height in
            self.levels
                .iter()
                .map(|level| level.elevation)
                .chain(self.structures.iter().flat_map(|(geometry, _)| {
                    geometry
                        .mesh()
                        .vertices
                        .iter()
                        .map(|vertex| vertex.position[1])
                }))
        {
            minimum = minimum.min(height);
            maximum = maximum.max(height);
        }
        if !minimum.is_finite() || !maximum.is_finite() {
            anyhow::bail!("no vertical extent for the saved lot");
        }
        let half = Vec3::new(width, maximum - minimum, depth) * 0.5;
        let center = Vec3::new(half.x, minimum + half.y, half.z);
        let mut forward = Vec3::from_array(direction);
        if let Some(back) = (-self.world_vector_to_lot(Vec3::from_array(heading))).try_normalize() {
            let right = Vec3::Y
                .cross(back)
                .try_normalize()
                .context("vertical lot heading")?;
            forward = right * forward.x + back.cross(right) * forward.y + back * forward.z;
        }
        let forward = forward
            .try_normalize()
            .context("empty lot camera direction")?;
        let distance = half.length() * scale / (horizontal_fov * 0.5).sin();
        self.start.project(
            center - forward * distance,
            center,
            distance,
            size,
            Some(horizontal_fov),
        )
    }

    /// Loaded instances, including those beyond the screen frustum.
    pub fn visit_photo_models(&self, visit: impl FnMut(Option<u64>, u32, Instance, &PreparedMesh)) {
        self.objects.visit_models(visit);
    }

    /// Read the palette associated with the current skinned vertex stream.
    pub fn photo_character(&self, id: u32) -> Option<&CharacterFrame> {
        self.characters.get(&id).filter(|(_, visible)| *visible)?;
        self.scene.character(id)
    }

    /// The water level is tested in world space, the pose in lot space.
    pub fn photo_waterline(&self) -> Option<f32> {
        let y = self.sea.as_ref()?.surface_y;
        (y + self.world_origin?[1] > 0.).then_some(y)
    }

    /// Projection shared by the scene and the photograph's privacy layer.
    pub fn photo_camera(&self, view: &PhotoView) -> Result<CameraView> {
        self.start.project(
            view.eye,
            view.target,
            view.eye.distance(view.target),
            [4, 3],
            Some(view.horizontal_fov),
        )
    }

    /// Keep the camera's four-to-three projection when writing square storage.
    pub fn draw_photo(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        view: &PhotoView,
    ) -> Result<()> {
        let camera = self.weather_camera(self.photo_camera(view)?)?;
        let mut light = SceneLight::default();
        if let Some(toward) = self.toward_light() {
            light.toward_light = toward;
        }
        let options = LotFrameOptions {
            view: view
                .level
                .map_or(BuildingView::Exterior, BuildingView::Cutaway),
            roofs: RoofVisibility::ExteriorOnly,
            light,
        };
        // Preserve the pending cursor and the live camera's texture leases,
        // LOD decisions and cutaway focus even if the photo cannot be drawn.
        let objects = self.objects.clone();
        let picking = std::mem::take(&mut self.picking);
        let wall = self.wall_cutaway_focus.replace(view.target.to_array());
        let result = self.draw_view(
            gpu,
            preview,
            renderer,
            target,
            &camera,
            (&options, ScenePass::Photograph),
        );
        self.wall_cutaway_focus = wall;
        self.picking = picking;
        self.objects = objects;
        result.map(|_| ())
    }

    /// Draws the lot as one opened only for its picture would show it: no
    /// Sims, no weather and no cutaway. The view of the player keeps its
    /// state. Waits until everything in the picture is loaded.
    pub fn draw_snapshot(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        options: &LotFrameOptions,
    ) -> Result<()> {
        let objects = self.objects.clone();
        let picking = std::mem::take(&mut self.picking);
        let characters = std::mem::take(&mut self.characters);
        let weather = std::mem::take(&mut self.weather);
        let wall = self.wall_cutaway_focus.take();
        self.objects.show_for_picture();
        let start = Instant::now();
        let result = (|| loop {
            if !self.interior_lightmaps_ready() {
                self.advance_lot_lighting(camera, options)?;
                self.refresh_interior_lightmaps(gpu, preview)?;
            }
            let pass = (options, ScenePass::Photograph);
            let (status, _) = self.draw_view(gpu, preview, renderer, target, camera, pass)?;
            if status.settled() && self.interior_lightmaps_ready() {
                return Ok(());
            }
            ensure!(
                start.elapsed() < SNAPSHOT_DEADLINE,
                "lot thumbnail asset deadline exceeded"
            );
            gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
        })();
        self.wall_cutaway_focus = wall;
        self.weather = weather;
        self.characters = characters;
        self.picking = picking;
        self.objects = objects;
        result
    }
}

const SNAPSHOT_DEADLINE: Duration = Duration::from_secs(60);

#[test]
fn a_distant_photo_preserves_the_terrain_shadow_anchor_for_the_next_live_frame() -> Result<()> {
    let live = ScenePass::Live(None);
    let mut shadow = WorldTerrainShadow {
        camera: TerrainShadowCamera::default(),
        resolution: 64,
    };
    let mut projection = |pass: &ScenePass<'_>, x: f32| -> Result<_> {
        let view = CameraView::look_at([x, 3., 5.], [x, 0., 0.], 1., [0.1, 100.])?;
        let frame = pass
            .terrain_shadow(&mut shadow, &view, SceneLight::default().toward_light)
            .context("invalid terrain shadow projection")?;
        Ok(frame.projection)
    };
    let original = projection(&live, 0.)?;
    assert_ne!(projection(&ScenePass::Photograph, 20.)?, original);
    assert_eq!(projection(&live, 0.5)?, original);
    Ok(())
}
