use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use oh_formats::types;
use oh_vfs::Vfs;

pub(super) fn run(vfs: &Vfs, output: &mut impl Write) -> anyhow::Result<()> {
    writeln!(output, "Type\tLayout\tVersion\tCount")?;
    for (kind, label, classify) in [
        (types::RIG, "_RIG", rig as fn(&[u8]) -> (&'static str, u32)),
        (types::CLIP, "CLIP", clip),
    ] {
        let mut counts = BTreeMap::new();
        for entry in vfs.iter_type(kind) {
            let key = match vfs.read(&entry) {
                Ok(bytes) => classify(&bytes),
                Err(_) => ("unreadable", 0),
            };
            *counts.entry(key).or_insert(0usize) += 1;
        }
        for ((layout, version), count) in counts {
            row(output, label, layout, version, count)?;
        }
    }
    Ok(())
}

fn row(
    output: &mut impl Write,
    kind: &str,
    layout: &str,
    version: u32,
    count: usize,
) -> io::Result<()> {
    writeln!(output, "{kind}\t{layout}\t{version}\t{count}")
}

fn word(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    Some(u32::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn rig(data: &[u8]) -> (&'static str, u32) {
    const GRANNY_PREFIX: [[u8; 16]; 5] = [
        0xb867b0caf86db10f84728c7e5e19001eu128.to_be_bytes(),
        0x29de6cc0baa4532b25f5b7a5f666e2eeu128.to_be_bytes(),
        0x0e1195b56aa5b54beb2828502578b304u128.to_be_bytes(),
        0xe59b495e6f631f141e13eba990beedc4u128.to_be_bytes(),
        0x3195d4e320dc4f62cc36d03ab182ff89u128.to_be_bytes(),
    ];
    if GRANNY_PREFIX.iter().any(|prefix| data.starts_with(prefix)) {
        return ("legacy-granny-prefix", 0);
    }
    match word(data, 0) {
        Some(types::RIG) => ("legacy-wrapper-prefix", 0),
        Some(version @ (3 | 4)) if modern_rig_table(data).is_some() => ("bone-table", version),
        Some(version @ (3 | 4)) => ("truncated-bone-table", version),
        _ => ("unknown", 0),
    }
}

fn modern_rig_table(data: &[u8]) -> Option<()> {
    let count = word(data, 8)? as usize;
    if count > data.len().saturating_sub(12) / 60 {
        return None;
    }
    let mut offset = 12usize;
    for _ in 0..count {
        let name_size = word(data, offset.checked_add(40)?)? as usize;
        let next = offset.checked_add(60)?.checked_add(name_size)?;
        data.get(offset..next)?;
        offset = next;
    }
    let name_size = word(data, offset)? as usize;
    let end = offset.checked_add(4)?.checked_add(name_size)?;
    data.get(offset..end)?;
    Some(())
}

fn clip(data: &[u8]) -> (&'static str, u32) {
    let Some(section) = clip_section(data) else {
        return ("unknown-wrapper-or-range", 0);
    };
    if !section.starts_with(b"_pilC3S_") && !section.starts_with(b"_S3Clip_") {
        return ("unknown-section-prefix", 0);
    }
    let Some(version) = word(section, 8) else {
        return ("truncated-section", 0);
    };
    if version != 2 {
        return ("unknown-section-version", version);
    }
    if clip_rule_table(section).is_none() {
        return ("truncated-rule-table", version);
    }
    ("rule-directory", version)
}

fn clip_section(data: &[u8]) -> Option<&[u8]> {
    let size = word(data, 8)? as usize;
    let start = 12usize.checked_add(word(data, 12)? as usize)?;
    if start < 40 {
        return None;
    }
    data.get(start..start.checked_add(size)?)
}

fn clip_rule_table(section: &[u8]) -> Option<()> {
    section.get(..48)?;
    let count = word(section, 24)? as usize;
    let offset = word(section, 32)? as usize;
    let frames = word(section, 36)? as usize;
    if offset < 48 || frames > section.len() {
        return None;
    }
    section.get(offset..offset.checked_add(count.checked_mul(20)?)?)?;
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{clip, rig};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn classifiers_do_not_panic(input in proptest::collection::vec(any::<u8>(), 0..256)) {
            let _ = rig(&input);
            let _ = clip(&input);
        }
    }

    #[test]
    fn checks_bone_name_and_rule_directory_bounds() {
        let mut skeleton = [0u8; 76];
        skeleton[0] = 3;
        skeleton[8] = 1;
        assert_eq!(rig(&skeleton), ("bone-table", 3));
        assert_eq!(rig(&skeleton[..75]), ("truncated-bone-table", 3));

        let mut animation = [0u8; 128];
        animation[8] = 68;
        animation[12] = 48;
        animation[60..68].copy_from_slice(b"_pilC3S_");
        animation[68] = 2;
        animation[84] = 1;
        animation[92] = 48;
        animation[96] = 68;
        assert_eq!(clip(&animation), ("rule-directory", 2));
        animation[84] = 2;
        assert_eq!(clip(&animation), ("truncated-rule-table", 2));
        assert_eq!(clip(&animation[..10]), ("unknown-wrapper-or-range", 0));
    }
}
