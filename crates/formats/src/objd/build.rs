//! Catalog records for the build tools. Each class has its own header
//! version and separate version thresholds for the key table and presets.
use super::{common_product, design_xml, key_section, lookup, Error, Object, PresetXml, Reader};
use crate::{catalog_foundation, catalog_wall, types};

pub const FENCE: u32 = 0x0418_fe2a;
pub const CURVE: u32 = 0x0a36_f07a;
pub const SCULPT: u32 = 0x04b3_0669;
pub const WATER: u32 = 0x060b_390c;
pub const FIREPLACE: u32 = 0x04f3_cc01;
pub const PAINT: u32 = catalog_wall::TERRAIN_BRUSH_TYPE;

/// The room plan is an XML link in the OBJD table. Do not confuse it
/// with the OBJK, thumbnail, or the preview bounds added in version 31.
pub fn blueprint(data: &[u8]) -> Result<Option<oh_dbpf::Tgi>, Error> {
    let (version, _, keys) = super::keyed(data, false)?;
    if version < 29 || super::catalog_entry(data)?.build_categories & (1 << 28) == 0 {
        return Ok(None);
    }
    let mut links = keys
        .into_iter()
        .filter(|k| k.type_id == types::XML && k.instance != 0);
    let first = links.next();
    if links.next().is_some() {
        return Err(Error::Invalid("ambiguous blueprint"));
    }
    Ok(first)
}

#[derive(Clone, Copy, Debug)]
pub struct TerrainBrush {
    pub operations: [u32; 2],
    pub tip: oh_dbpf::Tgi,
    pub rotation: f32,
    pub width: f32,
    pub strength: f32,
    pub texture: Option<oh_dbpf::Tgi>,
}

/// The tip is a catalog brush shape. Paint products also refer to the
/// independent diffuse texture that belongs in the lot's layer list.
pub fn terrain_brush(kind: u32, data: &[u8]) -> Result<TerrainBrush, Error> {
    if !matches!(kind, WATER | SCULPT | PAINT) {
        return Err(Error::Invalid("terrain brush type"));
    }
    let mut src = Reader(data);
    let version = src.word()?;
    if src.word()? != 1 {
        return Err(Error::Invalid("terrain brush header"));
    }
    common_product(&mut src, String::new())?;
    let operations = [src.word()?, src.word()?];
    let key = |src: &mut Reader<'_>| -> Result<_, Error> {
        Ok(oh_dbpf::Tgi {
            type_id: src.word()?,
            group: src.word()?,
            instance: src.long()?,
        })
    };
    let tip = key(&mut src)?;
    let rotation = f32::from_bits(src.word()?);
    let width = f32::from_bits(src.word()?);
    let strength = f32::from_bits(src.word()?);
    src.skip(5)?;
    let texture = if kind == PAINT {
        let texture = key(&mut src)?;
        if version >= 3 {
            src.skip(4)?;
        }
        if version >= 4 {
            src.skip(4)?;
        }
        Some(texture)
    } else {
        None
    };
    if !src.0.is_empty()
        || ![rotation, width, strength].into_iter().all(f32::is_finite)
        || width <= 0.
        || strength < 0.
    {
        return Err(Error::Invalid("terrain brush fields"));
    }
    Ok(TerrainBrush {
        operations,
        tip,
        rotation,
        width,
        strength,
        texture,
    })
}

#[derive(Clone, Copy, Default, Debug)]
pub struct BuildFields {
    pub kind: u32,
    pub subcategory: u32,
    pub half_wall: bool,
    pub diagonal: bool,
    pub foundation_id: u32,
    /// The catalog object representing this fireplace in the hand tool.
    pub fireplace_object: Option<oh_dbpf::Tgi>,
}

#[derive(Clone, Copy, Debug)]
pub struct PoolCurve {
    pub interior: bool,
    pub wall: oh_dbpf::Tgi,
    pub foundation: oh_dbpf::Tgi,
    pub cutout: oh_dbpf::Tgi,
    pub size: [u32; 2],
}

pub fn pool_curve(data: &[u8]) -> Result<PoolCurve, Error> {
    let mut src = Reader(data);
    if src.word()? != 1 {
        return Err(Error::Invalid("pool curve version"));
    }
    let (mut body, keys) = key_section(src, false)?;
    common_product(&mut body, String::new())?;
    let interior = body.word()? != 0;
    let wall = lookup(&keys, body.count()?)?.ok_or(Error::Invalid("pool wall key"))?;
    body.skip(8)?;
    let foundation = lookup(&keys, body.count()?)?.ok_or(Error::Invalid("pool foundation key"))?;
    let cutout = lookup(&keys, body.count()?)?.ok_or(Error::Invalid("pool cutout key"))?;
    let size = [body.word()?, body.word()?];
    if size.contains(&0) || !body.0.is_empty() {
        return Err(Error::Invalid("pool curve shape"));
    }
    Ok(PoolCurve {
        interior,
        wall,
        foundation,
        cutout,
        size,
    })
}

