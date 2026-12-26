use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use bevy_ecs::component::Component;
use oh_dbpf::Tgi;
use oh_formats::types;
use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

pub(super) const VERSION: u32 = 1;
const GRID_LIMIT: u32 = 1024;
const HEIGHT_LIMIT: f32 = 10_000.;

/// DBPF resource key stored in canonical hexadecimal form in the JSON document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetKey(pub Tgi);

impl Serialize for AssetKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for AssetKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map(Self)
            .map_err(D::Error::custom)
    }
}

/// A half-open rectangle of cells on the X/Z grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridRect {
    pub min: [u32; 2],
    pub max: [u32; 2],
}

impl GridRect {
    fn valid(self, size: [u32; 2]) -> bool {
        (0..2).all(|axis| self.min[axis] < self.max[axis] && self.max[axis] <= size[axis])
    }

    fn includes(self, point: [f32; 2], scale: f32) -> bool {
        (0..2).all(|axis| {
            (self.min[axis] as f32 * scale..=self.max[axis] as f32 * scale).contains(&point[axis])
        })
    }
}

/// A reusable sRGB surface color and an optional texture resource.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialSpec {
    pub id: u32,
    pub color: [u8; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<AssetKey>,
}

/// A paint layer with either cell-corner or quarter-cell coverage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainLayer {
    pub material: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage_size: Option<[u32; 2]>,
    pub coverage: Vec<u8>,
}

/// Height samples in metres, with X varying fastest and Z increasing by row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainSpec {
    pub heights: Vec<f32>,
    pub material: u32,
    #[serde(default)]
    pub layers: Vec<TerrainLayer>,
}

/// An author-defined floor and its absolute elevation in metres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelSpec {
    pub id: u32,
    pub elevation: f32,
}

/// Room with bounds on one floor.
#[derive(Clone, Debug, PartialEq, Component, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomSpec {
    pub id: u32,
    pub level: u32,
    pub bounds: GridRect,
}

/// A rectangular opening, normalized along the wall and measured vertically in metres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opening {
    pub along: [f32; 2],
    pub vertical: [f32; 2],
}

/// A wall running between two grid vertices on a single floor.
#[derive(Clone, Debug, PartialEq, Component, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallSpec {
    pub id: u32,
    pub level: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<u32>,
    pub from: [u32; 2],
    pub to: [u32; 2],
    pub height: f32,
    pub material: u32,
    #[serde(default)]
    pub openings: Vec<Opening>,
}

/// A rectangular floor surface.
#[derive(Clone, Debug, PartialEq, Component, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorSpec {
    pub id: u32,
    pub level: u32,
    pub bounds: GridRect,
    pub material: u32,
}

/// Horizontal ridge axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Z,
}

/// Roof geometry declared in a lot document.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoofShape {
    Flat,
    Gable {
        axis: Axis,
        rise: f32,
    },
    /// Two roof planes extending past their supporting walls.
    GableSurface {
        axis: Axis,
        rise: f32,
        overhang: f32,
    },
}

/// An independently bounded roof with a vertical offset from its floor elevation.
#[derive(Clone, Debug, PartialEq, Component, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoofSpec {
    pub id: u32,
    pub level: u32,
    pub bounds: GridRect,
    pub offset: f32,
    pub material: u32,
    pub shape: RoofShape,
}

/// Placement of an object resource. Its Y coordinate is relative to its floor.
#[derive(Clone, Debug, PartialEq, Component, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectSpec {
    pub id: u32,
    pub level: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<u32>,
    pub model: AssetKey,
    pub position: [f32; 3],
    pub yaw: f32,
    /// Unit quaternion (x, y, z, w) applied before the yaw to an object that
    /// does not stand upright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt: Option<[f32; 4]>,
    #[serde(default = "unit_scale")]
    pub scale: f32,
}

fn unit_scale() -> f32 {
    1.0
}

/// Versioned authored lot and stable render-neutral snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LotSpec {
    pub version: u32,
    pub size: [u32; 2],
    pub cell_size: f32,
    pub terrain: TerrainSpec,
    pub materials: Vec<MaterialSpec>,
    #[serde(default)]
    pub levels: Vec<LevelSpec>,
    #[serde(default)]
    pub rooms: Vec<RoomSpec>,
    #[serde(default)]
    pub walls: Vec<WallSpec>,
    #[serde(default)]
    pub floors: Vec<FloorSpec>,
    #[serde(default)]
    pub roofs: Vec<RoofSpec>,
    #[serde(default)]
    pub objects: Vec<ObjectSpec>,
}

