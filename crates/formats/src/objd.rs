use oh_dbpf::Tgi;

use crate::{rcol, types};
pub mod build;
mod design_resource;
pub use design_resource::{design_resource, encode_design_resource};

/// A malformed object catalog record or model link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated catalog resource")]
    Truncated,
    #[error("invalid {0}")]
    Invalid(&'static str),
}

/// One preset and its resource inputs.
#[derive(Debug, Default)]
pub struct Material {
    pub templates: Vec<Tgi>,
    pub textures: Vec<Tgi>,
    pub diffuse: Vec<Tgi>,
}

/// Catalog properties read from an OBJD record.
#[derive(Debug, Default)]
pub struct Object {
    pub name_key: u64,
    pub description_key: u64,
    /// Inline UTF-16 description used by products without a localized key.
    pub description: Vec<u16>,
    pub internal_name: String,
    /// The version 0x16 instance name, read before the common block; empty
    /// in older records. TS3W keeps it apart from the internal name.
    pub instance_name: String,
    pub price: f32,
    /// Full BuildBuyProduct fire type from the common catalog block.
    pub fire_type: u32,
    pub environment_score: f32,
    pub catalog_status: u8,
    pub stealable: bool,
    pub repossessable: bool,
    pub sort_priority: i32,
    pub product_set: u32,
    pub visible_in_world_builder: bool,
    pub levels: u32,
    /// Width of the opening of a door or gate, in tiles.
    pub passage_width: u32,
    pub build: Option<build::BuildFields>,
    pub finish: Option<FinishProduct>,
    pub show_in_catalog: bool,
    /// Instance of the catalog thumbnail override, if the record specifies one.
    pub thumbnail_instance: Option<u64>,
    /// First word of the placement block: the object's placement flags.
    pub object_flags: u32,
    /// Secondary OBJD flags introduced in version 0x1A, including snow exclusion.
    pub secondary_flags: u32,
    pub function_categories: u32,
    pub room_categories: u32,
    /// First 64-bit mask after the room and function categories.
    pub first_subcategories: u64,
    /// The second function mask is absent before OBJD version 0x1c.
    pub second_subcategories: u64,
    pub build_categories: u32,
    pub model_link: Option<Tgi>,
    /// Alternate OBJD used to select a diagonal product's model.
    pub diagonal_product: Option<Tgi>,
    /// Building surface affected when the object leaves or reaches a spatial configuration.
    pub cutout: Option<Cutout>,
    /// Name hash of the ambient emitter type the object registers with the
    /// world sound ambience (such as `tree`); zero for none. The word follows
    /// the wall cutout rows, the script flag and the diagonal model index.
    pub ambience: u32,
    /// The sole nonzero SpeedTree key in the catalog record, if present.
    pub speedtree: Option<Tgi>,
    pub materials: Vec<Material>,
    /// Stable ids in material order, available without decoding payloads.
    pub preset_ids: Vec<u32>,
    pub wall_cutouts: Vec<DirectedWallCutout>,
    /// Wall placement word: the fourth u32 from the end of the placement block after the
    /// OBJK index (word 1 of 5 before version `0x1A`, word 2 of 6 from it).
    pub wall_placement: u32,
    /// Movement flags immediately following the wall placement word.
    pub movement_flags: u32,
    /// The last of the 64-bit masks before the build categories, which the
    /// lot placement test reads with the word after the extended keys.
    pub placement_masks: u64,
}

/// Object flag of the products that go out of sight with a lowered wall.
pub const HIDE_WHEN_WALL_DOWN: u32 = 0x40;
/// Wall placement bit of every fence gate and of no door or window.
pub const FENCE_GATE: u32 = 0x1000;
/// Object flag of doors that the build categories do not name.
const DOOR_FLAG: u32 = 0x0010_0000;
/// Build category of windows.
const WINDOW_CATEGORY: u32 = 4;
/// Build categories of doors, windows, garage doors and arches.
const OPENING_CATEGORIES: u32 = 0x4000_010e;
/// Wall placement bits that name the tile sides which need a wall, and all side bits
/// together with the ones that must have none.
const WALL_SIDES: u32 = 0x3f;
const ALL_SIDES: u32 = 0xfff;
/// The back side of the tile.
const BACK_SIDE: u32 = 0x2;
const ON_WALL: u32 = 0x4000;

/// Catalog-controlled opening in a building surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutout {
    Wall,
    Floor,
}

/// A textured opening in a floor, located relative to the owner's Location.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorCutout {
    pub mask: Option<Tgi>,
    pub storey: i32,
    pub size: [f32; 2],
    pub offset: [f32; 2],
}

impl FloorCutout {
    /// The rectangle in the owner's frame.
    pub fn corners(&self) -> [[f32; 2]; 4] {
        let [x, z] = self.offset;
        let [w, d] = self.size.map(|v| v * 0.5);
        [
            [x - w, z - d],
            [x + w, z - d],
            [x + w, z + d],
            [x - w, z + d],
        ]
    }
}

/// Reads the rectangle and mask without interpreting unrelated object presets.
pub fn floor_cutout(data: &[u8]) -> Result<Option<FloorCutout>, Error> {
    let (product, version, mut body) = catalog_parts(data, false)?;
    if product.object_flags & (1 << 25) == 0 || version < 0x17 {
        return Ok(None);
    }
    let (_, _, keys) = keyed(data, false)?;
    body.skip(4)?;
    let mask = lookup(&keys, body.count()?)?;
    floor_rect(version, mask, body).map(Some)
}

fn floor_rect(version: u32, mask: Option<Tgi>, mut body: Reader<'_>) -> Result<FloorCutout, Error> {
    let storey = body.word()? as i32;
    let length = f32::from_bits(body.word()?);
    let width = if version >= 0x20 {
        f32::from_bits(body.word()?)
    } else {
        length
    };
    let size = [length, width];
    let offset = if version >= 0x21 {
        [f32::from_bits(body.word()?), f32::from_bits(body.word()?)]
    } else {
        [0.; 2]
    };
    if !size.into_iter().all(|x| x.is_finite() && x > 0.) || !offset.into_iter().all(f32::is_finite)
    {
        return Err(Error::Invalid("floor cutout bounds"));
    }
    Ok(FloorCutout {
        mask,
        storey,
        size,
        offset,
    })
}

#[cfg(test)]
#[test]
fn floor_mask_size_and_offset_follow_catalog_version() {
    let bytes: Vec<_> = [
        1u32,
        3f32.to_bits(),
        4f32.to_bits(),
        (-1f32).to_bits(),
        2f32.to_bits(),
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let square = floor_rect(26, None, Reader(&bytes[..8])).unwrap();
    assert_eq!(square.size, [3., 3.]);
    assert_eq!(square.offset, [0.; 2]);
    let rect = floor_rect(33, None, Reader(&bytes)).unwrap();
    assert_eq!(rect.size, [3., 4.]);
    assert_eq!(rect.offset, [-1., 2.]);
    assert!(floor_rect(33, None, Reader(&bytes[..12])).is_err());
}

/// One directed wall cutout segment in catalog coordinates.
///
/// The original adds the fifth word to the object's level. Four doors of the installed
/// catalogs, those of the stables, are taller than a storey: behind the rows of their
/// own level they repeat them with storey 1, whose masks open the foot of the wall
/// above. All other rows have storey 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectedWallCutout {
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub storey: i32,
    pub mask_key_index: u32,
    /// The wall mask resolved from the key index, if it names a resource.
    pub mask: Option<Tgi>,
}

