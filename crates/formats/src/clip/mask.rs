use crate::{
    rcol::{self, reader::Reader, Error},
    types,
};

/// Reads the per-joint coverage of a saved animation track, in RIG file order.
pub fn parse_track_mask(bytes: &[u8]) -> Result<Vec<f32>, Error> {
    let data = rcol::parse(bytes)?;
    let mut chunks = data
        .chunks
        .iter()
        .filter(|c| c.tgi.type_id == types::TRACK_MASK);
    let chunk = chunks.next().ok_or(Error::Invalid("missing TkMk chunk"))?;
    if chunks.next().is_some() {
        return Err(Error::Invalid("ambiguous TkMk chunk"));
    }
    weights(chunk.data)
}

fn weights(data: &[u8]) -> Result<Vec<f32>, Error> {
    let mut reader = Reader::tagged(data, b"TkMk", "track mask")?;
    if reader.word()? != 0x201 {
        return Err(Error::Invalid("TkMk version"));
    }
    reader.skip(48)?;
    let count = reader.count()?;
    if count.checked_mul(4) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("TkMk weight count"));
    }
    (0..count)
        .map(|_| {
            let value = f32::from_le_bytes(reader.array()?);
            (0. ..=1.)
                .contains(&value)
                .then_some(value)
                .ok_or(Error::Invalid("TkMk weight"))
        })
        .collect()
}

#[test]
fn track_mask_preserves_fractional_weights_and_checks_boundaries() {
    let mut bytes = b"TkMk".to_vec();
    bytes.extend(0x201u32.to_le_bytes());
    bytes.resize(56, 0);
    bytes.extend(3u32.to_le_bytes());
    for value in [0f32, 1., 0.375] {
        bytes.extend(value.to_le_bytes());
    }
    assert_eq!(weights(&bytes).unwrap(), [0., 1., 0.375]);
    for end in 0..bytes.len() {
        assert!(weights(&bytes[..end]).is_err());
    }
    for invalid in [f32::NAN, -0.01, 1.01] {
        bytes[68..].copy_from_slice(&invalid.to_le_bytes());
        assert!(weights(&bytes).is_err());
    }
    bytes[56..60].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(weights(&bytes).is_err());
}
