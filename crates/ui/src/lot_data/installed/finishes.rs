use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    character_materials::{EmbeddedRecipe, Recipe, Step},
    lot, types,
};
use oh_world::lot::{FloorSpec, GridRect, LotSpec};

use super::{resource, stairs::Stairs};

const FLOOR_PATTERNS: (u32, u32) = (types::LOT_GRID, 0x0093_deb7);
const FLOOR_FLAGS: (u32, u32) = (types::LOT_GRID, 0x0093_d6a5);
const FLOOR_PALETTE: (u32, u32) = (0x0553_ead4, 0x0093_d9d1);
const WALL_ATTRIBUTES: (u32, u32) = (types::LOT_WALL_ATTRIBUTES, 0x004b_faab);
const WALL_SPECULAR_ATTRIBUTES: (u32, u32) = (types::LOT_WALL_ATTRIBUTES, 0x0082_079a);
const WALL_PRESET_ATTRIBUTES: (u32, u32) = (types::LOT_WALL_ATTRIBUTES, 0x00dd_33e4);
const WALL_FIRST_PROGRAM: (u32, u32) = (0xf12e_5e12, 0x004b_e299);
const WALL_SECOND_PROGRAM: (u32, u32) = (0xf12e_5e12, 0x0082_07aa);
const WALL_PRESETS: (u32, u32) = (0xf12e_5e12, 0x00dd_3460);
const PRESET: u32 = 0x044a_e110;

fn key(lot: Tgi, (type_id, group): (u32, u32)) -> Tgi {
    Tgi {
        type_id,
        group,
        ..lot
    }
}

pub(super) fn floor_pattern_data(package: &Package, lot: Tgi) -> Result<Cow<'_, [u8]>> {
    resource(package, key(lot, FLOOR_PATTERNS))
}

pub(super) fn floor_finish_palette(
    package: &Package,
    lot: Tgi,
) -> Result<BTreeMap<u16, lot::FinishPaletteEntry<4>>> {
    let bytes = resource(package, key(lot, FLOOR_PALETTE))?;
    Ok(lot::parse_floor_finish_palette(&bytes)?)
}

/// Floor geometry with per-cell heights or individual sectors.
#[derive(Default)]
pub(in crate::lot_data) struct GroundFloorGeometry {
    pub omitted: usize,
    pub elevations: BTreeMap<u32, [f32; 4]>,
    pub centers: BTreeMap<u32, f32>,
    /// Covered triangles in source order: north, east, south, west.
    pub mixed: BTreeMap<u32, [bool; 4]>,
}

/// Adds ground cells covered by verified floor geometry.
pub(super) fn add_ground_floors(
    package: &Package,
    lot: Tgi,
    heights: &lot::HeightGrid<'_>,
    level: u32,
    spec: &mut LotSpec,
) -> Result<GroundFloorGeometry> {
    let pattern_data = floor_pattern_data(package, lot)?;
    let patterns = lot::parse_floor_patterns(&pattern_data)?;
    let flag_data = resource(package, key(lot, FLOOR_FLAGS))?;
    let flags = lot::parse_floor_flags(&flag_data)?;
    let palette = floor_finish_palette(package, lot)?;
    ensure!(
        patterns.size == heights.size
            && flags.size == spec.size
            && patterns.levels == heights.levels
            && flags.levels == heights.levels,
        "ground floor grids disagree with lot dimensions"
    );
    let elevation = spec
        .levels
        .iter()
        .find(|item| item.id == level)
        .context("missing ground floor level")?
        .elevation;
    let mut geometry = GroundFloorGeometry::default();
    for z in 0..spec.size[1] {
        for x in 0..spec.size[0] {
            let pieces = patterns
                .sample(level, x, z)
                .context("missing floor pattern cell")?;
            if pieces == [0; 4] {
                continue;
            }
            let corners = [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]];
            let [Some(nw), Some(sw), Some(se), Some(ne)] =
                corners.map(|[x, z]| heights.sample(level, x, z))
            else {
                geometry.omitted += 1;
                continue;
            };
            let mixed = pieces != [pieces[0]; 4];
            let nw_se = f64::from(nw) + f64::from(se);
            let sw_ne = f64::from(sw) + f64::from(ne);
            let planar = nw_se == sw_ne;
            if pieces
                .iter()
                .any(|id| *id != 0 && !palette.contains_key(id))
                || flags.sample(level, x, z) != Some(u8::MAX)
                || (!mixed && !planar)
            {
                geometry.omitted += 1;
                continue;
            }
            let id = u32::try_from(spec.floors.len())?;
            let corners = [nw, sw, se, ne];
            if corners != [elevation; 4] {
                geometry.elevations.insert(id, corners);
            }
            if mixed {
                geometry.mixed.insert(id, pieces.map(|index| index != 0));
                // The installed floor renderer joins the sectors on the higher diagonal.
                if !planar {
                    geometry.centers.insert(id, (nw_se.max(sw_ne) * 0.5) as f32);
                }
            }
            spec.floors.push(FloorSpec {
                id,
                level,
                bounds: GridRect {
                    min: [x, z],
                    max: [x + 1, z + 1],
                },
                material: 0,
            });
        }
    }
    Ok(geometry)
}

