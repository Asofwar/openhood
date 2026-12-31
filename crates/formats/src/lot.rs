use std::collections::{BTreeMap, BTreeSet};

use oh_dbpf::Tgi;

use crate::{
    rcol::{self, reader::Reader},
    types,
};

pub mod fence_posts;
/// Elevation samples and level selection for ordinary lots.
pub mod floors;
pub mod managers;
mod placements;
/// Ponds dug on ordinary lots.
pub mod ponds;
/// Curved pool edges on a saved lot.
pub mod pools;
pub mod room_grid;
pub mod rooms;
mod slots;
mod stairs;
pub mod stilts;
pub mod world_collision;
pub mod world_ground;
pub mod world_mesh;
pub mod world_roads;
pub use placements::{
    animation, parse_placement_prefix, parse_placements, without_trailer, AnimationSample,
    ModelBounds, ParentSlot, Placement, PlacementFootprint, PlacementLocation, PlacementPrefix,
    PlacementScript, PlacementTransform, Placements, PlantGroup, PlantInstance,
    ANIMATION_COMPONENT, SACS_COMPONENT,
};
pub use stairs::{
    move_modular_stairs, parse_modular_stair_groups, parse_modular_stairs, ModularRailing,
    ModularStairGroup, ModularStairPlacement, ModularStairPoint, ModularStyle, MODULAR_STAIRS_TYPE,
};

pub use slots::{
    parse_containment_slot_names, parse_routing_slots, parse_slot_table, SlotTable, StaticSlot,
    RSLT_TYPE,
};

/// A malformed or unconfirmed lot payload.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported {kind} version {version}")]
    Version { kind: &'static str, version: u32 },
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("truncated {0}")]
    Truncated(&'static str),
    /// The record has no length, so the reader cannot step over it.
    #[error("unknown animation controller {0:08X}")]
    UnknownController(u32),
    /// `offset` is the byte of the record table where reading stopped.
    #[error("lot object #{record} {object:016X}, component {hash:08X} v{version}, byte {offset} of the records: {source}")]
    Component {
        record: u32,
        object: u64,
        offset: usize,
        hash: u32,
        version: u16,
        source: Box<Error>,
    },
    #[error(transparent)]
    Input(rcol::Error),
    #[error(transparent)]
    Material(#[from] crate::character_materials::Error),
}

impl From<rcol::Error> for Error {
    fn from(error: rcol::Error) -> Self {
        match error {
            rcol::Error::Truncated(field) => Self::Truncated(field),
            error => Self::Input(error),
        }
    }
}

/// The description of a lot that gets one more level below its lowest one.
/// `height` is the lowest point of the floor of that level.
pub fn description_with_level_below(bytes: &[u8], height: f32) -> Result<Vec<u8>, Error> {
    let lowest = parse_description(bytes)?.level_range[0];
    let mut reader = Reader::new(bytes, "LDES common fields");
    let version = u16::from_le_bytes(reader.array()?);
    reader.skip(24)?;
    skip_utf16(&mut reader)?;
    // Eight bytes of newer versions, the position, the heading and the size.
    reader.skip(8 * usize::from(version >= 32) + 24)?;
    let at = bytes.len() - reader.remaining().len();
    let next = lowest.checked_sub(1).ok_or(Error::Invalid("LDES levels"))?;
    let mut data = bytes.to_vec();
    data[at..at + 4].copy_from_slice(&next.to_le_bytes());
    // The bounds of the heights follow both levels.
    data[at + 8..at + 12].copy_from_slice(&height.to_le_bytes());
    Ok(data)
}

/// The stable fields of an LDES version whose layout has been confirmed.
#[derive(Debug, Default)]
pub struct Description<'a> {
    pub version: u16,
    pub origin: [f32; 3],
    pub heading: f32,
    pub dimensions: [u32; 2],
    /// Minimum and maximum levels, inclusive.
    pub level_range: [i32; 2],
    /// Level the lot was shown at when saved (the display level), as stored:
    /// not clamped to `level_range`.
    pub display_level: i32,
    pub class: u32,
    /// Residential or commercial subtype, as TS3W keeps it: a lot saved before
    /// version 62 with a residential subtype above 4 is a houseboat of subtype 0.
    pub subtype: Option<u32>,
    /// The lot's Beautiful Vista value, stored independently of its price.
    pub beautiful_vista: f32,
    /// Property adjustment before truncation in the final furnished total.
    pub additional_property_value: f32,
    /// Whether build and buy modes are allowed on the lot (true before version 34).
    pub build_buy_enabled: bool,
    pub houseboat: bool,
    /// Stored STBL identifiers for name, description and address.
    pub text_ids: [u64; 3],
    /// Localization keys of the lot name, description and street address, in that order.
    pub text_keys: [String; 3],
    /// Version-specific bytes after the common valuation fields.
    pub tail: &'a [u8],
}

