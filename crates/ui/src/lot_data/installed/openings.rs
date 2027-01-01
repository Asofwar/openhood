use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::FRAC_PI_4;

use anyhow::{ensure, Context, Result};
use glam::{Mat2, Vec2};
use oh_dbpf::Tgi;
use oh_formats::lot::PlacementLocation;
use oh_formats::objd::{self, DirectedWallCutout};
use oh_formats::{footprint, types};
use oh_render::preview::PixelLayout;
use oh_vfs::Vfs;
use oh_world::lot::{LotSpec, ObjectSpec, Opening, WallSpec};

use crate::{
    lot_data::objects::{self, place_line, Behind, Contact, Fills, Line, Stand, WallObjects},
    viewer_data::TextureOptions,
};

const GRID_EPSILON: f32 = 0.001;
// Matches the alpha-test threshold in the object and shadow preview shaders.
const ALPHA_CUTOFF: u8 = 77;

use crate::lot_data::structures::{floor_openings::Rectangle, GableWall};
use oh_world::lot_build::Opening as Live;

struct Definition {
    walls: Vec<DirectedWallCutout>,
    floor: Option<objd::FloorCutout>,
    contact: Option<Contact>,
    window: bool,
    /// Width of the opening in tiles.
    width: u32,
}

fn read_cutouts(vfs: &Vfs, key: Tgi) -> Result<Definition> {
    let entry = vfs
        .find(&key)
        .with_context(|| format!("missing OBJD {key}"))?;
    let bytes = vfs.read(&entry)?;
    let object = objd::catalog_entry(&bytes)?;
    let floor = if object.object_flags & (1 << 25) != 0 {
        objd::floor_cutout(&bytes)?
    } else {
        None
    };
    Ok(Definition {
        contact: contact(vfs, &object),
        window: object.is_window(),
        width: object.passage_width,
        walls: object.wall_cutouts,
        floor,
    })
}

/// How a catalog object touches its walls, if it hides with them.
pub(in crate::lot_data) fn wall_contact(vfs: &Vfs, key: Tgi) -> Option<Contact> {
    read_cutouts(vfs, key).ok()?.contact
}

/// The lines of the wall cutouts, or the back of the object along its whole width.
fn contact(vfs: &Vfs, object: &objd::Object) -> Option<Contact> {
    if !object.hidden_by_lowered_walls() {
        return None;
    }
    let mut holes = (object.wall_cutouts.iter())
        .filter(|cut| cut.mask.is_some())
        .peekable();
    let lines = if holes.peek().is_some() {
        holes
            .filter(|cut| cut.storey == 0)
            .map(|cut| [cut.start, cut.end])
            .collect()
    } else if object.backs_onto_wall() {
        vec![back(placement_width(vfs, object).unwrap_or_default())]
    } else {
        Vec::new()
    };
    Some(Contact {
        lines,
        fills: object.fills_opening().then(|| match object.is_window() {
            true => Fills::Window,
            false => Fills::Door,
        }),
    })
}

/// The back edge of a footprint with these X bounds, widened evenly to at least a tile.
fn back([left, right]: [f32; 2]) -> Line {
    let missing = (1. - (right - left)).max(0.) / 2.;
    [left - missing, right + missing].map(|x| [x, BACK])
}

/// The X bounds of the placement footprint on the object's own floor.
fn placement_width(vfs: &Vfs, object: &objd::Object) -> Option<[f32; 2]> {
    let read = |key: Tgi| vfs.read(&vfs.find(&key)?).ok();
    let objk = read(object.model_link.filter(|key| key.type_id == types::OBJK)?)?;
    let named = objd::parse_objk_footprint_keys(&objk).ok()?[0];
    let key = named.or_else(|| {
        let vpxy = read(objd::parse_objk(&objk).ok()??)?;
        (objd::parse_vpxy_references(&vpxy).ok()?.into_iter())
            .map(|reference| reference.key)
            .find(|key| key.type_id == footprint::TYPE_ID)
    })?;
    let areas = footprint::parse(&read(key)?).ok()?.areas;
    (areas.iter())
        .filter(|area| area.level_offset == 0)
        .flat_map(|area| &area.points)
        .map(|point| [point[0]; 2])
        .reduce(|[left, right], [x, _]| [left.min(x), right.max(x)])
}

