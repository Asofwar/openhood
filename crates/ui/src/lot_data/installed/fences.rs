//! Fences of a lot: the segments on edges of the wall graph and the posts
//! between them.
//!
//! An edge with a fence preset is no wall. The original puts the preset's
//! segment model on it and builds a wall there only for the half-wall fences,
//! whose preset names a low wall. Posts are saved apart from the edges.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use glam::Vec2;
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_foundation,
    character_materials::Recipe,
    lot::{
        self,
        fence_posts::{self, Post},
        floors::{deck_foundation_key, DeckFoundationLayer},
    },
    objd::build::{self, FenceModels},
    types,
};
use oh_vfs::Vfs;
use oh_world::lot::{AssetKey, LotSpec, ObjectSpec};

use super::{
    grid_point,
    openings::{Fences, Section},
    resource, ObjectAppearance, WallHeights,
};

/// How far above the floor the models stand that belong on top of a low wall.
const ON_WALL: f32 = 1.;

/// How far fences beside a low platform stand above the ground, on its top.
const PLATFORM_TOP: f32 = 0.1875;

/// Foundation products of the tiles that have any, by display level and tile.
/// The four entries are the quarters towards -z, +x, +z and -x.
type Foundations = BTreeMap<(u32, [u32; 2]), [i32; 4]>;

/// A post on its display level with its elevation, preset and diffuse program.
struct PlacedPost {
    level: u32,
    point: Vec2,
    elevation: f32,
    preset: Tgi,
    diffuse: Option<Tgi>,
}

#[derive(Default)]
pub(in crate::lot_data) struct Set {
    /// Diffuse programs of the segments by edge.
    segments: BTreeMap<u32, Tgi>,
    posts: Vec<PlacedPost>,
    foundations: Foundations,
    /// Posts off the lot or without a preset.
    skipped: usize,
    recipes: BTreeMap<Tgi, Recipe>,
    issues: Vec<String>,
}

pub(super) fn read(
    package: &Package,
    (owner, ground_level): (Tgi, u32),
    keys: &BTreeMap<u16, Tgi>,
    segments: impl Iterator<Item = (u32, (Tgi, Recipe))>,
    program: impl Fn([u16; 3]) -> Option<(Tgi, Recipe)>,
) -> Set {
    let mut set = Set::default();
    for (edge, (key, recipe)) in segments {
        set.segments.insert(edge, key);
        set.recipes.insert(key, recipe);
    }
    let stored = |key: Tgi| -> Result<_> {
        let entries = package.entries();
        let stored = entries.iter().any(|e| e.tgi == key && e.has_stream());
        stored
            .then(|| Ok(resource(package, key)?.into_owned()))
            .transpose()
    };
    let layer = stored(deck_foundation_key(owner.instance));
    match layer.and_then(|data| Ok(data.as_deref().map(foundations).transpose()?)) {
        Ok(found) => set.foundations = found.unwrap_or_default(),
        Err(error) => set.issues.push(format!("Fences at platforms: {error:#}")),
    }
    // A lot with damaged posts keeps its segments and the finishes of its walls.
    if let Err(error) = set.read_posts(stored, (owner, ground_level), keys, program) {
        set.issues.push(format!("Fence posts: {error:#}"));
    }
    set
}

/// The layers start at the lowest level, as the display levels do.
fn foundations(data: &[u8]) -> Result<Foundations, lot::Error> {
    let layer = DeckFoundationLayer::parse(data)?;
    let [width, depth, levels] = layer.dimensions();
    let tiles = (0..levels)
        .flat_map(|level| (0..width).flat_map(move |x| (0..depth).map(move |z| (level, [x, z]))));
    Ok(tiles
        .filter_map(|(level, tile)| {
            let products = layer.products(tile.map(|at| at as i32), level)?;
            (products != [-1; 4]).then_some(((level, tile), products))
        })
        .collect())
}