/// Reads the common descriptor through the valuation fields without interpreting its tail.
pub fn parse_description(bytes: &[u8]) -> Result<Description<'_>, Error> {
    let mut reader = Reader::new(bytes, "LDES common fields");
    let version = u16::from_le_bytes(reader.array()?);
    if !matches!(
        version,
        31 | 32 | 35 | 38 | 39 | 43 | 44 | 45 | 56 | 57 | 65 | 67 | 69
    ) {
        return Err(Error::Version {
            kind: "LDES",
            version: u32::from(version),
        });
    }
    let text_ids = [
        u64::from_le_bytes(reader.array()?),
        u64::from_le_bytes(reader.array()?),
        u64::from_le_bytes(reader.array()?),
    ];
    skip_utf16(&mut reader)?;
    if version >= 32 {
        reader.skip(8)?;
    }
    let [x, y, z, heading] = [
        float(&mut reader)?,
        float(&mut reader)?,
        float(&mut reader)?,
        float(&mut reader)?,
    ];
    let dimensions = [reader.word()?, reader.word()?];
    if dimensions.contains(&0) {
        return Err(Error::Invalid("LDES dimensions"));
    }
    let level_range = [
        i32::from_le_bytes(reader.array()?),
        i32::from_le_bytes(reader.array()?),
    ];
    reader.skip(8)?;
    let display_level = i32::from_le_bytes(reader.array()?);
    reader.skip(4)?;
    let text_keys = [
        read_utf16(&mut reader)?,
        read_utf16(&mut reader)?,
        read_utf16(&mut reader)?,
    ];
    let class = reader.word()?;
    let mut subtype = if version >= 35 {
        Some(reader.word()?)
    } else {
        None
    };
    let beautiful_vista = f32::from_bits(reader.word()?);
    let additional_property_value = f32::from_bits(reader.word()?);
    reader.skip(4)?;
    let tail = reader.remaining();
    let mut flags = Reader::new(tail, "LDES lot flags");
    let build_buy_enabled = version < 34 || flags.take(1)?[0] != 0;
    flags.skip(if version >= 43 { 8 } else { 0 })?;
    flags.skip(usize::from(version >= 58) + if version >= 60 { 4 } else { 0 })?;
    let houseboat = if version >= 62 {
        flags.take(1)?[0] != 0
    } else if class == 0 && subtype.is_some_and(|value| value > 4) {
        subtype = Some(0);
        true
    } else {
        false
    };
    Ok(Description {
        version,
        origin: [x, y, z],
        heading,
        dimensions,
        level_range,
        display_level,
        class,
        subtype,
        beautiful_vista,
        additional_property_value,
        build_buy_enabled,
        houseboat,
        text_ids,
        text_keys,
        tail,
    })
}

fn skip_utf16(reader: &mut Reader<'_>) -> Result<(), Error> {
    let count = reader.count()?;
    reader.skip_items(count, 2)?;
    Ok(())
}

fn read_utf16(reader: &mut Reader<'_>) -> Result<String, Error> {
    let count = reader.count()?;
    let bytes = reader.take(
        count
            .checked_mul(2)
            .ok_or(Error::Invalid("LDES text length"))?,
    )?;
    let units = bytes
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| Error::Invalid("LDES text"))
}

fn float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    finite_float(reader, "LDES coordinate or heading")
}

fn finite_float(reader: &mut Reader<'_>, field: &'static str) -> Result<f32, Error> {
    let value = f32::from_bits(reader.word()?);
    if !value.is_finite() {
        return Err(Error::Invalid(field));
    }
    Ok(value)
}

/// A roof definition and its unresolved material ordinals.
#[derive(Debug)]
pub struct Roof {
    pub material_refs: [u16; 2],
    /// Default roof height parameter, as stored.
    pub default_height: f32,
    /// Ordinal of the pagoda profiles within each tuning section.
    pub pagoda_curve: u32,
    /// Direction of the ordinary gable ridge when both sides have equal length.
    pub square_ridge_x: bool,
    pub pieces: Vec<RoofPiece>,
}

/// One directed roof footprint in lot coordinates, with floors as stored.
#[derive(Debug)]
pub struct RoofPiece {
    pub id: u32,
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub floors: [i32; 2],
    pub shape_ref: u16,
    /// Per-piece roof height parameter, as stored.
    pub height: f32,
}

/// Reads versions four through six of roof definitions with 34-byte pieces.
pub fn parse_roof(bytes: &[u8]) -> Result<Roof, Error> {
    const PIECE_SIZE: usize = 34;
    let mut reader = Reader::new(bytes, "roof definition");
    let version = reader.word()?;
    if !(4..=6).contains(&version) {
        return Err(Error::Version {
            kind: "roof",
            version,
        });
    }
    let material_refs = [
        u16::from_le_bytes(reader.array()?),
        u16::from_le_bytes(reader.array()?),
    ];
    let default_height = roof_float(&mut reader)?;
    let pagoda_curve = if version >= 5 { reader.word()? } else { 0 };
    reader.skip(4)?;
    let square_ridge_x = reader.array::<1>()?[0] != 0;
    if version == 6 && reader.array::<1>()?[0] != 0 {
        reader.skip(6)?;
    }
    let count = reader.count()?;
    if count.checked_mul(PIECE_SIZE) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("roof piece table length"));
    }
    let mut pieces = Vec::with_capacity(count);
    for _ in 0..count {
        let id = reader.word()?;
        let start = [roof_float(&mut reader)?, roof_float(&mut reader)?];
        let start_floor = i32::from_le_bytes(reader.array()?);
        let end = [roof_float(&mut reader)?, roof_float(&mut reader)?];
        let end_floor = i32::from_le_bytes(reader.array()?);
        let shape_ref = u16::from_le_bytes(reader.array()?);
        let height = roof_float(&mut reader)?;
        pieces.push(RoofPiece {
            id,
            start,
            end,
            floors: [start_floor, end_floor],
            shape_ref,
            height,
        });
    }
    Ok(Roof {
        material_refs,
        default_height,
        pagoda_curve,
        square_ridge_x,
        pieces,
    })
}