/// Retain only the resolved initial placements. An owner's live rows
/// supersede its own saved rows of the same kind.
#[derive(Default)]
pub(in crate::lot_data) struct Saved {
    initial: Vec<Live>,
    original: BTreeMap<(u32, u32), Vec<Opening>>,
    fences: Fences,
}

/// The model of a fence on one edge.
pub(in crate::lot_data) struct Section {
    pub id: u32,
    pub level: u32,
    pub ends: [[u32; 2]; 2],
}

/// The placements that fences are built from.
#[derive(Default)]
pub(in crate::lot_data) struct Fences {
    /// Sections a gate replaces, so without the caps of low walls.
    pub sections: Vec<Section>,
    /// Posts by level and grid point.
    pub posts: Vec<(u32, [u32; 2], u32)>,
    /// Edges with a low wall. An object in one leaves it whole.
    pub low_walls: BTreeSet<u32>,
    /// Models on low walls, which go out of sight when walls are lowered.
    pub low_parts: BTreeSet<u32>,
}

#[derive(Default)]
pub(in crate::lot_data) struct Geometry {
    pub issues: Vec<String>,
    pub floors: Vec<Rectangle>,
    /// Openings of the walls with a window, without those of the windows.
    pub without_windows: BTreeMap<u32, Vec<Opening>>,
    /// Fence sections and posts that a gate stands in place of.
    pub gates: BTreeSet<u32>,
}

/// Where the back of a wall object without a mask touches its wall, in tiles from the
/// object along its own Z axis. The original rounds the back edge of the footprint to
/// the nearest line of the grid. In the catalog that edge lies between -0.03 and -0.7,
/// mostly at -0.42, and always rounds to the back of the tile.
const BACK: f32 = -0.5;

/// Collects the holes objects cut, and the walls of every object that hides with them.
pub(in crate::lot_data) fn collect(
    (lot, gables): (&LotSpec, &[GableWall]),
    vfs: &Vfs,
    lowest: i32,
    locations: &BTreeMap<u32, PlacementLocation>,
    owners: &BTreeMap<u32, u64>,
) -> (Saved, WallObjects, Vec<String>) {
    let mut saved = Saved::default();
    for w in &lot.walls {
        if !w.openings.is_empty() {
            saved.original.insert((w.level, w.id), w.openings.clone());
        }
    }
    let mut definitions = BTreeMap::new();
    let mut issues = Vec::new();
    let mut on_wall = WallObjects::new(lot, gables);
    for object in &lot.objects {
        let key = object.model.0;
        let Ok(def) = definitions
            .entry(key)
            .or_insert_with(|| read_cutouts(vfs, key))
        else {
            continue;
        };
        let owner = owners.get(&object.id).copied().unwrap_or_default();
        let location = locations.get(&object.id).copied();
        on_wall.learn(key, || def.contact.clone());
        if let Some(contact) = &def.contact {
            let [x, _, z] = object.position;
            let drawn = Stand {
                level: object.level,
                origin: Vec2::new(x, z),
                yaw: object.yaw,
                scale: object.scale,
            };
            // Few saved Locations are off the walls that their models are drawn on.
            let behind = [stand(object, location, lowest), Some(drawn)]
                .into_iter()
                .flatten()
                .filter_map(|stand| on_wall.behind(key, stand))
                .find(|behind| !behind.walls.is_empty())
                .unwrap_or(Behind {
                    fills: contact.fills,
                    ..Behind::default()
                });
            on_wall.insert_saved(object.id, behind);
        }
        if let (Some(cut), Some(loc)) = (def.floor, location.filter(|l| l.flags & (1 << 11) == 0)) {
            if let (Some(texture), Some(level)) = (cut.mask, loc.level.checked_add(cut.storey)) {
                let rotation = Mat2::from_angle(-object.yaw);
                let origin = Vec2::new(loc.x, loc.z) + rotation * Vec2::from_array(cut.offset);
                saved.initial.push(
                    Live {
                        owner,
                        kind: Live::FLOOR,
                        level,
                        a: origin.to_array(),
                        b: cut.size,
                        yaw: object.yaw,
                        ..Live::default()
                    }
                    .with_mask(texture),
                );
            }
        }
        for (i, cut) in def.walls.iter().enumerate() {
            let Some(texture) = cut.mask else { continue };
            if def.walls[..i].iter().any(|e| {
                e.mask == cut.mask
                    && e.storey == cut.storey
                    && e.start == cut.end
                    && e.end == cut.start
            }) {
                continue;
            }
            let Some((level, a, b)) = cut_line(object, location, lowest, def, i) else {
                issues.push(format!(
                    "Object {}: unsupported wall mask placement {texture}",
                    object.id
                ));
                continue;
            };
            saved.initial.push(
                Live {
                    owner,
                    kind: if def.window { Live::WINDOW } else { Live::WALL },
                    level: level as i32 + lowest,
                    a: a.to_array(),
                    b: b.to_array(),
                    ..Live::default()
                }
                .with_mask(texture),
            );
        }
    }
    (saved, on_wall, issues)
}

