use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};
use oh_render::preview::{
    wgpu, GpuImage, GpuMesh, InteriorSurfaceLightMap, PreviewRenderer, RoofAoMap,
};
use oh_vfs::Vfs;
use oh_world::lot_detail::Status;

use super::lighting_publish::{self, LevelPublication};
use super::{
    floor_light, lighting::LightInventory, resource, roof_ao::RoofAo, wall_ao::WallSources,
};
use crate::lot_data::structures::{StructureKind, Structures};

pub(in crate::lot_data) struct LotLighting {
    roofs: BTreeMap<i32, (u32, GpuImage)>,
    floor_maps: BTreeMap<(u32, i16), (f32, floor_light::FloorMap)>,
    wall_maps: BTreeMap<(u32, i16), (f32, floor_light::FloorMap)>,
    // Type-10 lightmaps retained even for rooms without a ceiling draw.
    ceilings_without_draw: BTreeMap<(u32, u16), GpuImage>,
    room_grid: Vec<u8>,
    stages: Vec<LevelPublication>,
}

impl LotLighting {
    pub(in crate::lot_data) fn prepare(
        (package, key): (&Package, Tgi),
        room_grid: Vec<u8>,
        lowest_level: i32,
        lights: &LightInventory,
        vfs: &Vfs,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
    ) -> Result<Self> {
        let grid = lot::room_grid::parse(&room_grid)?;
        let bytes = resource(
            package,
            Tgi {
                type_id: types::LOT_GRID,
                group: 0x0093_d6d4,
                ..key
            },
        )?;
        let heights = lot::parse_height_grid(&bytes)?;
        ensure!(
            heights.levels == grid.levels && heights.size == grid.size.map(|s| s + 1),
            "lighting grid mismatch"
        );
        let bytes = resource(
            package,
            Tgi {
                type_id: types::ROOM_INDEX,
                group: lot::room_grid::INDEX_GROUP,
                ..key
            },
        )?;
        let exterior: BTreeSet<_> = lot::room_grid::parse_index(&bytes)?
            .exterior
            .into_iter()
            .collect();
        let walls = WallSources::read(package, key, vfs);
        let mut roof = RoofAo::read(package, key, vfs)?;
        let mut roofs = BTreeMap::new();
        for (level, map) in roof.maps() {
            let image = renderer.upload_roof_ao(gpu.0, gpu.1, map.side, &map.texels)?;
            roofs.insert(level, (map.side, image));
        }
        for &level in roofs.keys() {
            roof.mark_uploaded(level);
        }
        let mut stages = Vec::new();
        let mut floor_maps = BTreeMap::new();
        let mut wall_maps = BTreeMap::new();
        let mut ceilings_without_draw = BTreeMap::new();
        let paint_bytes = super::finishes::floor_pattern_data(package, key).ok();
        let paints = paint_bytes
            .as_deref()
            .and_then(|data| lot::parse_floor_patterns(data).ok());
        for layer in 0..grid.levels {
            let level = i32::try_from(layer)?
                .checked_add(lowest_level)
                .context("lighting level overflow")?;
            let stage = LevelPublication::from_grid(
                &grid,
                layer,
                lowest_level,
                None,
                &exterior,
                walls.as_ref().map_or_else(
                    |_| super::wall_ao::first_pass(&grid, layer),
                    |walls| walls.first_pass(&grid, layer, lowest_level),
                ),
                roof.first_pass(level),
            )?;
            stages.push(stage);
            if !lights.complete_layer(layer) {
                continue;
            }
            let mut membership = BTreeMap::<u16, Vec<floor_light::FloorCell>>::new();
            let mut sloped = BTreeSet::new();
            for x in 0..grid.size[0] {
                for z in 0..grid.size[1] {
                    let ids = grid.cell(layer, x, z).context("missing lighting cell")?;
                    let y = heights
                        .sample(layer, x, z)
                        .context("missing floor height")?;
                    let flat = [[x + 1, z], [x, z + 1], [x + 1, z + 1]]
                        .into_iter()
                        .all(|[x, z]| heights.sample(layer, x, z) == Some(y));
                    let mut counts = BTreeMap::<u16, u8>::new();
                    for id in ids {
                        if id > 0 && !exterior.contains(&id) {
                            *counts.entry(id).or_default() += 1;
                        }
                    }
                    for (id, quarters) in counts {
                        if !flat {
                            sloped.insert(id);
                        }
                        membership
                            .entry(id)
                            .or_default()
                            .push(floor_light::FloorCell {
                                tile: [x, z],
                                y,
                                quarters,
                            });
                    }
                }
            }
            let raw_min = heights
                .level(layer)
                .context("missing height plane")?
                .fold(f32::INFINITY, f32::min);
            for (id, cells) in membership {
                let Ok(room) = i16::try_from(id) else {
                    continue;
                };
                if sloped.contains(&id) {
                    continue;
                }
                // A materialized tile at the raw lower bound proves the native
                // minimum over materialized tiles, even when other tiles are absent.
                if cells.iter().any(|cell| cell.y != raw_min) {
                    continue;
                }
                let Some(indices) = lights.rooms.candidates(layer, room) else {
                    continue;
                };
                let candidates: Vec<_> = indices.iter().map(|&i| &lights.lights[i]).collect();
                if candidates.iter().any(|l| l.source.kind != 3) {
                    continue;
                }
                let active: Vec<_> = candidates
                    .into_iter()
                    .filter(|l| l.dimmer > 0.0)
                    .map(|l| (l, true))
                    .collect();
                // The first published floor material uses solver profile zero.
                // Its point-light pass does not request either occlusion list.
                let steps = if active.is_empty() {
                    0
                } else if let Some(steps) = walls
                    .as_ref()
                    .ok()
                    .and_then(|walls| walls.room_steps(&grid, layer, lowest_level, id))
                {
                    steps
                } else {
                    continue;
                };
                let bounds = cells.iter().fold([[u32::MAX; 2], [0; 2]], |mut bounds, c| {
                    for (axis, coordinate) in c.tile.into_iter().enumerate() {
                        bounds[0][axis] = bounds[0][axis].min(coordinate);
                        bounds[1][axis] = bounds[1][axis].max(coordinate + 1);
                    }
                    bounds
                });
                if let Ok(map) = floor_light::solve(&floor_light::FloorRoom {
                    room,
                    cells: &cells,
                    bounds,
                    base_y: raw_min,
                    wall_steps: steps,
                    dark_room: false,
                    special_room: false,
                    quality: Some(0),
                    occlusion_clear: false,
                    lights: &active,
                }) {
                    if active.is_empty() {
                        if let Some(paints) = &paints {
                            if super::ceiling_light::has_no_ceiling_draw(
                                &grid, paints, layer, level, id,
                            )? {
                                let ceiling =
                                    super::ceiling_light::unlit_map(raw_min, raw_min, map.ambient)?;
                                let image =
                                    renderer.upload_baked_lot_image(gpu.0, gpu.1, &ceiling.image);
                                ceilings_without_draw.insert((layer, id), image);
                            }
                        }
                        let wall = lighting_publish::unlit_wall_map(raw_min, raw_min, map.ambient)?;
                        wall_maps.insert((layer, room), (raw_min, wall));
                    }
                    floor_maps.insert((layer, room), (raw_min, map));
                }
            }
        }
        Ok(Self {
            roofs,
            floor_maps,
            wall_maps,
            ceilings_without_draw,
            room_grid,
            stages,
        })
    }

