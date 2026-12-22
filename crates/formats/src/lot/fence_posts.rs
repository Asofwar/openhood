//! The fence posts of a lot. They stand on grid points apart from the wall graph,
//! whose edges carry the segments between them.

use super::{finite_float, table, Error, Reader};
use std::collections::BTreeMap;

/// Construction resource containing the posts.
pub const TYPE: u32 = 0x9133_81f2;
/// The posts' own finish palette, of group [`PALETTE_GROUP`].
pub const PALETTE_TYPE: u32 = 0x0891_32e8;
pub const PALETTE_GROUP: u32 = 0x0091_3c61;

const KIND: &str = "lot fence posts";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Post {
    /// Signed floor, zero on the ground.
    pub floor: i32,
    /// Grid coordinates X and Z.
    pub position: [f32; 2],
    /// Ordinal of the fence preset in the lot key table.
    pub preset: u16,
    /// Row of the finish palette, zero for the model's own materials.
    pub finish: u16,
}

/// Reads versions two and four. Version three spells the finish out in each
/// row; no known lot uses it.
pub fn parse(data: &[u8]) -> Result<Vec<Post>, Error> {
    let mut reader = Reader::new(data, KIND);
    let version = reader.word()?;
    if !matches!(version, 2 | 4) {
        return Err(Error::Version {
            kind: KIND,
            version,
        });
    }
    let mut rows = table(&mut reader, if version == 2 { 14 } else { 16 }, KIND)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid(KIND));
    }
    let mut posts = Vec::new();
    while !rows.remaining().is_empty() {
        posts.push(Post {
            floor: rows.word()? as i32,
            position: [
                finite_float(&mut rows, KIND)?,
                finite_float(&mut rows, KIND)?,
            ],
            preset: u16::from_le_bytes(rows.array()?),
            finish: if version == 2 {
                0
            } else {
                u16::from_le_bytes(rows.array()?)
            },
        });
    }
    Ok(posts)
}

/// Writes the posts as version four.
pub fn encode(posts: &[Post]) -> Vec<u8> {
    let mut data = 4u32.to_le_bytes().to_vec();
    data.extend((posts.len() as u32).to_le_bytes());
    for post in posts {
        data.extend(post.floor.to_le_bytes());
        for coordinate in post.position {
            data.extend(coordinate.to_le_bytes());
        }
        data.extend(post.preset.to_le_bytes());
        data.extend(post.finish.to_le_bytes());
    }
    data
}

/// Reads the finish palette: diffuse program, specular program and preset by row.
pub fn parse_palette(data: &[u8]) -> Result<BTreeMap<u16, [u16; 3]>, Error> {
    let mut reader = Reader::new(data, KIND);
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: KIND,
            version,
        });
    }
    let mut rows = table(&mut reader, 14, KIND)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid(KIND));
    }
    let mut palette = BTreeMap::new();
    while !rows.remaining().is_empty() {
        let mut keys = [0; 3];
        for key in &mut keys {
            *key = u16::from_le_bytes(rows.array()?);
        }
        let row = u16::try_from(rows.word()?).map_err(|_| Error::Invalid(KIND))?;
        rows.skip(4)?;
        if row == 0 || palette.insert(row, keys).is_some() {
            return Err(Error::Invalid(KIND));
        }
    }
    Ok(palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_versions_give_the_posts_and_only_the_later_one_their_finish() {
        for version in [2u32, 4] {
            let mut data = [version, 2].map(u32::to_le_bytes).concat();
            for (floor, x) in [(0i32, 4f32), (-1, 5.)] {
                data.extend(floor.to_le_bytes());
                data.extend([x, 9.].map(f32::to_le_bytes).concat());
                data.extend(0x31u16.to_le_bytes());
                if version == 4 {
                    data.extend(7u16.to_le_bytes());
                }
            }
            let post = |floor, x| Post {
                floor,
                position: [x, 9.],
                preset: 0x31,
                finish: if version == 4 { 7 } else { 0 },
            };
            assert_eq!(parse(&data).unwrap(), [post(0, 4.), post(-1, 5.)]);
            data.push(0);
            assert!(parse(&data).is_err());
        }
        assert!(parse(&[3, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn a_palette_row_keeps_its_three_keys() {
        let mut data = [1u32, 1].map(u32::to_le_bytes).concat();
        data.extend([5u16, 6, 7].map(u16::to_le_bytes).concat());
        data.extend([195u32, 12].map(u32::to_le_bytes).concat());
        assert_eq!(
            parse_palette(&data).unwrap(),
            BTreeMap::from([(195, [5, 6, 7])])
        );
    }
}