impl Object {
    /// Visible entries with a Buy Mode category appear in the purchase catalog.
    pub fn in_buy_catalog(&self) -> bool {
        self.show_in_catalog && (self.function_categories != 0 || self.room_categories != 0)
    }

    /// Disappears with the lowered wall it stands on. The product's own flag decides,
    /// neither its category nor the window or shelf it belongs to. One without a wall
    /// placement stands on no wall.
    pub fn hidden_by_lowered_walls(&self) -> bool {
        self.object_flags & HIDE_WHEN_WALL_DOWN != 0
            && self.wall_placement != 0
            && self.wall_placement & FENCE_GATE == 0
    }

    /// Whether the product fills an opening: a door, a window or an arch. Build mode
    /// leaves these in place when it lowers walls.
    pub fn fills_opening(&self) -> bool {
        self.object_flags & DOOR_FLAG != 0 || self.build_categories & OPENING_CATEGORIES != 0
    }

    /// Whether the product is a window rather than a door.
    pub fn is_window(&self) -> bool {
        self.build_categories & WINDOW_CATEGORY != 0
    }

    /// Whether a product without wall cutouts stands with its back to a wall. One that
    /// names no side at all but hangs on a wall does too.
    pub fn backs_onto_wall(&self) -> bool {
        match self.wall_placement & ALL_SIDES {
            0 => self.wall_placement & ON_WALL != 0,
            sides => sides & WALL_SIDES & BACK_SIDE != 0,
        }
    }
}

/// Reads catalog fields, the object key and material presets from a PC OBJD.
pub fn parse(data: &[u8]) -> Result<Object, Error> {
    parse_catalog(data, true)
}

/// Recorded OBJD words used by route queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Routing {
    pub object_flags: u32,
    pub secondary_flags: u32,
    pub wall_placement: u32,
    pub movement_flags: u32,
    /// Width of the opening of a door or gate, in tiles.
    pub passage_width: u32,
    pub build_categories: u32,
}

impl Routing {
    /// A rug: who walks on its tile sounds as if walking on the object.
    pub fn covers_floor(&self) -> bool {
        self.build_categories & (1 << 12) != 0 || self.secondary_flags & (1 << 6) != 0
    }
}

impl Object {
    /// Placement flags retained by catalog products and route queries.
    pub fn routing(&self) -> Routing {
        Routing {
            object_flags: self.object_flags,
            secondary_flags: self.secondary_flags,
            wall_placement: self.wall_placement,
            movement_flags: self.movement_flags,
            passage_width: self.passage_width,
            build_categories: self.build_categories,
        }
    }
}

/// Reads route constraints without decoding the object's material presets.
pub fn routing(data: &[u8]) -> Result<Routing, Error> {
    Ok(parse_catalog(data, false)?.routing())
}

/// Reads product fields for a catalog index. Material payloads are skipped,
/// so the returned object's materials vector is empty.
pub fn catalog_entry(data: &[u8]) -> Result<Object, Error> {
    parse_catalog(data, false)
}

/// Reads the OBJK link and flags in one pass when indexing catalog products.
pub fn model_link_and_routing(data: &[u8]) -> Result<(Option<Tgi>, Routing), Error> {
    let object = catalog_entry(data)?;
    Ok((object.model_link, object.routing()))
}

/// Reads an OBJD's indexed model link without decoding its material presets.
pub fn model_link(data: &[u8]) -> Result<Option<Tgi>, Error> {
    Ok(parse_catalog(data, false)?.model_link)
}

/// Reads an OBJD's thumbnail override without decoding material presets.
pub fn thumbnail_instance(data: &[u8]) -> Result<Option<u64>, Error> {
    Ok(parse_catalog(data, false)?.thumbnail_instance)
}

/// Reads the spatial cutout selector without decoding material presets.
pub fn spatial_cutout(data: &[u8]) -> Result<Option<Cutout>, Error> {
    Ok(parse_catalog(data, false)?.cutout)
}

/// Rotates a cutout segment by the object's eighth turns. Odd turns mirror one
/// coordinate according to the segment direction and add the caller's pair index.
pub fn rotate_door_segment([a, b]: [[f32; 2]; 2], octant: i32, index: u32) -> [[f32; 2]; 2] {
    let t = index as f32;
    let [[ax, az], [bx, bz]] = [a, b];
    let flip = (bx > ax) != (az > 0.0);
    match octant {
        1 => {
            let (x0, x1) = if flip { (az, -bz) } else { (-az, bz) };
            [[x0 + t, -ax], [x1 + t, -bx]]
        }
        2 => [[az, -ax], [bz, -bx]],
        3 => {
            let (x0, x1) = if flip { (-az, bz) } else { (az, -bz) };
            [[x0 - t, -ax], [x1 - t, -bx]]
        }
        4 => [[-ax, -az], [-bx, -bz]],
        5 => {
            let (z0, z1) = if flip { (az, -bz) } else { (-az, bz) };
            [[-ax, z0 + t], [-bx, z1 + t]]
        }
        6 => [[-az, ax], [-bz, bx]],
        7 => {
            let (x0, x1) = if flip { (az, -bz) } else { (-az, bz) };
            [[x0 + t, ax], [x1 + t, bx]]
        }
        _ => [a, b],
    }
}

/// The line on the lot that the mask of one cutout row spans, for an object saved at
/// `xz` and turned by `octant` eighths. `width` is the opening's width in tiles.
///
/// The original turns the line around the tile and rounds its ends to the grid. A mask
/// covers the whole edge, but only one metre of a diagonal that an odd turn leads to:
/// the middle for an opening of one tile, else the part beside the opening's other
/// tile. Products made for a diagonal stand there without an odd turn.
pub fn wall_cut_line(
    cuts: &[DirectedWallCutout],
    width: u32,
    index: usize,
    xz: [f32; 2],
    octant: i32,
) -> Option<[[f32; 2]; 2]> {
    let cut = cuts.get(index)?;
    // Each tile has one row for either side of the wall.
    let tile = (index / 2) as u32 % width.max(1);
    let [a, b] = rotate_door_segment([cut.start, cut.end], octant, tile)
        .map(|p| [0, 1].map(|axis: usize| (p[axis] + xz[axis]).round_ties_even()));
    let [x, z] = [b[0] - a[0], b[1] - a[1]];
    if !(x.is_finite() && z.is_finite()) || a == b {
        return None;
    }
    if octant & 1 == 0 || x == 0. || z == 0. {
        return Some([a, b]);
    }
    let covered = x.hypot(z).recip();
    let start = if cuts.len() <= 2 {
        (1. - covered) * 0.5
    } else if (tile == 0) == (index % 2 == 0) {
        1. - covered
    } else {
        0.
    };
    Some([start, start + covered].map(|along| [a[0] + x * along, a[1] + z * along]))
}

