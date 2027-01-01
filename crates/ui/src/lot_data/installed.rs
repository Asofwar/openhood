use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use glam::{Mat3, Quat, Vec3, Vec4};
use oh_dbpf::{Package, Tgi};
use oh_formats::{catalog_wall, character_materials::Recipe, lot, objd, types, world_water};
use oh_world::lot::{
    AssetKey, FloorSpec, GridRect, LevelSpec, LotSpec, MaterialSpec, ObjectSpec, TerrainLayer,
    TerrainSpec, WallSpec,
};
use oh_world::lot_detail::Status;

use super::structures::{WallHeights, HALF_WALL_HEIGHT};

mod attachments;
pub(super) mod daylight;
pub(super) mod fences;
pub(super) mod finishes;
pub(super) mod land_rim;
pub(super) mod lot_context;
pub(super) mod lot_paint;
pub(super) mod openings;
pub(super) mod paint_mip;
pub(super) mod roads;
mod roof_grid;
pub(super) mod roofs;
pub(super) mod room_lights;
pub use room_lights::{custom_head_lights, pie_menu_lights, portrait_lights, LiveLight};
pub(super) use wall_lighting::classes as wall_classes;
pub(super) mod lot_pools;
mod lot_water;
mod rooms;
pub(super) mod sea_material;
pub(super) mod sea_mesh;
pub(super) mod sky_material;
mod stairs;
mod stilts;
pub(super) mod terrain_lod;
pub(crate) mod vegetation;
mod wall_lighting;
mod water_settings;
pub mod world_ground;
pub(super) mod world_mesh;

pub(super) fn clear_noon_direction(world: &Path, heading: f32) -> Result<[f32; 3]> {
    let (root, _) = clear_noon_world(world)?;
    daylight::clear_noon(&root, heading)
}

/// The directory of the installed game, for its loose files.
pub(super) fn game_root() -> Result<PathBuf> {
    std::env::var_os("OPENHOOD_GAME_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .context("set OPENHOOD_GAME_DIR for the light and water settings of the installed game")
}

/// The worlds of the installed game and its packs.
#[cfg(test)]
fn installed_worlds() -> Result<(PathBuf, Vec<oh_vfs::Source>, Vec<PathBuf>)> {
    let root = game_root()?;
    let sources = oh_vfs::GameInstall::discover(&root)?.sources().to_vec();
    let worlds = (sources.iter().map(|source| source.path().to_path_buf()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "world")
        })
        .collect();
    Ok((root, sources, worlds))
}

pub(super) fn clear_noon_world(world: &Path) -> Result<(PathBuf, Package)> {
    let root = game_root()?;
    let expected = root.join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let expected = expected
        .canonicalize()
        .with_context(|| format!("resolve {}", expected.display()))?;
    let world = world
        .canonicalize()
        .with_context(|| format!("resolve {}", world.display()))?;
    ensure!(
        world == expected,
        "clear-noon lighting is verified for the installed Sunset Valley world"
    );
    let package = Package::open(&world).with_context(|| format!("open {}", world.display()))?;
    ensure!(
        !package
            .entries()
            .iter()
            .any(|entry| entry.tgi.type_id == 0x1f88_6ead),
        "installed world embeds INI overrides for the base environment"
    );
    Ok((root, package))
}

pub(super) fn sea_level(package: &Package) -> Result<f32> {
    let key = Tgi {
        type_id: world_water::TYPE_ID,
        group: 0,
        instance: 1,
    };
    let water = world_water::parse(&resource(package, key)?)?;
    ensure!(
        matches!(water.version, 3 | 4),
        "unsupported sea level resource version"
    );
    ensure!(water.sea_level.is_finite(), "nonfinite sea level");
    Ok(water.sea_level)
}

/// Parts of a residential lot that can be loaded without running game code.
pub struct InstalledLot {
    pub spec: LotSpec,
    pub issues: Vec<String>,
    pub(super) catalog: CatalogParts,
}

pub(super) struct CatalogParts {
    pub lowest_level: i32,
    pub terrain_openings: Vec<bool>,
    /// Level the lot was shown at when saved, as stored. The lot renderer
    /// starts at this level.
    pub display_level: i32,
    pub instance: u64,
    pub heading: f32,
    pub houseboat: bool,
    pub origin: [f32; 3],
    pub rooms: Option<rooms::RoomMembership>,
    pub roof: Option<roofs::RoofResources>,
    pub attachments: attachments::Resources,
    pub upper_edges: Vec<roofs::UpperEdge>,
    /// Catalog product of each edge of the main wall graph.
    pub wall_products: BTreeMap<u32, Tgi>,
    pub wall_heights: BTreeMap<u32, WallHeights>,
    pub wall_geometry: Status,
    pub world_ground: Option<world_ground::WorldGround>,
    /// The pond of the lot, laid out like the sea surface.
    pub water: Option<oh_render::preview::PreparedMesh>,
    pub pools: lot_pools::Pools,
    pub object_appearance: ObjectAppearance,
    pub stairs: stairs::Stairs,
    pub finishes: finishes::Bindings,
    pub ground_floors: finishes::GroundFloorGeometry,
    /// The color of the wall tops, when the world sets its own.
    pub wall_top: Option<[u8; 4]>,
    /// The world a saved neighborhood overrides, for resources the save leaves out.
    pub base_world: Option<PathBuf>,
}

/// Reads a residential lot directly from its world package.
pub fn read_lot(world: &Path, key: Tgi) -> Result<InstalledLot> {
    read_lot_with_ground_context(world, key, None)
}

/// The stored planes start at the lowest signed floor, including basements.
fn ground_layer(heights: &lot::HeightGrid<'_>, [lowest, highest]: [i32; 2]) -> Result<u32> {
    let layer = lowest.unsigned_abs();
    ensure!(
        (lowest..=highest).contains(&0) && layer < heights.levels,
        "lot has no level-zero elevation grid"
    );
    Ok(layer)
}

fn ground_vertices(heights: &lot::HeightGrid<'_>, range: [i32; 2]) -> Result<(u32, Vec<f32>)> {
    let layer = ground_layer(heights, range)?;
    let [width, depth] = heights.size;
    let vertices = (0..depth)
        .flat_map(|z| (0..width).map(move |x| (x, z)))
        .map(|(x, z)| {
            heights
                .sample(layer, x, z)
                .context("missing lot ground sample")
        })
        .collect::<Result<_>>()?;
    Ok((layer, vertices))
}

/// A lower storey alone does not cut the surface. An opening spans the
/// entire cell only if no sector of the ground plane is present.
fn ground_openings(flags: &lot::FloorFlags<'_>, layer: u32) -> Result<Vec<bool>> {
    let [width, depth] = flags.size;
    (0..depth)
        .flat_map(|z| (0..width).map(move |x| (x, z)))
        .map(|(x, z)| {
            Ok(flags
                .sample(layer, x, z)
                .context("missing lot ground cell")?
                & 15
                == 0)
        })
        .collect()
}

pub(super) fn read_lot_with_ground_context(
    world: &Path,
    key: Tgi,
    base_world: Option<&Path>,
) -> Result<InstalledLot> {
    read_lot_edit(world, key, base_world, Vec::new())
}

