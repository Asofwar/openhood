//! Original SpeedTree resources of the base game: billboards, bounds, the plant recipe
//! and the branches grown from it.

use oh_dbpf::Tgi;

use crate::{
    rcol::{self, reader::Reader, Error},
    types,
};

mod detail;
mod growth;
mod recipe;

pub use detail::{closeness, Detail};
pub use growth::{
    grow, Foliage, Plant, PlantLeaf, PlantSurface, Ribbon, Ring, Shoot, Shoots, SurfaceVertex,
};
pub use recipe::{
    recipe, Atlas, Bark, Bumps, ControlPoint, Crowding, Curve, Details, Flares, Floor, Frond,
    FrondRule, FrondShape, Growth, Leaf, LeafDetails, LeafFade, LeafMesh, LeafRule, LeafVertex,
    Level, Recipe, Rectangle, Roots, Snap,
};

/// Resource holding the legacy SpeedTree procedural definition and image atlas metadata.
pub const SPT: u32 = 0x00b5_52ea;

const HEADER: &[u8] = b"\xe8\x03\x00\x00\x0c\x00\x00\x00__IdvSpt_02_\xea\x03\x00\x00";
const ATLAS_SECTION: &[u8] = b"\x10\x27\x00\x00\x12\x27\x00\x00";
const BILLBOARD_MAP: &[u8] = b"\x69\xea\x00\x00\x70\x11\x01\x00";
const BILLBOARD_METADATA: &[u8] = b"\x20\x4e\x00\x00\x22\x4e\x00\x00";
const USER_DATA: &[u8] = b"\x38\x4a\x00\x00\x3a\x4a\x00\x00";

/// Plant category that the author wrote into the SPT user data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlantType {
    /// Also stands for a missing or unknown category.
    #[default]
    Large,
    Small,
    Shrub,
    Cover,
}

/// Reads `type` from the `key = value;` pairs of the SPT user data.
pub fn plant_type(spt: &[u8]) -> Result<PlantType, Error> {
    let data = spt
        .strip_prefix(HEADER)
        .ok_or(Error::Invalid("SPT header version"))?;
    let Some(section) = find_section(data, USER_DATA)? else {
        return Ok(PlantType::default());
    };
    let mut reader = Reader::new(section, "SPT user data");
    let length = reader.count()?;
    let text = reader.take(length)?;
    expect_tag(&mut reader, 19_001)?;
    let value = text.split(|&byte| byte == b';').find_map(|pair| {
        let split = pair.iter().position(|&byte| byte == b'=')?;
        let (key, value) = pair.split_at(split);
        key.trim_ascii()
            .eq_ignore_ascii_case(b"type")
            .then(|| value[1..].trim_ascii().to_ascii_lowercase())
    });
    Ok(match value.as_deref() {
        Some(b"small") => PlantType::Small,
        Some(b"shrub") => PlantType::Shrub,
        Some(b"cover") => PlantType::Cover,
        _ => PlantType::Large,
    })
}

/// Original billboard frames and their source atlas.
#[derive(Debug, PartialEq)]
pub struct Billboard {
    /// Diffuse DDS key derived from the billboard map name and SPT group.
    pub texture: Tgi,
    /// Vertical frames in stored order, each with right-top, left-top, left-bottom,
    /// right-bottom UVs in DDS coordinates.
    pub frames: Vec<[[f32; 2]; 4]>,
    /// Last atlas entry when the source marks it as a horizontal billboard.
    pub horizontal: Option<[[f32; 2]; 4]>,
}

/// Reads the XYZ minimum and maximum of the selected SPT2 TREE chunk.
pub fn bounds(spt2: &[u8], key: Tgi) -> Result<[[f32; 3]; 2], Error> {
    let (mut reader, _) = tree(spt2, key)?;
    read_bounds(&mut reader)
}

/// Whether TREE has a nonempty canopy point array for ground leaf cover.
/// Version 0x0202 stores point and coordinate counts at bytes 60 and 64,
/// followed by 12 bytes per point. Version 0x0201 has no such array.
pub fn drops_leaves(spt2: &[u8], key: Tgi) -> Result<bool, Error> {
    let (mut reader, version) = tree(spt2, key)?;
    if version == 0x0201 {
        return Ok(false);
    }
    reader.skip(60 - 8)?;
    let points = reader.word()?;
    let coordinates = reader.word()?;
    if points == 0 || points.checked_mul(3) != Some(coordinates) {
        return Ok(false);
    }
    reader.skip_items(points as usize, 12)?;
    Ok(true)
}