/// Quarters of tiles on both sides of an edge of the grid. A diagonal divides its
/// tile between them.
fn beside_edge([from, to]: [[u32; 2]; 2]) -> Vec<([u32; 2], usize)> {
    let [x, z] = [0, 1].map(|axis| from[axis].min(to[axis]));
    let near = if from[1] == to[1] {
        [(Some(x), Some(z), 0), (Some(x), z.checked_sub(1), 2)]
    } else if from[0] == to[0] {
        [(Some(x), Some(z), 3), (x.checked_sub(1), Some(z), 1)]
    } else {
        return (0..4).map(|quarter| ([x, z], quarter)).collect();
    };
    let near = near.into_iter();
    near.filter_map(|(x, z, quarter)| Some(([x?, z?], quarter)))
        .collect()
}

/// Quarters of tiles that meet at a point of the grid.
fn around_point([x, z]: [u32; 2]) -> Vec<([u32; 2], usize)> {
    let [left, above] = [x, z].map(|at| at.checked_sub(1));
    let tiles = [
        (Some(x), Some(z), [0, 3]),
        (left, Some(z), [0, 1]),
        (Some(x), above, [2, 3]),
        (left, above, [1, 2]),
    ];
    let tiles = tiles.into_iter();
    tiles
        .filter_map(|(x, z, quarters)| Some(([x?, z?], quarters)))
        .flat_map(|(tile, quarters)| quarters.map(|quarter| (tile, quarter)))
        .collect()
}

/// The products of one kind. Foundations are saved as the low half of a catalog
/// instance.
pub(super) fn foundation_products(vfs: &Vfs, kind: u32) -> BTreeSet<i32> {
    let keys = vfs.iter_type(catalog_foundation::TYPE);
    keys.filter(|entry| {
        let data = vfs.read(entry);
        data.is_ok_and(|data| catalog_foundation::kind(&data) == Ok(kind))
    })
    .map(|entry| entry.tgi().instance as u32 as i32)
    .collect()
}

fn place(
    post: &Post,
    heights: &lot::HeightGrid<'_>,
    ground_level: u32,
    keys: &BTreeMap<u16, Tgi>,
) -> Option<PlacedPost> {
    let level = ground_level.checked_add_signed(post.floor)?;
    let [x, z] = grid_point(post.position, heights.size.map(|side| side - 1))?;
    let preset = *keys.get(&post.preset)?;
    (preset.type_id == build::FENCE).then_some(())?;
    Some(PlacedPost {
        level,
        point: Vec2::from_array(post.position),
        elevation: heights.sample(level, x, z)?,
        preset,
        diffuse: None,
    })
}

/// A fence preset with its proxies resolved to models.
#[derive(Clone, Default)]
struct Preset {
    straight: Option<Tgi>,
    diagonal: Option<Tgi>,
    post: Option<Tgi>,
    half_wall: bool,
    lift: f32,
    issues: Vec<String>,
}

fn installed_preset(vfs: &Vfs, key: Tgi) -> Result<Preset> {
    let entry = vfs.find(&key).context("missing from the catalog")?;
    let (models, _) = build::fence_models(&vfs.read(&entry)?)?;
    let FenceModels {
        half_wall, on_wall, ..
    } = models;
    let mut issues = Vec::new();
    let mut model = |proxy: Option<Tgi>| {
        // Presets without posts name a proxy that no package holds.
        let entry = proxy.and_then(|proxy| vfs.find(&proxy))?;
        let read = || super::proxy_model(vfs, &vfs.read(&entry)?)?.context("missing fence model");
        read()
            .map_err(|error| issues.push(format!("{error:#}")))
            .ok()
    };
    Ok(Preset {
        straight: model(models.straight),
        diagonal: model(models.diagonal),
        post: model(models.post),
        half_wall,
        lift: if on_wall { ON_WALL } else { 0. },
        issues,
    })
}

