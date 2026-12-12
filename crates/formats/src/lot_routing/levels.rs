//! Routing spaces, geometry references and their saved quadtree masks.

use super::{field, Error};

/// One saved routing space on a lot.
#[derive(Debug, PartialEq, Eq)]
pub struct RoutingLevel<'a> {
    /// Signed floor ID used to select the routing space.
    pub floor: i32,
    /// Two words following the level record version, in their saved bit representation.
    pub header_fields: [u32; 2],
    /// Geometry map entries in the order used by quadtree leaf references.
    pub geometry: Vec<LevelGeometryRef>,
    /// Quadtree nodes in saved preorder, with branches before their children.
    pub nodes: Vec<LevelMaskNode<'a>>,
}

/// A footprint instance in a level's geometry table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelGeometryRef {
    /// Saved geometry register ID, independent of the record's byte order.
    pub geometry_id: u32,
    /// Four bytes retained in the native footprint map entry.
    pub metadata: u32,
}

/// A compact routing quadtree node with its saved header.
#[derive(Debug, PartialEq, Eq)]
pub enum LevelMaskNode<'a> {
    /// Child nodes follow in descending order of bits 27 through 24 of the header.
    Branch(u32),
    /// Leaf records hold indices into the level's geometry table and their mask words.
    Leaf(LevelMaskLeaf<'a>),
}

/// A quadtree leaf with a borrowed list of its geometry references.
#[derive(Debug, PartialEq, Eq)]
pub struct LevelMaskLeaf<'a> {
    /// The original packed node header.
    pub header: u32,
    references: &'a [u8],
}

impl LevelMaskLeaf<'_> {
    /// Returns the saved geometry references in this leaf.
    pub fn references(&self) -> impl ExactSizeIterator<Item = LevelMaskRef> + '_ {
        self.references.chunks_exact(12).map(|record| LevelMaskRef {
            level_index: u32::from_le_bytes(record[..4].try_into().expect("leaf index")),
            mask: u64::from_le_bytes(record[4..].try_into().expect("leaf mask")),
        })
    }
}

/// A saved mask for one footprint instance in the leaf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelMaskRef {
    /// Zero-based index into this level's geometry table.
    pub level_index: u32,
    /// Eight mask bytes in their saved bit representation.
    pub mask: u64,
}

pub(super) fn parse(
    mut bytes: &[u8],
    has_geometry: impl Fn(u32) -> bool,
) -> Result<Vec<RoutingLevel<'_>>, Error> {
    let count = take_word(&mut bytes)? as usize;
    if count > bytes.len() / 24 {
        return Err(Error::LevelSection);
    }
    let mut levels = Vec::with_capacity(count);
    for _ in 0..count {
        let floor = take_word(&mut bytes)? as i32;
        if take_word(&mut bytes)? != 1 {
            return Err(Error::LevelSection);
        }
        let header_fields = [take_word(&mut bytes)?, take_word(&mut bytes)?];
        let geometry_count = take_word(&mut bytes)?;
        if geometry_count as usize > bytes.len() / 8 {
            return Err(Error::LevelSection);
        }
        let mut geometry = Vec::with_capacity(geometry_count as usize);
        for _ in 0..geometry_count {
            let geometry_id = take_word(&mut bytes)?;
            if !has_geometry(geometry_id) {
                return Err(Error::LevelSection);
            }
            geometry.push(LevelGeometryRef {
                geometry_id,
                metadata: take_word(&mut bytes)?,
            });
        }
        let nodes = read_nodes(&mut bytes, geometry_count)?;
        levels.push(RoutingLevel {
            floor,
            header_fields,
            geometry,
            nodes,
        });
    }
    if !bytes.is_empty() {
        return Err(Error::LevelSection);
    }
    Ok(levels)
}

fn read_nodes<'a>(
    bytes: &mut &'a [u8],
    geometry_count: u32,
) -> Result<Vec<LevelMaskNode<'a>>, Error> {
    let count = take_word(bytes)? as usize;
    if count > bytes.len() / 4 {
        return Err(Error::LevelSection);
    }
    let mut nodes = Vec::with_capacity(count);
    let mut pending = usize::from(count != 0);
    for remaining in (0..count).rev() {
        pending = pending.checked_sub(1).ok_or(Error::LevelSection)?;
        let header = take_word(bytes)?;
        match header & 3 {
            0 => {
                let leaf = LevelMaskLeaf {
                    header,
                    references: take(bytes, (header >> 24) as usize * 12)?,
                };
                if leaf
                    .references()
                    .any(|entry| entry.level_index >= geometry_count)
                {
                    return Err(Error::LevelSection);
                }
                nodes.push(LevelMaskNode::Leaf(leaf));
            }
            1 => {
                pending += ((header >> 24) & 0xf).count_ones() as usize;
                nodes.push(LevelMaskNode::Branch(header));
            }
            _ => return Err(Error::LevelSection),
        }
        if pending > remaining {
            return Err(Error::LevelSection);
        }
    }
    Ok(nodes)
}

fn take_word(bytes: &mut &[u8]) -> Result<u32, Error> {
    let value = u32::from_le_bytes(field(bytes, 0).ok_or(Error::LevelSection)?);
    *bytes = &bytes[4..];
    Ok(value)
}

fn take<'a>(bytes: &mut &'a [u8], length: usize) -> Result<&'a [u8], Error> {
    let (value, rest) = bytes.split_at_checked(length).ok_or(Error::LevelSection)?;
    *bytes = rest;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture() -> Vec<u8> {
        [
            1_u32,
            u32::MAX,
            1,
            0x7f7fffff,
            12,
            2,
            955,
            0x200,
            955,
            2,
            3,
            0x09000001,
            0x01000000,
            0,
            0x80808080,
            0x80808080,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    #[test]
    fn reads_signed_floor_repeated_geometry_and_leaf_indices() {
        let fixture = fixture();
        let levels = parse(&fixture, |id| id == 955).unwrap();
        let level = &levels[0];
        assert_eq!(level.floor, -1);
        assert_eq!(
            level.geometry[1],
            LevelGeometryRef {
                geometry_id: 955,
                metadata: 2
            }
        );
        assert_eq!(level.nodes[0], LevelMaskNode::Branch(0x09000001));
        let LevelMaskNode::Leaf(leaf) = &level.nodes[1] else {
            panic!("missing leaf")
        };
        assert_eq!(
            leaf.references().next(),
            Some(LevelMaskRef {
                level_index: 0,
                mask: 0x8080808080808080
            })
        );
    }

    #[test]
    fn rejects_missing_geometry_truncated_nodes_and_dangling_leaf_indices() {
        let mut fixture = fixture();
        assert_eq!(parse(&fixture, |_| false), Err(Error::LevelSection));
        assert_eq!(
            parse(&fixture[..fixture.len() - 1], |_| true),
            Err(Error::LevelSection)
        );
        fixture[52..56].copy_from_slice(&2_u32.to_le_bytes());
        assert_eq!(parse(&fixture, |_| true), Err(Error::LevelSection));
        fixture[52..56].fill(0);
        fixture[44..48].copy_from_slice(&0x08000001_u32.to_le_bytes());
        assert_eq!(parse(&fixture, |_| true), Err(Error::LevelSection));
    }

    proptest! {
        #[test]
        fn arbitrary_level_data_does_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse(&bytes, |_| true);
        }
    }
}
