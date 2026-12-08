//! Original diffuse billboard data from the SpeedTree resources of the base game.

use oh_dbpf::Tgi;

use crate::{
    rcol::{self, reader::Reader, Error},
    types,
};

/// Resource holding the legacy SpeedTree procedural definition and image atlas metadata.
pub const SPT: u32 = 0x00b5_52ea;

const HEADER: &[u8] = b"\xe8\x03\x00\x00\x0c\x00\x00\x00__IdvSpt_02_\xea\x03\x00\x00";
const ATLAS_SECTION: &[u8] = b"\x10\x27\x00\x00\x12\x27\x00\x00";
const BILLBOARD_MAP: &[u8] = b"\x69\xea\x00\x00\x70\x11\x01\x00";

/// An original vertical billboard frame and its source image.
#[derive(Debug, PartialEq)]
pub struct Billboard {
    /// Diffuse DDS key derived from the billboard map name and SPT group.
    pub texture: Tgi,
    /// Right-top, left-top, left-bottom, right-bottom UVs in DDS coordinates.
    pub uv: [[f32; 2]; 4],
    /// Number of angles stored in the source atlas.
    pub frame_count: usize,
}

/// Reads the XYZ minimum and maximum of the selected SPT2 TREE chunk.
pub fn bounds(spt2: &[u8], key: Tgi) -> Result<[[f32; 3]; 2], Error> {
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

/// Reads the first baked vertical view of a legacy SPT, if the source stores one.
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
    let frames = atlas.take(frame_bytes)?;
    expect_tag(&mut atlas, 10_004)?;
    let fronds = atlas.count()?;
    atlas.skip_items(fronds, 32)?;
    expect_tag(&mut atlas, 10_001)?;
    if frames.is_empty() {
        return Ok(None);
    }
    let mut frame = Reader::new(frames, "SPT billboard frame");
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
    let basename = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let (name, _) = basename
        .rsplit_once('.')
        .filter(|(name, extension)| !name.is_empty() && extension.eq_ignore_ascii_case("tga"))
        .ok_or(Error::Invalid("SPT billboard map filename"))?;
    let instance = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    });
    Ok(Some(Billboard {
        texture: Tgi {
            type_id: types::DDS,
            group,
            instance,
        },
        uv,
        frame_count,
    }))
}

fn expect_tag(reader: &mut Reader<'_>, tag: u32) -> Result<(), Error> {
    if reader.word()? != tag {
        return Err(Error::Invalid("SPT section tag"));
    }
    Ok(())
}

fn unique_section<'a>(data: &'a [u8], marker: &[u8]) -> Result<&'a [u8], Error> {
    let mut matches = data
        .windows(marker.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == marker).then_some(index));
    let start = matches.next().ok_or(Error::Reference("SPT section"))?;
    if matches.next().is_some() {
        return Err(Error::Invalid("ambiguous SPT section"));
    }
    Ok(&data[start + marker.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn resource(with_frame: bool) -> Vec<u8> {
        let mut data = HEADER.to_vec();
        data.extend(ATLAS_SECTION);
        for word in [0u32, 10_003, u32::from(with_frame)] {
            data.extend(word.to_le_bytes());
        }
        if with_frame {
            for component in [0.5f32, 0.75, 0.25, 0.75, 0.25, 0.5, 0.5, 0.5] {
                data.extend(component.to_le_bytes());
            }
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
        let billboard = billboard(&resource(true), 7).unwrap().unwrap();
        assert_eq!(
            billboard.texture,
            Tgi {
                type_id: types::DDS,
                group: 7,
                instance: 0xd8cb_c718_6ba1_3533,
            }
        );
        assert_eq!(billboard.frame_count, 1);
        assert_eq!(
            billboard.uv,
            [[0.5, 0.25], [0.25, 0.25], [0.25, 0.5], [0.5, 0.5]]
        );
    }

    #[test]
    fn reports_when_the_source_has_only_leaf_or_frond_uvs() {
        assert_eq!(billboard(&resource(false), 0).unwrap(), None);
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

    proptest! {
        #[test]
        fn handles_untrusted_inputs(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = billboard(&bytes, 0);
            let mut spt = HEADER.to_vec();
            spt.extend(ATLAS_SECTION);
            spt.extend(&bytes);
            let _ = billboard(&spt, 0);
            let _ = bounds(&bytes, Tgi { type_id: types::SPT2, group: 0, instance: 0 });
        }
    }
}