#[derive(Default)]
pub(in crate::lot_data) struct Bindings {
    pub stilts: super::stilts::Set,
    pub fences: super::fences::Set,
    pub wall_sides: usize,
    pub floor_cells: usize,
    pub recipes: BTreeMap<u16, (Tgi, Recipe)>,
    pub walls: BTreeMap<u32, [Option<u16>; 2]>,
    pub floors: BTreeMap<u32, u16>,
    pub floor_faces: BTreeMap<u32, [Option<u16>; 4]>,
    pub ceilings: BTreeMap<u32, [Option<u16>; 4]>,
}

/// Resolves the visible building surfaces to their stored diffuse programs.
///
pub(super) fn inspect(
    package: &Package,
    lot: Tgi,
    spec: &LotSpec,
    ground_level: u32,
    stairs: &mut Stairs,
) -> Result<Bindings> {
    let keys_data = resource(package, lot::companion_key(lot, types::LOT_KEYS))?;
    let keys = lot::parse_key_table(&keys_data)?;
    let compositor_data = resource(
        package,
        lot::companion_key(lot, types::WALL_FLOOR_COMPOSITOR),
    )?;
    let compositor = lot::parse_compositor(&compositor_data)?;
    let rules = lot::parse_compositor_rules(&compositor_data, &keys)?;
    let programs = compositor
        .entries
        .iter()
        .filter(|entry| {
            !entry.rules.is_empty() && entry.rules.iter().all(|id| rules.contains_key(id))
        })
        .map(|entry| (entry.external_ordinal, entry))
        .collect::<BTreeMap<_, _>>();
    let presets: BTreeSet<_> = lot::parse_compositor_presets(&compositor_data)?
        .into_iter()
        .filter(|preset| {
            (!preset.material.is_empty() || (preset.version, preset.flags) == (2, 2))
                && preset
                    .references
                    .iter()
                    .all(|id| keys.keys.contains_key(id))
        })
        .map(|preset| preset.external_ordinal)
        .collect();
    let is_program = |ordinal| {
        programs.contains_key(&ordinal)
            && keys
                .keys
                .get(&ordinal)
                .is_some_and(|key| key.type_id == types::TXTC)
    };
    let is_preset = |ordinal| {
        presets.contains(&ordinal)
            && keys
                .keys
                .get(&ordinal)
                .is_some_and(|key| key.type_id == PRESET)
    };

    let wall_palettes =
        [WALL_FIRST_PROGRAM, WALL_SECOND_PROGRAM, WALL_PRESETS].map(|group| -> Result<_> {
            let bytes = resource(package, key(lot, group))?;
            Ok(lot::parse_wall_finish_palette(&bytes)?)
        });
    let [first, second, wall_presets] = wall_palettes;
    let (first, second, wall_presets) = (first?, second?, wall_presets?);
    let read_attributes = |group| -> Result<_> {
        Ok(lot::parse_wall_edge_attributes(&resource(
            package,
            key(lot, group),
        )?)?)
    };
    let wall_attributes = read_attributes(WALL_ATTRIBUTES)?;
    let specular_attributes = read_attributes(WALL_SPECULAR_ATTRIBUTES)?;
    let preset_attributes = read_attributes(WALL_PRESET_ATTRIBUTES)?;
    let specular =
        |ordinal| is_program(ordinal) || keys.keys.get(&ordinal).is_some_and(|k| k.type_id == 0);
    let wall_program = |id, side: usize| {
        let first = first.get(&wall_attributes.get(&id)?.sides[side])?;
        let second = second.get(&specular_attributes.get(&id)?.sides[side])?;
        let preset = wall_presets.get(&preset_attributes.get(&id)?.sides[side])?;
        let ordinal = first.key_ordinals[0];
        (is_program(ordinal)
            && specular(second.key_ordinals[0])
            && is_preset(preset.key_ordinals[0]))
        .then_some(ordinal)
    };
    let mut walls: BTreeMap<_, _> = spec
        .walls
        .iter()
        .map(|wall| wall.id)
        .map(|id| (id, [wall_program(id, 0), wall_program(id, 1)]))
        .collect();

    let optional = |kind, group| -> Result<_> {
        let target = key(lot, (kind, group));
        package
            .entries()
            .iter()
            .find(|entry| entry.tgi == target && entry.has_stream())
            .map(|entry| package.read(entry).map_err(Into::into))
            .transpose()
    };
    let style_program = |[_, first, second, preset]: [u16; 4]| {
        (is_program(first) && specular(second) && is_preset(preset)).then_some(first)
    };
    // A fence edge has a finish of its own beside the sides of its low wall.
    let mut segments = BTreeMap::new();
    for (binding, table, mask) in [
        (0x003b_166c, 0x003b_1255, 0),
        (0x000d_22a0, 0x000d_2507, super::PLATFORM_WALL_ID),
    ] {
        let (Some(edges), Some(palette)) = (
            optional(0x0a0c_e7a9, binding)?,
            optional(0x0553_ead4, table)?,
        ) else {
            continue;
        };
        let palette = lot::parse_floor_finish_palette(&palette)?;
        for (edge, index) in lot::parse_edge_finishes(&edges)? {
            if let Some(program) = palette
                .get(&index)
                .and_then(|entry| style_program(entry.key_ordinals))
            {
                if mask == 0 {
                    segments.insert(edge, program);
                } else {
                    walls.insert(mask | edge, [Some(program); 2]);
                }
            }
        }
    }
    let floor_palette = floor_finish_palette(package, lot)?;
    let pattern_data = floor_pattern_data(package, lot)?;
    let patterns = lot::parse_floor_patterns(&pattern_data)?;
    let floor_program = |id| style_program(floor_palette.get(&id)?.key_ordinals);
    let underside = optional(types::LOT_GRID, 0x0081_53da)?;
    let underside = underside
        .as_deref()
        .map(lot::parse_floor_patterns)
        .transpose()?;
    let mut ceilings = BTreeMap::new();
    let mut floors = BTreeMap::new();
    let mut floor_faces = BTreeMap::new();
    for floor in &spec.floors {
        let [x, z] = floor.bounds.min;
        if let Some(ids) = underside
            .as_ref()
            .and_then(|grid| grid.sample(floor.level, x, z))
        {
            let faces = ids.map(floor_program);
            if faces.iter().any(Option::is_some) {
                ceilings.insert(floor.id, faces);
            }
        }
        let Some(ids) = patterns.sample(floor.level, x, z) else {
            continue;
        };
        if ids == [ids[0]; 4] {
            if let Some(ordinal) = floor_program(ids[0]) {
                floors.insert(floor.id, ordinal);
            }
        } else {
            floor_faces.insert(floor.id, ids.map(floor_program));
        }
    }

    let fabrics: BTreeMap<_, _> = programs
        .iter()
        .filter_map(|(ordinal, &entry)| {
            let key = keys.keys.get(ordinal)?;
            (key.type_id == types::TXTF).then_some((*key, entry))
        })
        .collect();
    let recipe_for = |id: u16| {
        let entry = *programs.get(&id)?;
        let mut recipe = read_program(entry, &rules);
        let references = fabric_references(&recipe).collect::<Option<BTreeSet<_>>>()?;
        for fabric_key in references {
            let entry = fabrics.get(&fabric_key)?;
            let fabric = read_program(entry, &rules);
            if fabric_references(&fabric).next().is_some() {
                return None;
            }
            recipe.embedded.push(EmbeddedRecipe {
                key: Some(fabric_key),
                recipe: fabric,
            });
        }
        Some((keys.keys[&id], recipe))
    };
    stairs.bind(&keys.keys, |id| {
        is_program(id).then(|| recipe_for(id)).flatten()
    });
    let recipes: BTreeMap<_, _> = walls
        .values()
        .flat_map(|sides| sides.iter().flatten())
        .chain(floors.values())
        .chain(floor_faces.values().flatten().flatten())
        .chain(ceilings.values().flatten().flatten())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| Some((id, recipe_for(id)?)))
        .collect();
    walls.retain(|_, sides| {
        for side in sides.iter_mut() {
            *side = side.filter(|id| recipes.contains_key(id));
        }
        sides.iter().any(Option::is_some)
    });
    floors.retain(|_, id| recipes.contains_key(id));
    floor_faces.retain(|_, faces| {
        for face in faces.iter_mut() {
            *face = face.filter(|id| recipes.contains_key(id));
        }
        faces.iter().any(Option::is_some)
    });
    let fence_program = |[first, second, preset]: [u16; 3]| {
        (is_program(first) && specular(second) && is_preset(preset))
            .then(|| recipe_for(first))
            .flatten()
    };
    Ok(Bindings {
        stilts: super::stilts::read(package, lot, &keys.keys, recipe_for)?,
        fences: super::fences::read(
            package,
            (lot, ground_level),
            &keys.keys,
            segments
                .into_iter()
                .filter_map(|(edge, program)| Some((edge, recipe_for(program)?))),
            fence_program,
        )?,
        wall_sides: walls.values().flatten().flatten().count(),
        floor_cells: floors.len() + floor_faces.len(),
        recipes,
        walls,
        floors,
        floor_faces,
        ceilings,
    })
}

fn read_program(entry: &lot::CompositorEntry, rules: &BTreeMap<u32, Step>) -> Recipe {
    Recipe {
        version: 8,
        pattern_size: entry.pattern_size,
        part_type: entry.part_type,
        steps: entry.rules.iter().map(|id| rules[id].clone()).collect(),
        embedded: Vec::new(),
    }
}

fn fabric_references(recipe: &Recipe) -> impl Iterator<Item = Option<Tgi>> + '_ {
    recipe
        .steps
        .iter()
        .filter(|step| step.id == Some(0x0342_10a5))
        .map(|step| {
            step.references
                .iter()
                .find(|reference| reference.property == 0xdcff_6d7b)?
                .key
        })
}
