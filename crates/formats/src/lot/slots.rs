use crate::rcol::{self, reader::Reader};

use super::{finite_float, Error};

/// DBPF resource type of an RSLT slot table.
pub const RSLT_TYPE: u32 = 0xd304_4521;

const CONTAINER_SLOT_SIZE: usize = 58;
const ROUTING_MATRIX_SIZE: usize = 48;
const ROUTING_TABLE: &str = "RSLT routing table";
const ROUTING_MATRIX: &str = "RSLT routing slot matrix";

/// One routing slot from an RSLT v4 block, in serialized order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutingSlot {
    /// The slot name hash.
    pub name_hash: u32,
    /// The recorded bone name hash.
    pub bone_hash: u32,
    /// The routing slot flags.
    pub flags: u32,
    /// The three rows of the local affine matrix. The last column is translation.
    pub matrix: [[f32; 4]; 3],
}

/// Reads the routing slots from the sole RSLT v4 block of an RCOL resource.
/// Slot categories following the routing table remain opaque.
pub fn parse_routing_slots(input: &[u8]) -> Result<Vec<RoutingSlot>, Error> {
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
    let containers = reader.count()?;
    let count = reader.count()?;
    reader.skip_items(3, 4)?;
    reader.skip_items(containers, CONTAINER_SLOT_SIZE)?;

    let words_size = count
        .checked_mul(4)
        .ok_or(Error::Truncated(ROUTING_TABLE))?;
    let matrices_size = count
        .checked_mul(ROUTING_MATRIX_SIZE)
        .ok_or(Error::Truncated(ROUTING_TABLE))?;
    let mut names = Reader::new(reader.take(words_size)?, ROUTING_TABLE);
    let mut bones = Reader::new(reader.take(words_size)?, ROUTING_TABLE);
    let mut flags = Reader::new(reader.take(words_size)?, ROUTING_TABLE);
    let mut matrices = Reader::new(reader.take(matrices_size)?, ROUTING_MATRIX);

    let mut slots = Vec::new();
    slots
        .try_reserve_exact(count)
        .map_err(rcol::Error::Allocation)?;
    for _ in 0..count {
        let mut matrix = [[0.0; 4]; 3];
        for value in matrix.iter_mut().flatten() {
            *value = finite_float(&mut matrices, ROUTING_MATRIX)?;
        }
        slots.push(RoutingSlot {
            name_hash: names.word()?,
            bone_hash: bones.word()?,
            flags: flags.word()?,
            matrix,
        });
    }

    Ok(slots)
}

#[cfg(test)]
mod tests {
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

    fn routing_block() -> Vec<u8> {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 1, 2, 0, 0, 0] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        chunk.extend_from_slice(&[0xa5; 58]);
        for word in [14u32, 5, 21, 0, 0x4000_0001, 0x100] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        for row in [FIRST_MATRIX, SECOND_MATRIX].into_iter().flatten() {
            for value in row {
                chunk.extend_from_slice(&value.to_le_bytes());
            }
        }
        chunk
    }

    #[test]
    fn reads_routing_slots_in_serialized_order() {
        assert_eq!(
            parse_routing_slots(&rcol(&routing_block())).unwrap(),
            [
                RoutingSlot {
                    name_hash: 14,
                    bone_hash: 21,
                    flags: 0x4000_0001,
                    matrix: FIRST_MATRIX,
                },
                RoutingSlot {
                    name_hash: 5,
                    bone_hash: 0,
                    flags: 0x100,
                    matrix: SECOND_MATRIX,
                },
            ],
        );
    }

    #[test]
    fn accepts_an_empty_routing_table() {
        let mut chunk = b"RSLT".to_vec();
        chunk.extend_from_slice(&4u32.to_le_bytes());
        chunk.extend_from_slice(&[0; 20]);
        assert!(parse_routing_slots(&rcol(&chunk)).unwrap().is_empty());
    }

    #[test]
    fn rejects_a_truncated_routing_table_or_inconsistent_count() {
        let mut chunk = routing_block();
        for end in 0..chunk.len() {
            assert!(parse_routing_slots(&rcol(&chunk[..end])).is_err());
        }
        chunk[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_routing_slots(&rcol(&chunk)).is_err());
    }

    #[test]
    fn rejects_unsupported_versions_and_nonfinite_matrices() {
        let mut chunk = routing_block();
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
        chunk[end - 4..].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(matches!(
            parse_routing_slots(&rcol(&chunk)),
            Err(Error::Invalid("RSLT routing slot matrix"))
        ));
    }

    proptest! {
        #[test]
        fn handles_arbitrary_routing_payloads(
            containers in 0u32..16,
            routing_slots in 0u32..16,
            payload in proptest::collection::vec(any::<u8>(), 0..2048),
        ) {
            let mut chunk = b"RSLT".to_vec();
            for word in [4u32, containers, routing_slots, 0, 0, 0] {
                chunk.extend_from_slice(&word.to_le_bytes());
            }
            chunk.extend_from_slice(&payload);
            let _ = parse_routing_slots(&rcol(&chunk));
        }
    }
}
