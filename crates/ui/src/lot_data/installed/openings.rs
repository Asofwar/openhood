use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::{Mat2, Vec2};
use oh_dbpf::Tgi;
use oh_formats::lot::PlacementLocation;
use oh_formats::objd::{self, DirectedWallCutout};
use oh_render::preview::PixelLayout;
use oh_vfs::Vfs;
use oh_world::lot::{LotSpec, ObjectSpec, Opening, WallSpec};

use crate::{lot_data::objects, viewer_data::TextureOptions};

const GRID_EPSILON: f32 = 0.001;
// Matches the alpha-test threshold in the object and shadow preview shaders.
const ALPHA_CUTOFF: u8 = 77;

/// Cuts door and window openings into the lot's walls, at the saved Location of
/// objects that have one. Returns the issues and the
/// objects hidden with lowered walls (see [`objd::Object::hidden_by_lowered_walls`]).
pub(in crate::lot_data) fn apply(
    lot: &mut LotSpec,
    vfs: &Vfs,
    lowest_level: i32,
    locations: &BTreeMap<u32, PlacementLocation>,
) -> (Vec<String>, BTreeSet<u32>) {
    let mut definitions = BTreeMap::new();
    let mut masks = BTreeMap::new();
    let mut issues = Vec::new();
    let mut on_wall = BTreeSet::new();
    for object in &lot.objects {
        let key = object.model.0;
        let definition = definitions
            .entry(key)
            .or_insert_with(|| read_cutouts(vfs, key));
        let (cuts, hangs) = match definition {
            Ok(definition) => (&definition.0, definition.1),
            Err(_) => continue, // The shared object loader reports missing definitions.
        };
        if hangs {
            on_wall.insert(object.id);
        }
        for (index, cut) in cuts.iter().enumerate() {
            let Some(texture) = cut.mask else {
                continue;
            };
            // The same mask stored in both directions cuts the wall once.
            if cuts[..index].iter().any(|earlier| {
                earlier.mask == cut.mask
                    && earlier.mode == cut.mode
                    && earlier.start == cut.end
                    && earlier.end == cut.start
            }) {
                continue;
            }
            let location = locations.get(&object.id).copied();
            let Some((level, a, b)) = cut_line(object, location, lowest_level, cut) else {
                issues.push(format!(
                    "Object {}: unsupported wall mask placement {texture}",
                    object.id
                ));
                continue;
            };
            let mask = masks
                .entry(texture)
                .or_insert_with(|| read_mask(vfs, texture));
            let runs = match mask {
                Ok(runs) => runs,
                Err(error) => {
                    issues.push(format!("Wall mask {texture}: {error:#}"));
                    continue;
                }
            };
            let mut matched = false;
            for wall in lot.walls.iter_mut().filter(|wall| wall.level == level) {
                if let Some(along) = wall_coordinates(wall, lot.cell_size, a, b) {
                    matched = true;
                    append_openings(wall, along, runs);
                }
            }
            if !matched {
                issues.push(format!(
                    "Object {}: no wall segment for mask {texture}",
                    object.id
                ));
            }
        }
    }
    (issues, on_wall)
}

fn read_cutouts(vfs: &Vfs, key: Tgi) -> Result<(Vec<DirectedWallCutout>, bool)> {
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing OBJD {key}"))?;
    let object = objd::parse(&vfs.read(&entry)?)?;
    let on_wall = object.hidden_by_lowered_walls();
    Ok((object.wall_cutouts, on_wall))
}

fn cut_line(
    object: &ObjectSpec,
    location: Option<PlacementLocation>,
    lowest_level: i32,
    cut: &DirectedWallCutout,
) -> Option<(u32, Vec2, Vec2)> {
    // Only mode 0 occurs in the installed catalogs; it cuts on the object's level.
    if cut.mode != 0 {
        return None;
    }
    let (level, origin) = match location {
        // A saved object cuts at its saved Location tile and level.
        Some(location) => {
            let level = u32::try_from(location.level.checked_sub(lowest_level)?).ok()?;
            (level, Vec2::new(location.x, location.z))
        }
        None if object.position[1].abs() <= GRID_EPSILON => {
            let [x, _, z] = object.position;
            (object.level, Vec2::new(x, z))
        }
        None => return None,
    };
    let ([ax, az], [bx, bz]) = (cut.start, cut.end);
    let rotation = Mat2::from_angle(-object.yaw);
    let map = |x, z| {
        (origin + rotation * Vec2::new(x, z) * object.scale).map(|value| {
            let snapped = value.round();
            if (value - snapped).abs() <= GRID_EPSILON {
                snapped
            } else {
                value
            }
        })
    };
    let (a, b) = (map(ax, az), map(bx, bz));
    (a.is_finite() && b.is_finite() && a.distance_squared(b) > GRID_EPSILON.powi(2))
        .then_some((level, a, b))
}