fn roof_float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    finite_float(reader, "roof coordinate or height")
}

/// A lot wall graph with explicit vertex IDs, per-vertex floors and opaque edge labels.
#[derive(Debug)]
pub struct Walls {
    pub grid_size: [u32; 2],
    /// The graph discriminator stored in the header.
    pub kind: u32,
    pub vertices: BTreeMap<u32, WallVertex>,
    pub labels: Vec<u32>,
    pub edges: Vec<WallEdge>,
}

/// A point in a wall graph's lot-local coordinate system.
#[derive(Debug)]
pub struct WallVertex {
    pub position: [f32; 2],
    pub floor: i32,
}

/// A connection between two wall vertices with one label per direction.
#[derive(Debug)]
pub struct WallEdge {
    pub id: u32,
    pub vertices: [u32; 2],
    pub labels: [u32; 2],
}

/// The three stored attributes of a wall edge in a companion edge table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WallEdgeAttributes {
    /// Ordinal of the edge's catalog wall key in the lot key table.
    pub metadata: u16,
    /// Finish records of the first and second side.
    pub sides: [u16; 2],
}

/// Reads a version-four wall edge attribute table keyed by the wall graph's edge IDs.
pub fn parse_wall_edge_attributes(
    bytes: &[u8],
) -> Result<BTreeMap<u32, WallEdgeAttributes>, Error> {
    let mut reader = Reader::new(bytes, "lot wall edge attributes");
    let version = reader.word()?;
    if version != 4 {
        return Err(Error::Version {
            kind: "lot wall edge attributes",
            version,
        });
    }
    let mut rows = table(&mut reader, 10, "wall edge attribute count")?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("wall edge attributes trailing bytes"));
    }
    let mut attributes = BTreeMap::new();
    while !rows.remaining().is_empty() {
        let edge = rows.word()?;
        let metadata = u16::from_le_bytes(rows.array()?);
        let sides = [
            u16::from_le_bytes(rows.array()?),
            u16::from_le_bytes(rows.array()?),
        ];
        if attributes
            .insert(edge, WallEdgeAttributes { metadata, sides })
            .is_some()
        {
            return Err(Error::Invalid("duplicate wall edge attributes"));
        }
    }
    Ok(attributes)
}

/// Reads a version-one wall graph and checks every endpoint and label reference.
pub fn parse_walls(bytes: &[u8]) -> Result<Walls, Error> {
    let mut reader = Reader::new(bytes, "lot wall graph");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "lot walls",
            version,
        });
    }
    reader.skip(4)?;
    let grid_size = [reader.word()?, reader.word()?];
    if grid_size.iter().any(|&size| size < 2) {
        return Err(Error::Invalid("wall grid dimensions"));
    }
    let kind = reader.word()?;
    reader.skip(8)?;
    let mut vertex_data = table(&mut reader, 16, "wall vertex table")?;
    let mut vertices = BTreeMap::new();
    while !vertex_data.remaining().is_empty() {
        let id = vertex_data.word()?;
        let position = [
            finite_float(&mut vertex_data, "wall position")?,
            finite_float(&mut vertex_data, "wall position")?,
        ];
        let floor = i32::from_le_bytes(vertex_data.array()?);
        if vertices
            .insert(id, WallVertex { position, floor })
            .is_some()
        {
            return Err(Error::Invalid("duplicate wall vertex ID"));
        }
    }
    let mut label_data = table(&mut reader, 4, "wall label table")?;
    let mut labels = Vec::with_capacity(label_data.remaining().len() / 4);
    while !label_data.remaining().is_empty() {
        labels.push(label_data.word()?);
    }
    let known_labels: BTreeSet<_> = labels.iter().copied().collect();
    let mut edge_data = table(&mut reader, 20, "wall edge table")?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("wall graph trailing bytes"));
    }
    let mut edges = Vec::with_capacity(edge_data.remaining().len() / 20);
    while !edge_data.remaining().is_empty() {
        let id = edge_data.word()?;
        let first = edge_data.word()?;
        let first_label = edge_data.word()?;
        let second = edge_data.word()?;
        let second_label = edge_data.word()?;
        if !vertices.contains_key(&first) || !vertices.contains_key(&second) {
            return Err(Error::Invalid("wall vertex reference"));
        }
        if !known_labels.contains(&first_label) || !known_labels.contains(&second_label) {
            return Err(Error::Invalid("wall label reference"));
        }
        edges.push(WallEdge {
            id,
            vertices: [first, second],
            labels: [first_label, second_label],
        });
    }
    Ok(Walls {
        grid_size,
        kind,
        vertices,
        labels,
        edges,
    })
}