pub(super) fn read_lot_edit(
    world: &Path,
    key: Tgi,
    base_world: Option<&Path>,
    edits: Vec<(Tgi, Option<Vec<u8>>)>,
) -> Result<InstalledLot> {
    ensure!(key.type_id == types::LDES, "expected an LDES key");
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let package = if edits.is_empty() {
        package
    } else {
        ensure!(
            edits
                .iter()
                .all(|(asset, _)| asset.instance == key.instance),
            "mixed lot snapshot"
        );
        package.with_overlay(edits)?
    };
    let descriptor = resource(&package, key)?;
    let descriptor = lot::parse_description(&descriptor)?;
    let size = descriptor.dimensions;
    let height_key = Tgi {
        type_id: types::LOT_GRID,
        group: 0x0093_d6d4,
        instance: key.instance,
    };
    let heights = resource(&package, height_key)?;
    let heights = lot::parse_height_grid(&heights)?;
    ensure!(
        heights.size.map(|side| side - 1) == size,
        "height grid {height_key} disagrees with lot dimensions {size:?}"
    );
    let (ground_id, ground) = ground_vertices(&heights, descriptor.level_range)?;
    let mut issues = Vec::new();
    let mut spec = LotSpec {
        version: 1,
        size,
        cell_size: 1.,
        terrain: TerrainSpec {
            heights: ground,
            material: 0,
            layers: Vec::new(),
        },
        materials: vec![MaterialSpec {
            id: 0,
            color: [128, 128, 128, 255],
            texture: None,
        }],
        levels: vec![LevelSpec {
            id: ground_id,
            elevation: 0.,
        }],
        rooms: Vec::new(),
        walls: Vec::new(),
        floors: Vec::new(),
        roofs: Vec::new(),
        objects: Vec::new(),
    };
    spec.validate()?;
    if let Err(error) = read_terrain_paint(&package, key, &mut spec) {
        issues.push(format!("Lot terrain paint: {error:#}"));
    }
    let world_ground =
        match world_ground::read_with_base(&package, &descriptor, world, key, base_world) {
            Ok(ground) => Some(ground),
            Err(error) => {
                issues.push(format!("World ground material: {error:#}"));
                None
            }
        };
    let water =
        lot_water::load(&package, &descriptor, &heights, key.instance).unwrap_or_else(|error| {
            issues.push(format!("Lot water: {error:#}"));
            None
        });
    let pools =
        lot_pools::read(&package, &descriptor, &heights, key.instance).unwrap_or_else(|error| {
            issues.push(format!("Pool water: {error:#}"));
            Default::default()
        });
    let mut other_floors = finishes::GroundFloorGeometry::default();
    let terrain_openings = match read_other_floors(
        &package,
        key,
        &heights,
        ground_id,
        &mut spec,
        &mut other_floors,
    ) {
        Ok((skipped, openings)) => {
            if skipped > 0 {
                issues.push(format!(
                    "Skipped {skipped} floor cells with an unknown covering"
                ));
            }
            openings
        }
        Err(error) => {
            issues.push(format!("World lot floor flags: {error:#}"));
            Vec::new()
        }
    };
    let mut upper_edges = Vec::new();
    let mut wall_labels = BTreeMap::new();
    let mut wall_products = BTreeMap::new();
    let mut wall_heights = BTreeMap::new();
    let wall_geometry = match read_walls(
        &package,
        (key, descriptor.level_range[0]),
        &heights,
        &mut spec,
        &mut upper_edges,
        (&mut wall_labels, &mut wall_products),
        &mut wall_heights,
    ) {
        Ok((skipped, platform, notes)) => {
            issues.extend(notes);
            issues.extend(
                skipped
                    .iter()
                    .map(|(reason, count)| format!("Skipped {count} wall edges: {reason}")),
            );
            if platform != 0 {
                issues.push(format!(
                    "Skipped {platform} platform wall edges outside the floor grid"
                ));
            }
            Status::Complete
        }
        Err(error) => {
            issues.push(format!("World lot walls: {error:#}"));
            Status::Failed
        }
    };
    let mut ground_floors =
        match finishes::add_ground_floors(&package, key, &heights, ground_id, &mut spec) {
            Ok(geometry) => {
                if geometry.omitted > 0 {
                    issues.push(format!(
                        "Skipped {} ground floor cells without supported floor geometry",
                        geometry.omitted
                    ));
                }
                geometry
            }
            Err(error) => {
                issues.push(format!("World lot ground floors: {error:#}"));
                finishes::GroundFloorGeometry::default()
            }
        };
    ground_floors
        .elevations
        .append(&mut other_floors.elevations);
    ground_floors.centers.append(&mut other_floors.centers);
    ground_floors.mixed.append(&mut other_floors.mixed);
    let mut stairs = stairs::read(
        &package,
        key,
        &spec,
        &heights,
        descriptor.level_range[0],
        &mut issues,
    )
    .unwrap_or_else(|error| {
        issues.push(format!("World lot modular stairs: {error:#}"));
        stairs::Stairs::default()
    });
    let finishes = match finishes::inspect(&package, key, &spec, ground_id, &mut stairs) {
        Ok(bindings) => {
            issues.push(format!(
                "Lot finish programs identified for {} wall sides and {} floor cells",
                bindings.wall_sides, bindings.floor_cells
            ));
            bindings
        }
        Err(error) => {
            issues.push(format!("World lot finish bindings: {error:#}"));
            finishes::Bindings::default()
        }
    };
    let mut attachments = attachments::Resources::default();
    let mut object_recipes = ObjectAppearance::default();
    match read_objects(
        &package,
        key,
        &descriptor,
        &mut spec.objects,
        &mut attachments,
        &mut object_recipes,
        &mut issues,
    ) {
        Ok(omitted) if omitted > 0 => issues.push(format!(
            "Skipped {omitted} object placements with unsupported transforms or catalog keys"
        )),
        Ok(_) => {}
        Err(error) => issues.push(format!("World lot objects: {error:#}")),
    }
    if object_recipes.placements > 0 {
        issues.push(format!(
            "Lot appearance overrides: {} placements, {} texture recipes and {} fabric recipes; {} diffuse overrides resolved",
            object_recipes.placements,
            object_recipes.textures.len(),
            object_recipes.fabrics.len(),
            object_recipes.diffuse.len(),
        ));
    }
    bind_object_levels(
        &mut spec,
        descriptor.level_range[0],
        &object_recipes.wall_locations,
    );
    let rooms = match rooms::read(
        &package,
        key,
        &mut spec,
        &wall_labels,
        (&heights, descriptor.level_range[0]),
    ) {
        Ok(mut rooms) => {
            let frame = room_lights::world_to_lot(descriptor.origin, descriptor.heading);
            let lit = std::mem::take(&mut object_recipes.lit);
            let nodes = std::mem::take(&mut object_recipes.pose_nodes);
            rooms
                .lighting
                .set_lights(room_lights::read(&package, lit, nodes, frame));
            Some(rooms)
        }
        Err(error) => {
            issues.push(format!("World lot rooms: {error:#}"));
            None
        }
    };
    let roof = match roofs::read(
        &package,
        world,
        base_world,
        key,
        &heights,
        descriptor.level_range[0],
    ) {
        Ok(roof) => Some(roof),
        Err(error) => {
            issues.push(format!("World lot roof: {error:#}"));
            None
        }
    };
    let wall_top = world_ground::wall_top_color(&package, base_world).unwrap_or_else(|error| {
        issues.push(format!("World wall top color: {error:#}"));
        None
    });
    spec.validate()?;
    Ok(InstalledLot {
        spec,
        issues,
        catalog: CatalogParts {
            lowest_level: descriptor.level_range[0],
            terrain_openings,
            display_level: descriptor.display_level,
            instance: key.instance,
            heading: descriptor.heading,
            houseboat: descriptor.houseboat,
            origin: descriptor.origin,
            rooms,
            roof,
            attachments,
            upper_edges,
            wall_products,
            wall_heights,
            wall_geometry,
            world_ground,
            water,
            pools,
            object_appearance: object_recipes,
            stairs,
            finishes,
            ground_floors,
            wall_top,
            base_world: base_world.map(Path::to_path_buf),
        },
    })
}

#[derive(Default)]
pub(super) struct SurfaceAppearance {
    pub recipes: BTreeMap<Tgi, Recipe>,
    pub walls: BTreeMap<u32, [u32; 2]>,
    pub floors: BTreeMap<u32, super::structures::FloorDetail>,
}

pub(super) fn apply_surface_finishes(
    spec: &mut LotSpec,
    bindings: finishes::Bindings,
    ground_floors: finishes::GroundFloorGeometry,
) -> SurfaceAppearance {
    let mut appearance = SurfaceAppearance::default();
    let mut materials = BTreeMap::new();
    let used: BTreeSet<_> = bindings
        .floors
        .values()
        .copied()
        .chain(bindings.walls.values().flatten().flatten().copied())
        .chain(bindings.floor_faces.values().flatten().flatten().copied())
        .chain(bindings.ceilings.values().flatten().flatten().copied())
        .collect();
    for (ordinal, (key, recipe)) in bindings.recipes {
        if !used.contains(&ordinal) {
            continue;
        }
        let material = spec.materials.len() as u32;
        spec.materials.push(MaterialSpec {
            id: material,
            color: [128, 128, 128, 255],
            texture: Some(AssetKey(key)),
        });
        materials.insert(ordinal, material);
        appearance.recipes.insert(key, recipe);
    }
    for floor in &mut spec.floors {
        if let Some(material) = bindings
            .floors
            .get(&floor.id)
            .and_then(|id| materials.get(id))
        {
            floor.material = *material;
        }
        let elevations = ground_floors.elevations.get(&floor.id).copied();
        let sectors = ground_floors.mixed.get(&floor.id).map(|mask| {
            let ids = bindings
                .floor_faces
                .get(&floor.id)
                .copied()
                .unwrap_or([None; 4]);
            std::array::from_fn(|i| {
                mask[i].then(|| {
                    ids[i]
                        .and_then(|id| materials.get(&id).copied())
                        .unwrap_or(floor.material)
                })
            })
        });
        let sectors = sectors.or_else(|| {
            bindings.floor_faces.get(&floor.id).map(|ids| {
                ids.map(|id| {
                    Some(
                        id.and_then(|i| materials.get(&i).copied())
                            .unwrap_or(floor.material),
                    )
                })
            })
        });
        let ceiling = bindings
            .ceilings
            .get(&floor.id)
            .copied()
            .unwrap_or([None; 4])
            .map(|id| id.and_then(|i| materials.get(&i).copied()));
        if elevations.is_some() || sectors.is_some() || ceiling.iter().any(Option::is_some) {
            appearance.floors.insert(
                floor.id,
                super::structures::FloorDetail {
                    ceiling,
                    elevations,
                    sectors,
                    center_elevation: ground_floors.centers.get(&floor.id).copied(),
                },
            );
        }
    }
    // Upper-level gable edges have finishes too but no wall of their own; they fall back
    // to the default material like a wall without one.
    for (&id, sides) in &bindings.walls {
        let fallback = spec
            .walls
            .iter()
            .find(|wall| wall.id == id)
            .map_or(0, |wall| wall.material);
        appearance.walls.insert(
            id,
            sides.map(|side| {
                side.and_then(|id| materials.get(&id).copied())
                    .unwrap_or(fallback)
            }),
        );
    }
    appearance
}

/// Height of a wall on a storey without a floor plane above it. The original's
/// distance models show it: all 62 such walls of a saved lot are 3 m high,
/// whatever the height of the storeys below.
const OPEN_STOREY_HEIGHT: f32 = 3.;