/// Where a model stands, and whether it is on a low wall.
#[derive(Clone, Copy)]
enum Place {
    Edge([[u32; 2]; 2], bool),
    Post(Vec2, bool),
}

impl Set {
    fn read_posts(
        &mut self,
        stored: impl Fn(Tgi) -> Result<Option<Vec<u8>>>,
        (owner, ground_level): (Tgi, u32),
        keys: &BTreeMap<u16, Tgi>,
        program: impl Fn([u16; 3]) -> Option<(Tgi, Recipe)>,
    ) -> Result<()> {
        let Some(posts) = stored(lot::companion_key(owner, fence_posts::TYPE))? else {
            return Ok(());
        };
        let posts = fence_posts::parse(&posts)?;
        if posts.is_empty() {
            return Ok(());
        }
        let palette = stored(Tgi {
            type_id: fence_posts::PALETTE_TYPE,
            group: fence_posts::PALETTE_GROUP,
            ..owner
        });
        let palette = palette.and_then(|data| match data {
            Some(data) => Ok(fence_posts::parse_palette(&data)?),
            None => Ok(BTreeMap::new()),
        });
        let palette = palette.unwrap_or_else(|error| {
            self.issues.push(format!("Fence post finishes: {error:#}"));
            BTreeMap::new()
        });
        // Many posts share a row of the palette.
        let mut programs = BTreeMap::new();
        for (row, style) in palette {
            if let Some((key, recipe)) = program(style) {
                programs.insert(row, key);
                self.recipes.insert(key, recipe);
            }
        }
        let heights = stored(Tgi {
            type_id: types::LOT_GRID,
            group: 0x0093_d6d4,
            ..owner
        })?;
        let heights = heights.context("missing floor heights")?;
        let heights = lot::parse_height_grid(&heights)?;
        for post in posts {
            match place(&post, &heights, ground_level, keys) {
                Some(placed) => self.posts.push(PlacedPost {
                    diffuse: programs.get(&post.finish).copied(),
                    ..placed
                }),
                None => self.skipped += 1,
            }
        }
        Ok(())
    }

    /// Puts up the segments and posts, and removes the edges from the walls
    /// unless their preset has a low wall. An edge whose preset cannot be read
    /// keeps a low wall too. Returns what stands and what could not be built.
    pub(in crate::lot_data) fn apply(
        self,
        spec: &mut LotSpec,
        heights: &mut BTreeMap<u32, WallHeights>,
        vfs: &Vfs,
        appearance: &mut ObjectAppearance,
    ) -> (Fences, Vec<String>) {
        let platforms = if self.foundations.is_empty() {
            BTreeSet::new()
        } else {
            // Kind 5 is the stock product `Platform`, although the constant calls
            // it a fountain.
            foundation_products(vfs, catalog_foundation::FOUNTAIN)
        };
        self.build(spec, heights, appearance, &platforms, |key| {
            installed_preset(vfs, key)
        })
    }