fn table<'a>(
    reader: &mut Reader<'a>,
    width: usize,
    field: &'static str,
) -> Result<Reader<'a>, Error> {
    let length = reader
        .count()?
        .checked_mul(width)
        .ok_or(Error::Invalid(field))?;
    Ok(Reader::new(reader.take(length)?, field))
}

/// A rectangular grid of stored elevations for consecutive lot levels.
#[derive(Debug)]
pub struct HeightGrid<'a> {
    pub size: [u32; 2],
    pub levels: u32,
    planes: &'a [u8],
}

impl HeightGrid<'_> {
    /// Iterates the stored float heights for one level in file order.
    pub fn level(&self, level: u32) -> Option<impl Iterator<Item = f32> + '_> {
        if level >= self.levels {
            return None;
        }
        let bytes_per_level = self.planes.len() / self.levels as usize;
        let start = bytes_per_level * level as usize;
        let values = self.planes.get(start..start + bytes_per_level)?;
        Some(
            values
                .chunks_exact(4)
                .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        )
    }

    /// Reads a vertex from the native grid, where Z varies fastest.
    pub fn sample(&self, level: u32, x: u32, z: u32) -> Option<f32> {
        let index = grid_index(self.size, self.levels, level, x, z)?.checked_mul(4)?;
        let bytes = self.planes.get(index..)?.first_chunk()?;
        Some(f32::from_le_bytes(*bytes))
    }
}

/// Reads a version-one float lot grid from the floor-height group.
pub fn parse_height_grid(bytes: &[u8]) -> Result<HeightGrid<'_>, Error> {
    let (size, levels, planes) = grid(bytes, 4, "lot height grid")?;
    if planes
        .chunks_exact(4)
        .any(|bytes| !f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).is_finite())
    {
        return Err(Error::Invalid("nonfinite lot height"));
    }
    Ok(HeightGrid {
        size,
        levels,
        planes,
    })
}

/// Stored flags for each floor cell, with Z varying fastest within a level.
#[derive(Debug)]
pub struct FloorFlags<'a> {
    pub size: [u32; 2],
    pub levels: u32,
    bytes: &'a [u8],
}

impl FloorFlags<'_> {
    pub fn sample(&self, level: u32, x: u32, z: u32) -> Option<u8> {
        let index = grid_index(self.size, self.levels, level, x, z)?;
        self.bytes.get(index).copied()
    }
}

/// Reads the floor manager's version-one cell flags.
pub fn parse_floor_flags(bytes: &[u8]) -> Result<FloorFlags<'_>, Error> {
    let (size, levels, bytes) = grid(bytes, 1, "lot floor flags")?;
    Ok(FloorFlags {
        size,
        levels,
        bytes,
    })
}

/// Puddle coverage accompanying the state byte for a floor cell.
pub struct PuddleMask<'a> {
    size: [u32; 2],
    levels: u32,
    bytes: &'a [u8],
}

impl<'a> PuddleMask<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (size, levels, bytes) = grid(bytes, 2, "lot puddle masks")?;
        Ok(Self {
            size,
            levels,
            bytes,
        })
    }

    pub fn sample(&self, level: u32, x: u32, z: u32) -> Option<u16> {
        let index = grid_index(self.size, self.levels, level, x, z)?.checked_mul(2)?;
        Some(u16::from_le_bytes(*self.bytes.get(index..)?.first_chunk()?))
    }
}

/// Four stored finish indices per vertex in the floor pattern grid.
#[derive(Debug)]
pub struct FloorPatterns<'a> {
    pub size: [u32; 2],
    pub levels: u32,
    bytes: &'a [u8],
}

impl FloorPatterns<'_> {
    /// Reads the four indices at a coordinate, with Z varying fastest.
    pub fn sample(&self, level: u32, x: u32, z: u32) -> Option<[u16; 4]> {
        let index = grid_index(self.size, self.levels, level, x, z)?.checked_mul(8)?;
        let &[a, b, c, d, e, f, g, h] = self.bytes.get(index..)?.first_chunk()?;
        Some([
            u16::from_le_bytes([a, b]),
            u16::from_le_bytes([c, d]),
            u16::from_le_bytes([e, f]),
            u16::from_le_bytes([g, h]),
        ])
    }
}

pub fn parse_floor_patterns(bytes: &[u8]) -> Result<FloorPatterns<'_>, Error> {
    let (size, levels, bytes) = grid(bytes, 8, "lot floor pattern grid")?;
    Ok(FloorPatterns {
        size,
        levels,
        bytes,
    })
}

/// Construction key ordinals selected by a local finish index.
#[derive(Debug, PartialEq, Eq)]
pub struct FinishPaletteEntry<const N: usize> {
    pub key_ordinals: [u16; N],
    pub use_count: u32,
}

