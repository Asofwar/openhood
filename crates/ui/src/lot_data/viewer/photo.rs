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

    /// Keep the camera's four-to-three projection when writing square storage.
    pub fn draw_photo(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        view: &PhotoView,
    ) -> Result<()> {
        let camera = self.start.project(
            view.eye,
            view.target,
            view.eye.distance(view.target),
            [4, 3],
            Some(view.horizontal_fov),
        )?;
        let options = LotFrameOptions {
            view: view
                .level
                .map_or(BuildingView::Exterior, BuildingView::Cutaway),
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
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
}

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
