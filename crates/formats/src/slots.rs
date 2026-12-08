use std::collections::BTreeMap;

use crate::rcol::{reader::Reader, Error, Rcol};

/// A container slot and its object-local reference pose.
#[derive(Debug)]
pub struct ContainmentSlot {
    pub bone: u32,
    pub rows: [[f32; 4]; 3],
    pub offset: Option<[[f32; 3]; 2]>,
}

/// Reads the containment section of a version-four RSLT chunk.
pub fn parse_containment(graph: &Rcol<'_>) -> Result<BTreeMap<u32, ContainmentSlot>, Error> {
    let chunk = graph
        .chunks
        .iter()
        .find(|chunk| chunk.has_tag(b"RSLT"))
        .ok_or(Error::Invalid("RSLT chunk"))?;
    let mut reader = Reader::tagged(chunk.data, b"RSLT", "containment slots")?;
    if reader.word()? != 4 {
        return Err(Error::Invalid("RSLT version"));
    }
    let routes = reader.count()?;
    let count = reader.count()?;
    reader.skip(12)?;
    if routes > 0 {
        reader.skip_items(routes, 56)?;
        let offsets = reader.count()?;
        reader.skip_items(offsets, 28)?;
    }
    if count == 0 {
        return Ok(BTreeMap::new());
    }
    if count > reader.remaining().len() / 60 {
        return Err(Error::Truncated("RSLT containment slots"));
    }
    let names = (0..count)
        .map(|_| reader.word())
        .collect::<Result<Vec<_>, _>>()?;
    let bones = (0..count)
        .map(|_| reader.word())
        .collect::<Result<Vec<_>, _>>()?;
    reader.skip_items(count, 4)?;

    let mut entries = Vec::with_capacity(count);
    for bone in bones {
        entries.push(ContainmentSlot {
            bone,
            rows: [
                floats(&mut reader)?,
                floats(&mut reader)?,
                floats(&mut reader)?,
            ],
            offset: None,
        });
    }
    let offsets = reader.count()?;
    for _ in 0..offsets {
        let index = reader.count()?;
        let entry = entries
            .get_mut(index)
            .ok_or(Error::Invalid("RSLT offset index"))?;
        if entry.offset.is_some() {
            return Err(Error::Invalid("duplicate RSLT slot offset"));
        }
        entry.offset = Some([floats(&mut reader)?, floats(&mut reader)?]);
    }
    let entries: BTreeMap<_, _> = names.into_iter().zip(entries).collect();
    if entries.len() != count {
        return Err(Error::Invalid("duplicate containment slot name"));
    }
    Ok(entries)
}

fn floats<const N: usize>(reader: &mut Reader<'_>) -> Result<[f32; N], Error> {
    let mut result = [0.; N];
    for value in &mut result {
        *value = f32::from_bits(reader.word()?);
        if !value.is_finite() {
            return Err(Error::Invalid("RSLT transform"));
        }
    }
    Ok(result)
}