/// Sparse palette bindings shared by floor trims and fences. Each row
/// selects a local palette index for one graph edge.
pub fn parse_edge_finishes(bytes: &[u8]) -> Result<BTreeMap<u32, u16>, Error> {
    const KIND: &str = "lot edge finishes";
    let mut reader = Reader::new(bytes, KIND);
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: KIND,
            version,
        });
    }
    let mut rows = table(&mut reader, 8, KIND)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid(KIND));
    }
    let mut entries = BTreeMap::new();
    while !rows.remaining().is_empty() {
        let edge = rows.word()?;
        let index = u16::try_from(rows.word()?).map_err(|_| Error::Invalid(KIND))?;
        if entries.insert(edge, index).is_some() {
            return Err(Error::Invalid(KIND));
        }
    }
    Ok(entries)
}

/// Reads a version-two palette of wall compositor or preset keys.
pub fn parse_wall_finish_palette(
    bytes: &[u8],
) -> Result<BTreeMap<u16, FinishPaletteEntry<1>>, Error> {
    finish_palette(bytes, 2, "lot wall finish palette")
}

/// Reads the version-four palette of floor catalogue, compositor and preset keys.
pub fn parse_floor_finish_palette(
    bytes: &[u8],
) -> Result<BTreeMap<u16, FinishPaletteEntry<4>>, Error> {
    finish_palette(bytes, 4, "lot floor finish palette")
}

fn finish_palette<const N: usize>(
    bytes: &[u8],
    expected_version: u32,
    kind: &'static str,
) -> Result<BTreeMap<u16, FinishPaletteEntry<N>>, Error> {
    let mut reader = Reader::new(bytes, kind);
    let version = reader.word()?;
    if version != expected_version {
        return Err(Error::Version { kind, version });
    }
    reader.skip(16)?;
    let mut rows = table(&mut reader, 2 * N + 8, kind)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid(kind));
    }
    let mut entries = BTreeMap::new();
    while !rows.remaining().is_empty() {
        let mut key_ordinals = [0; N];
        for ordinal in &mut key_ordinals {
            *ordinal = u16::from_le_bytes(rows.array()?);
        }
        let index = u16::try_from(rows.word()?).map_err(|_| Error::Invalid(kind))?;
        let use_count = rows.word()?;
        let entry = FinishPaletteEntry {
            key_ordinals,
            use_count,
        };
        if index == 0 || entries.insert(index, entry).is_some() {
            return Err(Error::Invalid(kind));
        }
    }
    Ok(entries)
}

fn grid_index([width, depth]: [u32; 2], levels: u32, level: u32, x: u32, z: u32) -> Option<usize> {
    if level >= levels || x >= width || z >= depth {
        return None;
    }
    ((level as usize)
        .checked_mul(width as usize)?
        .checked_add(x as usize)?)
    .checked_mul(depth as usize)?
    .checked_add(z as usize)
}

fn grid<'a>(
    bytes: &'a [u8],
    value_bytes: usize,
    field: &'static str,
) -> Result<([u32; 2], u32, &'a [u8]), Error> {
    let mut reader = Reader::new(bytes, field);
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: field,
            version,
        });
    }
    let size = [reader.word()?, reader.word()?];
    let levels = reader.word()?;
    let Some(plane_bytes) = size.iter().try_fold(value_bytes, |product, &value| {
        product.checked_mul(value as usize)
    }) else {
        return Err(Error::Invalid(field));
    };
    let planes = reader.remaining();
    if plane_bytes == 0
        || levels == 0
        || plane_bytes.checked_mul(levels as usize) != Some(planes.len())
    {
        return Err(Error::Invalid(field));
    }
    Ok((size, levels, planes))
}

/// Key ordinals shared by the construction or object resources of one lot.
#[derive(Debug)]
pub struct KeyTable<'a> {
    pub keys: BTreeMap<u16, Tgi>,
    pub tail: &'a [u8],
}

/// Reads a lot key table without interpreting its trailing index lists.
/// Version 2 lacks the service byte before the records.
pub fn parse_key_table(bytes: &[u8]) -> Result<KeyTable<'_>, Error> {
    let mut reader = Reader::new(bytes, "lot key table");
    let version = u16::from_le_bytes(reader.array()?);
    match version {
        2 => {}
        3 => reader.skip(1)?,
        _ => {
            return Err(Error::Version {
                kind: "lot key table",
                version: u32::from(version),
            })
        }
    }
    let mut rows = table(&mut reader, 18, "lot key records")?;
    let mut keys = BTreeMap::new();
    while !rows.remaining().is_empty() {
        let key = Tgi {
            type_id: rows.word()?,
            group: rows.word()?,
            instance: u64::from_le_bytes(rows.array()?),
        };
        let ordinal = u16::from_le_bytes(rows.array()?);
        if keys.insert(ordinal, key).is_some() {
            return Err(Error::Invalid("duplicate lot key ordinal"));
        }
    }
    Ok(KeyTable {
        keys,
        tail: reader.remaining(),
    })
}

/// Reads a key table whose bytes the caller edits. Edits rely on the offsets
/// of version 3, so an older table is refused.
pub fn parse_editable_key_table(bytes: &[u8]) -> Result<KeyTable<'_>, Error> {
    if bytes.starts_with(&2u16.to_le_bytes()) {
        return Err(Error::Version {
            kind: "editable lot key table",
            version: 2,
        });
    }
    parse_key_table(bytes)
}