fn read_walls(
    package: &Package,
    (key, lowest_level): (Tgi, i32),
    heights: &lot::HeightGrid<'_>,
    spec: &mut LotSpec,
    upper_edges: &mut Vec<roofs::UpperEdge>,
    (wall_labels, wall_products): (&mut BTreeMap<u32, [u32; 2]>, &mut BTreeMap<u32, Tgi>),
    wall_heights: &mut BTreeMap<u32, WallHeights>,
) -> Result<(BTreeMap<&'static str, usize>, usize, Vec<String>)> {
    // The wall renderer reads slots +0x64 and +0x6c of the native lot build data.
    let graph = lot::parse_walls(&resource(
        package,
        Tgi {
            type_id: types::LOT_WALL,
            group: 0x002e_7b1e,
            instance: key.instance,
        },
    )?)?;
    let side_data = lot::parse_wall_edge_attributes(&resource(
        package,
        Tgi {
            type_id: types::LOT_WALL_ATTRIBUTES,
            group: 0x002f_dacf,
            instance: key.instance,
        },
    )?)?;
    ensure!(
        graph.grid_size == heights.size,
        "wall graph does not match the elevation grid"
    );
    let platform = Tgi {
        type_id: types::LOT_WALL,
        group: PLATFORM_WALL_GROUP,
        instance: key.instance,
    };
    let platform = package
        .stream(platform)?
        .map(|bytes| lot::parse_walls(&bytes))
        .transpose()?;
    let rooms = Tgi {
        type_id: types::LOT_WALL,
        group: ROOM_WALL_GROUP,
        instance: key.instance,
    };
    let rooms = resource(package, rooms).and_then(|bytes| Ok(lot::parse_walls(&bytes)?));
    let mut notes = Vec::new();
    // Without their rooms walls are still drawn, lit from outside.
    let side_rooms = match &rooms {
        Ok(rooms) => wall_side_rooms(rooms, &graph),
        Err(error) => {
            notes.push(format!("Rooms beside the lot walls: {error:#}"));
            BTreeMap::new()
        }
    };
    let mut roomless = 0;
    let (keys, roofs) = roofs::cutting(package, key);
    let mut base_elevation = None;
    let mut skipped = BTreeMap::new();
    for edge in &graph.edges {
        let mut add = || -> std::result::Result<(), &'static str> {
            let [from, to] = edge.vertices.map(|id| &graph.vertices[&id]);
            let level = from
                .floor
                .checked_sub(lowest_level)
                .and_then(|index| u32::try_from(index).ok())
                .ok_or("below the lowest level")?;
            let next = level.checked_add(1).ok_or("above the highest level")?;
            if to.floor != from.floor {
                return Err("ends on different levels");
            }
            let Some(row) = side_data.get(&edge.id) else {
                return Err("no side attributes");
            };
            let [Some(a), Some(b)] =
                [from.position, to.position].map(|coords| grid_point(coords, spec.size))
            else {
                return Err("ends off the lot grid");
            };
            if a == b {
                return Err("no length");
            }
            let [Some(bottom_a), Some(bottom_b)] = [a, b].map(|[x, z]| heights.sample(level, x, z))
            else {
                return Err("no floor plane");
            };
            let level_elevation = spec
                .levels
                .iter()
                .find(|item| item.id == level)
                .map_or(bottom_a, |item| item.elevation);
            let positions = [from.position, to.position];
            let product = (keys.get(&row.metadata).copied())
                .filter(|key| key.type_id == catalog_wall::TYPE)
                .filter(|_| (roofs.iter()).any(|roof| roofs::may_cut(roof, from.floor, positions)));
            let half_wall =
                (keys.get(&row.metadata).copied()).filter(|key| key.type_id == objd::build::FENCE);
            let [top_a, top_b] = [(a, bottom_a), (b, bottom_b)].map(|([x, z], bottom)| {
                if half_wall.is_some() {
                    return bottom + HALF_WALL_HEIGHT;
                }
                heights
                    .sample(next, x, z)
                    .filter(|&top| product.is_none() || top > bottom)
                    .unwrap_or(bottom + OPEN_STOREY_HEIGHT)
            });
            if top_a <= bottom_a || top_b <= bottom_b {
                return Err("no height");
            }
            if spec.levels.iter().all(|item| item.id != level) {
                spec.levels.push(LevelSpec {
                    id: level,
                    elevation: level_elevation,
                });
            }
            if from.floor == 0 {
                base_elevation.get_or_insert(bottom_a);
            }
            let height = (top_a - bottom_a).max(top_b - bottom_b);
            wall_heights.insert(
                edge.id,
                WallHeights {
                    bottom: [bottom_a, bottom_b],
                    top: [top_a, top_b],
                    half_wall,
                },
            );
            spec.walls.push(WallSpec {
                id: edge.id,
                level,
                room: None,
                from: a,
                to: b,
                height,
                material: 0,
                openings: Vec::new(),
            });
            if let Some(&key) = keys.get(&row.metadata) {
                wall_products.insert(edge.id, key);
            }
            let labels = side_rooms.get(&edge.id);
            if labels.is_none() && keys.get(&row.metadata).is_some_and(bounds_rooms) {
                roomless += 1;
            }
            wall_labels.insert(edge.id, labels.copied().unwrap_or_default());
            if let Some(product) = product {
                upper_edges.push(roofs::UpperEdge {
                    id: edge.id,
                    level,
                    points: [a, b],
                    height,
                    product,
                });
            }
            Ok(())
        };
        if let Err(reason) = add() {
            *skipped.entry(reason).or_insert(0) += 1;
        }
    }
    if let Some(elevation) = base_elevation {
        if let Some(ground) = spec
            .levels
            .iter_mut()
            .find(|item| item.id == lowest_level.unsigned_abs())
        {
            ground.elevation = elevation;
        }
    }
    let platform_skipped = platform.map_or(0, |platform| {
        add_platform_walls(&platform, lowest_level, heights, spec, wall_heights)
    });
    if roomless > 0 && rooms.is_ok() {
        notes.push(format!("{roomless} lot walls are not in the room graph"));
    }
    Ok((skipped, platform_skipped, notes))
}

/// Whether a wall of this product stands in the room graph. Fences and the walls
/// around platforms and water never do.
fn bounds_rooms(product: &Tgi) -> bool {
    use catalog_wall::{DECK, FOUNDATION, FOUNTAIN, POOL};
    product.type_id == catalog_wall::TYPE
        && ![DECK, FOUNDATION, FOUNTAIN, POOL].contains(&product.instance)
}

/// The wall graph that bounds the rooms (`0x512E7B4B` folded). Only its labels name them.
const ROOM_WALL_GROUP: u32 = 0x002e_7b1a;

/// The rooms at both sides of each drawn edge.
///
/// The labels of the drawn graph are all zero, and the edge IDs of the two
/// graphs are unrelated in most lots, so edges are matched by their ends.
fn wall_side_rooms(rooms: &lot::Walls, drawn: &lot::Walls) -> BTreeMap<u32, [u32; 2]> {
    let ends = |graph: &lot::Walls, edge: &lot::WallEdge| {
        edge.vertices.map(|id| {
            let vertex = &graph.vertices[&id];
            (vertex.position.map(f32::to_bits), vertex.floor)
        })
    };
    let labels: BTreeMap<_, _> = rooms
        .edges
        .iter()
        .flat_map(|edge| {
            let ([a, b], [front, back]) = (ends(rooms, edge), edge.labels);
            [([a, b], [front, back]), ([b, a], [back, front])]
        })
        .collect();
    drawn
        .edges
        .iter()
        .filter_map(|edge| Some((edge.id, *labels.get(&ends(drawn, edge))?)))
        .collect()
}

/// The sixth wall graph of a lot (`0x512E7B50` folded to group `002E7B01`).
const PLATFORM_WALL_GROUP: u32 = 0x002e_7b01;
/// Platform walls get IDs apart from the main graph's edge IDs.
pub(super) const PLATFORM_WALL_ID: u32 = 0x8000_0000;
/// Height mode 6 for walls in render category 4.
const PLATFORM_WALL_HEIGHT: f32 = 0.1875;

/// Every edge of the platform graph uses the catalog wall `Platform`.
/// Its type 9 puts it in render category 4 with pool walls. At each end,
/// the sides extend from the floor of their level to 0.1875 m above it.
/// Returns the number of edges left out.
fn add_platform_walls(
    graph: &lot::Walls,
    lowest_level: i32,
    heights: &lot::HeightGrid<'_>,
    spec: &mut LotSpec,
    wall_heights: &mut BTreeMap<u32, WallHeights>,
) -> usize {
    let mut skipped = 0;
    for edge in &graph.edges {
        let [from, to] = edge.vertices.map(|id| &graph.vertices[&id]);
        let wall = (|| {
            if to.floor != from.floor || edge.id & PLATFORM_WALL_ID != 0 {
                return None;
            }
            let level = u32::try_from(from.floor.checked_sub(lowest_level)?).ok()?;
            let [a, b] = [from.position, to.position].map(|coords| grid_point(coords, spec.size));
            let (a, b) = (a?, b?);
            if a == b {
                return None;
            }
            let [bottom_a, bottom_b] = [a, b].map(|[x, z]| heights.sample(level, x, z));
            Some((level, a, b, [bottom_a?, bottom_b?]))
        })();
        let Some((level, a, b, bottom)) = wall else {
            skipped += 1;
            continue;
        };
        if spec.levels.iter().all(|item| item.id != level) {
            spec.levels.push(LevelSpec {
                id: level,
                elevation: bottom[0],
            });
        }
        let id = PLATFORM_WALL_ID | edge.id;
        wall_heights.insert(
            id,
            WallHeights {
                bottom,
                top: bottom.map(|height| height + PLATFORM_WALL_HEIGHT),
                half_wall: None,
            },
        );
        spec.walls.push(WallSpec {
            id,
            level,
            room: None,
            from: a,
            to: b,
            height: PLATFORM_WALL_HEIGHT,
            material: 0,
            openings: Vec::new(),
        });
    }
    skipped
}

fn grid_point(point: [f32; 2], size: [u32; 2]) -> Option<[u32; 2]> {
    point
        .into_iter()
        .zip(size)
        .all(|(coord, limit)| (0. ..=limit as f32).contains(&coord) && coord.fract() == 0.)
        .then(|| point.map(|coord| coord as u32))
}

