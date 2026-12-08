use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    character_materials::{EmbeddedRecipe, Recipe, Step},
    lot, types,
};
use oh_world::lot::{FloorSpec, GridRect, LotSpec};

use super::resource;

const FLOOR_PATTERNS: (u32, u32) = (types::LOT_GRID, 0x0093_deb7);
const FLOOR_FLAGS: (u32, u32) = (types::LOT_GRID, 0x0093_d6a5);
const FLOOR_PALETTE: (u32, u32) = (0x0553_ead4, 0x0093_d9d1);
const WALL_ATTRIBUTES: (u32, u32) = (types::LOT_WALL_ATTRIBUTES, 0x004b_faab);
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

/// Adds whole cells on the ground plane where the pattern grid records a finish.
pub(super) fn add_ground_floors(
    package: &Package,
    lot: Tgi,
    heights: &lot::HeightGrid<'_>,
    spec: &mut LotSpec,
) -> Result<usize> {
    let pattern_data = resource(package, key(lot, FLOOR_PATTERNS))?;
    let patterns = lot::parse_floor_patterns(&pattern_data)?;
    let flag_data = resource(package, key(lot, FLOOR_FLAGS))?;
    let flags = lot::parse_floor_flags(&flag_data)?;
    let palette_data = resource(package, key(lot, FLOOR_PALETTE))?;
    let palette = lot::parse_floor_finish_palette(&palette_data)?;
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
        .find(|level| level.id == 0)
        .context("missing ground floor level")?
        .elevation;
    let mut omitted = 0;
    for z in 0..spec.size[1] {
        for x in 0..spec.size[0] {
            let pieces = patterns
                .sample(0, x, z)
                .context("missing floor pattern cell")?;
            if pieces == [0; 4] {
                continue;
            }
            let corners = [[x, z], [x + 1, z], [x, z + 1], [x + 1, z + 1]];
            if pieces != [pieces[0]; 4]
                || !palette.contains_key(&pieces[0])
                || flags.sample(0, x, z) != Some(u8::MAX)
                || corners
                    .into_iter()
                    .any(|[x, z]| heights.sample(0, x, z) != Some(elevation))
            {
                omitted += 1;
                continue;
            }
            spec.floors.push(FloorSpec {
                id: u32::try_from(spec.floors.len())?,
                level: 0,
                bounds: GridRect {
                    min: [x, z],
                    max: [x + 1, z + 1],
                },
                material: 0,
            });
        }
    }
    Ok(omitted)
}

#[derive(Default)]
pub(in crate::lot_data) struct Bindings {
    pub wall_sides: usize,
    pub floor_cells: usize,
    pub recipes: BTreeMap<u16, (Tgi, Recipe)>,
    pub walls: BTreeMap<u32, [Option<u16>; 2]>,
    pub floors: BTreeMap<u32, u16>,
}

/// Resolves the visible building surfaces to their stored diffuse programs.
pub(super) fn inspect(package: &Package, lot: Tgi, spec: &LotSpec) -> Result<Bindings> {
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
            !preset.material.is_empty()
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
    let wall_attributes =
        lot::parse_wall_edge_attributes(&resource(package, key(lot, WALL_ATTRIBUTES))?)?;
    let wall_program = |id| {
        let (first, second, preset) = (first.get(&id)?, second.get(&id)?, wall_presets.get(&id)?);
        let ordinal = first.key_ordinals[0];
        (first.use_count == second.use_count
            && first.use_count == preset.use_count
            && is_program(ordinal)
            && is_program(second.key_ordinals[0])
            && is_preset(preset.key_ordinals[0]))
        .then_some(ordinal)
    };
    let mut walls: BTreeMap<_, _> = spec
        .walls
        .iter()
        .filter_map(|wall| {
            let attributes = wall_attributes.get(&wall.id)?;
            Some((wall.id, attributes.sides.map(wall_program)))
        })
        .collect();

    let floor_palette =
        lot::parse_floor_finish_palette(&resource(package, key(lot, FLOOR_PALETTE))?)?;
    let pattern_data = resource(package, key(lot, FLOOR_PATTERNS))?;
    let patterns = lot::parse_floor_patterns(&pattern_data)?;
    let mut floors: BTreeMap<_, _> = spec
        .floors
        .iter()
        .filter_map(|floor| {
            let [x, z] = floor.bounds.min;
            let ids = patterns.sample(floor.level, x, z)?;
            if ids != [ids[0]; 4] {
                return None;
            }
            let [_, first, second, preset] = floor_palette.get(&ids[0])?.key_ordinals;
            (is_program(first) && is_program(second) && is_preset(preset))
                .then_some((floor.id, first))
        })
        .collect();

    let fabrics: BTreeMap<_, _> = programs
        .iter()
        .filter_map(|(ordinal, &entry)| {
            let key = keys.keys.get(ordinal)?;
            (key.type_id == types::TXTF).then_some((*key, entry))
        })
        .collect();
    let recipes: BTreeMap<_, _> = walls
        .values()
        .flat_map(|sides| sides.iter().flatten())
        .chain(floors.values())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| {
            let entry = programs[&id];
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
            Some((id, (keys.keys[&id], recipe)))
        })
        .collect();
    walls.retain(|_, sides| {
        for side in sides.iter_mut() {
            *side = side.filter(|id| recipes.contains_key(id));
        }
        sides.iter().any(Option::is_some)
    });
    floors.retain(|_, id| recipes.contains_key(id));
    Ok(Bindings {
        wall_sides: walls.values().flatten().flatten().count(),
        floor_cells: floors.len(),
        recipes,
        walls,
        floors,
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