/// An ordered terrain texture reference and its stored coverage count.
#[derive(Debug)]
pub struct TerrainLayer {
    pub texture_ref: u16,
    pub coverage_count: u32,
}

/// Terrain layer references and the values that follow them.
#[derive(Debug)]
pub struct TerrainLayers {
    /// 12, 13 or 14 in world files, 14 in saved neighborhoods.
    pub version: u32,
    pub layers: Vec<TerrainLayer>,
    /// The first and last words after the records, present in all three versions.
    pub trailer: [u32; 2],
    /// Version 14 keeps line segments between the trailer words. The original
    /// rebuilds them from the ground of a submerged lot for older versions.
    /// Each end is a tile corner: x, z and level.
    pub segments: Vec<[[u8; 3]; 2]>,
}

/// Reads the terrain texture list stored with a lot in a world or a save.
pub fn parse_terrain_layers(bytes: &[u8]) -> Result<TerrainLayers, Error> {
    let mut reader = Reader::new(bytes, "lot terrain layer header");
    let version = reader.word()?;
    if !matches!(version, 12..=14) {
        return Err(Error::Version {
            kind: "lot terrain layers",
            version,
        });
    }
    let mut rows = table(&mut reader, 6, "lot terrain layer records")?;
    let mut layers = Vec::with_capacity(rows.remaining().len() / 6);
    while !rows.remaining().is_empty() {
        layers.push(TerrainLayer {
            texture_ref: u16::from_le_bytes(rows.array()?),
            coverage_count: rows.word()?,
        });
    }
    let first = reader.word()?;
    let mut segments = Vec::new();
    if version == 14 {
        let mut pairs = table(&mut reader, 8, "lot terrain segments")?;
        while !pairs.remaining().is_empty() {
            segments.push([lot_corner(pairs.word()?), lot_corner(pairs.word()?)]);
        }
    }
    let trailer = [first, reader.word()?];
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("lot terrain layer trailer"));
    }
    Ok(TerrainLayers {
        version,
        layers,
        trailer,
        segments,
    })
}

/// Unpacks a tile corner. The original keeps the low byte of each field.
fn lot_corner(word: u32) -> [u8; 3] {
    [word as u8, (word >> 12) as u8, (word >> 24) as u8]
}

const SOLID_MASK_BLOCK: u16 = 0x8000;

/// Four-by-four terrain mask blocks with uniform blocks stored separately.
#[derive(Debug)]
pub struct TerrainMask<'a> {
    pub size: [u32; 2],
    selectors_le: &'a [u8],
    selector_width: usize,
    blocks: &'a [u8],
    uniform_values: &'a [u8],
}

impl TerrainMask<'_> {
    /// Returns the number of blocks with individually stored samples.
    pub fn explicit_blocks(&self) -> usize {
        self.blocks.len() / 16
    }

    /// Returns a block's samples in stored order, including uniform blocks.
    pub fn block(&self, index: usize) -> Option<[u8; 16]> {
        let offset = index.checked_mul(self.selector_width)?;
        let bytes = self.selectors_le.get(offset..)?;
        let (selector, solid) = if self.selector_width == 4 {
            (u32::from_le_bytes(*bytes.first_chunk()?), 1 << 31)
        } else {
            (
                u32::from(u16::from_le_bytes(*bytes.first_chunk()?)),
                u32::from(SOLID_MASK_BLOCK),
            )
        };
        if selector & solid != 0 {
            Some([*self.uniform_values.get(index)?; 16])
        } else {
            self.blocks
                .get((selector as usize).checked_mul(16)?..)?
                .first_chunk::<16>()
                .copied()
        }
    }

    /// Samples a mask vertex in lot-grid order, ignoring padding at the edges.
    pub fn sample(&self, x: u32, z: u32) -> Option<u8> {
        if x >= self.size[0] || z >= self.size[1] {
            return None;
        }
        let blocks_per_row = self.size[0].div_ceil(4) as usize;
        let block = (z as usize / 4)
            .checked_mul(blocks_per_row)?
            .checked_add(x as usize / 4)?;
        let sample = (z as usize % 4) * 4 + x as usize % 4;
        Some(self.block(block)?[sample])
    }
}

/// Validates the dimensions and section boundaries of a version-one terrain mask.
pub fn parse_terrain_mask(bytes: &[u8]) -> Result<TerrainMask<'_>, Error> {
    terrain_mask(bytes, 2)
}

/// The world's surface map uses four-byte selectors. Validate each explicit
/// block when sampled so a single point query does not scan the entire world.
pub fn parse_world_surface_mask(bytes: &[u8]) -> Result<TerrainMask<'_>, Error> {
    terrain_mask(bytes, 4)
}