#[cfg(test)]
#[test]
fn a_wall_mask_keeps_its_width_on_a_diagonal() {
    let cut = |start, end| DirectedWallCutout {
        start,
        end,
        storey: 0,
        mask_key_index: 1,
        mask: None,
    };
    let line = |cuts: &[DirectedWallCutout], index, octant| {
        wall_cut_line(cuts, cuts.len() as u32 / 2, index, [2.5, 3.5], octant).unwrap()
    };
    let near = |line: [[f32; 2]; 2], expected: [[f32; 2]; 2]| {
        let mut pairs = line.iter().flatten().zip(expected.iter().flatten());
        pairs.all(|(a, b)| (a - b).abs() < 1e-5)
    };
    let window = [
        cut([-0.5, -0.5], [0.5, -0.5]),
        cut([0.5, -0.5], [-0.5, -0.5]),
    ];
    assert_eq!(line(&window, 0, 0), [[2., 3.], [3., 3.]]);
    let half = 0.125_f32.sqrt();
    let [low, high] = [2.5 - half, 2.5 + half];
    let turned = [[low, high + 1.], [high, low + 1.]];
    assert!(near(line(&window, 0, 1), turned));
    assert!(near(line(&window, 1, 1), [turned[1], turned[0]]));
    // A gate made for the diagonal of its tile opens all of it.
    let gate = [cut([-0.5, -0.5], [0.5, 0.5]), cut([0.5, 0.5], [-0.5, -0.5])];
    assert_eq!(line(&gate, 0, 0), [[2., 3.], [3., 4.]]);
}

/// Reads the directed cutout rows in their serialized order.
pub fn wall_cutouts(data: &[u8]) -> Result<Vec<DirectedWallCutout>, Error> {
    Ok(parse_catalog(data, false)?.wall_cutouts)
}

/// Reads the ambient emitter type without decoding material presets.
pub fn ambience(data: &[u8]) -> Result<u32, Error> {
    Ok(parse_catalog(data, false)?.ambience)
}

/// VisualState uses bit thirteen of the secondary catalog flags when restoring snow.
pub fn catalog_blocks_snow(data: &[u8]) -> Result<bool, Error> {
    Ok(parse_catalog(data, false)?.secondary_flags & (1 << 13) != 0)
}

/// TS3W builds a lot's greenhouse around an object whose catalog entry has
/// bit 17 of the secondary flags.
pub fn catalog_marks_greenhouse(data: &[u8]) -> Result<bool, Error> {
    Ok(parse_catalog(data, false)?.secondary_flags & (1 << 17) != 0)
}

/// A Car with bit 55 of the first subcategories is a stroller, which no lot
/// takes over.
pub fn catalog_is_stroller(data: &[u8]) -> Result<bool, Error> {
    Ok(parse_catalog(data, false)?.first_subcategories & (1 << 55) != 0)
}

/// Whether a world object's footprint can close water routing cells.
pub fn catalog_blocks_water(data: &[u8]) -> Result<bool, Error> {
    const EXCLUDED: u64 = (1 << 5) | (1 << 6) | (1 << 9) | (1 << 16);
    let object = parse_catalog(data, false)?;
    Ok(object.object_flags != 0
        && object.object_flags & (1 << 23) == 0
        && object.first_subcategories & EXCLUDED == 0)
}

/// Product icon and counted effect rows following the two catalog sound names.
#[derive(Debug, Default)]
pub struct Moodlets<'a> {
    /// First 32-bit selector, or zero on pre-0x13 products.
    pub icon: u32,
    /// Second 32-bit selector.
    pub degree: u32,
    rows: &'a [u8],
}

impl Moodlets<'_> {
    /// Ordered [text ID, raw value] pairs up to the first empty ID.
    pub fn effects(&self) -> impl Iterator<Item = [u32; 2]> + '_ {
        self.rows
            .chunks_exact(8)
            .map(|row| {
                std::array::from_fn(|column| {
                    u32::from_le_bytes(std::array::from_fn(|i| row[4 * column + i]))
                })
            })
            .take_while(|pair| pair[0] != 0)
    }
}

fn after_sounds(data: &[u8]) -> Result<Reader<'_>, Error> {
    let mut body = placement_tail(data)?.1;
    body.skip(4)?;
    body.catalog_string()?;
    body.catalog_string()?;
    Ok(body)
}

fn read_moodlets<'a>(body: &mut Reader<'a>) -> Result<Moodlets<'a>, Error> {
    let icon = body.word()?;
    let degree = body.word()?;
    let size = body.count()?.checked_mul(8).ok_or(Error::Truncated)?;
    Ok(Moodlets {
        icon,
        degree,
        rows: body.take(size)?,
    })
}

/// Read the optional 0x13 product extension without copying its effect rows.
pub fn moodlets(data: &[u8]) -> Result<Moodlets<'_>, Error> {
    if Reader(data).word()? < 0x13 {
        catalog_entry(data)?;
        return Ok(Moodlets::default());
    }
    read_moodlets(&mut after_sounds(data)?)
}

/// Replacement object used when a catalog product cannot be imported.
pub fn fallback_object(data: &[u8]) -> Result<Option<Tgi>, Error> {
    let (version, _, keys) = keyed(data, false)?;
    if version < 0x12 {
        return Ok(None);
    }
    let mut body = after_sounds(data)?;
    if version >= 0x13 {
        read_moodlets(&mut body)?;
    }
    lookup(&keys, body.count()?)
}

/// The containment mask is serialized after optional cutout, shell and
/// blueprint fields. Prefix-only queries do not need this part of the record.
pub fn slot_placement_flags(data: &[u8]) -> Result<u32, Error> {
    placement_tail(data)?.1.word()
}

/// Object event suffixes after the placement mask. Pattern channels may
/// replace the generic surface unless the product fixes it explicitly.
#[derive(Debug, Eq, PartialEq)]
pub struct SoundTypes {
    pub surface: String,
    pub source: String,
    pub fixed: bool,
}

pub fn sound_types(data: &[u8]) -> Result<SoundTypes, Error> {
    let (flags, mut body) = placement_tail(data)?;
    body.skip(4)?;
    Ok(SoundTypes {
        surface: body.catalog_string()?,
        source: body.catalog_string()?,
        fixed: flags & (1 << 22) != 0,
    })
}

/// Template references in a standalone object design.
pub fn design_inputs(data: &[u8]) -> Result<Material, Error> {
    parse_material(Reader(design_resource::payload(data)?))
}

/// Whether the catalog key added in version `0x19`, after the shell state
/// hashes, is set. The lot placement test compares all sixteen bytes with
/// an empty key, so a zero type with another nonzero field still counts.
/// Earlier versions have no such key.
pub fn has_level_one_key(data: &[u8]) -> Result<bool, Error> {
    let (_, version, mut body) = catalog_parts(data, false)?;
    if version < 0x19 {
        return Ok(false);
    }
    skip_to_extended_keys(&mut body, version)?;
    let index = body.count()?;
    let (_, _, keys) = keyed(data, false)?;
    let key = keys.get(index).ok_or(Error::Invalid("key index"))?;
    Ok(key.type_id != 0 || key.group != 0 || key.instance != 0)
}

/// Cutout texture, floor cutout fields and shell state hashes.
fn skip_to_extended_keys(body: &mut Reader<'_>, version: u32) -> Result<(), Error> {
    body.skip(4)?; // cutout texture
    if version >= 0x17 {
        body.skip(12)?; // floor texture, storey and length
        if version >= 0x20 {
            body.skip(4)?;
        } // width
        if version >= 0x21 {
            body.skip(8)?;
        } // horizontal offsets
    }
    if version >= 0x18 {
        let hashes = body.count()?;
        body.skip(hashes.checked_mul(4).ok_or(Error::Truncated)?)?;
    }
    Ok(())
}