    pub(in crate::lot_data) fn bind(
        &mut self,
        structures: &Structures,
        mesh: &mut GpuMesh,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
    ) -> Result<usize> {
        let grid = lot::room_grid::parse(&self.room_grid)?;
        let geometry = structures.mesh();
        let mut images = BTreeMap::new();
        let mut keys = Vec::new();
        for (part, range) in structures.parts().iter().zip(&geometry.parts) {
            let mut key = None;
            if part.kind == StructureKind::Floor {
                let mut triangles = geometry.triangles[range.start as usize..range.end as usize]
                    .as_chunks::<3>()
                    .0
                    .iter();
                let mut room_at = |tri: &[u32; 3]| {
                    let vertices =
                        tri.map(|i| glam::Vec3::from_array(geometry.vertices[i as usize].position));
                    let center = vertices.iter().copied().sum::<glam::Vec3>() / 3.;
                    let [x, z] = [center.x.floor(), center.z.floor()];
                    if x < 0.
                        || z < 0.
                        || vertices
                            .iter()
                            .any(|v| v.x < x || v.x > x + 1. || v.z < z || v.z > z + 1.)
                    {
                        return None;
                    }
                    let labels = grid.cell(part.level, x as u32, z as u32)?;
                    let id = i16::try_from(labels[0]).ok()?;
                    let (elevation, _) = self.floor_maps.get(&(part.level, id))?;
                    (labels == [labels[0]; 4] && vertices.iter().all(|v| v.y == *elevation))
                        .then_some(id)
                };
                if let Some(room) = triangles.next().and_then(&mut room_at) {
                    let selected = (part.level, room);
                    if let Some((_, map)) = self
                        .floor_maps
                        .get(&selected)
                        .filter(|_| triangles.all(|tri| room_at(tri) == Some(room)))
                    {
                        images.entry((selected, false)).or_insert_with(|| {
                            renderer.upload_baked_lot_image(gpu.0, gpu.1, &map.image)
                        });
                        key = Some((selected, false));
                    }
                }
            }
            if let Some(normal) = part.wall_face_side() {
                if normal.x.abs() == 1. || normal.y.abs() == 1. {
                    let mut min = glam::Vec3::splat(f32::INFINITY);
                    let mut max = glam::Vec3::splat(f32::NEG_INFINITY);
                    for &index in &geometry.triangles[range.start as usize..range.end as usize] {
                        let point =
                            glam::Vec3::from_array(geometry.vertices[index as usize].position);
                        min = min.min(point);
                        max = max.max(point);
                    }
                    let center = (min + max) * 0.5;
                    let x = (center.x + normal.x * 0.25).floor();
                    let z = (center.z + normal.y * 0.25).floor();
                    if x >= 0.
                        && z >= 0.
                        && max.x - min.x <= 1.
                        && max.z - min.z <= 1.
                        && max.y - min.y == 3.
                    {
                        if let Some(ids) = grid
                            .cell(part.level, x as u32, z as u32)
                            .filter(|ids| *ids == [ids[0]; 4])
                        {
                            let selected = (part.level, ids[0] as i16);
                            if let Some((_, map)) =
                                self.wall_maps.get(&selected).filter(|(y, _)| *y == min.y)
                            {
                                images.entry((selected, true)).or_insert_with(|| {
                                    renderer.upload_baked_lot_image(gpu.0, gpu.1, &map.image)
                                });
                                key = Some((selected, true));
                            }
                        }
                    }
                }
            }
            keys.push(key);
        }
        if !images.is_empty() {
            let parts = keys
                .iter()
                .map(|key| {
                    key.map(|(k, wall)| {
                        let map = if wall {
                            &self.wall_maps[&k].1
                        } else {
                            &self.floor_maps[&k].1
                        };
                        InteriorSurfaceLightMap {
                            image: &images[&(k, wall)],
                            uv_planes: map.uv_planes,
                            ambient: map.ambient,
                        }
                    })
                })
                .collect::<Vec<_>>();
            renderer.set_interior_light_maps(gpu.0, mesh, &parts)?;
            for &((layer, room), wall) in images.keys() {
                if wall {
                    continue;
                }
                if let Some(publication) = self.stages[layer as usize].room_mut(room as u16) {
                    publication.floor = Status::Complete;
                    publication.publish();
                }
            }
        }
        let parts = structures
            .parts()
            .iter()
            .map(|part| {
                let level = part.roof_ao_level()?;
                let (side, image) = self.roofs.get(&level)?;
                let scale = 2. / *side as f32;
                Some(RoofAoMap {
                    image,
                    uv_planes: [[scale, 0., 0., 0.], [0., 0., scale, 0.]],
                })
            })
            .collect::<Vec<_>>();
        if parts.iter().any(Option::is_some) {
            renderer.set_roof_ao_maps(gpu.0, mesh, &parts)?;
        }
        for &(layer, id) in self.ceilings_without_draw.keys() {
            if let Some(room) = self.stages[layer as usize].room_mut(id) {
                room.ceiling = Status::Complete;
                room.publish();
            }
        }
        Ok(keys.iter().flatten().count())
    }