fn terrain_mask(bytes: &[u8], selector_width: usize) -> Result<TerrainMask<'_>, Error> {
    let mut reader = Reader::new(bytes, "lot terrain mask");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "lot terrain mask",
            version,
        });
    }
    let size = [reader.word()?, reader.word()?];
    let [columns, rows] = size.map(|extent| extent.div_ceil(4) as usize);
    let count = columns
        .checked_mul(rows)
        .filter(|&count| count > 0)
        .ok_or(Error::Invalid("lot terrain mask dimensions"))?;
    let compressed_bytes = reader.count()?;
    let selector_bytes = count
        .checked_mul(selector_width)
        .ok_or(Error::Invalid("lot terrain selectors"))?;
    let selectors_le = reader.take(selector_bytes)?;
    // One uniform value per block precedes the explicit sample blocks.
    let uniform_values = reader.take(count)?;
    let blocks = reader.take(compressed_bytes)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("lot terrain mask trailing bytes"));
    }
    if blocks.len() % 16 != 0
        || (selector_width == 2
            && selectors_le.chunks_exact(2).any(|selector| {
                let index = u16::from_le_bytes([selector[0], selector[1]]);
                index & SOLID_MASK_BLOCK == 0 && usize::from(index) >= blocks.len() / 16
            }))
    {
        return Err(Error::Invalid("lot terrain block reference"));
    }
    Ok(TerrainMask {
        size,
        selectors_le,
        selector_width,
        blocks,
        uniform_values,
    })
}

/// A compositor section-one entry and its referenced rule IDs.
#[derive(Debug)]
pub struct CompositorEntry {
    pub external_ordinal: u16,
    pub pattern_size: u32,
    pub part_type: u32,
    pub rules: Vec<u32>,
}

/// Stable compositor header and first reference section.
#[derive(Debug)]
pub struct Compositor {
    pub version: u32,
    pub marker: u32,
    pub entries: Vec<CompositorEntry>,
}

/// Reads indexed compositor entries. The later sections remain opaque.
pub fn parse_compositor(bytes: &[u8]) -> Result<Compositor, Error> {
    let (mut prefix, marker, _) = compositor_sections(bytes)?;
    let entries = read_compositor_directory(&mut prefix)?;
    prefix.skip(4)?; // The next section starts with an entry count.
    Ok(Compositor {
        version: 5,
        marker,
        entries,
    })
}

fn compositor_sections(bytes: &[u8]) -> Result<(Reader<'_>, u32, Reader<'_>), Error> {
    let mut header = Reader::new(bytes, "wall/floor compositor header");
    let version = header.word()?;
    if version != 5 {
        return Err(Error::Version {
            kind: "wall/floor compositor",
            version,
        });
    }
    let offset = header
        .count()?
        .checked_sub(8)
        .ok_or(Error::Invalid("compositor section offset"))?;
    let prefix = Reader::new(header.take(offset)?, "compositor entry directory");
    let marker = header.word()?;
    if !matches!(marker, 1 | 2) {
        return Err(Error::Invalid("compositor section marker"));
    }
    let size = header.count()?;
    if size != header.remaining().len() {
        return Err(Error::Invalid("compositor section size"));
    }
    Ok((prefix, marker, header))
}

fn read_compositor_directory(prefix: &mut Reader<'_>) -> Result<Vec<CompositorEntry>, Error> {
    let mut entries = Vec::new();
    for _ in 0..prefix.count()? {
        let external_ordinal = u16::from_le_bytes(prefix.array()?);
        if prefix.word()? != 8 {
            return Err(Error::Invalid("compositor entry kind"));
        }
        let size = prefix.count()?;
        let mut entry = Reader::new(prefix.take(size)?, "compositor reference entry");
        entry.skip(1)?;
        let pattern_size = entry.word()?;
        let part_type = entry.word()?;
        entry.skip(1)?;
        let count = entry.count()?;
        entry.skip(1)?;
        if count.checked_mul(4) != Some(entry.remaining().len()) {
            return Err(Error::Invalid("compositor rule count"));
        }
        let rules = (0..count)
            .map(|_| entry.word())
            .collect::<Result<Vec<_>, _>>()?;
        if prefix.array::<1>()? != [0] {
            return Err(Error::Invalid("compositor entry terminator"));
        }
        entries.push(CompositorEntry {
            external_ordinal,
            pattern_size,
            part_type,
            rules,
        });
    }
    Ok(entries)
}

/// An inline design preset referencing the surrounding object or construction key table.
#[derive(Debug)]
pub struct CompositorPreset<'a> {
    /// The preset's ordinal in the surrounding key table.
    pub external_ordinal: u16,
    /// Version of the inline preset envelope.
    pub version: u32,
    /// The stored preset flags.
    pub flags: u32,
    /// Original material body, without its length word.
    pub material: &'a [u8],
    /// Key ordinals in the order indexed by the material body.
    pub references: Vec<u16>,
}

/// Reads the inline design-preset section of a wall/floor compositor.
pub fn parse_compositor_presets(bytes: &[u8]) -> Result<Vec<CompositorPreset<'_>>, Error> {
    // A v2 flags=2 empty entry usually ends after the size field. Some
    // records include a reference count even for that empty form. Accept
    // either layout only if it consumes the entire bounded preset section.
    preset_section(bytes, true).or_else(|_| preset_section(bytes, false))
}