fn placement_tail(data: &[u8]) -> Result<(u32, Reader<'_>), Error> {
    let (product, version, mut body) = catalog_parts(data, false)?;
    skip_to_extended_keys(&mut body, version)?;
    for since in [0x19, 0x1b, 0x1d, 0x1e] {
        if version >= since {
            body.skip(4)?;
        }
    }
    if version >= 0x1f {
        body.skip(16)?;
    } // blueprint icon bounds
    Ok((product.object_flags, body))
}

fn parse_catalog(data: &[u8], decode_presets: bool) -> Result<Object, Error> {
    catalog_parts(data, decode_presets).map(|(object, _, _)| object)
}

/// Extra order fields follow the stable preset id in a floor or wall finish.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinishPreset {
    pub subsort: u32,
    pub group: u32,
    pub order: u32,
}
#[derive(Debug, Default)]
pub struct FinishProduct {
    pub kind: u32,
    pub category: u32,
    pub presets: Vec<FinishPreset>,
}

fn finish_preset<'a>(
    body: &mut Reader<'a>,
    version: u32,
) -> Result<(u32, Reader<'a>, FinishPreset), Error> {
    let (id, data) = read_preset(body, version >= 11)?;
    let subsort = if version >= 10 { body.word()? } else { 0 };
    let (group, order) = if version >= 12 {
        (body.word()?, body.word()?)
    } else {
        (0, 0)
    };
    Ok((
        id,
        data,
        FinishPreset {
            subsort,
            group,
            order,
        },
    ))
}

pub fn finish_product(bytes: &[u8]) -> Result<Object, Error> {
    let (version, mut body, keys) = keyed(bytes, false)?;
    let mut presets = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..body.count()? {
        let (id, _, values) = finish_preset(&mut body, version)?;
        ids.push(id);
        presets.push(values);
    }
    let mut product = common_product(&mut body, String::new())?;
    let kind = body.word()?;
    product.model_link = lookup(&keys, body.count()?)?;
    let category = body.word()?;
    product.finish = Some(FinishProduct {
        kind,
        category,
        presets,
    });
    product.preset_ids = ids;
    Ok(product)
}

pub fn finish_presets_xml(bytes: &[u8]) -> Result<Vec<PresetXml>, Error> {
    let (version, mut body, _) = keyed(bytes, false)?;
    let mut designs = Vec::new();
    for _ in 0..body.count()? {
        let (id, preset, _) = finish_preset(&mut body, version)?;
        designs.push((id, design_xml(preset.0).ok()));
    }
    Ok(designs)
}

fn common_product(body: &mut Reader<'_>, instance_name: String) -> Result<Object, Error> {
    const EMPTY: u64 = 0xcbf2_9ce4_8422_2325;
    let version = body.word()?;
    let (mut name_key, mut description_key) = if version >= 10 {
        (body.long()?, body.long()?)
    } else {
        (EMPTY, EMPTY)
    };
    let mut internal_name = body.catalog_string()?;
    if internal_name.is_empty() {
        internal_name = instance_name.clone();
    }
    let description = body
        .catalog_bytes()?
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    let price = f32::from_bits(body.word()?);
    if !price.is_finite() {
        return Err(Error::Invalid("catalog price"));
    }
    body.skip(8)?;
    let mut catalog_status = body.byte()?;
    if version < 5 {
        catalog_status |= if catalog_status & 2 != 0 { 16 } else { 32 };
    }
    if version < 6 {
        body.catalog_bytes()?;
    }
    let thumb = body.long()?;
    if version < 9 {
        body.skip(8)?;
    }
    body.skip(1)?;
    let environment_score = if version >= 3 {
        f32::from_bits(body.word()?)
    } else {
        0.
    };
    let fire_type = if version >= 7 { body.word()? } else { 0 };
    let stealable = version >= 8 && body.byte()? != 0;
    let repossessable = version >= 11 && body.byte()? != 0;
    let sort_priority = if version >= 12 {
        body.word()? as i32
    } else {
        0
    };
    if (4..10).contains(&version) {
        name_key = body.long()?;
        description_key = body.long()?;
    }
    if version >= 13 {
        body.skip(1)?;
    }
    let visible_in_world_builder = version >= 14 && body.byte()? != 0;
    let product_set = if version >= 15 { body.word()? } else { 0 };
    Ok(Object {
        name_key,
        description_key,
        description,
        internal_name,
        instance_name,
        price,
        environment_score,
        fire_type,
        stealable,
        repossessable,
        sort_priority,
        product_set,
        visible_in_world_builder,
        catalog_status,
        show_in_catalog: catalog_status & 1 != 0,
        thumbnail_instance: (thumb != 0).then_some(thumb),
        ..Object::default()
    })
}