/// In v3, the fourth stair link follows its three model proxies.
pub fn stair_railing(data: &[u8]) -> Result<Option<oh_dbpf::Tgi>, Error> {
    let (version, body, keys) = super::keyed(data, false)?;
    if version != 3 {
        return Err(Error::Invalid("stair style version"));
    }
    let mut fields = super::catalog_tail(body, 28)?;
    fields.skip(12)?;
    let railing = lookup(&keys, fields.count()?)?;
    if railing.is_some_and(|k| k.type_id != types::RAILING_STYLE) {
        return Err(Error::Invalid("stair railing style"));
    }
    Ok(railing)
}

pub fn preset_section(kind: u32) -> Option<u32> {
    Some(match kind {
        types::OBJD => 1,
        catalog_wall::FINISH_TYPE => 2,
        FENCE => 4,
        types::STAIR_STYLE => 5,
        types::RAILING_STYLE => 6,
        catalog_foundation::TYPE => 7,
        _ => return None,
    })
}

pub fn product(kind: u32, data: &[u8]) -> Result<Object, Error> {
    read(kind, data, None, None)
}

/// The catalog's stilted foundation variants each use one visual proxy.
/// Other entries in the table belong to presets, walls and floor finishes.
pub fn stilt_proxy(data: &[u8]) -> Result<oh_dbpf::Tgi, Error> {
    let (version, mut body, keys) = super::keyed(data, false)?;
    if version < 4 || !matches!(body.word()?, 7..=9) {
        return Err(Error::Invalid("stilted foundation catalog kind"));
    }
    let mut links = keys.into_iter().filter(|key| key.type_id == types::VPXY);
    let link = links
        .next()
        .ok_or(Error::Invalid("missing stilt model proxy"))?;
    if links.next().is_some() {
        return Err(Error::Invalid("ambiguous stilt model proxy"));
    }
    Ok(link)
}

/// The first linked segment in a keyed fence, or the appliance at the base
/// of a modular fireplace. The remaining links describe joins and chimneys.
pub fn preview_model(kind: u32, data: &[u8]) -> Result<Option<oh_dbpf::Tgi>, Error> {
    let (version, mut body, keys) = super::keyed(data, false)?;
    if kind == FENCE && version >= 5 {
        if version >= 7 {
            for _ in 0..body.count()? {
                body.skip(1)?;
                let size = body.count()?;
                body.skip(size)?;
                body.skip(4)?;
            }
        }
        common_product(&mut body, String::new())?;
        let key = lookup(&keys, body.count()?)?;
        return Ok(key.filter(|key| key.type_id == types::VPXY));
    }
    if kind == FIREPLACE && version == 2 {
        common_product(&mut body, String::new())?;
        body.skip(1)?;
        let key = lookup(&keys, body.count()?)?;
        return Ok(key.filter(|key| key.type_id == types::OBJD));
    }
    Ok(None)
}

pub fn presets_xml(kind: u32, data: &[u8]) -> Result<Vec<PresetXml>, Error> {
    let mut designs = Vec::new();
    read(kind, data, Some(&mut designs), None)?;
    Ok(designs)
}

/// The models a fence product is built from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FenceModels {
    /// The part between two posts along a grid line, one cell long.
    pub straight: Option<oh_dbpf::Tgi>,
    /// The part across a cell.
    pub diagonal: Option<oh_dbpf::Tgi>,
    pub post: Option<oh_dbpf::Tgi>,
    /// Grid cells between the posts of a straight run.
    pub post_spacing: u32,
    /// The product has a low wall of its own.
    pub half_wall: bool,
    /// The catalog wall it names for that.
    pub wall: Option<oh_dbpf::Tgi>,
    /// The models stand on that wall rather than on the floor.
    pub on_wall: bool,
    /// Sims walk through it.
    pub open: bool,
}

/// The models of a fence product. Old catalogs store the keys inline instead
/// of indices into the key table.
pub fn fence_models(data: &[u8]) -> Result<(FenceModels, Object), Error> {
    let mut models = FenceModels::default();
    let product = read(FENCE, data, None, Some(&mut models))?;
    Ok((models, product))
}

