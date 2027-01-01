//! The graphics options that an open lot takes over without being opened again.
use super::OpenLot;

impl OpenLot {
    /// Takes over the applied options: the side of the shadow map of the land in
    /// texels, the tree quality from 1 to 4 and whether the scene may bloom. A
    /// number that the lot does not know leaves what it has.
    pub fn set_scene_detail(&mut self, shadow_map: u32, tree_quality: u32, post_process: bool) {
        if let (Some(shadow), 1024 | 2048) = (&mut self.world_terrain_shadow, shadow_map) {
            shadow.resolution = shadow_map;
        }
        if let Ok(quality @ 1..=4) = u8::try_from(tree_quality) {
            let fading = self.objects.tree_fading().with_quality(Some(quality));
            self.objects.set_tree_fading(fading);
        }
        self.post_process = post_process;
    }

    /// The resolution of the bloom, if the scene blooms.
    pub(super) fn bloom(&self) -> Option<bool> {
        self.profile_bloom.filter(|_| self.post_process)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        demo, installed,
        near_land::tests::sunset_valley,
        open_lot,
        precipitation::tests::{save, Stage, SIZE},
        BuildingView, LotCamera, LotFrameOptions, RoofVisibility, TerrainShadowCamera,
        WorldTerrainShadow,
    };
    use anyhow::{Context, Result};
    use oh_render::preview::{wgpu, PreviewRenderer, SceneLight};
    use oh_world::lot_weather::Snapshot;

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn an_open_lot_takes_over_the_applied_options() -> Result<()> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(descriptor.backends);
        let gpu = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let mut lot = open_lot(demo::PRESET, &[], 0, 32 << 20, (&device, &queue), &preview)?;
        // What an installed lot has from its opening with the highest options.
        lot.world_terrain_shadow = Some(WorldTerrainShadow {
            camera: TerrainShadowCamera::default(),
            resolution: 2048,
        });
        lot.profile_bloom = Some(true);
        let authored = lot.objects.tree_fading();
        let trees = |quality| authored.with_quality(Some(quality));
        lot.objects.set_tree_fading(trees(4));

        for (options, shadow, quality, bloom) in [
            ((2048, 4, true), 2048, 4, Some(true)),
            ((1024, 1, false), 1024, 1, None),
            ((1024, 1, false), 1024, 1, None),
            // Rules without these options.
            ((0, 0, true), 1024, 1, Some(true)),
            ((4096, 5, true), 1024, 1, Some(true)),
            ((2048, 3, true), 2048, 3, Some(true)),
        ] {
            lot.set_scene_detail(options.0, options.1, options.2);
            let resolution = lot.world_terrain_shadow.as_ref().map(|map| map.resolution);
            assert_eq!(resolution, Some(shadow), "{options:?}");
            assert_eq!(lot.objects.tree_fading(), trees(quality), "{options:?}");
            assert_eq!(lot.bloom(), bloom, "{options:?}");
        }
        Ok(())
    }

    /// Pictures of a lot and the land around it while the options go down one
    /// after the other.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world and a wgpu adapter"]
    fn applied_options_change_the_picture_of_an_open_lot() -> Result<()> {
        let world = sunset_valley()?;
        let world = world.to_str().context("the path is not Unicode")?;
        let mut stage = Stage::open_lot(world, "6C11001BA64BDAF0", 1 << 30)?;
        let start = stage.lot.start.view(SIZE)?;
        let [x, y, z] = start.target();
        let lot = [start.eye(), [x, y, z]];
        // From up here the land around the lot shows the shadow map, too.
        let land = [[x + 120., 600., z + 120.], [x, y, z]];
        // Independent of the options of the player.
        stage.lot.profile_bloom = Some(true);
        let mut state = Snapshot::default();
        // The sky of the running game always brings a curve.
        state.environment.lighting.gamma = installed::daylight::DEFAULT_GAMMA;
        state.environment.lighting.bloom_threshold = 0.5;
        state.environment.lighting.bloom_intensity = 0.5;
        stage.lot.set_weather(state);
        let mut picture = |pose: [[f32; 3]; 2], (shadow, trees, bloom)| {
            stage.lot.set_scene_detail(shadow, trees, bloom);
            stage.settle(pose, BuildingView::Exterior)?;
            let camera = LotCamera::facing(pose[0].into(), pose[1].into()).view(SIZE)?;
            let options = LotFrameOptions {
                view: BuildingView::Exterior,
                roofs: RoofVisibility::ExteriorOnly,
                // A low sun for long shadows.
                light: SceneLight {
                    toward_light: [0.8, 0.25, 0.5],
                    ..Default::default()
                },
            };
            let camera = stage.lot.weather_camera(camera)?;
            stage.lot.draw(
                (&stage.device, &stage.queue),
                &stage.preview,
                &stage.renderer,
                &stage.target,
                &camera,
                &options,
            )?;
            stage.picture()
        };
        for (name, pose, old, new) in [
            ("shadow", land, (2048, 4, true), (1024, 4, true)),
            ("trees", lot, (1024, 4, true), (1024, 1, true)),
            ("bloom", lot, (1024, 1, true), (1024, 1, false)),
        ] {
            let before = picture(pose, old)?;
            let after = picture(pose, new)?;
            save(&format!("options-{name}-before"), &before)?;
            save(&format!("options-{name}-after"), &after)?;
            let pixels = before.pixels().zip(after.pixels());
            let changed = pixels.filter(|(before, after)| before != after).count();
            eprintln!("{name}: {changed} pixels changed");
            assert!(changed > 1000, "{name}: {changed}");
        }
        Ok(())
    }
}