fn catalog_parts(data: &[u8], decode_presets: bool) -> Result<(Object, u32, Reader<'_>), Error> {
    let (version, mut body, keys) = keyed(data, false)?;
    let material_count = body.count()?;
    let mut materials = Vec::new();
    let mut preset_ids = Vec::new();
    for _ in 0..material_count {
        let (id, preset) = material_preset(&mut body, version)?;
        preset_ids.push(id);
        if decode_presets {
            materials.push(parse_material(preset)?);
        }
    }
    let instance_name = if version >= 0x16 {
        body.catalog_string()?
    } else {
        String::new()
    };
    let common = common_product(&mut body, instance_name)?;

    let model_link = lookup(&keys, body.count()?)?;
    let placement = body.take(if version >= 0x1a { 24 } else { 20 })?;
    let object_flags = u32::from_le_bytes(std::array::from_fn(|i| placement[i]));
    let secondary_flags = if version >= 0x1a {
        u32::from_le_bytes(std::array::from_fn(|i| placement[4 + i]))
    } else {
        0
    };
    let wall_placement =
        u32::from_le_bytes(std::array::from_fn(|i| placement[placement.len() - 16 + i]));
    let movement_flags =
        u32::from_le_bytes(std::array::from_fn(|i| placement[placement.len() - 12 + i]));
    let passage_width =
        u32::from_le_bytes(std::array::from_fn(|i| placement[placement.len() - 8 + i]));
    let levels = u32::from_le_bytes(std::array::from_fn(|i| placement[placement.len() - 4 + i]));
    let cutouts = usize::from(body.byte()?);
    let wall_cutouts = body
        .take(cutouts * 24)?
        .chunks_exact(24)
        .map(|row| {
            let mut row = Reader(row);
            let mut point = || Ok([f32::from_bits(row.word()?), f32::from_bits(row.word()?)]);
            let start = point()?;
            let end = point()?;
            if !start.into_iter().chain(end).all(f32::is_finite) {
                return Err(Error::Invalid("wall cutout coordinates"));
            }
            let storey = row.word()? as i32;
            let mask_key_index = row.word()?;
            Ok(DirectedWallCutout {
                start,
                end,
                storey,
                mask_key_index,
                mask: lookup(&keys, mask_key_index as usize).ok().flatten(),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    body.skip(1)?; // Script flag.
    let diagonal_product = keys
        .get(body.count()?)
        .copied()
        .filter(|key| key.type_id == types::OBJD && key.instance != 0);
    let ambience = body.word()?;
    let room_categories = body.word()?;
    let function_categories = body.word()?;
    let first_subcategories = body.long()?;
    let second_subcategories = if version >= 0x1c { body.long()? } else { 0 };
    let placement_masks = if version >= 0x14 {
        body.long()?
    } else {
        first_subcategories
    };
    let build_categories = body.word()?;
    let mut plants = keys
        .into_iter()
        .filter(|key| key.type_id == types::SPT2 && key.instance != 0);
    let speedtree = plants
        .next()
        .filter(|first| plants.all(|key| key == *first));
    let object = Object {
        levels,
        passage_width,
        second_subcategories,
        object_flags,
        secondary_flags,
        function_categories,
        room_categories,
        first_subcategories,
        build_categories,
        model_link,
        diagonal_product,
        cutout: if cutouts > 0 {
            Some(Cutout::Wall)
        } else if object_flags & (1 << 25) != 0 {
            Some(Cutout::Floor)
        } else {
            None
        },
        ambience,
        speedtree,
        materials,
        preset_ids,
        wall_cutouts,
        wall_placement,
        movement_flags,
        placement_masks,
        ..common
    };
    Ok((object, version, body))
}

pub const MODULAR_OBJECT: u32 = 0xcf9a_4ace;

#[derive(Debug, PartialEq, Eq)]
pub struct ModularObject {
    pub kind: u16,
    pub keys: Vec<Tgi>,
}

/// A modular object's version and element count are both 16-bit values.
/// Its indices are words, with repeats and a possible non-identity order.
pub fn modular_object(bytes: &[u8]) -> Result<ModularObject, Error> {
    let mut reader = Reader(bytes);
    if u16::from_le_bytes(reader.array()?) == 0 {
        return Err(Error::Invalid("modular object version"));
    }
    let (mut data, table) = key_section(reader, false)?;
    let kind = u16::from_le_bytes(data.array()?);
    let count = u16::from_le_bytes(data.array()?);
    let mut keys = Vec::new();
    for _ in 0..count {
        keys.push(
            *table
                .get(data.count()?)
                .ok_or(Error::Invalid("modular object key index"))?,
        );
    }
    Ok(ModularObject { kind, keys })
}

/// Visual proxies for one tile, a single step, and the side cap or railing post.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModularModels {
    pub tile: Option<Tgi>,
    pub step: Option<Tgi>,
    pub trim: Option<Tgi>,
}

/// Reads the first three model links in the type-specific catalog tail.
pub fn parse_modular_models(kind: u32, data: &[u8]) -> Result<ModularModels, Error> {
    let (version, body, keys) = keyed(data, false)?;
    let length = match (kind, version) {
        (types::STAIR_STYLE, 3) => 28,
        (types::RAILING_STYLE, 3) => 12,
        _ => return Err(Error::Invalid("modular stair catalog type or version")),
    };
    let mut fields = catalog_tail(body, length)?;
    let mut proxy = || {
        let key = lookup(&keys, fields.count()?)?;
        if key.is_some_and(|key| key.type_id != types::VPXY) {
            return Err(Error::Invalid("modular stair model proxy"));
        }
        Ok(key)
    };
    Ok(ModularModels {
        tile: proxy()?,
        step: proxy()?,
        trim: proxy()?,
    })
}

/// Shape and fallback materials from a version-two Catalog Roof Style resource.
#[derive(Debug, Clone, Copy)]
pub struct RoofStyle {
    pub kind: u32,
    pub default_pattern: Option<Tgi>,
    pub default_floor: Option<Tgi>,
    pub default_slope: f32,
    pub flags: u32,
}

/// Reads the roof-specific fields following the common catalog block.
pub fn parse_roof_style(data: &[u8]) -> Result<RoofStyle, Error> {
    let (version, body, keys) = keyed(data, false)?;
    if version != 2 {
        return Err(Error::Invalid("roof style version"));
    }
    let mut fields = catalog_tail(body, 20)?;
    let kind = fields.word()?;
    let default_pattern = lookup(&keys, fields.count()?)?;
    let default_floor = lookup(&keys, fields.count()?)?;
    let default_slope = f32::from_bits(fields.word()?);
    if !default_slope.is_finite() || default_slope < 0. {
        return Err(Error::Invalid("roof style slope"));
    }
    Ok(RoofStyle {
        kind,
        default_pattern,
        default_floor,
        default_slope,
        flags: fields.word()?,
    })
}

/// Material proxies for the top, underside and side strips of a roof.
pub fn parse_roof_pattern(data: &[u8]) -> Result<[Option<Tgi>; 3], Error> {
    let (version, body, keys) = keyed(data, false)?;
    if version != 3 {
        return Err(Error::Invalid("roof pattern version"));
    }
    let mut fields = catalog_tail(body, 12)?;
    Ok([
        lookup(&keys, fields.count()?)?,
        lookup(&keys, fields.count()?)?,
        lookup(&keys, fields.count()?)?,
    ])
}

fn catalog_tail(body: Reader<'_>, length: usize) -> Result<Reader<'_>, Error> {
    let start = body.0.len().checked_sub(length).ok_or(Error::Truncated)?;
    Ok(Reader(&body.0[start..]))
}

/// Reads the modelKey property of a version 7 OBJK without executing its script.
pub fn parse_objk(data: &[u8]) -> Result<Option<Tgi>, Error> {
    let mut model = None;
    read_objk(data, |name, property, keys| {
        if let (b"modelKey", ObjkProperty::Reference(index)) = (name, property) {
            model = lookup(keys, index)?;
        }
        Ok(())
    })?;
    Ok(model)
}

/// Name hashes of the two Footprint resource properties of an OBJK.
///
/// TS3W looks up each property by the FNV-1 32-bit hash of its lowercased
/// name. `footprintKey` gives the placement resource. No shipped OBJK names
/// the second resource (slots), so the loader matches it by hash alone.
pub const OBJK_FOOTPRINT_PROPERTIES: [u32; 2] = [0xff0f_8907, 0x389c_ed06];

/// Reads the Footprint resources a version 7 OBJK names, placement first.
pub fn parse_objk_footprint_keys(data: &[u8]) -> Result<[Option<Tgi>; 2], Error> {
    let mut found = [None, None];
    read_objk(data, |name, property, keys| {
        let hash = name.iter().fold(0x811c_9dc5u32, |hash, byte| {
            hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
        });
        let Some(slot) = OBJK_FOOTPRINT_PROPERTIES
            .iter()
            .position(|&property| property == hash)
        else {
            return Ok(());
        };
        let ObjkProperty::Reference(index) = property else {
            return Err(Error::Invalid("OBJK footprint key type"));
        };
        found[slot] = lookup(keys, index)?;
        Ok(())
    })?;
    Ok(found)
}

/// Reads the explicitly declared Slot resource of a version 7 OBJK.
///
/// An absent property permits a reference from VPXY. An explicit null reference
/// is retained as `Some(None)`.
pub fn parse_objk_slot_key(data: &[u8]) -> Result<Option<Option<Tgi>>, Error> {
    let mut slot_key = None;
    read_objk(data, |name, property, keys| {
        if name.eq_ignore_ascii_case(b"slotKey") {
            let ObjkProperty::Reference(index) = property else {
                return Err(Error::Invalid("OBJK slot key type"));
            };
            if slot_key.replace(lookup(keys, index)?).is_some() {
                return Err(Error::Invalid("duplicate OBJK slot key"));
            }
        }
        Ok(())
    })?;
    Ok(slot_key)
}

/// Reads the outfit an OBJK names for its Sim component.
pub fn parse_objk_sim_outfit_key(data: &[u8]) -> Result<Option<Tgi>, Error> {
    let mut outfit = None;
    read_objk(data, |name, property, keys| {
        if name.eq_ignore_ascii_case(b"simOutfitKey") {
            let ObjkProperty::Reference(index) = property else {
                return Err(Error::Invalid("OBJK Sim outfit key type"));
            };
            outfit = lookup(keys, index)?;
        }
        Ok(())
    })?;
    Ok(outfit)
}

/// Reads the catalog ScriptProxy class name from version 7 OBJK properties.
pub fn parse_objk_script_class(data: &[u8]) -> Result<Option<&str>, Error> {
    let mut class = None;
    read_objk(data, |name, property, _| {
        if name == b"scriptClass" {
            let ObjkProperty::Text(_, value) = property else {
                return Err(Error::Invalid("OBJK script class type"));
            };
            let value =
                std::str::from_utf8(value).map_err(|_| Error::Invalid("OBJK UTF-8 string"))?;
            if value.contains('\0') || class.replace(value).is_some() {
                return Err(Error::Invalid("OBJK script class"));
            }
        }
        Ok(())
    })?;
    Ok(class.filter(|value| !value.is_empty()))
}

/// Optional numeric VisualState setting. Absent and explicitly disabled differ.
pub fn parse_objk_allows_hiding(data: &[u8]) -> Result<Option<bool>, Error> {
    let mut enabled = None;
    read_objk(data, |name, property, _| {
        if name.eq_ignore_ascii_case(b"allowObjectHiding") {
            let ObjkProperty::Number(value) = property else {
                return Err(Error::Invalid("OBJK allowObjectHiding type"));
            };
            if enabled.replace(value != 0).is_some() {
                return Err(Error::Invalid("duplicate OBJK allowObjectHiding"));
            }
        }
        Ok(())
    })?;
    Ok(enabled)
}

/// Reads the controller name from a version 7 OBJK typed name property.
pub fn parse_objk_steering_instance(data: &[u8]) -> Result<Option<&str>, Error> {
    let mut instance = None;
    read_objk(data, |name, property, _| {
        if name == b"steeringInstance" {
            let ObjkProperty::Text(3, value) = property else {
                return Err(Error::Invalid("OBJK steering instance type"));
            };
            let value =
                std::str::from_utf8(value).map_err(|_| Error::Invalid("OBJK UTF-8 string"))?;
            if value.contains('\0') || instance.replace(value).is_some() {
                return Err(Error::Invalid("OBJK steering instance"));
            }
        }
        Ok(())
    })?;
    Ok(instance.filter(|name| !name.is_empty()))
}

enum ObjkProperty<'a> {
    Text(u8, &'a [u8]),
    Reference(usize),
    Number(u32),
}

/// Tests whether the catalog object declares the component with this name hash.
pub fn objk_has_component(data: &[u8], component: u32) -> Result<bool, Error> {
    let (components, _, _) = objk_sections(data)?;
    Ok(components
        .chunks_exact(4)
        .any(|id| id == component.to_le_bytes()))
}

/// Reads the byte that follows the OBJK properties. TS3W keeps it in the
/// Model component: 1 marks the model `0x80000000` and 2 marks it
/// `0x40000000`, which limits the physics box of terrain objects.
pub fn parse_objk_visibility(data: &[u8]) -> Result<u8, Error> {
    let mut tail = None;
    read_objk_tail(data, |_, _, _| Ok(()), &mut tail)?;
    tail.ok_or(Error::Truncated)
}

fn objk_sections(data: &[u8]) -> Result<(&[u8], Reader<'_>, Vec<Tgi>), Error> {
    let (version, mut body, keys) = keyed(data, false)?;
    if version != 7 {
        return Err(Error::Invalid("OBJK version"));
    }
    let count = usize::from(body.byte()?);
    Ok((body.take(count * 4)?, body, keys))
}

fn read_objk<'a>(
    data: &'a [u8],
    visit: impl FnMut(&'a [u8], ObjkProperty<'a>, &[Tgi]) -> Result<(), Error>,
) -> Result<(), Error> {
    read_objk_tail(data, visit, &mut None)
}

fn read_objk_tail<'a>(
    data: &'a [u8],
    mut visit: impl FnMut(&'a [u8], ObjkProperty<'a>, &[Tgi]) -> Result<(), Error>,
    tail: &mut Option<u8>,
) -> Result<(), Error> {
    let (_, mut body, keys) = objk_sections(data)?;
    for _ in 0..body.byte()? {
        let name = body.objk_string()?;
        let property = match body.byte()? {
            kind @ (0 | 3) => ObjkProperty::Text(kind, body.objk_string()?),
            1 | 2 => ObjkProperty::Reference(body.count()?),
            4 => ObjkProperty::Number(body.word()?),
            _ => return Err(Error::Invalid("OBJK property type")),
        };
        visit(name, property, &keys)?;
    }
    *tail = body.byte().ok();
    Ok(())
}

/// Reads model references in a VPXY payload or its RCOL container.
pub fn parse_vpxy(data: &[u8]) -> Result<Vec<Tgi>, Error> {
    let mut models = Vec::new();
    for entry in parse_vpxy_references(data)? {
        if matches!(entry.key.type_id, types::MODL | types::MLOD | types::SPT2)
            && !models.contains(&entry.key)
        {
            models.push(entry.key);
        }
    }
    Ok(models)
}

/// A referenced visual resource with the optional detail level from VPXY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualReference {
    pub level: Option<u8>,
    pub key: Tgi,
}

/// Reads indexed visual resources without filtering their types.
pub fn parse_vpxy_references(data: &[u8]) -> Result<Vec<VisualReference>, Error> {
    read_vpxy(data).map(|(references, _, _)| references)
}

/// Reads the model-space bounding box of a VPXY as its minimum and maximum
/// corners. TS3W sizes an object's physics box from it.
pub fn parse_vpxy_bounds(data: &[u8]) -> Result<[[f32; 3]; 2], Error> {
    let (_, mut tail, _) = read_vpxy(data)?;
    read_vpxy_bounds(&mut tail)
}

/// Reads the footprint resource with the slot areas that a modular VPXY
/// names after its bounds.
pub fn parse_vpxy_slot_footprint(data: &[u8]) -> Result<Option<Tgi>, Error> {
    let (_, mut tail, keys) = read_vpxy(data)?;
    read_vpxy_bounds(&mut tail)?;
    tail.word()?;
    if tail.byte()? == 0 {
        return Ok(None);
    }
    lookup(&keys, tail.count()?)
}

fn read_vpxy_bounds(tail: &mut Reader<'_>) -> Result<[[f32; 3]; 2], Error> {
    if tail.byte()? != 2 {
        return Err(Error::Invalid("VPXY bounds tag"));
    }
    let mut bounds = [[0.0; 3]; 2];
    for value in bounds.as_flattened_mut() {
        *value = f32::from_le_bytes(tail.array()?);
    }
    Ok(bounds)
}

/// Reads the Model state a VPXY stores after its box. TS3W copies it to the
/// component together with the box.
pub fn parse_vpxy_model_state(data: &[u8]) -> Result<u8, Error> {
    let (_, mut tail, _) = read_vpxy(data)?;
    tail.array::<25>()?;
    tail.byte()
}

/// The references, the reader after them and the key table.
type Vpxy<'a> = (Vec<VisualReference>, Reader<'a>, Vec<Tgi>);

