//! Stilted foundations are grouped by the lot, independently of its wall
//! graph. A single set of finish ordinals covers every post in a group.

use super::{finite_float, Error, Reader};
use std::collections::{BTreeMap, BTreeSet};

/// Construction resource containing the grouped foundation posts.
pub const TYPE: u32 = 0x0f3f_5476;

#[derive(Debug, Clone, Copy)]
pub struct Post {
    pub id: u32,
    pub position: [f32; 3],
    pub yaw: f32,
    pub anchor: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct Group {
    pub id: u32,
    /// Catalog, diffuse program, specular program, preset.
    pub style: [u16; 4],
    pub top: f32,
    pub posts: Vec<Post>,
}

/// Read versions one through three. The oldest form shares the physical
/// post coordinates with its partition anchor.
pub fn parse(data: &[u8]) -> Result<Vec<Group>, Error> {
    let mut src = Reader::new(data, "stilted foundation");
    let version = src.word()?;
    if !(1..=3).contains(&version) {
        return Err(Error::Version {
            kind: "stilted foundation",
            version,
        });
    }
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for _ in 0..src.count()? {
        let id = src.word()?;
        if !seen.insert(id) {
            return Err(Error::Invalid("duplicate foundation group"));
        }
        let mut style = [0u16; 4];
        for field in &mut style {
            *field = u16::from_le_bytes(src.array()?);
        }
        let top = finite_float(&mut src, "foundation height")?;
        let mut posts = Vec::new();
        for _ in 0..src.count()? {
            let id = src.word()?;
            let mut float = || finite_float(&mut src, "foundation post");
            let position = [float()?, float()?, float()?];
            let yaw = float()?;
            let anchor = if version >= 2 {
                [float()?, float()?]
            } else {
                [position[0], position[2]]
            };
            posts.push(Post {
                id,
                position,
                yaw,
                anchor,
            });
        }
        result.push(Group {
            id,
            style,
            top,
            posts,
        });
    }
    if !src.remaining().is_empty() {
        return Err(Error::Invalid("foundation trailing data"));
    }
    Ok(result)
}

/// Return the closest post's group in the pick's local partition.
pub fn closest(groups: &[Group], point: [f32; 2]) -> Option<&Group> {
    groups
        .iter()
        .flat_map(|group| {
            group.posts.iter().filter_map(move |post| {
                let [x, z] = [point[0] - post.position[0], point[1] - post.position[2]];
                (x.abs() <= 3. && z.abs() <= 3.).then_some((x * x + z * z, group))
            })
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)))
        .map(|(_, group)| group)
}

/// Change only style fields, preserving post IDs, position, yaw and anchors.
pub fn with_styles(mut data: Vec<u8>, changes: &BTreeMap<u32, [u16; 4]>) -> Result<Vec<u8>, Error> {
    let groups = parse(&data)?;
    let stride = if data[0] == 1 { 20 } else { 28 };
    let mut offset = 8;
    let mut changed = 0;
    for group in groups {
        if let Some(style) = changes.get(&group.id) {
            for (dst, n) in data[offset + 4..offset + 12].chunks_exact_mut(2).zip(style) {
                dst.copy_from_slice(&n.to_le_bytes());
            }
            changed += 1;
        }
        offset += 20 + stride * group.posts.len();
    }
    if changed != changes.len() {
        return Err(Error::Invalid("missing foundation group"));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_pick_and_repaint_leave_the_neighbour_and_geometry_intact() {
        for version in 1..=3u32 {
            let mut bytes = version.to_le_bytes().to_vec();
            bytes.extend(2u32.to_le_bytes());
            for n in [1u32, 2] {
                bytes.extend(n.to_le_bytes());
                bytes.extend([0; 8]);
                bytes.extend(2f32.to_le_bytes());
                bytes.extend(1u32.to_le_bytes());
                bytes.extend((n * 8).to_le_bytes());
                for f in [n as f32, 0., 1., 0.] {
                    bytes.extend(f.to_le_bytes());
                }
                if version >= 2 {
                    bytes.extend([0; 8]);
                }
            }
            let groups = parse(&bytes).unwrap();
            assert_eq!(closest(&groups, [1.8, 1.]).unwrap().id, 2);
            assert!(closest(&groups, [7., 1.]).is_none());
            let saved = with_styles(bytes.clone(), &BTreeMap::from([(2, [3, 4, 5, 6])])).unwrap();
            let changed = parse(&saved).unwrap();
            assert_eq!(changed[0].style, [0; 4]);
            assert_eq!(changed[1].style, [3, 4, 5, 6]);
            assert_eq!(changed[1].posts[0].id, 16);
            bytes.pop();
            assert!(parse(&bytes).is_err());
        }
    }
}
