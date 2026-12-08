use std::{collections::BTreeMap, io::Write};

use oh_formats::types;
use oh_vfs::Vfs;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Label {
    layout: &'static str,
    codec: Option<u8>,
}

impl Label {
    fn layout(layout: &'static str) -> Self {
        Self {
            layout,
            codec: None,
        }
    }
}

pub(super) fn run(vfs: &Vfs, out: &mut impl Write) -> anyhow::Result<()> {
    let mut companions = BTreeMap::new();
    writeln!(out, "Type\tLayout\tCodec\tCount")?;
    for (kind, name) in [
        (types::AUDIO_SNR, "SNR"),
        (types::AUDIO_SNS, "SNS"),
        (types::AUDT, "AUDT"),
        (types::VOCE, "VOCE"),
        (types::MIXR, "MIXR"),
    ] {
        let mut counts = BTreeMap::<Label, usize>::new();
        for entry in vfs.iter_type(kind) {
            let tgi = entry.tgi();
            let key = (tgi.group, tgi.instance);
            let label = match vfs.read(&entry) {
                Ok(data) if kind == types::AUDIO_SNR => {
                    let result = header(&data, 0);
                    if let Some(codec) = result.codec {
                        companions.insert(key, codec);
                    }
                    result
                }
                Ok(data) if kind == types::AUDIO_SNS => {
                    stream(&data, companions.get(&key).copied())
                }
                Ok(data) if data.is_empty() => Label::layout("empty"),
                Ok(_) => Label::layout("metadata-unmapped"),
                Err(_) => Label::layout("unreadable"),
            };
            *counts.entry(label).or_default() += 1;
        }
        for (label, count) in counts {
            let codec = label.codec.map_or_else(
                || "-".into(),
                |codec| {
                    format!(
                        "0x{codec:02X} {}",
                        match codec {
                            0x02 => "PCM16BE",
                            0x03 => "EA XMA",
                            0x04 => "EA XAS",
                            0x05 => "EA Layer 3 v1",
                            0x06 => "EA Layer 3 v2 PCM",
                            0x07 => "EA Layer 3 v2 Spike",
                            0x08 => "GC ADPCM",
                            0x09 => "EA Speex",
                            _ => "unclassified",
                        }
                    )
                },
            );
            writeln!(out, "{name}\t{}\t{codec}\t{count}", label.layout)?;
        }
    }
    Ok(())
}

fn header(data: &[u8], expected_version: u8) -> Label {
    if data.len() < 8 {
        return Label::layout("truncated-header");
    }
    let rate = u32::from(data[1] & 3) << 16 | u32::from(u16::from_be_bytes([data[2], data[3]]));
    if data[0] >> 4 != expected_version || !(4_000..=192_000).contains(&rate) {
        return Label::layout("unknown-header");
    }
    Label {
        layout: "eaac-header",
        codec: Some(data[0] & 15),
    }
}

fn stream(data: &[u8], companion: Option<u8>) -> Label {
    let Some(&[kind, a, b, c]) = data.first_chunk::<4>() else {
        return Label::layout("truncated-block");
    };
    let bytes = u32::from_be_bytes([0, a, b, c]) as usize;
    match kind {
        0x00 if bytes >= 8 && bytes <= data.len() => Label {
            layout: if companion.is_some() {
                "eaac-data-linked"
            } else {
                "eaac-data-unpaired"
            },
            codec: companion,
        },
        0x80 if bytes >= 4 && bytes <= data.len() => Label::layout("eaac-end-marker"),
        0x48 if bytes >= 12 && bytes <= data.len() => {
            let embedded = header(&data[4..bytes], 1);
            Label {
                layout: if embedded.codec.is_some() {
                    "sps-header"
                } else {
                    "unknown-sps-header"
                },
                ..embedded
            }
        }
        0x00 | 0x80 | 0x48 => Label::layout("invalid-block-size"),
        _ => Label::layout("unknown-stream-prefix"),
    }
}

#[cfg(test)]
mod tests {
    use super::{header, stream};
    use proptest::prelude::*;

    #[test]
    fn recognizes_a_public_header_and_checks_stream_block_bounds() {
        assert_eq!(header(&[4, 0, 187, 128, 0, 0, 0, 1], 0).codec, Some(4));
        assert_eq!(header(&[4, 0, 187, 128], 0).layout, "truncated-header");
        assert_eq!(stream(&[0, 0, 0, 8, 0, 0, 0, 0], Some(5)).codec, Some(5));
        assert_eq!(
            stream(&[0, 0, 0, 8, 0, 0, 0, 0], None).layout,
            "eaac-data-unpaired"
        );
        assert_eq!(stream(&[0, 0, 0, 8], Some(5)).layout, "invalid-block-size");
    }

    proptest! {
        #[test]
        fn arbitrary_header_bytes_do_not_panic(data in prop::collection::vec(any::<u8>(), 0..128)) {
            let _ = header(&data, 0);
            let _ = stream(&data, Some(4));
        }
    }
}