fn read_vpxy(data: &[u8]) -> Result<Vpxy<'_>, Error> {
    let data = if data.starts_with(b"VPXY") {
        data
    } else {
        rcol::parse(data)
            .map_err(|_| Error::Invalid("VPXY RCOL"))?
            .chunks
            .iter()
            .find(|chunk| chunk.data.starts_with(b"VPXY"))
            .ok_or(Error::Invalid("VPXY chunk"))?
            .data
    };
    let (version, mut body, keys) = keyed(&data[4..], true)?;
    if version != 4 {
        return Err(Error::Invalid("VPXY version"));
    }
    let mut references = Vec::new();
    for _ in 0..body.byte()? {
        match body.byte()? {
            0 => {
                let level = Some(body.byte()?);
                for _ in 0..body.byte()? {
                    if let Some(key) = lookup(&keys, body.count()?)? {
                        references.push(VisualReference { level, key });
                    }
                }
            }
            1 => {
                if let Some(key) = lookup(&keys, body.count()?)? {
                    references.push(VisualReference { level: None, key });
                }
            }
            _ => return Err(Error::Invalid("VPXY entry type")),
        }
    }
    Ok((references, body, keys))
}

fn material_preset<'a>(body: &mut Reader<'a>, version: u32) -> Result<(u32, Reader<'a>), Error> {
    read_preset(body, version >= 0x15)
}