    pub(in crate::lot_data) fn readiness(&self) -> Status {
        lighting_publish::readiness(&self.stages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_vfs::{GameInstall, Source};
    use std::path::PathBuf;

    #[test]
    #[ignore = "requires the P01 save, installed game and a GPU adapter"]
    fn aurora_lighting_uploads_the_three_saved_roof_levels() -> Result<()> {
        let save = PathBuf::from(std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?);
        let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game directory")?);
        let install = GameInstall::discover_with_user_content(&game, None)?;
        let mut mounts = install.sources().to_vec();
        mounts.push(Source::new(&save, 0));
        let vfs = Vfs::new(mounts)?;
        let package = Package::open(&save)?;
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0xae66_0050_4969_0af0,
        };
        let mut lot = super::super::read_lot(&save, key)?;
        lot.catalog.attachments.apply(&mut lot.spec, &vfs);
        let grid = lot.catalog.room_grid.context("room grid")?;
        let inputs = lot.catalog.object_appearance.lighting.resolve(
            &lot.spec,
            &vfs,
            &grid,
            lot.catalog.lowest_level,
        )?;
        let wgpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(wgpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let renderer = PreviewRenderer::new(&device, &queue);
        let mut lighting = LotLighting::prepare(
            (&package, key),
            grid,
            lot.catalog.lowest_level,
            &inputs,
            &vfs,
            (&device, &queue),
            &renderer,
        )?;
        assert_eq!(
            lighting.roofs.keys().copied().collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(lighting.roofs.values().all(|(size, _)| *size == 128));
        assert_eq!(lighting.stages.len(), 5);
        assert!(lighting.ceilings_without_draw.contains_key(&(3, 32)));
        assert_eq!(
            lighting.stages[3].room_mut(32).unwrap().ceiling,
            Status::Unknown
        );
        assert_eq!(lighting.readiness(), Status::Unknown);
        let structures = crate::lot_data::structures::prepare_structures(&lot.spec)?
            .context("saved lot structures")?;
        let textures = crate::viewer_data::TextureOptions {
            bc: false,
            max_dimension: device.limits().max_texture_dimension_2d,
        };
        let (mut mesh, _) = structures.upload(&device, &queue, &renderer, |key| {
            crate::lot_data::objects::read_image(&vfs, key, textures)
        })?;
        let bound = lighting.bind(&structures, &mut mesh, (&device, &queue), &renderer)?;
        assert_eq!(
            lighting.stages[3].room_mut(32).unwrap().ceiling,
            Status::Complete
        );
        assert!(lighting.floor_maps.contains_key(&(3, 32)));
        assert!(bound >= 4, "expected the four saved room-32 floors");
        assert_eq!(inputs.lights.len(), 276);
        assert!(inputs.errors.is_empty());
        assert!(pollster::block_on(validation.pop()).is_none());
        Ok(())
    }
}
