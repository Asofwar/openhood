use crate::rcol::{self, reader::Reader};

use super::{finite_float, Error};

/// DBPF resource type of an RSLT slot table.
pub const RSLT_TYPE: u32 = 0xd304_4521;

const SLOT_MATRIX_SIZE: usize = 48;
const SLOT_TABLE: &str = "RSLT slot table";
const SLOT_MATRIX: &str = "RSLT slot matrix";
/// A containment slot with this flag floats on the water of the world.
const ON_WATER: u32 = 0x0080_0000;

/// A slot authored in an RSLT v4 resource.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticSlot {
    /// The slot name hash.
    pub name_hash: u32,
    /// The recorded bone name hash.
    pub bone_hash: u32,
    /// Containment slot flags. Routing slots have no flags in the resource.
    pub flags: Option<u32>,
    /// The three rows of the local affine matrix. The last column is translation.
    pub matrix: [[f32; 4]; 3],
    /// Optional translation XYZ followed by Euler angles XYZ in radians.
    pub offset: Option<[f32; 6]>,
}

impl StaticSlot {
    /// The adjustment alone, which a child on an animated bone takes in the
    /// frame of that bone. The bone already carries the recorded matrix.
    pub fn adjustment(&self) -> Option<[[f32; 4]; 3]> {
        self.offset?;
        let matrix = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        Some(Self { matrix, ..*self }.frame())
    }

    /// The frame of the slot in its owner: the recorded matrix, which the
    /// adjustment turns about X, Y and Z of the owner and then moves.
    pub fn frame(&self) -> [[f32; 4]; 3] {
        let Some([tx, ty, tz, rx, ry, rz]) = self.offset else {
            return self.matrix;
        };
        let [(sx, cx), (sy, cy), (sz, cz)] = [rx, ry, rz].map(|angle| {
            let (sin, cos) = f64::from(angle).sin_cos();
            (sin as f32, cos as f32)
        });
        let turn = [
            [cz * cy, cz * sx * sy - sz * cx, cz * cx * sy + sz * sx, tx],
            [sz * cy, sz * sx * sy + cz * cx, sz * cx * sy - cz * sx, ty],
            [-sy, cy * sx, cy * cx, tz],
        ];
        let [x, y, z] = self.matrix;
        turn.map(|[a, b, c, t]| {
            std::array::from_fn(|i| {
                let turned = y[i] * b + x[i] * a + z[i] * c;
                if i == 3 {
                    turned + t
                } else {
                    turned
                }
            })
        })
    }
}

/// Parsed slot rows from an RSLT v4 resource.
#[derive(Clone, Debug, Default)]
pub struct SlotTable {
    /// The routing slots in serialized order.
    pub routing: Vec<StaticSlot>,
    /// The containment slots in serialized order.
    pub containment: Vec<StaticSlot>,
    /// The effect slots in serialized order.
    pub effects: Vec<StaticSlot>,
    other: Vec<StaticSlot>,
}

impl SlotTable {
    /// Whether the component can change the enabled flag of this static name.
    pub fn contains_name(&self, name: u32) -> bool {
        self.named_slot(name).is_some()
    }

    /// First row with this nonzero name across all five categories in file order.
    /// Includes rows with live joint bindings and authored adjustments.
    pub fn named_slot(&self, name: u32) -> Option<&StaticSlot> {
        if name == 0 {
            return None;
        }
        self.routing
            .iter()
            .chain(&self.containment)
            .chain(&self.effects)
            .chain(&self.other)
            .find(|slot| slot.name_hash == name)
    }

    /// Puts the slots that float on the water at `height`, the height of the
    /// water in the frame of the owner, wherever an adjustment moves them. They
    /// then are slots like any other.
    pub fn float(&mut self, height: f32) {
        for slot in &mut self.containment {
            if let Some(flags) = slot.flags.as_mut().filter(|flags| **flags & ON_WATER != 0) {
                *flags &= !ON_WATER;
                slot.matrix = slot.frame();
                slot.offset = None;
                slot.matrix[1][3] = height;
            }
        }
    }

    /// A bone selector searches slots with a joint binding. Routing slots
    /// carry a static matrix even when a bone hash is present in the file.
    pub fn bone_slot(&self, bone: u32) -> Option<&StaticSlot> {
        if bone == 0 {
            return None;
        }
        self.containment
            .iter()
            .chain(&self.effects)
            .chain(&self.other)
            .find(|slot| slot.bone_hash == bone)
    }