fn read_preset<'a>(body: &mut Reader<'a>, has_tag: bool) -> Result<(u32, Reader<'a>), Error> {
    let binary = has_tag && body.byte()? != 0;
    let length = body.count()?;
    // The binary branch counts bytes. The text stream counts UTF-16 units.
    let size = if binary {
        length
    } else {
        length.checked_mul(2).ok_or(Error::Truncated)?
    };
    let preset = Reader(body.take(size)?);
    let id = body.word()?;
    Ok((id, preset))
}

/// Render a single installed design. Decoding another preset is unnecessary.
pub fn object_preset_xml(bytes: &[u8], index: usize) -> Result<Option<Vec<u16>>, Error> {
    let (version, mut body, _) = keyed(bytes, false)?;
    if index >= body.count()? {
        return Ok(None);
    }
    for _ in 0..index {
        material_preset(&mut body, version)?;
    }
    let (_, preset) = material_preset(&mut body, version)?;
    design_xml(preset.0).map(Some)
}

pub type PresetXml = (u32, Option<Vec<u16>>);

/// Visit all designs in stream order. Preserve each id even if the
/// corresponding payload is unreadable and the next record is intact.
pub fn object_presets_xml(bytes: &[u8]) -> Result<Vec<PresetXml>, Error> {
    let (version, mut body, _) = keyed(bytes, false)?;
    let mut designs = Vec::new();
    for _ in 0..body.count()? {
        let (id, preset) = material_preset(&mut body, version)?;
        designs.push((id, design_xml(preset.0).ok()));
    }
    Ok(designs)
}

/// Expand either a standalone binary design or the text form stored in
/// older object resources.
pub fn design_xml(bytes: &[u8]) -> Result<Vec<u16>, Error> {
    let bytes = design_resource::payload(bytes)?;
    if bytes.len() >= 2 && bytes.first() == Some(&b'B') {
        let (block, keys) = key_section(Reader(&bytes[2..]), false)?;
        let keys = keys
            .into_iter()
            .map(|key| (key.type_id != 0).then_some(key))
            .collect::<Vec<_>>();
        sim_material::object_xml(block, &keys)
    } else {
        Ok(material_xml(bytes))
    }
}

fn parse_material(mut preset: Reader<'_>) -> Result<Material, Error> {
    if preset.0.first() != Some(&b'B') {
        return sim_material::text_inputs(preset.0);
    }
    preset.skip(2)?;
    let (block, keys) = key_section(preset, false)?;
    parse_complate(block, &keys, false)
}

/// Expand a lot's inline design with the surrounding table's resolved keys.
/// The first two bytes identify a binary Complate. The container length
/// at offset 2 includes a four-byte zero trailer following the tree.
pub fn inline_design_xml(body: &[u8], keys: &[Tgi]) -> Result<Vec<u16>, Error> {
    let tree = inline_design_tree(body)?;
    let keys = keys
        .iter()
        .map(|key| (key.type_id != 0).then_some(*key))
        .collect::<Vec<_>>();
    sim_material::object_xml(tree, &keys)
}

/// Reads a lot's inline Complate material using the supplied resource keys.
///
/// The wrapper is a little-endian u16 tag at offset 0, a u32 size at offset 2,
/// and a u32 discriminator at offset 6. The size covers the node stream at
/// offset 10 and its four-byte zero trailer. The keys are in the order used
/// by the node stream's one-byte key indices.
pub fn parse_inline_material(body: &[u8], keys: &[Tgi]) -> Result<Material, Error> {
    parse_complate(inline_design_tree(body)?, keys, true)
}

fn inline_design_tree(body: &[u8]) -> Result<Reader<'_>, Error> {
    let mut body = Reader(body);
    if u16::from_le_bytes(body.array()?) != 0x42 {
        return Err(Error::Invalid("inline Complate tag"));
    }
    let size = body.count()?;
    if body.word()? != 4 {
        return Err(Error::Invalid("inline Complate discriminator"));
    }
    if body.0.len() != size {
        return Err(Error::Invalid("inline Complate size"));
    }
    let block = Reader(body.take(size.checked_sub(4).ok_or(Error::Truncated)?)?);
    if body.word()? != 0 {
        return Err(Error::Invalid("inline Complate trailer"));
    }
    Ok(block)
}

fn parse_complate(
    mut block: Reader<'_>,
    keys: &[Tgi],
    strict_keys: bool,
) -> Result<Material, Error> {
    let lookup_key = |index: u8| match keys.get(usize::from(index)).copied() {
        None if strict_keys => Err(Error::Invalid("inline Complate key index")),
        key => Ok(key),
    };
    let mut material = Material::default();
    let mut pending = 1usize;
    while pending > 0 {
        pending -= 1;
        if let Some(template) = lookup_key(block.byte()?)? {
            if template.type_id == types::XML && !material.templates.contains(&template) {
                material.templates.push(template);
            }
        }
        block.complate_string()?; // Name.
        block.complate_string()?; // Pattern.
        for _ in 0..block.count()? {
            let variable = block.complate_string()?;
            match block.byte()? {
                1 => {
                    block.complate_string()?;
                }
                2 | 4 => block.skip(4)?,
                3 => {
                    if let Some(key) = lookup_key(block.byte()?)? {
                        if matches!(key.type_id, types::DDS | types::IMAG_PNG | types::TXTC) {
                            material.textures.push(key);
                            if is_diffuse_input(variable) {
                                material.diffuse.push(key);
                            }
                        }
                    }
                }
                5 => block.skip(8)?,
                6 => block.skip(12)?,
                7 => block.skip(1)?,
                _ => return Err(Error::Invalid("Complate value type")),
            }
        }
        pending = pending
            .checked_add(block.count()?)
            .ok_or(Error::Truncated)?;
    }
    if !block.0.is_empty() {
        return Err(Error::Invalid("Complate block size"));
    }
    Ok(material)
}

