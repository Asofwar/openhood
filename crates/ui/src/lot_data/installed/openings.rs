use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::{Mat2, Vec2};
use oh_dbpf::Tgi;
use oh_formats::objd::{self, DirectedWallCutout};
use oh_render::preview::PixelLayout;
use oh_vfs::Vfs;
use oh_world::lot::{LotSpec, ObjectSpec, Opening, WallSpec};

use crate::{lot_data::objects, viewer_data::TextureOptions};

const GRID_EPSILON: f32 = 0.001;
// Matches the alpha-test threshold in the object and shadow preview shaders.
const ALPHA_CUTOFF: u8 = 77;

/// Cuts door and window openings into the lot's walls. Returns the issues and the
/// objects that hang on a wall or fill a wall opening (see [`objd::Object::on_wall`]).
pub(crate) fn apply(lot: &mut LotSpec, vfs: &Vfs) -> (Vec<String>, BTreeSet<u32>) {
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
            let Some((level, a, b)) = cut_line(object, cut) else {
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
    let on_wall = object.on_wall();
    Ok((object.wall_cutouts, on_wall))
}

fn cut_line(object: &ObjectSpec, cut: &DirectedWallCutout) -> Option<(u32, Vec2, Vec2)> {
    // TS3W cuts on the object's own level; only mode 0 occurs in the installed catalogs.
    if object.position[1].abs() > GRID_EPSILON || cut.mode != 0 {
        return None;
    }
    let level = object.level;
    let ([ax, az], [bx, bz]) = (cut.start, cut.end);
    let [x, _, z] = object.position;
    let origin = Vec2::new(x, z);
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
    use oh_world::lot::AssetKey;

    use super::*;

    #[test]
    fn cuts_on_the_object_level_whatever_the_mode_word_would_add() {
        let object = ObjectSpec {
            id: 1,
            level: 2,
            room: None,
            model: AssetKey(Tgi {
                type_id: 0,
                group: 0,
                instance: 0,
            }),
            position: [4., 0., 6.],
            yaw: 0.,
            scale: 1.,
        };
        let mut cut = DirectedWallCutout {
            start: [-0.5, -0.5],
            end: [0.5, -0.5],
            mode: 0,
            mask_key_index: 1,
            mask: None,
        };
        let (level, a, b) = cut_line(&object, &cut).unwrap();
        assert_eq!(level, 2);
        assert_eq!((a, b), (Vec2::new(3.5, 5.5), Vec2::new(4.5, 5.5)));
        cut.mode = 1;
        assert!(cut_line(&object, &cut).is_none());
    }
}