    /// Resolves a static attachment using the runtime's routing-before-containment lookup.
    ///
    /// Rows on the water have an answer only after [`Self::float`].
    pub fn static_placement_matrix(&self, name: u32) -> Option<[[f32; 4]; 3]> {
        if name == 0 {
            return None;
        }
        let slot = self
            .routing
            .iter()
            .chain(&self.containment)
            .find(|slot| slot.name_hash == name)?;
        (slot.flags.unwrap_or(0) & ON_WATER == 0).then(|| slot.frame())
    }

    /// The slot an attachment by name uses: the first row with the name in
    /// any of the five tables, each of which gives its static
    /// [`frame`](StaticSlot::frame). Rows on the water have one only after
    /// [`Self::float`].
    pub fn attachment_slot(&self, name: u32) -> Result<Option<&StaticSlot>, Error> {
        match self.named_slot(name) {
            // Bit 30 of a containment row only selects the link kind the
            // native world receives; the attached pose does not read it.
            Some(slot) if slot.flags.unwrap_or(0) & ON_WATER != 0 => {
                Err(Error::Invalid("attachment slot without a water height"))
            }
            slot => Ok(slot),
        }
    }
}

/// Reads the static routing slots in serialized order.
pub fn parse_routing_slots(input: &[u8]) -> Result<Vec<StaticSlot>, Error> {
    Ok(parse_slot_table(input)?.routing)
}

/// Reads the static containment slot names in serialized order.
pub fn parse_containment_slot_names(input: &[u8]) -> Result<Vec<u32>, Error> {
    Ok(parse_slot_table(input)?
        .containment
        .into_iter()
        .map(|slot| slot.name_hash)
        .collect())
}

/// Reads all five slot categories from one RSLT v4 block.
pub fn parse_slot_table(input: &[u8]) -> Result<SlotTable, Error> {
    let resource = rcol::parse(input)?;
    let mut blocks = resource
        .chunks
        .iter()
        .filter(|chunk| chunk.tgi.type_id == RSLT_TYPE);
    let block = blocks.next().ok_or(rcol::Error::Reference("RSLT block"))?;
    if blocks.next().is_some() {
        return Err(Error::Invalid("duplicate RSLT block"));
    }

    let mut reader = Reader::tagged(block.data, b"RSLT", "RSLT block tag")?;
    let version = reader.word()?;
    if version != 4 {
        return Err(Error::Version {
            kind: "RSLT",
            version,
        });
    }
    let routing_count = reader.count()?;
    let containment_count = reader.count()?;
    let effect_count = reader.count()?;
    let first_other_count = reader.count()?;
    let second_other_count = reader.count()?;
    let routing = read_rows(&mut reader, routing_count, Layout::Common)?;
    let containment = read_rows(&mut reader, containment_count, Layout::Containment)?;
    let effects = read_rows(&mut reader, effect_count, Layout::Common)?;
    let mut other = read_rows(&mut reader, first_other_count, Layout::Common)?;
    let second = read_rows(&mut reader, second_other_count, Layout::ExtraPair)?;
    other.extend(second);
    Ok(SlotTable {
        routing,
        containment,
        effects,
        other,
    })
}

enum Layout {
    Common,
    Containment,
    ExtraPair,
}