/// Dimensions used to insert a group of plants into the spatial index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collision {
    /// How deep the plant is set into the ground, before per-instance
    /// scaling.
    pub depth: f32,
    /// Half of the vertical extent, before per-instance scaling.
    pub half_height: f32,
    /// Horizontal extent of the physical shape, independent of the foliage.
    pub radius: f32,
    /// Shape selector, widened from a byte in the older version.
    pub kind: u32,
}

/// Reads the shape parameters that follow the bounds in an SPT2 TREE chunk.
pub fn collision(spt2: &[u8], key: Tgi) -> Result<Collision, Error> {
    let (mut reader, version) = tree(spt2, key)?;
    let [min, max] = read_bounds(&mut reader)?;
    reader.skip(2 * 4)?;
    let depth = f32::from_bits(reader.word()?);
    let radius = f32::from_bits(reader.word()?);
    if !radius.is_finite() || radius < 0. {
        return Err(Error::Invalid("SPT2 TREE radius"));
    }
    let kind = if version == 0x0201 {
        u32::from(reader.array::<1>()?[0])
    } else {
        reader.word()?
    };
    Ok(Collision {
        depth,
        half_height: (max[1] - min[1]) * 0.5,
        radius,
        kind,
    })
}

/// Reads the average size of the plant and how far from it a new one can be.
/// They follow the bounds in an SPT2 TREE chunk.
pub fn size(spt2: &[u8], key: Tgi) -> Result<[f32; 2], Error> {
    let (mut reader, _) = tree(spt2, key)?;
    read_bounds(&mut reader)?;
    let average = f32::from_bits(reader.word()?);
    let variance = f32::from_bits(reader.word()?);
    if !(average > 0. && average.is_finite() && variance.is_finite()) {
        return Err(Error::Invalid("SPT2 TREE size"));
    }
    Ok([average, variance])
}

fn tree(spt2: &[u8], key: Tgi) -> Result<(Reader<'_>, u32), Error> {
    let graph = rcol::parse(spt2)?;
    let chunk = graph
        .chunks
        .iter()
        .find(|chunk| chunk.tgi == key && chunk.has_tag(b"TREE"))
        .ok_or(Error::Reference("SPT2 TREE chunk"))?;
    let mut reader = Reader::tagged(chunk.data, b"TREE", "SPT2 TREE chunk")?;
    let version = reader.word()?;
    if !matches!(version, 0x0201 | 0x0202) {
        return Err(Error::Invalid("SPT2 TREE version"));
    }
    Ok((reader, version))
}

fn read_bounds(reader: &mut Reader<'_>) -> Result<[[f32; 3]; 2], Error> {
    let mut bounds = [[0.; 3]; 2];
    for coordinate in bounds.iter_mut().flatten() {
        *coordinate = f32::from_bits(reader.word()?);
    }
    let [min, max] = bounds;
    if min
        .into_iter()
        .zip(max)
        .any(|(lower, upper)| lower >= upper || !(upper - lower).is_finite())
    {
        return Err(Error::Invalid("SPT2 TREE bounds"));
    }
    Ok(bounds)
}

/// Reads the baked views of a legacy SPT, if the source stores any.
pub fn billboard(spt: &[u8], group: u32) -> Result<Option<Billboard>, Error> {
    let data = spt
        .strip_prefix(HEADER)
        .ok_or(Error::Invalid("SPT header version"))?;
    let mut atlas = Reader::new(unique_section(data, ATLAS_SECTION)?, "SPT atlas UVs");
    let leaves = atlas.count()?;
    atlas.skip_items(leaves, 32)?;
    expect_tag(&mut atlas, 10_003)?;
    let frame_count = atlas.count()?;
    let frame_bytes = frame_count
        .checked_mul(32)
        .ok_or(Error::Invalid("SPT billboard frame count"))?;
    let mut frame_data = Reader::new(atlas.take(frame_bytes)?, "SPT billboard frames");
    expect_tag(&mut atlas, 10_004)?;
    let fronds = atlas.count()?;
    atlas.skip_items(fronds, 32)?;
    expect_tag(&mut atlas, 10_001)?;
    if frame_count == 0 {
        return Ok(None);
    }
    let mut frames = Vec::with_capacity(frame_count);
    for _ in 0..frame_count {
        frames.push(read_frame(&mut frame_data)?);
    }
    let horizontal = if has_horizontal_billboard(data)? {
        frames.pop()
    } else {
        None
    };
    let mut map = Reader::new(unique_section(data, BILLBOARD_MAP)?, "SPT billboard map");
    expect_tag(&mut map, 70_002)?;
    let length = map.count()?;
    let filename = map.take(length)?;
    for tag in 70_003..=70_008 {
        expect_tag(&mut map, tag)?;
        let size = map.count()?;
        map.skip(size)?;
    }
    expect_tag(&mut map, 70_001)?;
    let path =
        std::str::from_utf8(filename).map_err(|_| Error::Invalid("SPT billboard map path"))?;
    let texture = path
        .to_ascii_lowercase()
        .ends_with(".tga")
        .then(|| texture(path, group))
        .flatten()
        .ok_or(Error::Invalid("SPT billboard map filename"))?;
    Ok(Some(Billboard {
        texture,
        frames,
        horizontal,
    }))
}