/// Adds the covered floor sectors of every level except the ground.
///
/// A sector shows when it has a covering and its bit in the low half of the
/// cell flag is set. Returns the cells whose covering is unknown and the
/// openings of the ground.
fn read_other_floors(
    package: &Package,
    key: Tgi,
    heights: &lot::HeightGrid<'_>,
    ground: u32,
    spec: &mut LotSpec,
    geometry: &mut finishes::GroundFloorGeometry,
) -> Result<(usize, Vec<bool>)> {
    let raw = resource(
        package,
        Tgi {
            type_id: types::LOT_GRID,
            group: 0x0093_d6a5,
            instance: key.instance,
        },
    )?;
    let flags = lot::parse_floor_flags(&raw)?;
    ensure!(
        flags.size == spec.size && flags.levels == heights.levels,
        "floor flags do not match the elevation grid"
    );
    let pattern_data = finishes::floor_pattern_data(package, key).ok();
    let patterns = pattern_data
        .as_deref()
        .and_then(|data| lot::parse_floor_patterns(data).ok())
        .filter(|patterns| patterns.size == heights.size && patterns.levels == heights.levels);
    let palette = finishes::floor_finish_palette(package, key).ok();
    let mut skipped = 0;
    let openings = ground_openings(&flags, ground)?;
    for level in (0..flags.levels).filter(|&level| level != ground) {
        let mut corner_heights = Vec::new();
        // The first flat whole cell sets the level, even without a covering.
        let mut elevation = None;
        for z in 0..flags.size[1] {
            for x in 0..flags.size[0] {
                let flag = flags.sample(level, x, z).context("missing floor cell")?;
                let corners = [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]];
                let [Some(nw), Some(sw), Some(se), Some(ne)] =
                    corners.map(|[x, z]| heights.sample(level, x, z))
                else {
                    skipped += 1;
                    continue;
                };
                let corners = [nw, sw, se, ne];
                let whole = flag == u8::MAX && corners == [nw; 4];
                let on_level = whole && *elevation.get_or_insert(nw) == nw;
                let pattern = patterns.as_ref().and_then(|grid| grid.sample(level, x, z));
                // Without a pattern grid only the flag tells where a floor lies.
                let pieces = pattern.unwrap_or([if flag == 0x0f { 0 } else { u16::MAX }; 4]);
                let visible: [bool; 4] =
                    std::array::from_fn(|i| pieces[i] != 0 && (flag >> i) & 1 != 0);
                if visible == [false; 4] {
                    continue;
                }
                let known = pattern.is_some()
                    && palette.as_ref().is_some_and(|items| {
                        (pieces.iter().zip(visible))
                            .all(|(id, visible)| !visible || items.contains_key(id))
                    });
                if !known && !on_level {
                    skipped += 1;
                    continue;
                }
                let id = u32::try_from(spec.floors.len())?;
                let nw_se = f64::from(nw) + f64::from(se);
                let sw_ne = f64::from(sw) + f64::from(ne);
                let planar = nw_se == sw_ne;
                if visible != [true; 4] || pieces != [pieces[0]; 4] || !planar {
                    geometry.mixed.insert(id, visible);
                }
                if !planar {
                    geometry.centers.insert(id, (nw_se.max(sw_ne) * 0.5) as f32);
                }
                corner_heights.push((id, corners));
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
        let elevation = elevation.or_else(|| Some(corner_heights.first()?.1[0]));
        if let Some(elevation) = elevation {
            spec.levels.push(LevelSpec {
                id: level,
                elevation,
            });
            geometry.elevations.extend(
                corner_heights
                    .into_iter()
                    .filter(|(_, corners)| *corners != [elevation; 4]),
            );
        }
    }
    Ok((skipped, openings))
}

fn read_terrain_paint(package: &Package, key: Tgi, spec: &mut LotSpec) -> Result<()> {
    let raw = resource(package, lot::companion_key(key, types::LOT_TERRAIN_LAYERS))?;
    let layers = lot::parse_terrain_layers(&raw)?;
    let raw_keys = resource(package, lot::companion_key(key, types::LOT_KEYS))?;
    let keys = lot::parse_key_table(&raw_keys)?;
    for (slot, layer) in layers.layers.iter().enumerate() {
        let slot = u32::try_from(slot)?;
        let asset = keys
            .keys
            .get(&layer.texture_ref)
            .filter(|asset| asset.type_id == types::DDS)
            .with_context(|| {
                format!(
                    "terrain texture index {} does not resolve",
                    layer.texture_ref
                )
            })?;
        let mask_key = Tgi {
            type_id: types::LOT_TERRAIN_PAINT,
            group: 0x00d4_daa4 + slot,
            instance: key.instance,
        };
        let raw_mask = resource(package, mask_key)?;
        let mask = lot::parse_terrain_mask(&raw_mask)?;
        let [width, depth] = spec.size.map(|side| 4 * side + 1);
        ensure!(
            mask.size == [width, depth],
            "invalid mask grid for {mask_key}"
        );
        let mut coverage = Vec::with_capacity((width * depth) as usize);
        for z in 0..depth {
            for x in 0..width {
                coverage.push(mask.sample(x, z).context("missing terrain mask sample")?);
            }
        }
        let material = slot + 1;
        spec.materials.push(MaterialSpec {
            id: material,
            color: [128, 128, 128, 255],
            texture: Some(AssetKey(*asset)),
        });
        spec.terrain.layers.push(TerrainLayer {
            material,
            coverage_size: Some(mask.size),
            coverage,
        });
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct ObjectAppearance {
    pub stilt_parts: BTreeMap<u32, u32>,
    pub stilt_scale: BTreeMap<u32, f32>,
    pub stair_parts: BTreeMap<u32, (u64, Option<u32>)>,
    pub native_ids: BTreeMap<u32, u64>,
    /// The products that stand in for those no package has.
    alternates: BTreeMap<u32, Tgi>,
    /// Owners of the slots that placements stand in.
    pub parents: BTreeMap<u32, u64>,
    pub hideable: BTreeSet<u32>,
    pub wall_locations: BTreeMap<u32, lot::PlacementLocation>,
    placements: usize,
    textures: BTreeSet<Tgi>,
    fabrics: BTreeSet<Tgi>,
    pub diffuse: BTreeMap<u32, Tgi>,
    pub plant_models: BTreeMap<u32, Tgi>,
    pub recipes: BTreeMap<Tgi, Recipe>,
    /// Objects with a Lighting component, in stream order.
    lit: Vec<room_lights::LitPlacement>,
    /// Saved poses of all placed objects, by native id.
    pose_nodes: BTreeMap<u64, room_lights::PoseNode>,
}

impl ObjectAppearance {
    /// Gives a further placement of an object what the first one has.
    fn copy_owner(&mut self, first: u32, id: u32) {
        fn copy<T: Clone>(rows: &mut BTreeMap<u32, T>, first: u32, id: u32) {
            if let Some(row) = rows.get(&first).cloned() {
                rows.insert(id, row);
            }
        }
        copy(&mut self.native_ids, first, id);
        copy(&mut self.alternates, first, id);
        copy(&mut self.plant_models, first, id);
        copy(&mut self.wall_locations, first, id);
        if self.hideable.contains(&first) {
            self.hideable.insert(id);
        }
    }

    /// Shows an object whose product no package has through the alternate
    /// product of its row, which the script side also gives it.
    pub fn use_alternate_products(&self, lot: &mut LotSpec, vfs: &oh_vfs::Vfs) {
        for object in &mut lot.objects {
            let Some(&alternate) = self.alternates.get(&object.id) else {
                continue;
            };
            if vfs.find(&object.model.0).is_none() && vfs.find(&alternate).is_some() {
                object.model = AssetKey(alternate);
            }
        }
    }
}

fn read_objects(
    package: &Package,
    key: Tgi,
    descriptor: &lot::Description<'_>,
    out: &mut Vec<ObjectSpec>,
    attachments: &mut attachments::Resources,
    recipes: &mut ObjectAppearance,
    issues: &mut Vec<String>,
) -> Result<usize> {
    let object_data = resource(package, lot::companion_key(key, types::LOT_OBJECTS))?;
    let placements = lot::parse_placements(&object_data)?;
    ensure!(
        placements.origin == descriptor.origin && placements.heading == descriptor.heading,
        "placement and LDES coordinate frames disagree"
    );
    let key_data = resource(
        package,
        Tgi {
            group: 0x00f0_b54d,
            ..lot::companion_key(key, types::LOT_KEYS)
        },
    )?;
    let keys = lot::parse_key_table(&key_data)?;
    let rules = placements.parse_texture_rules(&keys);
    let origin = Vec3::from_array(placements.origin);
    let world_to_lot = Quat::from_rotation_y(-placements.heading);
    let mut index = 0;
    let mut effects = 0;
    // A group of plants is one object. Each plant after the first is drawn
    // as a placement of its own that belongs to the same object.
    let mut further = 0;
    let mut plants = Vec::new();
    let decoded = placements.read_records(&keys, |placement| {
        index += 1;
        if let Some(preset) = placement
            .model_preset
            .as_ref()
            .filter(|preset| !preset.material.is_empty())
        {
            let result = (|| -> Result<()> {
                ensure!(
                    preset.version == 2,
                    "unsupported wrapper version {}",
                    preset.version
                );
                let references = preset
                    .references
                    .iter()
                    .map(|ordinal| {
                        keys.keys
                            .get(ordinal)
                            .copied()
                            .with_context(|| format!("missing lot key ordinal {ordinal:#06x}"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                objd::parse_inline_material(preset.material, &references)?;
                Ok(())
            })();
            if let Err(error) = result {
                issues.push(format!(
                    "Object {index}: inline model preset {:#06x}: {error:#}",
                    preset.external_ordinal
                ));
            }
        }
        if !placement.texture_recipes.is_empty() {
            recipes.placements += 1;
            for (key, _) in &placement.texture_recipes {
                match key.type_id {
                    types::TXTC => {
                        recipes.textures.insert(*key);
                    }
                    types::TXTF => {
                        recipes.fabrics.insert(*key);
                    }
                    _ => {}
                }
            }
        }
        if let Ok(rules) = &rules {
            if let Ok(Some((key, recipe))) = placement.model_diffuse_recipe(&keys, rules) {
                recipes.recipes.entry(key).or_insert(recipe);
                recipes.diffuse.insert(index, key);
            }
        }
        if let (Some(lite), Some(transform)) = (
            placement
                .lighting_ref
                .and_then(|ordinal| keys.keys.get(&ordinal))
                .copied(),
            placement.transform.as_ref(),
        ) {
            recipes.lit.push(room_lights::LitPlacement {
                lite,
                position: transform.position,
                rotation: transform.rotation,
                level: placement.location.map(|location| location.level),
                dimmer: placement.lighting_dimmer.unwrap_or(1.0),
                color: placement.lighting_color,
                visible: !matches!(placement.visual_state_flags, Some(f) if f & 1 == 0),
                native_id: placement.prefix.id,
                parent: transform.parent,
            });
        }
        if let Some(transform) = placement.transform.as_ref() {
            recipes.pose_nodes.insert(
                placement.prefix.id,
                room_lights::PoseNode {
                    position: transform.position,
                    rotation: transform.rotation,
                    parent: transform.parent,
                    slots: placement
                        .slots_ref
                        .and_then(|ordinal| keys.keys.get(&ordinal))
                        .copied()
                        .filter(|key| key.type_id == types::RSLT),
                },
            );
        }
        let catalog = keys.keys.get(&placement.prefix.catalog_ref).copied();
        // Effect objects name a visual effect, not a catalog model, and carry no geometry.
        if catalog.is_some_and(|key| key.type_id == types::EFFECT_OBJECT) {
            effects += 1;
            return;
        }
        let Some(model) = catalog.filter(|key| key.type_id == types::OBJD) else {
            return;
        };
        let Some(transform) = placement.transform else {
            return;
        };
        let slots = placement
            .slots_ref
            .and_then(|ordinal| keys.keys.get(&ordinal))
            .copied()
            .filter(|key| key.type_id == types::RSLT);
        recipes.native_ids.insert(index, placement.prefix.id);
        let alternate = keys.keys.get(&placement.prefix.preset_ref).copied();
        if let Some(alternate) = alternate.filter(|key| key.type_id == types::OBJD) {
            recipes.alternates.insert(index, alternate);
        }
        // The visual state already carries the inherited location bit and
        // the inverse of the model's allowObjectHiding property.
        if placement
            .visual_state_flags
            .is_some_and(|flags| flags & 0x1004 == 4)
            && placement
                .location
                .is_none_or(|l| (-4..=5).contains(&l.level))
        {
            recipes.hideable.insert(index);
        }
        if let Some(location) = placement.location {
            recipes.wall_locations.insert(index, location);
        }
        let owner = attachments::Owner {
            native_id: placement.prefix.id,
            id: index,
            slots,
        };
        let rotation = Quat::from_array(transform.rotation);
        let position = Vec3::from_array(transform.position);
        if let Some(parent) = transform.parent {
            recipes.parents.insert(index, parent.object_id);
            attachments.add_child(
                parent,
                attachments::Child {
                    owner,
                    model,
                    position,
                    rotation,
                },
            );
            return;
        }
        if let Some(mut object) = object_spec(
            descriptor.dimensions,
            index,
            0,
            model,
            world_to_lot * (position - origin),
            world_to_lot * rotation,
        ) {
            if let Some(group) = placement.plants {
                // OBJN selects the plant's SPT. The companion TREE metadata
                // uses the same group and instance in the installed package.
                recipes.plant_models.insert(
                    index,
                    Tgi {
                        type_id: types::SPT2,
                        ..group.model
                    },
                );
                if group.object_id_low == owner.native_id as u32 {
                    if let Some((first, others)) = group.instances.split_first() {
                        if PLANT_SIZES.contains(&first.instance_factor) {
                            object.scale = first.instance_factor;
                        }
                        // No record has these numbers.
                        let ids = placements.record_count + 1 + further..;
                        further += others.len() as u32;
                        let others = further_plants(ids, others, |id, at, turn| {
                            let (at, turn) = (world_to_lot * (at - origin), world_to_lot * turn);
                            object_spec(descriptor.dimensions, id, 0, model, at, turn)
                        });
                        for other in others {
                            recipes.copy_owner(index, other.id);
                            plants.push(other);
                        }
                    }
                }
            }
            out.push(object);
            attachments.add_root(owner);
        }
    });
    decoded.with_context(|| {
        format!(
            "{} of {} positions decoded",
            out.len() + attachments.pending(),
            placements.record_count
        )
    })?;
    if effects > 0 {
        issues.push(format!(
            "Skipped {effects} visual effect objects without geometry"
        ));
    }
    let skipped = placements.record_count as usize - out.len() - attachments.pending() - effects;
    out.extend(plants);
    Ok(skipped)
}

/// The sizes a plant group may give its plants.
const PLANT_SIZES: std::ops::RangeInclusive<f32> = 0.001..=1000.;

/// The plants of a group after its first one. `place` takes the place and the
/// rotation of a plant in the world.
fn further_plants(
    ids: std::ops::RangeFrom<u32>,
    plants: &[lot::PlantInstance],
    place: impl Fn(u32, Vec3, Quat) -> Option<ObjectSpec>,
) -> Vec<ObjectSpec> {
    let placed = ids.zip(plants).filter_map(|(id, plant)| {
        let [x, y, z, at] = plant.columns.map(|column| Vec4::from(column).truncate());
        let mut object = place(id, at, Quat::from_mat3(&Mat3::from_cols(x, y, z)))?;
        if PLANT_SIZES.contains(&plant.instance_factor) {
            object.scale = plant.instance_factor;
        }
        Some(object)
    });
    placed.collect()
}

/// Location, the room solver and the saved renderer count floors from ground zero.
pub(super) fn rendered_level(levels: &[LevelSpec], lowest: i32, level: i32) -> Option<&LevelSpec> {
    let id = u32::try_from(level.checked_sub(lowest)?).ok()?;
    levels.iter().find(|rendered| rendered.id == id)
}

fn bind_object_levels(
    spec: &mut LotSpec,
    lowest: i32,
    locations: &BTreeMap<u32, lot::PlacementLocation>,
) {
    for object in &mut spec.objects {
        let level = locations
            .get(&object.id)
            .and_then(|location| rendered_level(&spec.levels, lowest, location.level))
            .unwrap_or(&spec.levels[0]);
        object.level = level.id;
        object.position[1] -= level.elevation;
    }
}

fn object_spec(
    size: [u32; 2],
    id: u32,
    level: u32,
    model: Tgi,
    position: Vec3,
    rotation: Quat,
) -> Option<ObjectSpec> {
    if !rotation.is_finite() || (rotation.length_squared() - 1.).abs() > 0.001 {
        return None;
    }
    if !(0. ..=size[0] as f32).contains(&position.x)
        || !(0. ..=size[1] as f32).contains(&position.z)
        || position.y.abs() > 10_000.
    {
        return None;
    }
    let forward = rotation * Vec3::Z;
    let yaw = forward.x.atan2(forward.z);
    // An upright object keeps the plain yaw transform; anything else carries
    // the rotation left after its yaw.
    let upright = rotation.x.abs().max(rotation.z.abs()) <= 0.001;
    let tilt = (!upright).then(|| {
        (Quat::from_rotation_y(-yaw) * rotation)
            .normalize()
            .to_array()
    });
    Some(ObjectSpec {
        id,
        level,
        room: None,
        model: AssetKey(model),
        position: position.to_array(),
        yaw,
        tilt,
        scale: 1.,
    })
}

/// The installed model a model proxy names, the full one before a single detail level.
fn proxy_model(vfs: &oh_vfs::Vfs, proxy: &[u8]) -> Result<Option<Tgi>> {
    Ok(objd::parse_vpxy(proxy)?
        .into_iter()
        .filter(|key| matches!(key.type_id, types::MODL | types::MLOD) && vfs.find(key).is_some())
        .min_by_key(|key| key.type_id != types::MODL))
}

fn resource(package: &Package, key: Tgi) -> Result<Cow<'_, [u8]>> {
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == key)
        .with_context(|| format!("missing {key} in selected world"))?;
    package.read(entry).with_context(|| format!("read {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_spec_keeps_a_tilt_after_the_yaw_and_no_tilt_for_upright_objects() {
        let model = Tgi {
            type_id: types::MODL,
            group: 0,
            instance: 1,
        };
        let spec = |rotation| object_spec([10, 10], 1, 0, model, Vec3::new(1., 0., 1.), rotation);
        let upright = spec(Quat::from_rotation_y(0.4)).unwrap();
        assert!((upright.yaw - 0.4).abs() < 1e-6);
        assert_eq!(upright.tilt, None);
        let lying = Quat::from_rotation_y(0.4) * Quat::from_rotation_x(0.6);
        let tilted = spec(lying).unwrap();
        let tilt = Quat::from_array(tilted.tilt.unwrap());
        assert!(
            (Quat::from_rotation_y(tilted.yaw) * tilt).abs_diff_eq(lying, 1e-5)
                || (Quat::from_rotation_y(tilted.yaw) * tilt).abs_diff_eq(-lying, 1e-5)
        );
        assert!(spec(lying * 2.).is_none());
    }

    #[test]
    fn only_an_object_of_a_missing_product_shows_the_alternate_one() -> Result<()> {
        let key = |instance| Tgi {
            type_id: types::OBJD,
            group: 0,
            instance,
        };
        let root = tempfile::tempdir()?;
        let path = root.path().join("catalog.package");
        let mut package = oh_dbpf::PackageWriter::new();
        package.add(key(1), &[0], false)?;
        package.add(key(2), &[0], false)?;
        std::fs::write(&path, package.finish()?)?;
        let vfs = oh_vfs::Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        let mut lot = crate::lot_data::demo::courtyard();
        let mut appearance = ObjectAppearance::default();
        // Product, alternate product and the one that is shown.
        let rows = [
            (1, Some(2), 1),
            (8, Some(2), 2),
            (8, Some(9), 8),
            (8, None, 8),
        ];
        lot.objects = (1..)
            .zip(rows)
            .filter_map(|(id, (product, alternate, _))| {
                if let Some(alternate) = alternate {
                    appearance.alternates.insert(id, key(alternate));
                }
                object_spec([8, 8], id, 0, key(product), Vec3::ONE, Quat::IDENTITY)
            })
            .collect();
        appearance.use_alternate_products(&mut lot, &vfs);
        let shown: Vec<_> = lot.objects.iter().map(|object| object.model.0).collect();
        assert_eq!(shown, rows.map(|(.., shown)| key(shown)));
        Ok(())
    }

    #[test]
    fn the_further_plants_of_a_group_stand_apart_and_belong_to_its_object() {
        let model = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 7,
        };
        let plant = |x: f32, instance_factor| {
            let turn = Mat3::from_rotation_y(0.4);
            let columns = [turn.x_axis, turn.y_axis, turn.z_axis].map(|a| a.extend(0.).to_array());
            let [x_axis, y_axis, z_axis] = columns;
            lot::PlantInstance {
                columns: [x_axis, y_axis, z_axis, [x, 0.5, 3., 1.]],
                instance_factor,
            }
        };
        let plants = [plant(2., 1.25), plant(400., 1.), plant(4., f32::NAN)];
        let placed = further_plants(9.., &plants, |id, at, turn| {
            object_spec([10, 10], id, 0, model, at, turn)
        });
        let seen: Vec<_> = (placed.iter())
            .map(|object| (object.id, object.position, object.scale))
            .collect();
        // The second one is outside the lot.
        assert_eq!(seen, [(9, [2., 0.5, 3.], 1.25), (11, [4., 0.5, 3.], 1.)]);
        assert!(placed.iter().all(|object| (object.yaw - 0.4).abs() < 1e-5));

        let mut recipes = ObjectAppearance::default();
        recipes.native_ids.insert(3, 77);
        recipes.plant_models.insert(3, model);
        recipes.hideable.insert(3);
        recipes.copy_owner(3, 9);
        assert_eq!(recipes.native_ids[&9], 77);
        assert_eq!(recipes.plant_models[&9], model);
        assert!(recipes.hideable.contains(&9) && recipes.wall_locations.is_empty());
    }

    #[test]
    fn terrain_uses_signed_zero_and_preserves_openings_above_lower_storeys() -> Result<()> {
        for lowest in [0_i32, -1, -2] {
            let count = lowest.unsigned_abs() + 2;
            let mut heights = Vec::new();
            let mut flags = Vec::new();
            for word in [1, 4, 3, count] {
                heights.extend(word.to_le_bytes());
            }
            for word in [1, 3, 2, count] {
                flags.extend(word.to_le_bytes());
            }
            for level in lowest..=1 {
                for value in 0..12 {
                    let y = level as f32 * 3. + value as f32 / 16.;
                    heights.extend(y.to_le_bytes());
                }
                flags.extend(if level == 0 {
                    [0xff, 0x0f, 0xf0, 0xff, 0x0f, 0xf7]
                } else {
                    [0xff; 6]
                });
            }
            let heights = lot::parse_height_grid(&heights)?;
            let (layer, vertices) = ground_vertices(&heights, [lowest, 1])?;
            assert_eq!(layer, lowest.unsigned_abs());
            assert_eq!(
                vertices,
                [0., 3., 6., 9., 1., 4., 7., 10., 2., 5., 8., 11.].map(|n| n / 16.)
            );
            let mask = lot::parse_floor_flags(&flags)?;
            assert_eq!(
                ground_openings(&mask, layer)?,
                [false, true, false, false, false, false]
            );
            assert!(ground_vertices(&heights, [1, 2]).is_err());
            assert!(ground_vertices(&heights, [-2, -1]).is_err());
            assert!(ground_vertices(&heights, [-6, 0]).is_err());
        }
        Ok(())
    }

    #[test]
    fn placed_objects_use_their_signed_floor_without_moving_in_world_space() {
        let mut spec = crate::lot_data::demo::courtyard();
        spec.levels = vec![
            LevelSpec {
                id: 0,
                elevation: -3.,
            },
            LevelSpec {
                id: 2,
                elevation: 3.,
            },
        ];
        spec.objects.truncate(2);
        let location = |level| lot::PlacementLocation {
            flags: 0,
            x: 1.,
            z: 1.,
            level,
        };
        let locations = BTreeMap::from([
            (spec.objects[0].id, location(1)),
            (spec.objects[1].id, location(-1)),
        ]);
        spec.objects[0].level = 0;
        spec.objects[0].position[1] = 4.25;
        spec.objects[1].level = 0;
        spec.objects[1].position[1] = -2.5;
        bind_object_levels(&mut spec, -1, &locations);
        assert_eq!(spec.objects[0].level, 2);
        assert_eq!(spec.objects[0].position[1], 1.25);
        assert_eq!(spec.objects[1].level, 0);
        assert_eq!(spec.objects[1].position[1], 0.5);
        assert!(rendered_level(&spec.levels, -1, 0).is_none());
        assert!(rendered_level(&spec.levels, -1, i32::MAX).is_none());
    }

    fn two_storeys() -> Result<(Package, Tgi, Vec<u8>)> {
        fn words<const N: usize>(values: [u32; N]) -> impl Iterator<Item = u8> {
            values.into_iter().flat_map(u32::to_le_bytes)
        }
        let mut heights: Vec<_> = words([1, 6, 2, 2]).collect();
        heights.extend(
            [0.0f32; 12]
                .into_iter()
                .chain([3.0; 4])
                .chain([0.75; 8])
                .flat_map(f32::to_le_bytes),
        );
        let key: Tgi = "D063545B:00000000:0000000000000001".parse()?;
        let grid_key = |group| Tgi {
            group,
            ..lot::companion_key(key, types::LOT_GRID)
        };
        let mut flags: Vec<_> = words([1, 5, 1, 2]).collect();
        flags.extend([u8::MAX; 10]);
        let mut patterns: Vec<_> = words([1, 6, 2, 2]).collect();
        patterns.extend([0; 12 * 8]);
        for ids in [[7; 4], [7; 4], [7; 4], [99; 4], [7, 8, 7, 8], [0; 4]] {
            patterns.extend(ids.into_iter().chain([0; 4]).flat_map(u16::to_le_bytes));
        }
        let mut palette: Vec<_> = words([4, 0, 0, 0, 0, 2]).collect();
        for id in [7, 8] {
            palette.extend(words([0, 0, id, 1]));
        }
        let mut builder = oh_dbpf::PackageWriter::new();
        builder.add(grid_key(0x0093_d6a5), &flags, false)?;
        builder.add(grid_key(0x0093_deb7), &patterns, false)?;
        builder.add(
            Tgi {
                type_id: 0x0553_ead4,
                group: 0x0093_d9d1,
                ..key
            },
            &palette,
            false,
        )?;
        Ok((Package::from_bytes(builder.finish()?)?, key, heights))
    }

    #[test]
    fn raised_ground_id_keeps_sloped_and_mixed_floors_distinct_from_basement() -> Result<()> {
        let (package, key, heights) = two_storeys()?;
        let heights = lot::parse_height_grid(&heights)?;
        let (ground, vertices) = ground_vertices(&heights, [-1, 0])?;
        let mut spec = crate::lot_data::demo::courtyard();
        spec.size = [5, 1];
        spec.terrain.heights = vertices;
        spec.levels = vec![LevelSpec {
            id: ground,
            elevation: 3.,
        }];
        spec.floors.clear();
        let mut other = finishes::GroundFloorGeometry::default();
        let (skipped, holes) =
            read_other_floors(&package, key, &heights, ground, &mut spec, &mut other)?;
        assert_eq!(skipped, 0);
        assert_eq!(holes, [false; 5]);
        assert_eq!(rendered_level(&spec.levels, -1, -1).unwrap().elevation, 0.);
        assert!(spec.floors.is_empty());
        let geometry = finishes::add_ground_floors(&package, key, &heights, ground, &mut spec)?;
        assert_eq!(geometry.omitted, 1);
        assert_eq!(spec.floors.len(), 4);
        assert!(spec.floors.iter().all(|floor| floor.level == 1));
        assert_eq!(geometry.elevations[&1], [3., 3., 0.75, 0.75]);
        assert_eq!(geometry.mixed[&3], [true; 4]);
        Ok(())
    }

    #[test]
    fn upper_floor_away_from_its_level_requires_a_known_covering() -> Result<()> {
        let mut spec = crate::lot_data::demo::courtyard();
        spec.size = [5, 1];
        spec.levels.truncate(1);
        spec.floors.clear();
        let (package, key, heights) = two_storeys()?;
        let heights = lot::parse_height_grid(&heights)?;
        let mut geometry = finishes::GroundFloorGeometry::default();
        let (skipped, _) = read_other_floors(&package, key, &heights, 0, &mut spec, &mut geometry)?;
        assert_eq!(skipped, 1);
        assert_eq!(spec.levels.last().map(|level| level.elevation), Some(3.0));
        assert_eq!(
            spec.floors
                .iter()
                .map(|floor| floor.bounds.min)
                .collect::<Vec<_>>(),
            [[0, 0], [1, 0], [2, 0], [4, 0]]
        );
        assert_eq!(
            geometry.elevations,
            BTreeMap::from([(1, [3., 3., 0.75, 0.75]), (2, [0.75; 4]), (3, [0.75; 4])])
        );
        assert_eq!(geometry.mixed, BTreeMap::from([(3, [true; 4])]));
        assert!(geometry.centers.is_empty());
        Ok(())
    }

    #[test]
    fn upper_floor_sectors_need_a_covering_and_their_low_flag_bit() -> Result<()> {
        // Patterns and flags of lot 6C11001ADE9027C0 and of Bridgeport.
        let cells = [
            (0xff, [0; 4]),
            (0x0f, [5; 4]),
            (0xff, [0, 0, 18, 18]),
            (0xf0, [69; 4]),
            (0x0f, [0; 4]),
            (0xff, [8; 4]),
        ];
        let read = |cells: &[(u8, [u16; 4])], last: f32| -> Result<_> {
            let width = cells.len() as u32;
            let words = |values: [u32; 4]| values.into_iter().flat_map(u32::to_le_bytes).collect();
            let mut heights: Vec<u8> = words([1, width + 1, 2, 2]);
            let corners = 2 * (width as usize + 1);
            let mut upper = vec![3.0f32; corners];
            upper[corners - 1] = last;
            heights.extend(vec![0; corners * 4]);
            heights.extend(upper.into_iter().flat_map(f32::to_le_bytes));
            let mut flags: Vec<u8> = words([1, width, 1, 2]);
            flags.extend(vec![u8::MAX; cells.len()]);
            flags.extend(cells.iter().map(|cell| cell.0));
            let mut patterns: Vec<u8> = words([1, width + 1, 2, 2]);
            patterns.extend(vec![0; corners * 8]);
            for (_, ids) in cells {
                patterns.extend(ids.iter().chain(&[0; 4]).flat_map(|id| id.to_le_bytes()));
            }
            patterns.extend([0; 16]);
            let ids = [5u32, 8, 18, 69];
            let mut palette: Vec<u8> = words([4, 0, 0, 0]);
            palette.extend([0, 4].into_iter().flat_map(u32::to_le_bytes));
            for id in ids {
                palette.extend(words([0, 0, id, 1]));
            }
            let key: Tgi = "D063545B:00000000:0000000000000001".parse()?;
            let mut builder = oh_dbpf::PackageWriter::new();
            for (type_id, group, bytes) in [
                (types::LOT_GRID, 0x0093_d6a5, &flags),
                (types::LOT_GRID, 0x0093_deb7, &patterns),
                (0x0553_ead4, 0x0093_d9d1, &palette),
            ] {
                let key = Tgi {
                    type_id,
                    group,
                    ..key
                };
                builder.add(key, bytes, false)?;
            }
            let package = Package::from_bytes(builder.finish()?)?;
            let heights = lot::parse_height_grid(&heights)?;
            let mut spec = crate::lot_data::demo::courtyard();
            spec.size = [width, 1];
            spec.levels.truncate(1);
            spec.floors.clear();
            let mut geometry = finishes::GroundFloorGeometry::default();
            let (skipped, _) =
                read_other_floors(&package, key, &heights, 0, &mut spec, &mut geometry)?;
            assert_eq!(skipped, 0);
            let tiles: Vec<_> = spec.floors.iter().map(|f| f.bounds.min[0]).collect();
            Ok((tiles, spec.levels[1].elevation, geometry))
        };
        let (tiles, elevation, geometry) = read(&cells, 2.995)?;
        assert_eq!(tiles, [1, 2, 5]);
        assert_eq!(elevation, 3.);
        assert_eq!(
            geometry.mixed,
            BTreeMap::from([(1, [false, false, true, true]), (2, [true; 4])])
        );
        assert_eq!(
            geometry.elevations,
            BTreeMap::from([(2, [3., 3., 2.995, 3.])])
        );
        assert_eq!(geometry.centers, BTreeMap::from([(2, 3.)]));

        // A level of such cells alone still has an elevation.
        let (tiles, elevation, geometry) = read(&cells[1..2], 3.)?;
        assert_eq!((tiles, elevation), (vec![0], 3.));
        assert!(geometry.elevations.is_empty() && geometry.mixed.is_empty());
        Ok(())
    }

    #[test]
    fn drawn_walls_take_their_rooms_from_the_room_graph() {
        let graph = |points: &[[f32; 3]], edges: &[(u32, [u32; 2], [u32; 2])]| lot::Walls {
            grid_size: [6, 6],
            kind: 0,
            vertices: (0..)
                .zip(points)
                .map(|(id, &[x, z, floor])| {
                    let vertex = lot::WallVertex {
                        position: [x, z],
                        floor: floor as i32,
                    };
                    (id, vertex)
                })
                .collect(),
            labels: Vec::new(),
            edges: edges
                .iter()
                .map(|&(id, vertices, labels)| lot::WallEdge {
                    id,
                    vertices,
                    labels,
                })
                .collect(),
        };
        let rooms = graph(
            &[
                [1., 1., 0.],
                [2., 1., 0.],
                [2., 2., 0.],
                [1., 1., 1.],
                [2., 1., 1.],
            ],
            &[
                (7, [0, 1], [0, 3]),
                (8, [2, 1], [4, 0]),
                (9, [3, 4], [5, 6]),
            ],
        );
        let drawn = graph(
            &[[2., 2., 0.], [2., 1., 0.], [1., 1., 0.], [3., 1., 0.]],
            &[
                (7, [1, 0], [0; 2]),
                (20, [2, 1], [0; 2]),
                (21, [1, 3], [0; 2]),
            ],
        );
        // Edge 7 runs against the room graph's edge 8; no room edge matches edge 21.
        assert_eq!(
            wall_side_rooms(&rooms, &drawn),
            BTreeMap::from([(7, [0, 4]), (20, [0, 3])])
        );
    }

    type Labels = BTreeMap<u32, [u32; 2]>;

    /// Reads a lot of two walls on a 5 by 5 grid; `rooms` is its room graph resource.
    /// Returns the walls' labels and the notes.
    fn walls_beside(rooms: Option<&[u8]>) -> Result<(Labels, Vec<String>)> {
        let (labels, notes, heights) = walls_of(catalog_wall::TYPE, rooms)?;
        assert!(heights
            .values()
            .all(|wall| wall.top == [3.; 2] && wall.half_wall.is_none()));
        Ok((labels, notes))
    }

    type Heights = BTreeMap<u32, WallHeights>;

    /// The same lot whose edges name a product of type `product`.
    fn walls_of(product: u32, rooms: Option<&[u8]>) -> Result<(Labels, Vec<String>, Heights)> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("oh-ui-walls-{}-{next}", std::process::id()));
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 5,
        };
        let wall = |group| Tgi {
            type_id: types::LOT_WALL,
            group,
            instance: 5,
        };
        let mut package = oh_dbpf::PackageWriter::new();
        let drawn = room_graph(&[[1., 1.], [2., 1.], [3., 1.]], &[[0, 1], [2, 1]], [0, 0]);
        package.add(wall(0x002e_7b1e), &drawn, false)?;
        if let Some(rooms) = rooms {
            package.add(wall(ROOM_WALL_GROUP), rooms, false)?;
        }
        let mut sides = [4u32, 2].map(u32::to_le_bytes).concat();
        for edge in [0u32, 1] {
            sides.extend(edge.to_le_bytes());
            sides.extend([1u16, 0, 0].map(u16::to_le_bytes).concat());
        }
        let sides_key = Tgi {
            type_id: types::LOT_WALL_ATTRIBUTES,
            group: 0x002f_dacf,
            instance: 5,
        };
        package.add(sides_key, &sides, false)?;
        let mut keys = vec![3, 0, 0];
        keys.extend([1, product, 0].map(u32::to_le_bytes).concat());
        keys.extend(9u64.to_le_bytes());
        keys.extend(1u16.to_le_bytes());
        package.add(lot::companion_key(key, types::LOT_KEYS), &keys, false)?;
        std::fs::write(&path, package.finish()?)?;

        let mut heights = [1u32, 6, 6, 2].map(u32::to_le_bytes).concat();
        for y in [0f32, 3.] {
            heights.extend([y; 36].map(f32::to_le_bytes).concat());
        }
        let mut spec = crate::lot_data::demo::courtyard();
        spec.size = [5, 5];
        spec.walls.clear();
        let (mut upper, mut labels) = (Vec::new(), BTreeMap::new());
        let mut wall_heights = BTreeMap::new();
        let (skipped, _, notes) = read_walls(
            &Package::open(&path)?,
            (key, 0),
            &lot::parse_height_grid(&heights)?,
            &mut spec,
            &mut upper,
            (&mut labels, &mut BTreeMap::new()),
            &mut wall_heights,
        )?;
        std::fs::remove_file(&path)?;
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(spec.walls.len(), 2);
        Ok((labels, notes, wall_heights))
    }

    #[test]
    fn a_fence_edge_is_read_as_a_low_wall_of_its_preset() -> Result<()> {
        let rooms = room_graph(&[[1., 1.], [2., 1.]], &[], [0; 2]);
        let (_, notes, heights) = walls_of(objd::build::FENCE, Some(&rooms))?;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(heights.len(), 2);
        for wall in heights.values() {
            assert_eq!((wall.bottom, wall.top), ([0.; 2], [1.025; 2]));
            assert_eq!(wall.half_wall.map(|key| key.instance), Some(9));
        }
        Ok(())
    }

    /// A wall graph resource on floor 0 whose edges all carry `labels`.
    fn room_graph(points: &[[f32; 2]], edges: &[[u32; 2]], labels: [u32; 2]) -> Vec<u8> {
        let mut words = vec![1, 0, 6, 6, 0, 0, 0, points.len() as u32];
        for (id, [x, z]) in (0..).zip(points) {
            words.extend([id, x.to_bits(), z.to_bits(), 0]);
        }
        words.extend([2, labels[0], labels[1], edges.len() as u32]);
        for (id, [from, to]) in (0..).zip(edges) {
            words.extend([id, *from, labels[0], *to, labels[1]]);
        }
        words.into_iter().flat_map(u32::to_le_bytes).collect()
    }

    #[test]
    fn a_read_wall_carries_the_rooms_of_the_room_graph() -> Result<()> {
        let both = room_graph(&[[1., 1.], [2., 1.], [3., 1.]], &[[0, 1], [1, 2]], [3, 7]);
        let (labels, notes) = walls_beside(Some(&both))?;
        assert_eq!(labels, BTreeMap::from([(0, [3, 7]), (1, [7, 3])]));
        assert!(notes.is_empty(), "{notes:?}");

        let one = room_graph(&[[1., 1.], [2., 1.]], &[[0, 1]], [3, 7]);
        let (labels, notes) = walls_beside(Some(&one))?;
        assert_eq!(labels, BTreeMap::from([(0, [3, 7]), (1, [0, 0])]));
        assert_eq!(notes, ["1 lot walls are not in the room graph"]);

        // The walls stay without a readable room graph.
        for rooms in [None, Some(&[9; 12][..])] {
            let (labels, notes) = walls_beside(rooms)?;
            assert_eq!(labels, BTreeMap::from([(0, [0, 0]), (1, [0, 0])]));
            assert!(
                notes[0].starts_with("Rooms beside the lot walls"),
                "{notes:?}"
            );
            assert_eq!(notes.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn platform_walls_rise_a_fixed_height_above_their_floor() -> Result<()> {
        let mut spec = crate::lot_data::demo::courtyard();
        spec.size = [5, 1];
        spec.levels.truncate(1);
        spec.walls.clear();
        let mut heights: Vec<_> = [1u32, 6, 2, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let floor: Vec<f32> = (0..12).map(|index| index as f32 * 0.5).collect();
        heights.extend(
            floor
                .iter()
                .copied()
                .chain([3.0; 12])
                .flat_map(f32::to_le_bytes),
        );
        let heights = lot::parse_height_grid(&heights)?;
        let vertex = |x: f32, floor| lot::WallVertex {
            position: [x, 0.],
            floor,
        };
        let graph = lot::Walls {
            grid_size: [6, 2],
            kind: 5,
            vertices: BTreeMap::from([
                (1, vertex(1., 0)),
                (2, vertex(2., 0)),
                (3, vertex(9., 0)),
                (4, vertex(2., 1)),
            ]),
            labels: Vec::new(),
            edges: [(7, [1, 2]), (8, [2, 3]), (9, [2, 4])]
                .map(|(id, vertices)| lot::WallEdge {
                    id,
                    vertices,
                    labels: [0; 2],
                })
                .into(),
        };
        let mut wall_heights = BTreeMap::new();
        let skipped = add_platform_walls(&graph, 0, &heights, &mut spec, &mut wall_heights);
        assert_eq!(skipped, 2);
        let id = PLATFORM_WALL_ID | 7;
        assert_eq!(
            spec.walls
                .iter()
                .map(|wall| (wall.id, wall.level, wall.from, wall.to))
                .collect::<Vec<_>>(),
            [(id, 0, [1, 0], [2, 0])]
        );
        let wall = wall_heights[&id];
        assert_eq!(wall.bottom, [1.0, 2.0]);
        assert_eq!(wall.top, [1.1875, 2.1875]);
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies save under OPENHOOD_SAVED_LOT_NHD"]
    fn saved_lot_flat_floors_keep_their_actual_height() -> Result<()> {
        let world = std::env::var_os("OPENHOOD_SAVED_LOT_NHD")
            .context("set OPENHOOD_SAVED_LOT_NHD to the Aurora Skies NHD")?;
        let mut lot = read_lot(
            Path::new(&world),
            "D063545B:00000000:AE66005049690AF0".parse()?,
        )?;
        let floor = lot
            .spec
            .floors
            .iter()
            .find(|floor| floor.level == 2 && floor.bounds.min == [30, 9])
            .context("missing authored floor cell [30, 9] on level 2")?;
        let id = floor.id;
        let levels = &lot.spec.levels;
        assert_eq!(
            levels
                .iter()
                .find(|level| level.id == 2)
                .map(|level| level.elevation),
            Some(3.0)
        );
        assert_eq!(
            lot.spec
                .floors
                .iter()
                .filter(|floor| floor.level == 2)
                .count(),
            1130
        );
        let finishes = apply_surface_finishes(
            &mut lot.spec,
            lot.catalog.finishes,
            lot.catalog.ground_floors,
        );
        assert_eq!(finishes.floors[&id].elevations, Some([0.75; 4]));
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies save under OPENHOOD_SAVED_LOT_NHD"]
    fn saved_community_lot_opens_like_a_residential_one() -> Result<()> {
        let world = std::env::var_os("OPENHOOD_SAVED_LOT_NHD")
            .context("set OPENHOOD_SAVED_LOT_NHD to the Aurora Skies NHD")?;
        let lot = read_lot(
            Path::new(&world),
            "D063545B:00000000:AE660050496908A0".parse()?,
        )?;
        assert!(!lot.spec.floors.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and the Monotone save under OPENHOOD_SAVED_MONOTONE_NHD"]
    fn saved_monotone_reads_save_versions_and_base_world_distance_model() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let base =
            PathBuf::from(&root).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let save = std::env::var_os("OPENHOOD_SAVED_MONOTONE_NHD").context(
            "set OPENHOOD_SAVED_MONOTONE_NHD to the Sunset Valley NHD of the Monotone save",
        )?;
        let key = "D063545B:00000000:6C11001BA64BDAF0".parse()?;
        let mut lot = read_lot_with_ground_context(Path::new(&save), key, Some(&base))?;
        let issues = lot.issues.join("\n");
        assert!(!issues.contains("unsupported"), "{issues}");
        assert!(!issues.contains("object placements"), "{issues}");
        assert!(
            issues.contains("Skipped 3 visual effect objects without geometry"),
            "{issues}"
        );
        assert_eq!(lot.spec.terrain.layers.len(), 4);
        assert!(lot.catalog.rooms.is_some());
        let install = oh_vfs::GameInstall::discover_with_user_content(Path::new(&root), None)?;
        let vfs = oh_vfs::Vfs::new(install.sources().to_vec())?;
        let roof = lot.catalog.roof.take().context("missing roof")?;
        let (roof_issues, _) = roof.apply(&mut lot.spec, &vfs);
        assert!(roof_issues.is_empty(), "{roof_issues:?}");
        // Without wall finishes the gable ends fall back to the distance model.
        let (gables, _) =
            roof.gable_walls(&mut lot.spec, &lot.catalog.upper_edges, &BTreeMap::new())?;
        assert!(!gables.walls.is_empty());
        assert!(gables.atlas.is_some());
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies save under OPENHOOD_SAVED_LOT_NHD"]
    fn saved_lot_room_lighting_finishes() -> Result<()> {
        use oh_world::lot_lighting::GLOBAL_DETAIL;
        use oh_world::lot_lighting_job::{LotLightingJob, FRAME_BUDGET};
        let world = std::env::var_os("OPENHOOD_SAVED_LOT_NHD")
            .context("set OPENHOOD_SAVED_LOT_NHD to the Aurora Skies NHD")?;
        let lot = read_lot(
            Path::new(&world),
            "D063545B:00000000:AE66005049690AF0".parse()?,
        )?;
        // The installed catalog is optional here: without it only the
        // catalog walls stored in the save are found.
        let vfs = std::env::var_os("OPENHOOD_GAME_DIR")
            .map(|game| -> Result<_> {
                let game = oh_vfs::GameInstall::discover_with_user_content(Path::new(&game), None)?;
                oh_vfs::Vfs::new(game.sources().to_vec())
            })
            .transpose()?;
        let roofs = match (&lot.catalog.roof, &vfs) {
            (Some(roof), Some(vfs)) => Some(roof.lighting_roofs(vfs)),
            _ => None,
        };
        let (levels, sunny, issues) = lot
            .catalog
            .rooms
            .context("rooms")?
            .lighting
            .finish(vfs.as_ref(), roofs.as_deref());
        eprintln!("room lighting issues: {}", issues.len());
        for issue in &issues {
            eprintln!("{issue}");
        }
        for level in &levels {
            eprintln!(
                "level {}: {} lights in {} rooms, {} occluders in {} rooms",
                level.level,
                level.lights.values().map(Vec::len).sum::<usize>(),
                level.lights.len(),
                level.occluders.len(),
                level.clusters.len(),
            );
        }
        let shown = lot.catalog.display_level;
        let levels_count = levels.len();
        let mut job = LotLightingJob::new(levels, &sunny, shown, true, GLOBAL_DETAIL);
        let start = std::time::Instant::now();
        let mut frames = 0;
        while job.readiness() != Status::Complete {
            job.frame(FRAME_BUDGET);
            frames += 1;
            assert!(frames < 1000, "room lighting never finished");
        }
        eprintln!(
            "room lighting complete after {frames} frames, {:?} (shown level {shown})",
            start.elapsed()
        );
        let maps = (0..levels_count)
            .filter_map(|level| job.basis_maps(level))
            .collect::<Vec<_>>();
        let lit = maps
            .iter()
            .flat_map(|maps| maps.iter())
            .flatten()
            .filter(|&&texel| texel != 0 && texel != 0xFF00_0000)
            .count();
        eprintln!(
            "directional maps: {} solvers, {lit} texels with light",
            maps.len()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies save under OPENHOOD_SAVED_LOT_NHD"]
    fn saved_lot_walls_meet_the_upper_slab() -> Result<()> {
        let world = std::env::var_os("OPENHOOD_SAVED_LOT_NHD")
            .context("set OPENHOOD_SAVED_LOT_NHD to the Aurora Skies NHD")?;
        let lot = read_lot(
            Path::new(&world),
            "D063545B:00000000:AE66005049690AF0".parse()?,
        )?;
        let walls = &lot.spec.walls;
        let supported = walls
            .iter()
            .filter(|wall| {
                wall.level == 2
                    && lot
                        .catalog
                        .wall_heights
                        .get(&wall.id)
                        .is_some_and(|heights| {
                            heights.bottom == [0.75; 2] && heights.top == [3.75; 2]
                        })
            })
            .count();
        let slab = lot
            .spec
            .floors
            .iter()
            .filter(|floor| floor.level == 3)
            .count();
        let slab_elevation = lot
            .spec
            .levels
            .iter()
            .find(|level| level.id == 3)
            .map(|level| level.elevation);
        println!(
            "walls={} slab_supports={supported} slab_cells={slab}",
            walls.len()
        );
        // 70 of them are platform walls.
        assert_eq!((walls.len(), supported, slab), (1463, 430, 603));
        // Fences of that storey are low walls and do not reach the slab.
        let fences = walls
            .iter()
            .filter(|wall| wall.level == 2)
            .filter_map(|wall| lot.catalog.wall_heights.get(&wall.id))
            .filter(|heights| {
                heights.half_wall.is_some() && heights.top == [0.75 + HALF_WALL_HEIGHT; 2]
            })
            .count();
        assert_eq!(fences, 22);
        assert_eq!(walls.iter().filter(|wall| wall.level == 0).count(), 38);
        assert_eq!(
            lot.catalog
                .wall_heights
                .values()
                .filter(|heights| heights.bottom[0] != heights.bottom[1]
                    || heights.top[0] != heights.top[1])
                .count(),
            62
        );
        assert_eq!(slab_elevation, Some(3.75));
        Ok(())
    }
}