/// The straight segment link of a fence product.
pub fn fence_segment(data: &[u8]) -> Result<(Option<oh_dbpf::Tgi>, Object), Error> {
    fence_models(data).map(|(models, product)| (models.straight, product))
}

fn read(
    kind: u32,
    data: &[u8],
    mut designs: Option<&mut Vec<PresetXml>>,
    mut fence: Option<&mut FenceModels>,
) -> Result<Object, Error> {
    let mut src = Reader(data);
    let version = src.word()?;
    let table_from = match kind {
        catalog_wall::TYPE
        | catalog_foundation::TYPE
        | types::STAIR_STYLE
        | types::RAILING_STYLE
        | types::ROOF_STYLE
        | FIREPLACE => 2,
        types::ROOF_PATTERN => 3,
        FENCE => 5,
        CURVE => 1,
        WATER | SCULPT | PAINT => u32::MAX,
        _ => return Err(Error::Invalid("build product type")),
    };
    let (mut body, keys) = if version >= table_from {
        key_section(src, false)?
    } else {
        (src, Vec::new())
    };
    let mut fields = BuildFields::default();
    let has_presets = match kind {
        catalog_foundation::TYPE if version >= 4 => {
            fields.kind = body.word()?;
            (7..=9).contains(&fields.kind)
        }
        FENCE => version >= 7,
        types::STAIR_STYLE | types::RAILING_STYLE => version >= 3,
        catalog_wall::TYPE | PAINT | WATER | SCULPT => {
            body.skip(4)?;
            false
        }
        _ => false,
    };
    let mut ids = Vec::new();
    if has_presets {
        for _ in 0..body.count()? {
            body.skip(1)?;
            let len = body.count()?;
            let payload = body.take(len)?;
            let id = body.word()?;
            ids.push(id);
            if let Some(rows) = &mut designs {
                rows.push((id, design_xml(payload).ok()));
            }
        }
    }
    let mut object = common_product(&mut body, String::new())?;
    object.preset_ids = ids;
    match kind {
        FIREPLACE if version >= 2 => {
            body.skip(1)?;
            fields.fireplace_object = lookup(&keys, body.count()?)?;
        }
        catalog_foundation::TYPE => {
            if version < 4 {
                fields.kind = body.word()?;
            }
            body.skip(match version {
                0 | 1 => 64,
                2 => 16,
                _ => 20,
            })?;
            body.skip(8)?;
            fields.subcategory = body.word()?;
        }
        FENCE => {
            if let Some(models) = fence.as_deref_mut() {
                for link in [&mut models.straight, &mut models.diagonal, &mut models.post] {
                    *link = if version < 5 {
                        let key = oh_dbpf::Tgi {
                            type_id: body.word()?,
                            group: body.word()?,
                            instance: body.long()?,
                        };
                        (key.type_id != 0).then_some(key)
                    } else {
                        lookup(&keys, body.count()?)?
                    };
                }
            } else {
                body.skip(if version < 5 { 48 } else { 12 })?;
            }
            let post_spacing = body.word()?;
            if let Some(models) = fence.as_deref_mut() {
                models.post_spacing = post_spacing;
            }
            if version >= 6 {
                let open = body.byte()? != 0;
                if let Some(models) = fence.as_deref_mut() {
                    models.open = open;
                }
            }
            body.skip(usize::from(version >= 9))?;
            let extra = if version >= 10 {
                body.skip(1 + 16)?;
                body.byte()? != 0
            } else {
                version == 8
            };
            if extra {
                let on_wall = body.byte()? != 0;
                let wall = lookup(&keys, body.count()?)?;
                fields.half_wall = wall.is_some();
                if let Some(models) = fence {
                    models.half_wall = fields.half_wall;
                    models.wall = wall;
                    models.on_wall = fields.half_wall && on_wall;
                }
            }
        }
        types::ROOF_STYLE => {
            fields.kind = body.word()?;
            body.skip(if version < 2 { 36 } else { 12 })?;
            fields.diagonal = body.word()? & 2 != 0;
        }
        PAINT if version >= 4 => {
            body.skip(41 + 16 + 4)?;
            fields.subcategory = body.word()?;
        }
        CURVE => {
            body.skip(4 + 3 * 4)?;
            fields.foundation_id =
                lookup(&keys, body.count()?)?.map_or(0, |key| key.instance as u32);
        }
        _ => {}
    }
    object.build = Some(fields);
    Ok(object)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefix() -> Vec<u8> {
        let mut body = 15u32.to_le_bytes().to_vec();
        body.extend([0; 16 + 2 + 12 + 1 + 29]);
        body
    }
    fn keyed(body: Vec<u8>, version: u32) -> Vec<u8> {
        let mut record = version.to_le_bytes().to_vec();
        record.extend((body.len() as u32 + 4).to_le_bytes());
        record.extend(4u32.to_le_bytes());
        record.extend(body);
        record.extend(0u32.to_le_bytes());
        record
    }
    #[test]
    fn fireplace_links_the_body_not_the_chimney() {
        let mut body = prefix();
        body.push(2);
        body.extend(1u32.to_le_bytes());
        body.extend([0; 24]);
        let mut data = keyed(body, 2);
        data[8..12].copy_from_slice(&36u32.to_le_bytes());
        data.truncate(data.len() - 4);
        data.extend(2u32.to_le_bytes());
        for id in [11u64, 12] {
            data.extend(types::OBJD.to_le_bytes());
            data.extend(0u32.to_le_bytes());
            data.extend(id.to_le_bytes());
        }
        let fields = product(FIREPLACE, &data).unwrap().build.unwrap();
        assert_eq!(fields.fireplace_object.unwrap().instance, 12);
    }
    #[test]
    fn a_fence_segment_uses_the_serialized_index() {
        let mut body = prefix();
        body.extend(1u32.to_le_bytes());
        body.extend([0; 12]);
        let mut record = keyed(body, 5);
        record[8..12].copy_from_slice(&36u32.to_le_bytes());
        record.truncate(record.len() - 4);
        record.extend(2u32.to_le_bytes());
        for id in [11u64, 22] {
            record.extend(types::OBJD.to_le_bytes());
            record.extend(1u32.to_le_bytes());
            record.extend(id.to_le_bytes());
        }
        assert_eq!(fence_segment(&record).unwrap().0.unwrap().instance, 22);
    }
    #[test]
    fn a_half_wall_fence_names_three_models_and_its_wall() {
        for (index, on_wall) in [(3u32, 1u8), (3, 0), (u32::MAX, 1)] {
            let mut body = 0u32.to_le_bytes().to_vec();
            body.extend(prefix());
            for link in [1u32, 0, 2] {
                body.extend(link.to_le_bytes());
            }
            body.extend([0; 4 + 1 + 1 + 1 + 16]);
            body.extend([1, on_wall]);
            body.extend(index.to_le_bytes());
            let mut record = 10u32.to_le_bytes().to_vec();
            record.extend((body.len() as u32 + 4).to_le_bytes());
            record.extend(68u32.to_le_bytes());
            record.extend(body);
            record.extend(4u32.to_le_bytes());
            for id in [11u64, 22, 33, 44] {
                record.extend(types::VPXY.to_le_bytes());
                record.extend(1u32.to_le_bytes());
                record.extend(id.to_le_bytes());
            }
            let (models, product) = fence_models(&record).unwrap();
            let links = [models.straight, models.diagonal, models.post];
            assert_eq!(links.map(|key| key.unwrap().instance), [22, 11, 33]);
            assert_eq!(models.half_wall, index == 3);
            assert_eq!(models.wall.is_some(), index == 3);
            assert_eq!(models.on_wall, index == 3 && on_wall == 1);
            assert_eq!(product.build.unwrap().half_wall, index == 3);
        }
    }
    #[test]
    fn deck_kind_precedes_designs_and_subcategory_follows_geometry() {
        let mut body = Vec::new();
        body.extend(7u32.to_le_bytes());
        body.extend(1u32.to_le_bytes());
        body.push(1);
        body.extend(0u32.to_le_bytes());
        body.extend(32u32.to_le_bytes());
        body.extend(prefix());
        body.extend([0; 28]);
        body.extend(3u32.to_le_bytes());
        let product = product(catalog_foundation::TYPE, &keyed(body, 4)).unwrap();
        assert_eq!(product.preset_ids, [32]);
        assert_eq!(product.build.unwrap().subcategory, 3);
    }
    #[test]
    fn roof_orientation_depends_only_on_the_second_flag() {
        let mut body = prefix();
        body.extend([18u32, 0, 0, 0, 6].into_iter().flat_map(u32::to_le_bytes));
        let roof = product(types::ROOF_STYLE, &keyed(body, 2))
            .unwrap()
            .build
            .unwrap();
        assert!(roof.diagonal);
        assert_eq!(roof.kind, 18);
    }
}