impl LotSpec {
    /// Reads and validates an authored JSON lot, then orders its entities by stable IDs.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let mut lot: Self = serde_json::from_slice(bytes).context("invalid lot JSON")?;
        lot.validate()?;
        lot.sort_by_id();
        Ok(lot)
    }

    /// Validates and serializes a lot in deterministic order.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut lot = self.clone();
        lot.sort_by_id();
        let mut bytes = serde_json::to_vec_pretty(&lot)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Checks ranges, author IDs, resource types and references internal to the lot.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "unsupported lot version {}",
            self.version
        );
        ensure!(
            self.size.into_iter().all(|n| (1..=GRID_LIMIT).contains(&n)),
            "invalid lot bounds"
        );
        ensure!(
            (0.001..=1000.).contains(&self.cell_size),
            "invalid cell size"
        );
        let samples = (self.size[0] as usize + 1) * (self.size[1] as usize + 1);
        ensure!(
            self.terrain.heights.len() == samples
                && self.terrain.heights.iter().copied().all(height),
            "invalid terrain height samples"
        );

        let materials = ids(self.materials.iter().map(|item| item.id), "material")?;
        let levels = ids(self.levels.iter().map(|item| item.id), "level")?;
        ids(self.rooms.iter().map(|item| item.id), "room")?;
        ids(self.walls.iter().map(|item| item.id), "wall")?;
        ids(self.floors.iter().map(|item| item.id), "floor")?;
        ids(self.roofs.iter().map(|item| item.id), "roof")?;
        ids(self.objects.iter().map(|item| item.id), "object")?;
        let rooms = self
            .rooms
            .iter()
            .map(|room| (room.id, room))
            .collect::<BTreeMap<_, _>>();

        for material in &self.materials {
            if let Some(texture) = material.texture {
                // The design tools compose the finish of a surface as a PNG.
                let images = [types::DDS, types::ADS, types::TXTC, types::IMAG_PNG];
                ensure!(
                    asset(texture, &images),
                    "invalid texture for material {}",
                    material.id
                );
            }
        }
        ensure!(
            materials.contains(&self.terrain.material),
            "missing terrain material {}",
            self.terrain.material
        );
        for (index, layer) in self.terrain.layers.iter().enumerate() {
            let full = self.size.map(|side| side * 4 + 1);
            let corners = self.size.map(|side| side + 1);
            let [width, depth] = layer.coverage_size.unwrap_or(corners);
            ensure!(
                ([width, depth] == corners || [width, depth] == full)
                    && layer.coverage.len() == (width * depth) as usize,
                "invalid coverage samples in terrain layer {index}"
            );
            ensure!(
                materials.contains(&layer.material),
                "missing material {} for terrain layer {index}",
                layer.material
            );
        }
        for level in &self.levels {
            ensure!(
                height(level.elevation),
                "invalid elevation for level {}",
                level.id
            );
        }
        for room in &self.rooms {
            ensure!(
                levels.contains(&room.level),
                "unknown level for room {}",
                room.id
            );
            ensure!(
                room.bounds.valid(self.size),
                "invalid bounds for room {}",
                room.id
            );
        }
        for wall in &self.walls {
            ensure!(
                levels.contains(&wall.level),
                "unknown level for wall {}",
                wall.id
            );
            ensure!(
                materials.contains(&wall.material),
                "unknown material for wall {}",
                wall.id
            );
            let in_lot = |p: [u32; 2]| (0..2).all(|axis| p[axis] <= self.size[axis]);
            ensure!(
                wall.from != wall.to && in_lot(wall.from) && in_lot(wall.to),
                "invalid endpoints for wall {}",
                wall.id
            );
            ensure!(
                positive_height(wall.height),
                "invalid height for wall {}",
                wall.id
            );
            if let Some(room) = related_room(&rooms, wall.room, wall.level)? {
                let in_room = |p: [u32; 2]| room.bounds.includes(p.map(|n| n as f32), 1.);
                ensure!(
                    in_room(wall.from) && in_room(wall.to),
                    "wall {} outside room {}",
                    wall.id,
                    room.id
                );
            }
            for (index, opening) in wall.openings.iter().enumerate() {
                ensure!(
                    interval(opening.along, 1.) && interval(opening.vertical, wall.height),
                    "invalid opening {index} on wall {}",
                    wall.id
                );
            }
        }
        for floor in &self.floors {
            ensure!(
                levels.contains(&floor.level),
                "unknown level for floor {}",
                floor.id
            );
            ensure!(
                materials.contains(&floor.material),
                "unknown material for floor {}",
                floor.id
            );
            ensure!(
                floor.bounds.valid(self.size),
                "invalid bounds for floor {}",
                floor.id
            );
        }
        for roof in &self.roofs {
            ensure!(
                levels.contains(&roof.level),
                "unknown level for roof {}",
                roof.id
            );
            ensure!(
                materials.contains(&roof.material),
                "unknown material for roof {}",
                roof.id
            );
            ensure!(
                roof.bounds.valid(self.size),
                "invalid bounds for roof {}",
                roof.id
            );
            ensure!(
                (0. ..=HEIGHT_LIMIT).contains(&roof.offset),
                "invalid offset for roof {}",
                roof.id
            );
            match roof.shape {
                RoofShape::Flat => {}
                RoofShape::Gable { rise, .. } => {
                    ensure!(positive_height(rise), "invalid rise for roof {}", roof.id);
                }
                RoofShape::GableSurface { rise, overhang, .. } => {
                    ensure!(
                        positive_height(rise) && positive_height(overhang),
                        "invalid slope or overhang for roof {}",
                        roof.id
                    );
                }
            }
        }
        for object in &self.objects {
            ensure!(
                levels.contains(&object.level),
                "unknown level for object {}",
                object.id
            );
            ensure!(
                asset(object.model, &[types::OBJD, types::MODL, types::MLOD]),
                "invalid model for object {}",
                object.id
            );
            let [x, y, z] = object.position;
            let footprint = [x, z];
            let lot_bounds = GridRect {
                min: [0, 0],
                max: self.size,
            };
            ensure!(
                lot_bounds.includes(footprint, self.cell_size) && height(y),
                "invalid position for object {}",
                object.id
            );
            ensure!(
                object.yaw.is_finite() && (0.001..=1000.).contains(&object.scale),
                "invalid transform for object {}",
                object.id
            );
            if let Some(room) = related_room(&rooms, object.room, object.level)? {
                ensure!(
                    room.bounds.includes(footprint, self.cell_size),
                    "object {} outside room {}",
                    object.id,
                    room.id
                );
            }
        }
        Ok(())
    }

    pub(super) fn sort_by_id(&mut self) {
        self.materials.sort_unstable_by_key(|item| item.id);
        self.levels.sort_unstable_by_key(|item| item.id);
        self.rooms.sort_unstable_by_key(|item| item.id);
        self.walls.sort_unstable_by_key(|item| item.id);
        self.floors.sort_unstable_by_key(|item| item.id);
        self.roofs.sort_unstable_by_key(|item| item.id);
        self.objects.sort_unstable_by_key(|item| item.id);
    }
}

fn ids(values: impl Iterator<Item = u32>, kind: &str) -> Result<BTreeSet<u32>> {
    let mut result = BTreeSet::new();
    for id in values {
        ensure!(result.insert(id), "duplicate {kind} ID {id}");
    }
    Ok(result)
}

fn related_room<'a>(
    rooms: &BTreeMap<u32, &'a RoomSpec>,
    room: Option<u32>,
    level: u32,
) -> Result<Option<&'a RoomSpec>> {
    let Some(id) = room else { return Ok(None) };
    let room = *rooms
        .get(&id)
        .with_context(|| format!("unknown room {id}"))?;
    ensure!(room.level == level, "room {id} is on a different level");
    Ok(Some(room))
}

fn height(value: f32) -> bool {
    (-HEIGHT_LIMIT..=HEIGHT_LIMIT).contains(&value)
}

fn positive_height(value: f32) -> bool {
    value > 0. && value <= HEIGHT_LIMIT
}

fn interval([start, end]: [f32; 2], max: f32) -> bool {
    0. <= start && start < end && end <= max
}

fn asset(AssetKey(key): AssetKey, types: &[u32]) -> bool {
    key.instance != 0 && types.contains(&key.type_id)
}