    fn build(
        mut self,
        spec: &mut LotSpec,
        heights: &mut BTreeMap<u32, WallHeights>,
        appearance: &mut ObjectAppearance,
        platforms: &BTreeSet<i32>,
        mut read: impl FnMut(Tgi) -> Result<Preset>,
    ) -> (Fences, Vec<String>) {
        let mut issues = std::mem::take(&mut self.issues);
        let mut presets = BTreeMap::new();
        let mut find = |key: Tgi| -> Preset {
            let preset = presets.entry(key).or_insert_with(|| {
                let mut preset = read(key).unwrap_or_else(|error| Preset {
                    half_wall: true,
                    issues: vec![format!("{error:#}")],
                    ..Default::default()
                });
                issues.extend(
                    (preset.issues.drain(..)).map(|issue| format!("Fence preset {key}: {issue}")),
                );
                preset
            });
            preset.clone()
        };
        let lift = |level: u32, near: Vec<([u32; 2], usize)>| {
            let raised = near.into_iter().any(|(tile, quarter)| {
                (self.foundations.get(&(level, tile)))
                    .is_some_and(|products| platforms.contains(&products[quarter]))
            });
            if raised {
                PLATFORM_TOP
            } else {
                0.
            }
        };
        let mut fences = Fences::default();
        // Place, model, position with its elevation, yaw and diffuse program.
        let mut parts = Vec::new();
        spec.walls.retain(|wall| {
            let Some(height) = heights.get(&wall.id) else {
                return true;
            };
            let Some(key) = height.half_wall else {
                return true;
            };
            let preset = find(key);
            let [from, to] =
                [wall.from, wall.to].map(|[x, z]| Vec2::new(x as f32, z as f32) * spec.cell_size);
            let along = to - from;
            let model = if along.x != 0. && along.y != 0. {
                preset.diagonal
            } else {
                preset.straight
            };
            if let Some(model) = model {
                let diffuse = self.segments.get(&wall.id).copied();
                // The models run along +X from the edge's first vertex and stay level.
                let yaw = (-along.y).atan2(along.x);
                let ends = [wall.from, wall.to];
                let lift = lift(wall.level, beside_edge(ends));
                let elevation = height.bottom[0] + preset.lift + lift;
                let place = Place::Edge(ends, preset.half_wall);
                parts.push((place, model, wall.level, from, elevation, yaw, diffuse));
            }
            if preset.half_wall {
                fences.low_walls.insert(wall.id);
            } else {
                heights.remove(&wall.id);
            }
            preset.half_wall
        });
        for post in &self.posts {
            let preset = find(post.preset);
            if let Some(model) = preset.post {
                let point = post.point * spec.cell_size;
                let at = post.point.to_array().map(|value| value.round() as u32);
                let elevation = post.elevation + preset.lift + lift(post.level, around_point(at));
                let place = Place::Post(post.point, preset.half_wall);
                parts.push((place, model, post.level, point, elevation, 0., post.diffuse));
            }
        }
        if self.skipped > 0 {
            issues.push(format!("Skipped {} fence posts off the lot", self.skipped));
        }
        let ids = spec.objects.iter().map(|object| object.id);
        let ids = ids.chain(appearance.native_ids.keys().copied());
        let mut last = ids.max().unwrap_or_default();
        for (place, model, level, point, elevation, yaw, diffuse) in parts {
            let Some(floor) = spec.levels.iter().find(|item| item.id == level) else {
                issues.push(format!("Fence on the missing level {level}"));
                continue;
            };
            let Some(id) = last.checked_add(1) else {
                issues.push("No remaining placement identifiers for fences".into());
                break;
            };
            last = id;
            match place {
                Place::Edge(ends, false) => fences.sections.push(Section { id, level, ends }),
                Place::Post(point, false) => {
                    let point = point.to_array().map(|value| value.round() as u32);
                    fences.posts.push((level, point, id));
                }
                Place::Edge(_, true) | Place::Post(_, true) => {
                    fences.low_parts.insert(id);
                }
            }
            spec.objects.push(ObjectSpec {
                id,
                level,
                room: None,
                model: AssetKey(model),
                position: [point.x, elevation - floor.elevation, point.y],
                yaw,
                tilt: None,
                scale: 1.,
            });
            if let Some(diffuse) = diffuse {
                appearance.diffuse.insert(id, diffuse);
            }
        }
        for (key, program) in self.recipes {
            appearance.recipes.entry(key).or_insert(program);
        }
        (fences, issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::lot::WallSpec;

    fn key(type_id: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            group: 0,
            instance,
        }
    }

    /// Preset 1 is a plain fence, preset 2 a half wall with its rail on top.
    fn preset(key: Tgi) -> Result<Preset> {
        let model = |kind| Some(self::key(types::MODL, key.instance * 10 + kind));
        anyhow::ensure!(key.instance < 3, "unreadable");
        Ok(Preset {
            straight: model(1),
            diagonal: model(2),
            post: model(3),
            half_wall: key.instance == 2,
            lift: if key.instance == 2 { ON_WALL } else { 0. },
            issues: Vec::new(),
        })
    }

    #[test]
    fn damaged_posts_leave_the_segments_in_place() {
        let owner = key(types::LDES, 1);
        let program = |_: [u16; 3]| None;
        let keys = BTreeMap::from([(4, key(build::FENCE, 1))]);
        // One post of version two at (1, 1), the only point of a grid of one cell.
        let mut posts = [2_u32, 1, 0].map(u32::to_le_bytes).concat();
        posts.extend([1_f32; 2].map(f32::to_le_bytes).concat());
        posts.extend(4_u16.to_le_bytes());
        for (damaged, expected) in [
            (fence_posts::TYPE, 0),
            (fence_posts::PALETTE_TYPE, 1),
            (types::LOT_GRID, 0),
        ] {
            let mut set = Set::default();
            let stored = |key: Tgi| -> Result<_> {
                Ok(Some(match key.type_id {
                    kind if kind == damaged => vec![9; 4],
                    fence_posts::TYPE => posts.clone(),
                    fence_posts::PALETTE_TYPE => [1_u32, 0].map(u32::to_le_bytes).concat(),
                    _ => {
                        let mut grid = [1_u32, 2, 2, 1].map(u32::to_le_bytes).concat();
                        grid.extend([0_f32; 4].map(f32::to_le_bytes).concat());
                        grid
                    }
                }))
            };
            if let Err(error) = set.read_posts(stored, (owner, 0), &keys, program) {
                set.issues.push(error.to_string());
            }
            assert_eq!(set.posts.len(), expected, "{damaged:08X}");
            assert_eq!(set.issues.len(), 1, "{damaged:08X} {:?}", set.issues);
        }
    }

    #[test]
    fn fences_beside_a_platform_stand_on_its_top() {
        let mut spec = crate::lot_data::demo::courtyard();
        spec.objects.clear();
        let level = spec.levels[0].id;
        let floor = spec.levels[0].elevation;
        let plain = spec.walls[0].clone();
        spec.walls.clear();
        let mut heights = BTreeMap::new();
        // A platform in tile (2, 2), a deck in (4, 2), and half a platform in (6, 2).
        for (id, from, to) in [
            (1, [2, 2], [3, 2]),
            (2, [2, 3], [2, 2]),
            (3, [3, 3], [2, 3]),
            (4, [2, 2], [3, 3]),
            (5, [1, 2], [2, 2]),
            (6, [4, 2], [5, 2]),
            (7, [6, 2], [7, 2]),
            (8, [6, 3], [7, 3]),
        ] {
            spec.walls.push(oh_world::lot::WallSpec {
                id,
                level,
                from,
                to,
                ..plain.clone()
            });
            let height = WallHeights {
                bottom: [floor; 2],
                top: [floor + 3.; 2],
                half_wall: Some(key(build::FENCE, 1)),
            };
            heights.insert(id, height);
        }
        let post = |x: f32, z: f32| PlacedPost {
            level,
            point: Vec2::new(x, z),
            elevation: floor,
            preset: key(build::FENCE, 1),
            diffuse: None,
        };
        let set = Set {
            posts: vec![post(3., 3.), post(4., 4.), post(6., 2.), post(6., 3.)],
            foundations: BTreeMap::from([
                ((level, [2, 2]), [5; 4]),
                ((level, [4, 2]), [9; 4]),
                ((level, [6, 2]), [5, 5, -1, -1]),
                ((level + 1, [1, 2]), [5; 4]),
            ]),
            ..Default::default()
        };
        let mut appearance = ObjectAppearance::default();
        let platforms = BTreeSet::from([5]);
        let (_, issues) = set.build(&mut spec, &mut heights, &mut appearance, &platforms, preset);
        assert!(issues.is_empty(), "{issues:?}");
        let raised: Vec<_> = (spec.objects.iter())
            .map(|object| object.position[1] == PLATFORM_TOP)
            .collect();
        let sections = [true, true, true, true, false, false, true, false];
        assert_eq!(raised[..8], sections);
        assert_eq!(raised[8..], [true, false, true, false]);
    }

    #[test]
    fn a_fence_stands_on_its_edges_and_only_a_half_wall_stays_a_wall() {
        let mut spec = crate::lot_data::demo::courtyard();
        spec.objects.clear();
        spec.walls.truncate(1);
        let floor = spec.levels[0].elevation;
        let plain = spec.walls[0].clone();
        let mut heights = BTreeMap::new();
        for (id, from, to, instance) in [
            (10, [1, 1], [2, 1], 0),
            (11, [1, 1], [1, 2], 1),
            (12, [3, 2], [2, 3], 1),
            (13, [2, 1], [1, 1], 2),
            (14, [2, 2], [3, 2], 3),
        ] {
            spec.walls.push(WallSpec {
                id,
                level: spec.levels[0].id,
                from,
                to,
                ..plain.clone()
            });
            heights.insert(
                id,
                WallHeights {
                    bottom: [floor + 0.5; 2],
                    top: [floor + 3.; 2],
                    half_wall: (instance != 0).then(|| key(build::FENCE, instance)),
                },
            );
        }
        let program = key(types::TXTC, 7);
        let set = Set {
            segments: BTreeMap::from([(11, program)]),
            posts: vec![PlacedPost {
                level: spec.levels[0].id,
                point: Vec2::new(4., 5.),
                elevation: floor + 0.25,
                preset: key(build::FENCE, 1),
                diffuse: Some(program),
            }],
            ..Default::default()
        };
        let mut appearance = ObjectAppearance::default();
        let (fences, issues) = set.build(
            &mut spec,
            &mut heights,
            &mut appearance,
            &BTreeSet::new(),
            preset,
        );
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains("0000000000000003"), "{issues:?}");
        let walls: Vec<_> = spec.walls.iter().map(|wall| wall.id).collect();
        // The unreadable preset may be a half wall, so its edge keeps one.
        assert_eq!(walls, [plain.id, 10, 13, 14]);
        assert!(heights.keys().eq(&[10, 13, 14]));

        let ends: Vec<_> = spec
            .objects
            .iter()
            .map(|object| {
                let along = glam::Quat::from_rotation_y(object.yaw) * glam::Vec3::X;
                let [x, y, z] = object.position;
                let round = |value: f32| (value * 100.).round() as i32;
                (
                    object.model.0.instance,
                    [x, y, z].map(round),
                    [along.x, along.z].map(round),
                )
            })
            .collect();
        let cell = (spec.cell_size * 100.).round() as i32;
        assert_eq!(
            ends,
            [
                (11, [cell, 50, cell], [0, 100]),
                (12, [3 * cell, 50, 2 * cell], [-71, 71]),
                (21, [2 * cell, 150, cell], [-100, 0]),
                (13, [4 * cell, 25, 5 * cell], [100, 0]),
            ]
        );
        let ids: Vec<_> = spec.objects.iter().map(|object| object.id).collect();
        let sections: Vec<_> = fences.sections.iter().map(|s| (s.id, s.ends)).collect();
        assert_eq!(
            sections,
            [(ids[0], [[1, 1], [1, 2]]), (ids[1], [[3, 2], [2, 3]])]
        );
        assert_eq!(fences.posts, [(spec.levels[0].id, [4, 5], ids[3])]);
        assert_eq!(fences.low_walls, [13, 14].into());
        assert_eq!(fences.low_parts, [ids[2]].into());
        assert_eq!(
            appearance.diffuse,
            BTreeMap::from([(ids[0], program), (ids[3], program)])
        );
    }
}
