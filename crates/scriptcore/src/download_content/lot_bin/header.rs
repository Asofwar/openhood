//! The common lot header is shared by saves and library packages. An
//! export resolves all three labels and clears the installation-local IDs.

use super::super::source::Reader;
use crate::saved_native_reader::{
    component_queries::{self, LotText},
    lot_state,
};

fn text(bytes: &mut Vec<u8>, units: &[u16]) -> Option<()> {
    bytes.extend(u32::try_from(units.len()).ok()?.to_le_bytes());
    bytes.extend(units.iter().flat_map(|v| v.to_le_bytes()));
    Some(())
}

pub(super) fn export(source: &[u8], id: u64, date: i64) -> Option<Vec<u8>> {
    let desc = oh_formats::lot::parse_description(source).ok()?;
    let mut input = Reader(source);
    let version = input.u16()?;
    input.bytes::<24>()?;
    let internal = input.text()?;
    if version >= 32 {
        input.u64()?;
    }
    let frame = input.bytes::<48>()?;
    for _ in 0..3 {
        input.text()?;
    }
    let _class = input.u32()?;
    if version >= 35 {
        input.u32()?;
    }
    let _vista = input.u32()?;
    let _extra = input.u32()?;
    let price = input.u32()?;
    let (class, subtype, vista, extra, allowed, houseboat) = lot_state::export_kind(id)?;
    let mut bytes = 69u16.to_le_bytes().to_vec();
    bytes.extend([0; 24]);
    text(&mut bytes, &internal)?;
    bytes.extend(date.to_le_bytes());
    bytes.extend(frame);
    for field in [LotText::Name, LotText::Description, LotText::Address] {
        text(&mut bytes, &component_queries::lot_text(id, field)?)?
    }
    bytes.extend(class.to_le_bytes());
    bytes.extend(subtype.to_le_bytes());
    bytes.extend(vista.to_le_bytes());
    bytes.extend(extra.to_le_bytes());
    bytes.extend(price.to_le_bytes());
    bytes.push(u8::from(allowed));
    let mut tail = Reader(desc.tail);
    if version >= 34 {
        tail.bytes::<1>()?;
    }
    let owner = if version >= 43 { tail.u64()? } else { 0 };
    bytes.extend(owner.to_le_bytes());
    let water = if version >= 58 {
        tail.bytes::<1>()?[0]
    } else {
        0
    };
    let level = if version >= 60 {
        tail.u32()?
    } else {
        f32::MIN.to_bits()
    };
    bytes.push(water);
    bytes.extend(level.to_le_bytes());
    bytes.push(u8::from(houseboat));
    if version >= 62 {
        tail.bytes::<1>()?;
    }
    bytes.extend((if version >= 63 { tail.u32()? } else { 0 }).to_le_bytes());
    bytes.push(if version >= 67 {
        tail.bytes::<1>()?[0]
    } else {
        0
    });
    Some(bytes)
}