/// Key of the texture that an authoring path names, in the group of the SPT.
/// `None` for a path without a file name.
#[must_use]
pub fn texture(path: &str, group: u32) -> Option<Tgi> {
    let basename = path.rsplit(['/', '\\']).next()?;
    let name = basename.rsplit_once('.').map_or(basename, |(name, _)| name);
    if name.is_empty() {
        return None;
    }
    let instance = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    });
    Some(Tgi {
        type_id: types::DDS,
        group,
        instance,
    })
}

fn has_horizontal_billboard(data: &[u8]) -> Result<bool, Error> {
    let Some(metadata) = find_section(data, BILLBOARD_METADATA)? else {
        return Ok(false);
    };
    let mut reader = Reader::new(metadata, "SPT billboard metadata");
    let length = reader.count()?;
    reader.skip(length)?;
    let mut horizontal = false;
    loop {
        match reader.word()? {
            20_001 => return Ok(horizontal),
            20_003 => horizontal = reader.array::<1>()?[0] != 0,
            20_004 => reader.skip(1)?,
            20_005 => reader.skip(32)?,
            _ => return Err(Error::Invalid("SPT billboard metadata tag")),
        }
    }
}

fn read_frame(frame: &mut Reader<'_>) -> Result<[[f32; 2]; 4], Error> {
    let mut uv = [[0.; 2]; 4];
    for [u, v] in &mut uv {
        *u = f32::from_bits(frame.word()?);
        *v = 1. - f32::from_bits(frame.word()?);
    }
    let [[right, top], [left, top_left], [left_bottom, bottom], [right_bottom, bottom_right]] = uv;
    if !(0. ..right).contains(&left)
        || right > 1.
        || !(0. ..bottom).contains(&top)
        || bottom > 1.
        || [right, left, top, bottom] != [right_bottom, left_bottom, top_left, bottom_right]
    {
        return Err(Error::Invalid("SPT billboard UV rectangle"));
    }
    Ok(uv)
}

fn expect_tag(reader: &mut Reader<'_>, tag: u32) -> Result<(), Error> {
    if reader.word()? != tag {
        return Err(Error::Invalid("SPT section tag"));
    }
    Ok(())
}

fn unique_section<'a>(data: &'a [u8], marker: &[u8]) -> Result<&'a [u8], Error> {
    find_section(data, marker)?.ok_or(Error::Reference("SPT section"))
}

