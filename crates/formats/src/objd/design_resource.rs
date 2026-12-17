//! Standalone design resources carry a version and optional finish subsort.
//! Embedded catalog designs start directly at the material payload.

use super::{material_xml, Error, Reader};

fn split(bytes: &[u8]) -> Result<(&[u8], u32), Error> {
    let mut input = Reader(bytes);
    let version = input.word()?;
    if !matches!(version, 1 | 2) {
        return Err(Error::Invalid("design resource version"));
    }
    let length = input.count()?.checked_mul(2).ok_or(Error::Truncated)?;
    let text = input.take(length)?;
    let subsort = if version == 2 { input.word()? } else { 0 };
    Ok((text, subsort))
}

pub(super) fn payload(bytes: &[u8]) -> Result<&[u8], Error> {
    if matches!(bytes, [1 | 2, 0, 0, 0, ..]) {
        Ok(split(bytes)?.0)
    } else {
        Ok(bytes)
    }
}

/// Read the script-visible XML and the optional finish classification
/// from a standalone 0x044AE110 resource.
pub fn design_resource(bytes: &[u8]) -> Result<(Vec<u16>, u32), Error> {
    let (xml, subsort) = split(bytes)?;
    Ok((material_xml(xml), subsort))
}

/// Store a version-two standalone design. The native length counts UTF-16
/// code units and excludes a terminator, including for non-BMP characters.
pub fn encode_design_resource(xml: &[u16], subsort: u32) -> Result<Vec<u8>, Error> {
    let count = u32::try_from(xml.len()).map_err(|_| Error::Invalid("design resource length"))?;
    let length = xml
        .len()
        .checked_mul(2)
        .and_then(|n| n.checked_add(12))
        .ok_or(Error::Invalid("design resource length"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(length)
        .map_err(|_| Error::Invalid("design resource length"))?;
    out.extend(2u32.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(xml.iter().flat_map(|unit| unit.to_le_bytes()));
    out.extend(subsort.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn both_versions_count_units_and_version_two_preserves_subsort() {
        let xml: Vec<_> = "<sample>\u{1f9f5}</sample>".encode_utf16().collect();
        let mut data = encode_design_resource(&xml, 0x8100_0040).unwrap();
        assert_eq!(data.len(), 12 + xml.len() * 2);
        let raw: Vec<_> = xml.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(&data[8..data.len() - 4], raw.as_slice());
        let expected = material_xml(&raw);
        assert_eq!(
            design_resource(&data).unwrap(),
            (expected.clone(), 0x8100_0040)
        );
        assert_eq!(super::super::design_xml(&data).unwrap(), expected);
        for end in 0..data.len() {
            assert!(design_resource(&data[..end]).is_err());
        }
        data[0] = 1;
        data.truncate(data.len() - 4);
        assert_eq!(design_resource(&data).unwrap(), (expected, 0));
    }

    #[test]
    fn unknown_versions_and_impossible_lengths_are_rejected() {
        assert!(design_resource(&[3, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(design_resource(&[1, 0, 0, 0, 255, 255, 255, 255]).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_design_records_are_bounded(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = design_resource(&bytes);
            for version in [1u32, 2] {
                let mut data = version.to_le_bytes().to_vec();
                data.extend_from_slice(&bytes);
                let _ = design_resource(&data);
            }
        }
    }
}