fn read_rows(
    reader: &mut Reader<'_>,
    count: usize,
    layout: Layout,
) -> Result<Vec<StaticSlot>, Error> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let words_size = count.checked_mul(4).ok_or(Error::Truncated(SLOT_TABLE))?;
    let matrices_size = count
        .checked_mul(SLOT_MATRIX_SIZE)
        .ok_or(Error::Truncated(SLOT_TABLE))?;
    let mut names = Reader::new(reader.take(words_size)?, SLOT_TABLE);
    let mut bones = Reader::new(reader.take(words_size)?, SLOT_TABLE);
    let mut flags = if matches!(layout, Layout::Containment) {
        Some(Reader::new(reader.take(words_size)?, SLOT_TABLE))
    } else {
        None
    };
    let mut matrices = Reader::new(reader.take(matrices_size)?, SLOT_MATRIX);
    if matches!(layout, Layout::ExtraPair) {
        reader.skip(count.checked_mul(8).ok_or(Error::Truncated(SLOT_TABLE))?)?;
    }
    let offsets = reader.count()?;
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(count)
        .map_err(rcol::Error::Allocation)?;
    for _ in 0..count {
        let mut matrix = [[0.0; 4]; 3];
        for value in matrix.iter_mut().flatten() {
            *value = finite_float(&mut matrices, SLOT_MATRIX)?;
        }
        slots.push(StaticSlot {
            name_hash: names.word()?,
            bone_hash: bones.word()?,
            flags: flags.as_mut().map(Reader::word).transpose()?,
            matrix,
            offset: None,
        });
    }
    for _ in 0..offsets {
        let index = reader.count()?;
        let slot = slots
            .get_mut(index)
            .ok_or(Error::Invalid("RSLT slot offset index"))?;
        let mut offset = [0.; 6];
        for value in &mut offset {
            *value = finite_float(reader, "RSLT slot adjustment")?;
        }
        slot.offset = Some(offset);
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;
    use proptest::prelude::*;

    const FIRST_MATRIX: [[f32; 4]; 3] = [
        [0.0, 0.0, -1.0, 2.75],
        [0.0, 1.0, 0.0, -4.0],
        [1.0, 0.0, 0.0, 8.25],
    ];
    const SECOND_MATRIX: [[f32; 4]; 3] = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 2.0],
        [0.0, 0.0, 1.0, 3.0],
    ];

    fn rcol(chunk: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [3, 1, 0, 0, 1, 1, 0, 0xd304_4521, 0, 44, chunk.len() as u32] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(chunk);
        bytes
    }

    fn mixed_block() -> Vec<u8> {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 2, 2, 0, 0, 0, 14, 5, 21, 0] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for value in [FIRST_MATRIX, SECOND_MATRIX]
            .into_iter()
            .flatten()
            .flatten()
        {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        for word in [1u32, 1, 0, 0, 0, 0, 0, 0, 5, 9, 23, 0, 0x100, 0x0080_0000] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for value in [SECOND_MATRIX, FIRST_MATRIX]
            .into_iter()
            .flatten()
            .flatten()
        {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk
    }

    #[test]
    fn a_slot_on_the_water_takes_the_height_of_the_water() {
        let mut table = parse_slot_table(&rcol(&mixed_block())).unwrap();
        // The second row has the flag.
        assert_eq!(table.static_placement_matrix(9), None);
        table.float(-1.5);
        let mut floating = FIRST_MATRIX;
        floating[1][3] = -1.5;
        assert_eq!(table.static_placement_matrix(9), Some(floating));
        assert_eq!(table.attachment_slot(9).unwrap().unwrap().matrix, floating);
        assert_eq!(table.containment[0].matrix, SECOND_MATRIX);
    }

    #[test]
    fn reads_distinct_routing_and_containment_slots_in_serialized_order() {
        let bytes = rcol(&mixed_block());
        assert_eq!(
            parse_routing_slots(&bytes).unwrap(),
            [
                StaticSlot {
                    name_hash: 14,
                    bone_hash: 21,
                    flags: None,
                    matrix: FIRST_MATRIX,
                    offset: None,
                },
                StaticSlot {
                    name_hash: 5,
                    bone_hash: 0,
                    flags: None,
                    matrix: SECOND_MATRIX,
                    offset: Some([0.; 6]),
                },
            ],
        );
        assert_eq!(parse_containment_slot_names(&bytes).unwrap(), [5, 9]);
        let slots = parse_slot_table(&bytes).unwrap();
        assert_eq!(slots.named_slot(5), Some(&slots.routing[1]));
        assert_eq!(slots.named_slot(9), Some(&slots.containment[1]));
        assert_eq!(slots.named_slot(0), None);
        assert_eq!(slots.containment[0].flags, Some(0x100));
        assert_eq!(slots.containment[0].matrix, SECOND_MATRIX);
        assert_eq!(slots.static_placement_matrix(14), Some(FIRST_MATRIX));
        // A same-name route with an offset still precedes the containment row.
        assert_eq!(slots.routing[1].offset, Some([0.; 6]));
        assert_eq!(slots.static_placement_matrix(5), Some(SECOND_MATRIX));
        assert_eq!(slots.static_placement_matrix(9), None);
    }

    /// Without the adjustment a saved object in such a slot has no place, and
    /// every search around it is refused.
    #[test]
    fn an_adjusted_slot_places_its_child_where_the_adjustment_says() {
        let mut table = parse_slot_table(&rcol(&mixed_block())).unwrap();
        table.containment[0].name_hash = 6;
        table.containment[0].offset = Some([10., 20., 30., 0., FRAC_PI_2, 0.]);
        // The turn about Y takes +Z to +X and +X to -Z, after the move of the
        // recorded matrix (1, 2, 3).
        let expected = [[0., 0., 1., 13.], [0., 1., 0., 22.], [-1., 0., 0., 29.]];
        let frame = table.static_placement_matrix(6).unwrap();
        for (value, expected) in frame.iter().flatten().zip(expected.iter().flatten()) {
            assert!((value - expected).abs() < 1e-5, "{frame:?}");
        }
    }

    /// The height of the water comes after the adjustment, which may turn and
    /// move the slot before.
    #[test]
    fn an_adjusted_slot_on_the_water_keeps_the_height_of_the_water() {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 0, 1, 0, 0, 0, 33, 0, ON_WATER] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for value in FIRST_MATRIX.into_iter().flatten() {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        for word in [1u32, 0] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for value in [10f32, 20., 30., 0., 0., 0.] {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        let mut table = parse_slot_table(&rcol(&chunk)).unwrap();
        let mut wanted = table.named_slot(33).unwrap().frame();
        assert_ne!(wanted, FIRST_MATRIX);
        wanted[1][3] = 7.;
        table.float(7.);
        let slot = table.attachment_slot(33).unwrap().unwrap();
        assert_eq!((slot.frame(), slot.adjustment()), (wanted, None));
    }

    #[test]
    fn accepts_an_empty_routing_table() {
        let mut chunk = b"RSLT".to_vec();
        chunk.extend_from_slice(&4u32.to_le_bytes());
        chunk.extend_from_slice(&[0; 20]);
        assert!(parse_routing_slots(&rcol(&chunk)).unwrap().is_empty());
        assert!(parse_containment_slot_names(&rcol(&chunk))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn reads_containment_when_routing_has_no_rows() {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 0, 1, 0, 0, 0, 33, 0, 4] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for value in FIRST_MATRIX.into_iter().flatten() {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        chunk.extend_from_slice(&0u32.to_le_bytes());
        let bytes = rcol(&chunk);
        assert_eq!(parse_containment_slot_names(&bytes).unwrap(), [33]);
        assert_eq!(
            parse_slot_table(&bytes)
                .unwrap()
                .static_placement_matrix(33),
            Some(FIRST_MATRIX)
        );
    }

    #[test]
    fn only_the_height_flag_refuses_a_containment_attachment_frame() {
        let table = |flags: u32| {
            let mut chunk = b"RSLT".to_vec();
            for word in [4u32, 0, 1, 0, 0, 0, 33, 7, flags] {
                chunk.extend_from_slice(&word.to_le_bytes());
            }
            for value in FIRST_MATRIX.into_iter().flatten() {
                chunk.extend_from_slice(&value.to_le_bytes());
            }
            chunk.extend_from_slice(&0u32.to_le_bytes());
            parse_slot_table(&rcol(&chunk)).unwrap()
        };
        // The horse plumb bob row: bit 30 only selects how the world links bodies.
        let saddle = table(0x4000_0001);
        let slot = saddle.attachment_slot(33).unwrap().unwrap();
        assert_eq!((slot.bone_hash, slot.matrix), (7, FIRST_MATRIX));
        assert!(table(0x0080_0001).attachment_slot(33).is_err());
        assert!(table(0x4080_0001).attachment_slot(33).is_err());
    }

    #[test]
    fn reads_the_effect_slot_category_for_attachment() {
        const FX_SLOT: u32 = 0x7019_9320;
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 0, 0, 1, 0, 0, FX_SLOT, FX_SLOT] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for value in SECOND_MATRIX.into_iter().flatten() {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        chunk.extend_from_slice(&0u32.to_le_bytes());
        let slots = parse_slot_table(&rcol(&chunk)).unwrap();
        let slot = slots.attachment_slot(FX_SLOT).unwrap().unwrap();
        assert_eq!(slots.named_slot(FX_SLOT), Some(slot));
        assert_eq!(slot.bone_hash, FX_SLOT);
        assert_eq!(slot.matrix, SECOND_MATRIX);
        assert!(slots.attachment_slot(FX_SLOT + 1).unwrap().is_none());
        chunk[20..24].copy_from_slice(&1u32.to_le_bytes());
        assert!(parse_slot_table(&rcol(&chunk)).is_err());
        chunk.extend_from_slice(&(FX_SLOT + 1).to_le_bytes());
        chunk.extend_from_slice(&[0; 4 + 48 + 4]);
        let slots = parse_slot_table(&rcol(&chunk)).unwrap();
        // The last two tables attach like the others.
        let last = slots.attachment_slot(FX_SLOT + 1).unwrap().unwrap();
        assert_eq!(slots.named_slot(FX_SLOT + 1), Some(last));
        assert_eq!(slots.named_slot(FX_SLOT + 1).unwrap().matrix, [[0.; 4]; 3]);
        assert_eq!(slots.named_slot(FX_SLOT + 2), None);
        assert_eq!(slots.attachment_slot(FX_SLOT + 2).unwrap(), None);
        assert!(slots.contains_name(FX_SLOT + 1));
        assert!(!slots.contains_name(0));
    }

    #[test]
    fn reads_the_final_table_and_keeps_the_last_adjustment() {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 0, 0, 0, 0, 1, 23, 7] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        chunk.extend_from_slice(&[0; 48 + 8]);
        chunk.extend_from_slice(&2u32.to_le_bytes());
        chunk.extend_from_slice(&[0; 28 + 4]);
        let values = [0.1f32, -0.2, 0.3, 1.0, 2.0, 3.0];
        for value in values {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        let slots = parse_slot_table(&rcol(&chunk)).unwrap();
        assert!(slots.contains_name(23));
        let last = slots.named_slot(23).unwrap();
        assert_eq!(last.bone_hash, 7);
        assert_eq!(last.offset, Some(values));
        assert_eq!(slots.attachment_slot(23).unwrap(), Some(last));
        // The same payload as routing, without the final table's two extra floats.
        chunk[8..12].copy_from_slice(&1u32.to_le_bytes());
        chunk[24..28].copy_from_slice(&0u32.to_le_bytes());
        chunk.drain(84..92);
        let slots = parse_routing_slots(&rcol(&chunk)).unwrap();
        assert_eq!(slots[0].offset, Some(values));
        let end = chunk.len();
        chunk[end - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(parse_slot_table(&rcol(&chunk)).is_err());
    }

    #[test]
    fn rejects_a_truncated_routing_table_or_inconsistent_count() {
        let mut chunk = mixed_block();
        for end in 0..chunk.len() {
            assert!(parse_routing_slots(&rcol(&chunk[..end])).is_err());
        }
        chunk[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_routing_slots(&rcol(&chunk)).is_err());
        let mut chunk = mixed_block();
        chunk[144..148].copy_from_slice(&2u32.to_le_bytes());
        assert!(matches!(
            parse_slot_table(&rcol(&chunk)),
            Err(Error::Invalid("RSLT slot offset index"))
        ));
    }

    #[test]
    fn rejects_unsupported_versions_and_nonfinite_matrices() {
        let mut chunk = mixed_block();
        chunk[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(matches!(
            parse_routing_slots(&rcol(&chunk)),
            Err(Error::Version {
                kind: "RSLT",
                version: 3,
            })
        ));
        chunk[4..8].copy_from_slice(&4u32.to_le_bytes());
        let end = chunk.len();
        chunk[end - 8..end - 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(matches!(
            parse_routing_slots(&rcol(&chunk)),
            Err(Error::Invalid("RSLT slot matrix"))
        ));
    }

    proptest! {
        #[test]
        fn handles_arbitrary_routing_payloads(
            containers in 0u32..16,
            routing_slots in 0u32..16,
            remaining in proptest::array::uniform3(0u32..8),
            payload in proptest::collection::vec(any::<u8>(), 0..2048),
        ) {
            let mut chunk = b"RSLT".to_vec();
            for word in [4u32, routing_slots, containers].into_iter().chain(remaining) {
                chunk.extend_from_slice(&word.to_le_bytes());
            }
            chunk.extend_from_slice(&payload);
            let _ = parse_slot_table(&rcol(&chunk));
        }
    }
}