fn preset_section(bytes: &[u8], compact_empty: bool) -> Result<Vec<CompositorPreset<'_>>, Error> {
    let (mut reader, _, _) = compositor_sections(bytes)?;
    read_compositor_directory(&mut reader)?;
    let count = reader.count()?;
    if count > reader.remaining().len() / 14 {
        return Err(Error::Invalid("compositor preset count"));
    }
    let mut presets = Vec::with_capacity(count);
    for _ in 0..count {
        let external_ordinal = u16::from_le_bytes(reader.array()?);
        let preset =
            read_inline_preset(&mut reader, external_ordinal, (!compact_empty).then_some(2))?;
        if preset.version != 2 {
            return Err(Error::Invalid("compositor preset version"));
        }
        presets.push(preset);
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("compositor preset trailing bytes"));
    }
    Ok(presets)
}

fn read_inline_preset<'a>(
    reader: &mut Reader<'a>,
    external_ordinal: u16,
    expected_version: Option<u32>,
) -> Result<CompositorPreset<'a>, Error> {
    let version = reader.word()?;
    if expected_version.is_some_and(|expected| version != expected) {
        return Err(Error::Invalid("compositor preset version"));
    }
    let flags = reader.word()?;
    let length = reader.count()?;
    let material = reader.take(length)?;
    let references = if expected_version.is_none() && (version, flags, length) == (2, 2, 0) {
        // Compact empty presets end at the material length itself.
        Vec::new()
    } else {
        let [count] = reader.array()?;
        (0..count)
            .map(|_| reader.array().map(u16::from_le_bytes))
            .collect::<Result<_, _>>()?
    };
    Ok(CompositorPreset {
        external_ordinal,
        version,
        flags,
        material,
        references,
    })
}

/// Reads the shared rule definitions of a marker-two wall/floor compositor.
/// Resource references in this section index the lot's construction key table.
pub fn parse_compositor_rules(
    bytes: &[u8],
    keys: &KeyTable<'_>,
) -> Result<BTreeMap<u32, crate::character_materials::Step>, Error> {
    let (_, marker, mut reader) = compositor_sections(bytes)?;
    if marker != 2 {
        return Err(Error::Invalid("wall/floor compositor rule marker"));
    }
    let count = reader.count()?;
    let mut rules = BTreeMap::new();
    for _ in 0..count {
        let id = reader.word()?;
        let rule = crate::character_materials::read_step(&mut reader, |reader| {
            let index = u16::from_le_bytes(reader.array()?);
            Ok(keys
                .keys
                .get(&index)
                .copied()
                .filter(|key| key.type_id != 0))
        })?;
        if rules.insert(id, rule).is_some() {
            return Err(Error::Invalid("duplicate wall/floor compositor rule"));
        }
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("wall/floor compositor rule trailing bytes"));
    }
    Ok(rules)
}

/// Types recorded beside a description under the same group and instance.
pub const COMPANION_TYPES: [u32; 4] = [
    types::WALL_FLOOR_COMPOSITOR,
    types::LOT_ROOF,
    types::LOT_LOCATION,
    types::LOT_THUMBNAIL,
];

/// Returns the observed key form for a descriptor's indexed companion.
pub fn companion_key(description: Tgi, type_id: u32) -> Tgi {
    Tgi {
        type_id,
        ..description
    }
}

#[cfg(test)]
mod finish_tests {
    use super::*;

    #[test]
    fn sparse_bindings_allow_edge_zero_and_reject_overflow_or_duplicates() {
        let encoded = |last: u32, finish: u32| {
            [1, 2, 0, 3, last, finish]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse_edge_finishes(&encoded(41, 9)).unwrap(),
            BTreeMap::from([(0, 3), (41, 9)])
        );
        assert!(parse_edge_finishes(&encoded(0, 9)).is_err());
        assert!(parse_edge_finishes(&encoded(41, 65536)).is_err());
        assert!(parse_edge_finishes(&encoded(41, 9)[..23]).is_err());
    }

    #[test]
    fn finish_palette_rejects_duplicate_local_indices() {
        let mut bytes = vec![0; 24];
        bytes[0] = 2;
        bytes[20] = 2;
        for ordinal in [0x104_u16, 0x105] {
            bytes.extend(ordinal.to_le_bytes());
            bytes.extend(43_u32.to_le_bytes());
            bytes.extend(11_u32.to_le_bytes());
        }
        assert!(parse_wall_finish_palette(&bytes).is_err());
        bytes.truncate(34);
        bytes[20] = 1;
        let rows = parse_wall_finish_palette(&bytes).unwrap();
        assert_eq!(rows[&43].key_ordinals, [0x104]);
        assert_eq!(rows[&43].use_count, 11);
    }

    #[test]
    fn floor_finish_grid_keeps_native_z_major_coordinates() {
        let mut bytes = Vec::new();
        for header_word in [1_u32, 2, 3, 1] {
            bytes.extend(header_word.to_le_bytes());
        }
        for index in 0..24_u16 {
            bytes.extend(index.to_le_bytes());
        }
        let grid = parse_floor_patterns(&bytes).unwrap();
        assert_eq!(grid.sample(0, 0, 1), Some([4, 5, 6, 7]));
        assert_eq!(grid.sample(0, 1, 0), Some([12, 13, 14, 15]));
        assert_eq!(grid.sample(0, 0, 3), None);
    }
}