fn find_section<'a>(data: &'a [u8], marker: &[u8]) -> Result<Option<&'a [u8]>, Error> {
    let mut matches = data
        .windows(marker.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == marker).then_some(index));
    let Some(start) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(Error::Invalid("ambiguous SPT section"));
    }
    Ok(Some(&data[start + marker.len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const FRAME: [f32; 8] = [0.5, 0.75, 0.25, 0.75, 0.25, 0.5, 0.5, 0.5];
    const OTHER_FRAME: [f32; 8] = [1., 0.5, 0.75, 0.5, 0.75, 0.25, 1., 0.25];

    fn resource(frames: &[[f32; 8]]) -> Vec<u8> {
        let mut data = HEADER.to_vec();
        data.extend(ATLAS_SECTION);
        for word in [0u32, 10_003, frames.len() as u32] {
            data.extend(word.to_le_bytes());
        }
        for component in frames.iter().flatten() {
            data.extend(component.to_le_bytes());
        }
        for word in [10_004u32, 0, 10_001] {
            data.extend(word.to_le_bytes());
        }
        data.extend(BILLBOARD_MAP);
        let filename = b"test\\Foo.TGA";
        for word in [70_002u32, filename.len() as u32] {
            data.extend(word.to_le_bytes());
        }
        data.extend(filename);
        for tag in 70_003u32..=70_008 {
            data.extend(tag.to_le_bytes());
            data.extend(0u32.to_le_bytes());
        }
        data.extend(70_001u32.to_le_bytes());
        data
    }

    #[test]
    fn reads_vertical_billboard_and_converts_image_coordinates() {
        let billboard = billboard(&resource(&[FRAME, OTHER_FRAME]), 7)
            .unwrap()
            .unwrap();
        assert_eq!(
            billboard.texture,
            Tgi {
                type_id: types::DDS,
                group: 7,
                instance: 0xd8cb_c718_6ba1_3533,
            }
        );
        assert_eq!(
            billboard.frames,
            [
                [[0.5, 0.25], [0.25, 0.25], [0.25, 0.5], [0.5, 0.5]],
                [[1., 0.5], [0.75, 0.5], [0.75, 0.75], [1., 0.75]],
            ]
        );
    }

    #[test]
    fn rejects_an_invalid_billboard_frame_after_a_valid_one() {
        let mut invalid = OTHER_FRAME;
        invalid[0] = f32::NAN;
        assert!(matches!(
            billboard(&resource(&[FRAME, invalid]), 7),
            Err(Error::Invalid("SPT billboard UV rectangle"))
        ));
    }

    #[test]
    fn handles_horizontal_frame_separately_from_vertical_angles() {
        let mut data = resource(&[FRAME, OTHER_FRAME]);
        for word in [20_000u32, 20_002, 0, 20_003] {
            data.extend(word.to_le_bytes());
        }
        data.push(1);
        data.extend(20_004u32.to_le_bytes());
        data.push(0);
        data.extend(20_005u32.to_le_bytes());
        data.extend([0; 32]);
        data.extend(20_001u32.to_le_bytes());
        let atlas = billboard(&data, 7).unwrap().unwrap();
        assert_eq!(atlas.frames.len(), 1);
        assert_eq!(
            atlas.horizontal,
            Some([[1., 0.5], [0.75, 0.5], [0.75, 0.75], [1., 0.75]])
        );
    }

    #[test]
    fn reports_when_the_source_has_only_leaf_or_frond_uvs() {
        assert_eq!(billboard(&resource(&[]), 0).unwrap(), None);
    }

    #[test]
    fn reads_tree_bounds_and_rejects_nonfinite_values() {
        let key = Tgi {
            type_id: types::SPT2,
            group: 7,
            instance: 42,
        };
        let mut rcol = Vec::new();
        for word in [3u32, 1, 0, 0, 1, 42, 0, key.type_id, key.group, 44, 32] {
            rcol.extend(word.to_le_bytes());
        }
        rcol.extend(b"TREE");
        rcol.extend(0x0202u32.to_le_bytes());
        for value in [-2.0f32, 0., -4., 2., 3., 4.] {
            rcol.extend(value.to_le_bytes());
        }
        assert_eq!(bounds(&rcol, key).unwrap(), [[-2., 0., -4.], [2., 3., 4.]]);
        rcol[52..56].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(bounds(&rcol, key).is_err());
    }

    fn tree_sample(version: u32, kind: u32, radius: f32) -> (Vec<u8>, Tgi) {
        let key = Tgi {
            type_id: types::SPT2,
            group: 7,
            instance: 42,
        };
        let size = if version == 0x0201 { 49 } else { 52 };
        let mut bytes = Vec::new();
        for word in [3u32, 1, 0, 0, 1, 42, 0, key.type_id, key.group, 44, size] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(b"TREE");
        bytes.extend(version.to_le_bytes());
        for value in [-2.0f32, -0.5, -4., 2., 3.5, 4., 8., 3., 1., radius] {
            bytes.extend(value.to_le_bytes());
        }
        if version == 0x0201 {
            bytes.push(kind as u8);
        } else {
            bytes.extend(kind.to_le_bytes());
        }
        (bytes, key)
    }

    #[test]
    fn the_average_size_and_its_variance_follow_the_bounds() {
        for version in [0x0201, 0x0202] {
            let (mut bytes, key) = tree_sample(version, 1, 0.);
            assert_eq!(size(&bytes, key).unwrap(), [8., 3.]);
            for broken in [0., f32::NAN] {
                bytes[76..80].copy_from_slice(&f32::to_le_bytes(broken));
                assert!(size(&bytes, key).is_err(), "{broken}");
            }
        }
    }

    #[test]
    fn ground_leaves_require_complete_canopy_triples() {
        let (legacy, key) = tree_sample(0x0201, 1, 0.);
        assert!(!drops_leaves(&legacy, key).unwrap());
        let (mut bytes, key) = tree_sample(0x0202, 1, 0.);
        bytes[40..44].copy_from_slice(&80u32.to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(3u32.to_le_bytes());
        bytes.extend([0; 12]);
        assert!(drops_leaves(&bytes, key).unwrap());
        for end in 0..bytes.len() {
            assert!(drops_leaves(&bytes[..end], key).is_err());
        }
        for (points, words) in [(0u32, 0u32), (2, 5), (u32::MAX, 3)] {
            bytes[104..108].copy_from_slice(&points.to_le_bytes());
            bytes[108..112].copy_from_slice(&words.to_le_bytes());
            assert!(!drops_leaves(&bytes, key).unwrap());
        }
        bytes[104..108].copy_from_slice(&2u32.to_le_bytes());
        bytes[108..112].copy_from_slice(&6u32.to_le_bytes());
        assert!(drops_leaves(&bytes, key).is_err());
    }

    #[test]
    fn reads_the_collision_dimensions_of_both_tree_versions() {
        for version in [0x0201, 0x0202] {
            let (bytes, key) = tree_sample(version, 2, 0.25);
            let shape = collision(&bytes, key).unwrap();
            assert_eq!((shape.half_height, shape.radius, shape.kind), (2., 0.25, 2));
            assert_eq!(shape.depth, 1.);
            for end in 0..bytes.len() {
                assert!(collision(&bytes[..end], key).is_err());
            }
            for radius in [f32::NAN, f32::INFINITY, -0.1] {
                let (bytes, key) = tree_sample(version, 1, radius);
                assert!(collision(&bytes, key).is_err());
            }
        }
        let (bytes, key) = tree_sample(0x0202, 0x103, 0.75);
        assert_eq!(collision(&bytes, key).unwrap().kind, 0x103);
    }

    fn with_user_data(text: &[u8]) -> Vec<u8> {
        let mut data = resource(&[FRAME]);
        data.extend(USER_DATA);
        data.extend((text.len() as u32).to_le_bytes());
        data.extend(text);
        data.extend(19_001u32.to_le_bytes());
        data
    }

    #[test]
    fn plant_type_comes_from_the_user_data() {
        for (text, expected) in [
            (
                &b"pivot=.3;\r\ntype=small;\r\nradius=2"[..],
                PlantType::Small,
            ),
            (b"\r\nTYPE = Shrub ;", PlantType::Shrub),
            (b"type=cover", PlantType::Cover),
            (b"pivot=1;type=large;", PlantType::Large),
            (b"subtype=small;", PlantType::Large),
            (b"type=oak;", PlantType::Large),
            (b"", PlantType::Large),
        ] {
            assert_eq!(plant_type(&with_user_data(text)).unwrap(), expected);
        }
        assert_eq!(plant_type(&resource(&[FRAME])).unwrap(), PlantType::Large);
    }

    #[test]
    fn plant_type_rejects_cut_user_data() {
        let whole = with_user_data(b"type=small;");
        for end in resource(&[FRAME]).len() + USER_DATA.len()..whole.len() {
            assert!(plant_type(&whole[..end]).is_err());
        }
    }

    proptest! {
        #[test]
        fn handles_untrusted_inputs(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = plant_type(&bytes);
            let mut user = HEADER.to_vec();
            user.extend(USER_DATA);
            user.extend(&bytes);
            let _ = plant_type(&user);
            let _ = billboard(&bytes, 0);
            let mut spt = HEADER.to_vec();
            spt.extend(ATLAS_SECTION);
            spt.extend(&bytes);
            let _ = billboard(&spt, 0);
            let key = Tgi { type_id: types::SPT2, group: 0, instance: 0 };
            let _ = bounds(&bytes, key);
            let _ = collision(&bytes, key);
        }
    }
}