fn is_diffuse_input(name: ComplateString<'_>) -> bool {
    match name {
        ComplateString::Token(token) => matches!(token, 0x0b | 0x14 | 0x16 | 0x18),
        ComplateString::Inline(bytes) => [
            b"Background Image".as_slice(),
            b"Multiplier",
            b"1X Multiplier",
            b"Overlay",
            b"DiffuseMap",
        ]
        .iter()
        .any(|name| bytes.eq_ignore_ascii_case(name)),
    }
}
fn lookup(keys: &[Tgi], index: usize) -> Result<Option<Tgi>, Error> {
    if index == u32::MAX as usize || (index == 0 && keys.is_empty()) {
        return Ok(None);
    }
    let key = keys
        .get(index)
        .copied()
        .ok_or(Error::Invalid("key index"))?;
    Ok((key.type_id != 0).then_some(key))
}

fn keyed(data: &[u8], ignore_size: bool) -> Result<(u32, Reader<'_>, Vec<Tgi>), Error> {
    let mut reader = Reader(data);
    let version = reader.word()?;
    let (body, keys) = key_section(reader, ignore_size)?;
    Ok((version, body, keys))
}

fn key_section(mut reader: Reader<'_>, ignore_size: bool) -> Result<(Reader<'_>, Vec<Tgi>), Error> {
    let offset = reader.count()?;
    let (body, table) = reader.0.split_at_checked(offset).ok_or(Error::Truncated)?;
    let size = reader.count()?;
    let body = Reader(body.get(4..).ok_or(Error::Invalid("key table offset"))?);
    let mut table = Reader(if ignore_size {
        table
    } else {
        table.get(..size).ok_or(Error::Truncated)?
    });
    if table.0.is_empty() {
        return Ok((body, Vec::new()));
    }
    let count = table.count()?;
    let expected = count.checked_mul(16).ok_or(Error::Truncated)?;
    if expected > table.0.len() || (!ignore_size && expected != table.0.len()) {
        return Err(Error::Invalid("key table size"));
    }
    let keys = (0..count)
        .map(|_| {
            Ok(Tgi {
                type_id: table.word()?,
                group: table.word()?,
                instance: table.long()?,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok((body, keys))
}

mod sim_material;
pub use sim_material::design_presets_equal;
pub use sim_material::encode_inline_design;
pub use sim_material::material_key;
pub use sim_material::remap_design_keys;
pub use sim_material::TattooPreset;
pub(crate) use sim_material::{compiled_preset_xml, parse_sim_material};
pub use sim_material::{material_value_words, material_xml, replace_material_colors};
pub use sim_material::{replace_preset_colors, replace_required_color};

enum ComplateString<'a> {
    Token(u8),
    Inline(&'a [u8]),
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (bytes, rest) = self.0.split_at_checked(count).ok_or(Error::Truncated)?;
        self.0 = rest;
        Ok(bytes)
    }

    fn skip(&mut self, count: usize) -> Result<(), Error> {
        self.take(count).map(|_| ())
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (bytes, rest) = self.0.split_first_chunk().ok_or(Error::Truncated)?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>()?[0])
    }

    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn count(&mut self) -> Result<usize, Error> {
        Ok(self.word()? as usize)
    }

    fn long(&mut self) -> Result<u64, Error> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn catalog_string(&mut self) -> Result<String, Error> {
        let bytes = self.catalog_bytes()?;
        if bytes.len() % 2 != 0 {
            return Err(Error::Invalid("catalog UTF-16 string"));
        }
        let units = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
        char::decode_utf16(units)
            .collect::<Result<_, _>>()
            .map_err(|_| Error::Invalid("catalog UTF-16 string"))
    }

    fn catalog_bytes(&mut self) -> Result<&'a [u8], Error> {
        let mut length = 0usize;
        for shift in (0..=28).step_by(7) {
            let byte = self.byte()?;
            if shift == 28 && byte > 7 {
                break;
            }
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return self.take(length);
            }
        }
        Err(Error::Invalid("catalog string length"))
    }

    fn objk_string(&mut self) -> Result<&'a [u8], Error> {
        // OBJK counts UTF-16 code units and stores the text as UTF-8.
        let mut units = self.count()?;
        let original = self.0;
        let prefix = original.get(..units).ok_or(Error::Truncated)?;
        if prefix.is_ascii() {
            return self.take(units);
        }
        while units > 0 {
            let width = match self.0.first().copied().ok_or(Error::Truncated)? {
                0x00..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return Err(Error::Invalid("OBJK UTF-8 string")),
            };
            let bytes = self.take(width)?;
            std::str::from_utf8(bytes).map_err(|_| Error::Invalid("OBJK UTF-8 string"))?;
            units = units
                .checked_sub(if width == 4 { 2 } else { 1 })
                .ok_or(Error::Invalid("OBJK string length"))?;
        }
        Ok(&original[..original.len() - self.0.len()])
    }

    fn complate_string(&mut self) -> Result<ComplateString<'a>, Error> {
        let tag = self.byte()?;
        match tag {
            0xc0..=0xff => {
                let count = (usize::from(tag & 0x3f) << 8) | usize::from(self.byte()?);
                Ok(ComplateString::Inline(self.take(count)?))
            }
            0x80..=0xbf => Ok(ComplateString::Inline(self.take(usize::from(tag & 0x3f))?)),
            0x40 => Ok(ComplateString::Token(
                self.byte()?
                    .checked_add(0x40)
                    .ok_or(Error::Invalid("Complate string token"))?,
            )),
            0x41..=0x7f => Err(Error::Invalid("Complate string token")),
            _ => Ok(ComplateString::Token(tag)),
        }
    }
}

#[cfg(test)]
mod modular_tests {
    use super::*;

    #[test]
    fn independent_style_tails_use_indices_and_allow_a_missing_trim() {
        let mut fields = vec![2, 0, u32::MAX];
        for kind in [types::RAILING_STYLE, types::STAIR_STYLE] {
            if kind == types::STAIR_STYLE {
                fields.extend([4, 6, 8, 10]);
            }
            let mut words = vec![3, 4 + 4 * fields.len() as u32, 52];
            words.extend(&fields);
            words.push(3);
            for id in 0..3 {
                words.extend([types::VPXY, 5, id, 1]);
            }
            let mut data: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
            let models = parse_modular_models(kind, &data).unwrap();
            assert_eq!(models.tile.unwrap().instance, (1 << 32) + 2);
            assert_eq!(models.step.unwrap().instance, 1 << 32);
            assert_eq!(models.trim, None);
            data[12] = 3;
            assert!(parse_modular_models(kind, &data).is_err());
            data[12] = 2;
            let last = data.len() - 16;
            data[last..last + 4].copy_from_slice(&types::OBJD.to_le_bytes());
            assert!(parse_modular_models(kind, &data).is_err());
        }
    }
}