impl Saved {
    /// Opens these fences too wherever an object cuts through them.
    pub(in crate::lot_data) fn with_fences(self, fences: Fences) -> Self {
        Self { fences, ..self }
    }

    pub(in crate::lot_data) fn apply(
        &self,
        lot: &mut LotSpec,
        gables: &mut [GableWall],
        vfs: &Vfs,
        lowest: i32,
        live: &[Live],
    ) -> Geometry {
        let mut result = Geometry::default();
        let original = |level, id| self.original.get(&(level, id)).cloned().unwrap_or_default();
        for wall in &mut lot.walls {
            wall.openings = original(wall.level, wall.id);
        }
        for gable in gables.iter_mut() {
            gable.openings.clear();
        }
        let overridden: BTreeSet<_> = live
            .iter()
            .map(|row| (row.owner, row.cuts_wall() || row.kind == Live::CLEAR_WALL))
            .collect();
        let initial = self
            .initial
            .iter()
            .filter(|row| !overridden.contains(&(row.owner, row.cuts_wall())));
        let mut masks = BTreeMap::new();
        let mut crossed = BTreeSet::new();
        let mut joints = BTreeSet::new();
        let mut windows = BTreeSet::new();
        let mut without_windows = BTreeMap::new();
        for row in initial.chain(live) {
            let Some(texture) = row.mask() else { continue };
            let Some(level) = row
                .level
                .checked_sub(lowest)
                .and_then(|l| u32::try_from(l).ok())
            else {
                continue;
            };
            let [a, b] = [row.a, row.b].map(Vec2::from_array);
            let mut matched = false;
            if row.cuts_wall() {
                let sections = self.fences.sections.iter();
                for section in sections.filter(|section| section.level == level) {
                    if wall_coordinates(section.ends, lot.cell_size, a, b).is_none() {
                        continue;
                    }
                    matched = true;
                    result.gates.insert(section.id);
                    if !crossed.insert((row.owner, section.id)) {
                        continue;
                    }
                    // No post stands between two sections of the same gate.
                    for point in section.ends {
                        if !joints.insert((row.owner, level, point)) {
                            let posts = self.fences.posts.iter();
                            result.gates.extend(
                                posts
                                    .filter(|post| (post.0, post.1) == (level, point))
                                    .map(|post| post.2),
                            );
                        }
                    }
                }
            }
            let low_wall = lot.walls.iter().any(|wall| {
                wall.level == level
                    && self.fences.low_walls.contains(&wall.id)
                    && wall_coordinates([wall.from, wall.to], lot.cell_size, a, b).is_some()
            });
            matched |= low_wall;
            let runs = match masks
                .entry(texture)
                .or_insert_with(|| read_mask(vfs, texture))
            {
                Ok(runs) => runs,
                // A gate needs no mask: its whole section is gone.
                Err(_) if matched => continue,
                Err(error) => {
                    result
                        .issues
                        .push(format!("Opening mask {texture}: {error:#}"));
                    continue;
                }
            };
            if row.kind == Live::FLOOR {
                result
                    .floors
                    .extend(runs.iter().map(|span| Rectangle::new(level, row, span)));
                continue;
            }
            for wall in lot.walls.iter_mut().filter(|w| w.level == level) {
                let ends = [wall.from, wall.to];
                if let Some(along) = wall_coordinates(ends, lot.cell_size, a, b) {
                    matched = true;
                    if self.fences.low_walls.contains(&wall.id) {
                        continue;
                    }
                    append_openings(&mut wall.openings, wall.height, along, runs);
                    if row.kind == Live::WINDOW {
                        windows.insert(wall.id);
                    } else {
                        let others = without_windows
                            .entry(wall.id)
                            .or_insert_with(|| original(wall.level, wall.id));
                        append_openings(others, wall.height, along, runs);
                    }
                }
            }
            for gable in gables.iter_mut().filter(|gable| gable.level == level) {
                let ends = [gable.from, gable.to];
                if let Some(along) = wall_coordinates(ends, lot.cell_size, a, b) {
                    matched = true;
                    append_openings(&mut gable.openings, gable.height, along, runs);
                }
            }
            if !matched {
                result.issues.push(format!(
                    "Object {}: no wall segment for mask {texture}",
                    row.owner
                ));
            }
        }
        let mut others = |wall: &WallSpec| {
            let openings = without_windows.remove(&wall.id);
            openings.unwrap_or_else(|| original(wall.level, wall.id))
        };
        result.without_windows = (lot.walls.iter())
            .filter(|wall| windows.contains(&wall.id))
            .map(|wall| (wall.id, others(wall)))
            .collect();
        result
    }
}