fn wall_coordinates(wall: &WallSpec, cell: f32, a: Vec2, b: Vec2) -> Option<[f32; 2]> {
    let point = |p: [u32; 2]| Vec2::from_array(p.map(|c| c as f32 * cell));
    let origin = point(wall.from);
    let delta = point(wall.to) - origin;
    let length = delta.length();
    let axis = delta / length;
    let offsets = [a - origin, b - origin];
    if offsets
        .iter()
        .any(|offset| offset.perp_dot(axis).abs() > GRID_EPSILON)
    {
        return None;
    }
    let along = offsets.map(|offset| offset.dot(axis) / length);
    let overlap = along[0].max(along[1]).min(1.) - along[0].min(along[1]).max(0.);
    (overlap > GRID_EPSILON).then_some(along)
}

fn append_openings(wall: &mut WallSpec, along: [f32; 2], runs: &[Opening]) {
    for run in runs {
        let [a, b] = run.along.map(|u| along[0] + (along[1] - along[0]) * u);
        let range = [a.min(b).max(0.), a.max(b).min(1.)];
        if range[0] < range[1] {
            wall.openings.push(Opening {
                along: range,
                vertical: run.vertical.map(|v| v * wall.height),
            });
        }
    }
}

fn read_mask(vfs: &Vfs, key: Tgi) -> Result<Vec<Opening>> {
    let image = objects::read_image(
        vfs,
        key,
        TextureOptions {
            bc: false,
            max_dimension: 256,
        },
    )?;
    ensure!(
        matches!(image.layout, PixelLayout::Rgba8),
        "expected RGBA wall mask"
    );
    let [width, height] = image.size.map(|side| side as usize);
    let mut spans = Vec::<([usize; 2], [usize; 2])>::new();
    let mut active: BTreeMap<[usize; 2], usize> = BTreeMap::new();
    for (row, bytes) in image
        .data
        .chunks_exact(image.row_pitch as usize)
        .take(height)
        .enumerate()
    {
        let mut x = 0;
        while x < width {
            if bytes[x * 4 + 3] >= ALPHA_CUTOFF {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && bytes[x * 4 + 3] < ALPHA_CUTOFF {
                x += 1;
            }
            let columns = [start, x];
            if let Some(span) = active
                .get(&columns)
                .copied()
                .filter(|&i| spans[i].1[1] == row)
            {
                spans[span].1[1] += 1;
            } else {
                active.insert(columns, spans.len());
                spans.push((columns, [row, row + 1]));
            }
        }
    }
    Ok(spans
        .into_iter()
        .map(|(x, [top, bottom])| Opening {
            along: x.map(|x| x as f32 / width as f32),
            vertical: [
                1. - bottom as f32 / height as f32,
                1. - top as f32 / height as f32,
            ],
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_render::preview::{
        wgpu, CameraView, CascadeSettings, PreviewRenderer, RenderTarget, SceneBatches, SceneLight,
        SceneRenderer, StaticBatch,
    };

    #[test]
    fn cuts_on_the_saved_level_relative_to_the_lot_range() {
        let mut object = crate::lot_data::demo::courtyard().objects.remove(0);
        object.position = [40., 6.75, 30.];
        object.yaw = 0.;
        object.scale = 1.;
        let location = PlacementLocation {
            flags: 130,
            x: 4.5,
            z: 3.5,
            level: 1,
        };
        let mut cut = DirectedWallCutout {
            start: [-0.5, 0.5],
            end: [0.5, 0.5],
            mode: 0,
            mask_key_index: 1,
            mask: None,
        };
        assert_eq!(
            cut_line(&object, Some(location), -1, &cut),
            Some((2, Vec2::new(4., 4.), Vec2::new(5., 4.)))
        );
        assert!(cut_line(&object, Some(location), 2, &cut).is_none());
        // Without a saved Location a grounded object cuts on its own level.
        object.position = [4., 0., 6.];
        object.level = 3;
        assert_eq!(
            cut_line(&object, None, -1, &cut),
            Some((3, Vec2::new(3.5, 6.5), Vec2::new(4.5, 6.5)))
        );
        cut.mode = 1;
        assert!(cut_line(&object, Some(location), -1, &cut).is_none());
    }

    #[test]
    #[ignore = "requires installed game and the Aurora Skies NHD"]
    fn aurora_wall_masks_follow_the_saved_location() -> Result<()> {
        let world = std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("set saved NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set game directory")?;
        let user = std::env::var_os("OPENHOOD_USER_DIR");
        let world = std::path::PathBuf::from(world);
        let lot_key: Tgi = "D063545B:00000000:AE66005049690AF0".parse()?;
        let mut installed = super::super::read_lot(&world, lot_key)?;
        let install = oh_vfs::GameInstall::discover_with_user_content(
            std::path::Path::new(&game),
            user.as_deref().map(std::path::Path::new),
        )?;
        let mut sources = install.sources().to_vec();
        sources.push(oh_vfs::Source::new(world, 0));
        let vfs = Vfs::new(sources)?;
        let (issues, _) = apply(
            &mut installed.spec,
            &vfs,
            installed.catalog.lowest_level,
            &installed.catalog.object_appearance.wall_locations,
        );
        let opened = installed
            .spec
            .walls
            .iter()
            .filter(|wall| !wall.openings.is_empty())
            .count();
        assert!(
            issues.is_empty(),
            "{} errors: {:?}",
            issues.len(),
            &issues[..issues.len().min(8)]
        );
        assert_eq!(opened, 287);
        let wall_id = 2771;
        installed.spec.walls.retain(|wall| wall.id == wall_id);
        installed.spec.objects.clear();
        installed.spec.floors.clear();
        installed.spec.roofs.clear();
        let wall = installed
            .spec
            .walls
            .first()
            .context("missing mask witness wall")?;
        let opening = wall
            .openings
            .iter()
            .max_by(|a, b| {
                let area = |run: &Opening| {
                    (run.along[1] - run.along[0]) * (run.vertical[1] - run.vertical[0])
                };
                area(a).total_cmp(&area(b))
            })
            .context("no transparent area in the witness wall")?;
        let along = (opening.along[0] + opening.along[1]) * 0.5;
        let up = (opening.vertical[0] + opening.vertical[1]) * 0.5 / wall.height;
        let heights = installed.catalog.wall_heights[&wall_id];
        let [start_y, end_y] =
            std::array::from_fn(|i| heights.bottom[i] + (heights.top[i] - heights.bottom[i]) * up);
        let grid = |point: [u32; 2]| Vec2::new(point[0] as f32, point[1] as f32);
        let start = grid(wall.from);
        let end = grid(wall.to);
        let center = start.lerp(end, along);
        let normal = (end - start).perp().normalize();
        let y = start_y + (end_y - start_y) * along;
        let eye = center + normal * 2.;
        let camera =
            CameraView::look_at([eye.x, y, eye.y], [center.x, y, center.y], 1., [0.1, 20.])?;
        let prepare = |spec: &LotSpec| -> Result<_> {
            crate::lot_data::structures::prepare_structures_with_details(
                spec,
                &crate::lot_data::structures::RoofDetails::default(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                &crate::lot_data::structures::RoomSurfaces::default(),
                &installed.catalog.wall_heights,
            )?
            .context("witness wall has no drawable geometry")
        };
        let open = prepare(&installed.spec)?;
        installed.spec.walls[0].openings.clear();
        let closed = prepare(&installed.spec)?;

        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let target = RenderTarget::new(&device, [33, 33]);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &camera,
            &SceneBatches::default(),
            light,
        )?;
        let empty_pixel = center_pixel(&device, &queue, target.color.texture())?;
        let draw = |geometry: &crate::lot_data::structures::Structures| {
            let (mesh, errors) = geometry.upload(&device, &queue, &preview, |_| {
                anyhow::bail!("the witness uses the wall's untextured material");
            })?;
            assert!(errors.is_empty());
            let surfaces = [StaticBatch {
                mesh: &mesh,
                parts: None,
            }];
            let scene = SceneBatches {
                surfaces: &surfaces,
                objects: None,
            };
            renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
            center_pixel(&device, &queue, target.color.texture())
        };
        assert_eq!(draw(&open)?, empty_pixel);
        assert_ne!(draw(&closed)?, empty_pixel);
        assert!(pollster::block_on(validation.pop()).is_none());
        eprintln!("{opened} authored openings and a verified GPU opening on wall {wall_id}");
        Ok(())
    }

    fn center_pixel(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> Result<[u8; 4]> {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Wall mask verification"),
            size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut source = texture.as_image_copy();
        source.origin.x = texture.width() / 2;
        source.origin.y = texture.height() / 2;
        encoder.copy_texture_to_buffer(
            source,
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: Default::default(),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let mapped = buffer.slice(..).get_mapped_range()?;
        Ok(mapped[..4].try_into()?)
    }
}