fn cut_line(
    object: &ObjectSpec,
    location: Option<PlacementLocation>,
    lowest_level: i32,
    def: &Definition,
    index: usize,
) -> Option<(u32, Vec2, Vec2)> {
    let cut = def.walls.get(index)?;
    let stand = stand(object, location, lowest_level)?;
    let (a, b) = if location.is_some() {
        let octant = (object.yaw / FRAC_PI_4).round_ties_even().rem_euclid(8.) as i32;
        let at = stand.origin.to_array();
        let [a, b] = objd::wall_cut_line(&def.walls, def.width, index, at, octant)?;
        (a.into(), b.into())
    } else {
        place_line(stand, [cut.start, cut.end])?
    };
    Some((stand.level.checked_add_signed(cut.storey)?, a, b))
}

/// Where an object meets its walls.
fn stand(
    object: &ObjectSpec,
    location: Option<PlacementLocation>,
    lowest_level: i32,
) -> Option<Stand> {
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
    Some(Stand {
        level,
        origin,
        yaw: object.yaw,
        scale: object.scale,
    })
}

fn wall_coordinates([from, to]: [[u32; 2]; 2], cell: f32, a: Vec2, b: Vec2) -> Option<[f32; 2]> {
    let point = |p: [u32; 2]| Vec2::from_array(p.map(|c| c as f32 * cell));
    let origin = point(from);
    let delta = point(to) - origin;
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

fn append_openings(openings: &mut Vec<Opening>, height: f32, along: [f32; 2], runs: &[Opening]) {
    for run in runs {
        let [a, b] = run.along.map(|u| along[0] + (along[1] - along[0]) * u);
        let range = [a.min(b).max(0.), a.max(b).min(1.)];
        if range[0] < range[1] {
            openings.push(Opening {
                along: range,
                vertical: run.vertical.map(|v| v * height),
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

    fn cuts(walls: Vec<DirectedWallCutout>, width: u32) -> Definition {
        Definition {
            walls,
            floor: None,
            contact: None,
            window: false,
            width,
        }
    }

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
        let cut = DirectedWallCutout {
            start: [-0.5, 0.5],
            end: [0.5, 0.5],
            storey: 0,
            mask_key_index: 1,
            mask: None,
        };
        let mut def = cuts(vec![cut], 1);
        assert_eq!(
            cut_line(&object, Some(location), -1, &def, 0),
            Some((2, Vec2::new(4., 4.), Vec2::new(5., 4.)))
        );
        assert!(cut_line(&object, Some(location), 2, &def, 0).is_none());
        // Without a saved Location a grounded object cuts on its own level.
        object.position = [4., 0., 6.];
        object.level = 3;
        assert_eq!(
            cut_line(&object, None, -1, &def, 0),
            Some((3, Vec2::new(3.5, 6.5), Vec2::new(4.5, 6.5)))
        );
        // The upper rows of a stable door cut the wall above it.
        def.walls[0].storey = 1;
        assert_eq!(
            cut_line(&object, Some(location), -1, &def, 0),
            Some((3, Vec2::new(4., 4.), Vec2::new(5., 4.)))
        );
    }

    #[test]
    fn a_saved_cut_lies_on_the_wall_of_its_model() {
        let mut object = crate::lot_data::demo::courtyard().objects.remove(0);
        object.scale = 1.;
        let mut location = PlacementLocation {
            flags: 2,
            x: 4.5,
            z: 5.5,
            level: 0,
        };
        let cut = |[start, end]: [f32; 2]| DirectedWallCutout {
            start: [start, -0.5],
            end: [end, -0.5],
            storey: 0,
            mask_key_index: 1,
            mask: None,
        };
        // A double door on a diagonal of China, whose model stands off its tile.
        object.position = [5.00081, 0., 5.7071037];
        object.yaw = FRAC_PI_4;
        let door = cuts(
            [[-0.5, 0.5], [0.5, -0.5], [0.5, 1.5], [1.5, 0.5]]
                .map(cut)
                .into(),
            2,
        );
        let middle = Vec2::new(5., 5.);
        let half = Vec2::new(1., -1.).normalize();
        let on_lot = |object: &ObjectSpec, location, index| {
            let (_, a, b) = cut_line(object, Some(location), 0, &door, index).unwrap();
            [a, b]
        };
        let near = |line: [Vec2; 2], expected: [Vec2; 2]| {
            (line.iter().zip(expected)).all(|(a, b)| a.abs_diff_eq(b, 1e-5))
        };
        assert!(near(on_lot(&object, location, 0), [middle - half, middle]));
        assert!(near(on_lot(&object, location, 1), [middle, middle - half]));
        assert!(near(on_lot(&object, location, 2), [middle, middle + half]));
        assert!(near(on_lot(&object, location, 3), [middle + half, middle]));
        // A door of Twinbrook saved a few millimetres off the middle of its tile.
        (location.x, location.z) = (8.497437, 32.500122);
        object.yaw = 1.571;
        let edge = [Vec2::new(8., 33.), Vec2::new(8., 32.)];
        assert_eq!(on_lot(&object, location, 0), edge);
    }

    #[test]
    fn the_back_edge_spans_the_footprint_and_at_least_a_tile() {
        assert_eq!(back([-0.25, 0.25]), [[-0.5, -0.5], [0.5, -0.5]]);
        assert_eq!(back([-1., 1.]), [[-1., -0.5], [1., -0.5]]);
        // It grows evenly about the middle of the footprint.
        assert_eq!(back([0.25, 0.75]), [[0., -0.5], [1., -0.5]]);
    }

    #[test]
    fn a_gate_takes_the_place_of_its_fence_sections() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.walls.truncate(1);
        let low = lot.walls[0].id;
        let [from, to] = [lot.walls[0].from, lot.walls[0].to];
        lot.walls[0].openings.clear();
        let level = lot.walls[0].level;
        let section = |id, from, to| Section {
            id,
            level,
            ends: [from, to],
        };
        let gate = |owner, a: [u32; 2], b: [u32; 2]| {
            let [a, b] = [a, b].map(|p| p.map(|c| c as f32 * lot.cell_size));
            Live {
                owner,
                kind: Live::WALL,
                level: level as i32,
                a,
                b,
                ..Live::default()
            }
            .with_mask("00B2D882:00000000:0000000000000001".parse().unwrap())
        };
        let saved = Saved {
            // A gate of one cell, a gate of two, and one in a low wall.
            initial: vec![
                gate(5, [1, 1], [1, 2]),
                gate(6, [5, 1], [3, 1]),
                gate(7, from, to),
            ],
            fences: Fences {
                sections: vec![
                    section(20, [1, 1], [1, 2]),
                    section(21, [1, 2], [1, 3]),
                    section(22, [3, 1], [4, 1]),
                    section(23, [4, 1], [5, 1]),
                    section(24, [5, 1], [6, 1]),
                ],
                posts: vec![
                    (level, [1, 1], 30),
                    (level, [1, 2], 31),
                    (level, [3, 1], 32),
                    (level, [4, 1], 33),
                    (level + 1, [4, 1], 34),
                    (level, [5, 1], 35),
                ],
                low_walls: BTreeSet::from([low]),
                low_parts: BTreeSet::new(),
            },
            ..Default::default()
        };
        let vfs = Vfs::new(Vec::new())?;
        // The post between the two halves of a gate goes with the sections.
        let cuts = saved.apply(&mut lot, &mut [], &vfs, 0, &[]);
        assert_eq!(cuts.gates, BTreeSet::from([20, 22, 23, 33]));
        assert!(cuts.issues.is_empty(), "{:?}", cuts.issues);
        assert!(lot.walls[0].openings.is_empty());

        // A gate taken away during the session gives its sections back.
        let gone = Live {
            owner: 6,
            kind: Live::CLEAR_WALL,
            ..Live::default()
        };
        let cuts = saved.apply(&mut lot, &mut [], &vfs, 0, &[gone]);
        assert_eq!(cuts.gates, BTreeSet::from([20]));
        Ok(())
    }

    /// A wall that is taken down and built again gets the cut of a door that
    /// stayed, whatever its new number is.
    #[test]
    fn a_wall_built_again_has_the_cut_of_its_door() -> Result<()> {
        let mask: Tgi = "00B2D882:00000000:0000000000000001".parse()?;
        // Two pixels of 32 bits: an open one and a closed one.
        let mut dds = vec![0; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124_u32),
            (12, 1),
            (16, 2),
            (76, 32),
            (80, 0x41),
            (88, 32),
            (92, 0xff),
            (96, 0xff00),
            (100, 0xff_0000),
            (104, 0xff00_0000),
        ] {
            dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        dds.extend([0, 0, 0, 0, 0, 0, 0, 255]);
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(mask, &dds, false)?;
        let root = tempfile::tempdir()?;
        let path = root.path().join("mask.package");
        std::fs::write(&path, writer.finish()?)?;
        let vfs = Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;

        let mut lot = crate::lot_data::demo::courtyard();
        lot.walls.truncate(1);
        lot.walls[0].openings.clear();
        let wall = lot.walls[0].clone();
        let [a, b] = [wall.from, wall.to].map(|p| p.map(|c| c as f32 * lot.cell_size));
        let door = Live {
            owner: 5,
            kind: Live::WALL,
            level: wall.level as i32,
            a,
            b,
            ..Live::default()
        }
        .with_mask(mask);
        let saved = Saved::default();
        let cuts = saved.apply(&mut lot, &mut [], &vfs, 0, &[door]);
        assert!(cuts.issues.is_empty(), "{:?}", cuts.issues);
        let open = lot.walls[0].openings.clone();
        assert_eq!(open.len(), 1);

        lot.walls.clear();
        let cuts = saved.apply(&mut lot, &mut [], &vfs, 0, &[door]);
        assert_eq!(cuts.issues.len(), 1);

        lot.walls.push(oh_world::lot::WallSpec {
            id: wall.id + 100,
            ..wall
        });
        let cuts = saved.apply(&mut lot, &mut [], &vfs, 0, &[door]);
        assert!(cuts.issues.is_empty(), "{:?}", cuts.issues);
        assert_eq!(lot.walls[0].openings, open);
        Ok(())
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
        let (saved, on_wall, mut issues) = collect(
            (&installed.spec, &[]),
            &vfs,
            installed.catalog.lowest_level,
            &installed.catalog.object_appearance.wall_locations,
            &installed.catalog.object_appearance.native_ids,
        );
        issues.extend(
            saved
                .apply(
                    &mut installed.spec,
                    &mut [],
                    &vfs,
                    installed.catalog.lowest_level,
                    &[],
                )
                .issues,
        );
        // An object that has not moved finds the same walls by its pose, as it will
        // after a move, as by its saved Location.
        let mut bound = 0;
        let mut free = BTreeMap::<_, usize>::new();
        let mut strays = Vec::new();
        for object in &installed.spec.objects {
            let Some(behind) = on_wall.get(object.id) else {
                continue;
            };
            let [x, _, z] = object.position;
            let stand = Stand {
                level: object.level,
                origin: Vec2::new(x, z),
                yaw: object.yaw,
                scale: object.scale,
            };
            bound += usize::from(!behind.walls.is_empty());
            if behind.walls.is_empty() {
                *free.entry(object.model.0).or_default() += 1;
            }
            let found = on_wall.behind(object.model.0, stand);
            if found.as_ref() != Some(behind) {
                strays.push((object.id, object.position, behind, found));
            }
        }
        eprintln!(
            "{bound} objects on walls, without one {free:?}, {} strays: {strays:?}",
            strays.len()
        );
        assert!(bound > 0 && strays.is_empty());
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
