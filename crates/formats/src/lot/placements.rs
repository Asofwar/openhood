use std::collections::{BTreeMap, BTreeSet};

use oh_dbpf::Tgi;

use super::{finite_float, read_inline_preset, table, CompositorPreset, Error, KeyTable, Reader};
use crate::{
    character_materials::{read_step, EmbeddedRecipe, Recipe, Step},
    speedtree, types,
};

mod animation;

/// A version-twenty placement container with an opaque record region.
#[derive(Debug)]
pub struct Placements<'a> {
    pub origin: [f32; 3],
    pub heading: f32,
    pub record_count: u32,
    /// The serialized components in each object use the version from this table.
    pub component_versions: BTreeMap<u32, u16>,
    /// Object records followed by the region's final word.
    pub records: &'a [u8],
    model_metadata: &'a [u8],
}

/// Common object fields that precede all serialized component data.
#[derive(Debug)]
pub struct PlacementPrefix {
    pub id: u64,
    pub components: Vec<u32>,
    pub catalog_ref: u16,
    pub preset_ref: u16,
    pub visual_ref: u16,
}

/// One object's placement transform in the coordinate system stored by the game.
#[derive(Debug)]
pub struct PlacementTransform {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub parent: Option<ParentSlot>,
}

/// A parent object and the named attachment slot stored with the child.
#[derive(Debug, Eq, PartialEq)]
pub struct ParentSlot {
    pub object_id: u64,
    pub slot_hash: u32,
    pub flags: [u8; 2],
}

/// Saved instances of one procedural plant definition in the lot.
#[derive(Debug)]
pub struct PlantGroup {
    /// The source SpeedTree resource selected by the component's key ordinal.
    pub model: Tgi,
    /// Low 32 bits of the group owner's native object ID.
    pub object_id_low: u32,
    /// Individual plant positions and rotations in serialized order.
    pub instances: Vec<PlantInstance>,
}

/// One whole-plant placement in the world coordinate frame.
#[derive(Debug)]
pub struct PlantInstance {
    /// Columns of the saved affine matrix, with translation in the fourth column.
    pub columns: [[f32; 4]; 4],
    /// Uniform size factor applied to the original plant's dimensions.
    pub instance_factor: f32,
}

#[derive(Debug)]
pub struct Placement<'a> {
    pub prefix: PlacementPrefix,
    pub transform: Option<PlacementTransform>,
    /// Whole-plant transforms from the legacy SpeedTree component, when available.
    pub plants: Option<PlantGroup>,
    /// Key ordinal of the attachment-slot resource referenced by this object.
    pub slots_ref: Option<u16>,
    /// Raw texture compositor payloads, including compact overrides, from the model component.
    pub texture_recipes: Vec<(Tgi, &'a [u8])>,
    /// Inline design preset from the model component, with references into the object key table.
    pub model_preset: Option<CompositorPreset<'a>>,
}

impl Placement<'_> {
    /// Resolves the compact diffuse recipe and the fabrics referenced by its draw steps.
    /// The diffuse program is identified by the image pass that modulates the color atlas.
    pub fn diffuse_recipe(
        &self,
        rules: &BTreeMap<u32, Step>,
    ) -> Result<Option<(Tgi, Recipe)>, Error> {
        let mut result = None;
        for &(key, raw) in &self.texture_recipes {
            if key.type_id != types::TXTC {
                continue;
            }
            let mut recipe = compact_recipe(raw, rules)?;
            if !recipe.steps.iter().any(is_diffuse_multiplier) {
                continue;
            }
            if result.is_some() {
                return Err(Error::Invalid("multiple object diffuse recipes"));
            }
            let mut seen = BTreeSet::new();
            for step in &recipe.steps {
                if step.id != Some(0x0342_10a5) {
                    continue;
                }
                let fabric_key = step
                    .references
                    .iter()
                    .find(|reference| reference.property == 0xdcff_6d7b)
                    .and_then(|reference| reference.key)
                    .filter(|key| key.type_id == types::TXTF)
                    .ok_or(Error::Invalid("object diffuse fabric reference"))?;
                if seen.insert(fabric_key) {
                    let (_, bytes) = self
                        .texture_recipes
                        .iter()
                        .find(|(key, _)| *key == fabric_key)
                        .ok_or(Error::Invalid("missing inline object fabric"))?;
                    recipe.embedded.push(EmbeddedRecipe {
                        key: Some(fabric_key),
                        recipe: compact_recipe(bytes, rules)?,
                    });
                }
            }
            result = Some((key, recipe));
        }
        Ok(result)
    }
}

fn is_diffuse_multiplier(step: &Step) -> bool {
    let blend = |property, value: u32| {
        step.parameters.iter().any(|parameter| {
            parameter.property == property
                && parameter.encoding == 3
                && parameter.value == value.to_le_bytes()
        })
    };
    step.id == Some(0xa152_00b1)
        && blend(0xe055_ee36, 8)
        && blend(0x048f_7567, 2)
        && step.references.iter().any(|reference| {
            reference.property == 0xf6cc_8471
                && reference.key.is_some_and(|key| key.type_id == types::DDS)
        })
}

fn compact_recipe(raw: &[u8], rules: &BTreeMap<u32, Step>) -> Result<Recipe, Error> {
    let mut header = Reader::new(raw, "compact object compositor");
    let version = header.word()?;
    if version != 8 {
        return Err(Error::Version {
            kind: "compact object compositor",
            version,
        });
    }
    let bytes = header.count()?;
    let mut body = Reader::new(header.take(bytes)?, "compact object compositor body");
    if body.array::<1>()? != [0] || header.remaining() != [0] {
        return Err(Error::Invalid("compact object compositor key tables"));
    }
    let pattern_size = body.word()?;
    let part_type = body.word()?;
    body.skip(1)?;
    let count = body.count()?;
    if body.array::<1>()? != [1] || count.checked_mul(4) != Some(body.remaining().len()) {
        return Err(Error::Invalid("compact object compositor rule list"));
    }
    let steps = (0..count)
        .map(|_| {
            rules
                .get(&body.word()?)
                .cloned()
                .ok_or(Error::Invalid("missing object compositor rule"))
        })
        .collect::<Result<_, _>>()?;
    Ok(Recipe {
        version,
        pattern_size,
        part_type,
        steps,
        embedded: Vec::new(),
    })
}

impl<'a> Placements<'a> {
    /// Resolves rule references in the model component metadata to the object key table.
    pub fn parse_texture_rules(&self, keys: &KeyTable<'_>) -> Result<BTreeMap<u32, Step>, Error> {
        let mut rules = BTreeMap::new();
        if self.model_metadata.is_empty() {
            return Ok(rules);
        }
        let mut reader = Reader::new(self.model_metadata, "object compositor dictionary");
        if reader.word()? != 2 || reader.count()? != reader.remaining().len() {
            return Err(Error::Invalid("object compositor dictionary section"));
        }
        let count = reader.count()?;
        if count > reader.remaining().len() / 8 {
            return Err(Error::Invalid("object compositor dictionary count"));
        }
        for _ in 0..count {
            let id = reader.word()?;
            let step = read_step(&mut reader, |reader| {
                let index = u16::from_le_bytes(reader.array()?);
                Ok(keys
                    .keys
                    .get(&index)
                    .copied()
                    .filter(|key| key.type_id != 0))
            })?;
            if rules.insert(id, step).is_some() {
                return Err(Error::Invalid("duplicate object compositor rule"));
            }
        }
        if !reader.remaining().is_empty() {
            return Err(Error::Invalid(
                "object compositor dictionary trailing bytes",
            ));
        }
        Ok(rules)
    }

    /// Reads the records in order. Component boundaries depend on the version
    /// table and the types of keys referenced by the model component.
    pub fn read_records(
        &self,
        keys: &KeyTable<'_>,
        mut visit: impl FnMut(Placement<'a>),
    ) -> Result<(), Error> {
        let mut records = self.records;
        for record in 0..self.record_count {
            let (prefix, components) = parse_placement_prefix(records)?;
            let mut reader = Reader::new(components, "lot object components");
            let mut transform = None;
            let mut plants = None;
            let mut slots_ref = None;
            let mut texture_recipes = Vec::new();
            let mut model_preset = None;
            for hash in &prefix.components {
                let version = self
                    .component_versions
                    .get(hash)
                    .copied()
                    .ok_or(Error::Invalid("missing lot object component version"))?;
                let decoded = match (*hash, version) {
                    (0x54cb_7ebb, 3) => {
                        read_transform(&mut reader).map(|value| transform = Some(value))
                    }
                    (0x2ef1_e401, 0) => reader
                        .array()
                        .map(|value| {
                            slots_ref = Some(u16::from_le_bytes(value));
                        })
                        .map_err(Error::from),
                    (0x2954_e734, 14 | 16) => {
                        read_model(&mut reader, version, keys, &mut texture_recipes)
                            .map(|preset| model_preset = preset)
                    }
                    (0xc602_cd31, 0) => {
                        read_plant_group(&mut reader, keys).map(|value| plants = value)
                    }
                    _ => skip_component(&mut reader, *hash, version),
                };
                decoded.map_err(|source| Error::Component {
                    record,
                    hash: *hash,
                    version,
                    source: Box::new(source),
                })?;
            }
            visit(Placement {
                prefix,
                transform,
                plants,
                slots_ref,
                texture_recipes,
                model_preset,
            });
            records = reader.remaining();
        }
        if records.len() != 4 {
            return Err(Error::Invalid("lot object record region size"));
        }
        Ok(())
    }
}

const TRAILER_BYTES: usize = 28;

/// Separates a placement container's record region from the component version table.
pub fn parse_placements(bytes: &[u8]) -> Result<Placements<'_>, Error> {
    let mut reader = Reader::new(bytes, "lot object container");
    let version = reader.word()?;
    if version != 20 {
        return Err(Error::Version {
            kind: "lot objects",
            version,
        });
    }
    for expected in [types::OBJK, types::VPXY] {
        if reader.word()? != 1 || reader.word()? != expected {
            return Err(Error::Invalid("lot object dependency table tag"));
        }
        table(&mut reader, 12, "lot object dependencies")?;
    }
    let mut coordinate = || finite_float(&mut reader, "lot object frame");
    let origin = [coordinate()?, coordinate()?, coordinate()?];
    let heading = coordinate()?;
    let trailer_offset = reader.count()?;
    let trailer_bytes = reader.count()?;
    let region_word = reader.word()?;
    // Saved worlds end with the component table and leave both trailer fields zero.
    let no_trailer = trailer_offset == 0 && trailer_bytes == 0;
    if !no_trailer
        && (trailer_bytes != TRAILER_BYTES
            || trailer_offset.checked_add(trailer_bytes) != Some(bytes.len())
            || region_word != u32::MAX)
    {
        return Err(Error::Invalid("lot object region descriptor"));
    }
    let record_bytes = reader.count()?;
    let record_count = reader.word()?;
    if record_bytes < 4 || (record_count as usize) > (record_bytes - 4) / 22 {
        return Err(Error::Invalid("lot object record count"));
    }
    let records = reader.take(record_bytes)?;
    let component_bytes = reader
        .remaining()
        .len()
        .checked_sub(trailer_bytes)
        .ok_or(Error::Invalid("lot object trailer length"))?;
    let mut entries = Reader::new(reader.take(component_bytes)?, "lot object component table");
    if !no_trailer && !reader.remaining().starts_with(b"NOBJ") {
        return Err(Error::Invalid("lot object trailer tag"));
    }
    let mut component_versions = BTreeMap::new();
    let mut model_metadata = &[][..];
    while !entries.remaining().is_empty() {
        let hash = entries.word()?;
        let bytes = entries.count()?;
        let mut row = Reader::new(entries.take(bytes)?, "lot object component metadata");
        row.skip(2)?;
        let version = u16::from_le_bytes(row.array()?);
        if matches!((hash, version), (0x2954_e734, 14 | 16)) {
            model_metadata = row.remaining();
        }
        if component_versions.insert(hash, version).is_some() {
            return Err(Error::Invalid("duplicate lot object component"));
        }
    }
    Ok(Placements {
        origin,
        heading,
        record_count,
        component_versions,
        records,
        model_metadata,
    })
}

/// Reads the common prefix and returns the remaining component stream.
pub fn parse_placement_prefix(bytes: &[u8]) -> Result<(PlacementPrefix, &[u8]), Error> {
    let mut reader = Reader::new(bytes, "lot object record");
    let id = u64::from_le_bytes(reader.array()?);
    let tag = reader.word()?;
    if tag != 10 {
        return Err(Error::Invalid("lot object record tag"));
    }
    let mut hashes = table(&mut reader, 4, "lot object component list")?;
    let mut components = Vec::with_capacity(hashes.remaining().len() / 4);
    while !hashes.remaining().is_empty() {
        components.push(hashes.word()?);
    }
    let prefix = PlacementPrefix {
        id,
        components,
        catalog_ref: u16::from_le_bytes(reader.array()?),
        preset_ref: u16::from_le_bytes(reader.array()?),
        visual_ref: u16::from_le_bytes(reader.array()?),
    };
    Ok((prefix, reader.remaining()))
}

fn read_transform(reader: &mut Reader<'_>) -> Result<PlacementTransform, Error> {
    let mut value = || finite_float(reader, "lot object transform");
    let position = [value()?, value()?, value()?];
    let rotation = [value()?, value()?, value()?, value()?];
    let id = u64::from_le_bytes(reader.array()?);
    let parent = if id == 0 {
        None
    } else {
        Some(ParentSlot {
            object_id: id,
            slot_hash: reader.word()?,
            flags: reader.array()?,
        })
    };
    Ok(PlacementTransform {
        position,
        rotation,
        parent,
    })
}

fn read_plant_group(
    reader: &mut Reader<'_>,
    keys: &KeyTable<'_>,
) -> Result<Option<PlantGroup>, Error> {
    let ordinal = u16::from_le_bytes(reader.array()?);
    let object_id_low = reader.word()?;
    let mut rows = table(reader, 68, "lot object tree instances")?;
    let Some(model) = keys
        .keys
        .get(&ordinal)
        .copied()
        .filter(|key| key.type_id == speedtree::SPT && key.instance != 0)
    else {
        return Ok(None);
    };
    let mut instances = Vec::with_capacity(rows.remaining().len() / 68);
    while !rows.remaining().is_empty() {
        let mut columns = [[0.; 4]; 4];
        for entry in columns.iter_mut().flatten() {
            *entry = f32::from_le_bytes(rows.array()?);
        }
        let instance_factor = f32::from_le_bytes(rows.array()?);
        if !instance_factor.is_finite() || !columns.iter().flatten().all(|value| value.is_finite())
        {
            return Ok(None);
        }
        instances.push(PlantInstance {
            columns,
            instance_factor,
        });
    }
    Ok((!instances.is_empty()).then_some(PlantGroup {
        model,
        object_id_low,
        instances,
    }))
}

fn skip_component(reader: &mut Reader<'_>, hash: u32, version: u16) -> Result<(), Error> {
    let trailing = match (hash, version) {
        (0xee17_c6ad, 7) => return animation::read_component(reader),
        (0x2317_7498, _) => {
            let layout = reader.word()?;
            let (length, tail) = match layout {
                3 => (usize::from(reader.array::<1>()?[0]), 4),
                4 | 5 => (usize::from(reader.array::<1>()?[0]), 8),
                6 => (reader.count()?, 9),
                _ => {
                    return Err(Error::Version {
                        kind: "lot object script metadata",
                        version: layout,
                    });
                }
            };
            reader.skip(length)?;
            tail
        }
        (0x1a8f_eb14, 1) => 1,
        (0x3ae9_a8e7, 0x101) => {
            reader.skip(2)?;
            let marker = reader.array::<1>()?[0];
            let (columns, rows) = if marker == u8::MAX {
                (reader.array::<1>()?[0], reader.count()?)
            } else {
                (marker, usize::from(reader.array::<1>()?[0]))
            };
            rows.checked_mul((usize::from(columns) + 1) * 4)
                .ok_or(Error::Invalid("lot object SACS array size"))?
        }
        (0xda6c_50fd, 2) => 18,
        (0x50b3_d17c, 8) => 10,
        (0xc807_312a, 3) => {
            reader.skip(3)?;
            table(reader, 4, "lot object footprint list")?;
            reader.skip(2)?;
            table(reader, 4, "lot object footprint list")?;
            5
        }
        (0x3fc4_0859, 2) => 0,
        (0x4619_22c8, 3) => 20,
        (0x4619_22c8, 4) => 24,
        (0x80d9_1e9e, 3) => {
            reader.skip(2)?;
            u32::from_be_bytes(reader.array()?) as usize
        }
        (0xc602_cd31, _) => {
            reader.skip(6)?;
            table(reader, 68, "lot object tree instances")?;
            0
        }
        (0x2270_6efa, _) | (0x61bd_317c, 1) => 4,
        (0x61bd_317c, 2) => {
            reader.skip(4)?;
            usize::from(reader.array::<1>()?[0] != 0) * 28
        }
        (0x61bd_317c, 6) => {
            reader.skip(12)?;
            let has_pose = reader.array::<1>()?[0] != 0;
            12 + usize::from(has_pose) * 28
        }
        _ => return Err(Error::Invalid("unsupported lot object component")),
    };
    Ok(reader.skip(trailing)?)
}

fn read_model<'a>(
    reader: &mut Reader<'a>,
    version: u16,
    keys: &KeyTable<'_>,
    texture_recipes: &mut Vec<(Tgi, &'a [u8])>,
) -> Result<Option<CompositorPreset<'a>>, Error> {
    let key_type = |index| keys.keys.get(&index).map_or(0, |key| key.type_id);
    reader.skip(6)?;
    let count = reader.count()?;
    for _ in 0..count {
        let index = u16::from_le_bytes(reader.array()?);
        if let Some(&key) = keys
            .keys
            .get(&index)
            .filter(|key| matches!(key.type_id, types::TXTC | types::TXTF))
        {
            let start = reader.remaining();
            let layout = reader.word()?;
            if !(6..=8).contains(&layout) {
                return Err(Error::Version {
                    kind: "lot object inline compositor",
                    version: layout,
                });
            }
            let body_bytes = reader.count()?;
            reader.skip(body_bytes)?;
            let key_count = usize::from(reader.array::<1>()?[0]);
            reader.skip(key_count * 16)?;
            texture_recipes.push((key, &start[..start.len() - reader.remaining().len()]));
        }
    }
    let preset = u16::from_le_bytes(reader.array()?);
    let model_preset = (key_type(preset) != 0)
        .then(|| read_inline_preset(reader, preset, None))
        .transpose()?
        .filter(|preset| !preset.material.is_empty());
    reader.skip(if version == 14 { 36 } else { 37 })?;
    Ok(model_preset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_saved_steering_with_or_without_a_pose() {
        for (flag, length) in [(0, 25), (1, 53)] {
            let mut data = vec![0; length + 1];
            data[12] = flag;
            data[length] = 0xa7;
            let mut reader = Reader::new(&data, "saved steering");
            skip_component(&mut reader, 0x61bd_317c, 6).unwrap();
            assert_eq!(reader.remaining(), [0xa7]);
            let mut truncated = Reader::new(&data[..length - 1], "saved steering");
            assert!(skip_component(&mut truncated, 0x61bd_317c, 6).is_err());
        }
    }

    #[test]
    fn empty_saved_model_preset_ends_at_the_material_length() {
        let mut data: Vec<_> = [2u32, 2, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend([1, 3, 0, 0xa7]);
        let mut model = Reader::new(&data, "saved model preset");
        let preset = read_inline_preset(&mut model, 7, None).unwrap();
        assert!(preset.references.is_empty());
        assert_eq!(model.remaining(), [1, 3, 0, 0xa7]);

        let mut surface = Reader::new(&data, "surface preset");
        let preset = read_inline_preset(&mut surface, 7, Some(2)).unwrap();
        assert_eq!(preset.references, [3]);
        assert_eq!(surface.remaining(), [0xa7]);
    }

    fn inline(rules: &[u32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&(15 + rules.len() as u32 * 4).to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&(rules.len() as u32).to_le_bytes());
        bytes.push(1);
        for rule in rules {
            bytes.extend_from_slice(&rule.to_le_bytes());
        }
        bytes.push(0);
        bytes
    }

    #[test]
    fn resolves_compact_diffuse_and_its_own_fabric_from_the_rule_dictionary() {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let image = key(types::DDS, 5);
        let fabric = key(types::TXTF, 6);
        let diffuse = key(types::TXTC, 7);
        let specular = key(types::TXTC, 8);
        let keys = KeyTable {
            keys: BTreeMap::from([(3, image), (4, fabric)]),
            tail: &[],
        };
        let mut entries = Vec::new();
        let word = |entries: &mut Vec<u8>, id: u32| entries.extend_from_slice(&id.to_le_bytes());
        let record = |entries: &mut Vec<u8>, id, encoding, bytes: &[u8]| {
            word(entries, id);
            entries.extend_from_slice(&[0, encoding]);
            entries.extend_from_slice(bytes);
        };
        word(&mut entries, 1);
        record(&mut entries, 0x6877_20a6, 7, &0xa152_00b1u32.to_le_bytes());
        record(&mut entries, 0xe055_ee36, 3, &8u32.to_le_bytes());
        record(&mut entries, 0x048f_7567, 3, &2u32.to_le_bytes());
        record(&mut entries, 0xf6cc_8471, 12, &3u16.to_le_bytes());
        word(&mut entries, 0);
        word(&mut entries, 2);
        record(&mut entries, 0x6877_20a6, 7, &0x0342_10a5u32.to_le_bytes());
        record(&mut entries, 0xdcff_6d7b, 12, &4u16.to_le_bytes());
        word(&mut entries, 0);
        word(&mut entries, 3);
        record(&mut entries, 0x6877_20a6, 7, &0x9cd1_269du32.to_le_bytes());
        word(&mut entries, 0);
        let mut metadata = Vec::new();
        word(&mut metadata, 2);
        word(&mut metadata, 4 + entries.len() as u32);
        word(&mut metadata, 3);
        metadata.extend(entries);
        let placements = Placements {
            origin: [0.; 3],
            heading: 0.,
            record_count: 0,
            component_versions: BTreeMap::new(),
            records: &[],
            model_metadata: &metadata,
        };
        let rules = placements.parse_texture_rules(&keys).unwrap();
        let first = inline(&[2, 1]);
        let second = inline(&[2]);
        let nested = inline(&[3]);
        let mut placement = Placement {
            prefix: PlacementPrefix {
                id: 1,
                components: Vec::new(),
                catalog_ref: 0,
                preset_ref: 0,
                visual_ref: 0,
            },
            transform: None,
            plants: None,
            slots_ref: None,
            texture_recipes: vec![(specular, &second), (fabric, &nested), (diffuse, &first)],
            model_preset: None,
        };
        let (key, recipe) = placement.diffuse_recipe(&rules).unwrap().unwrap();
        assert_eq!(key, diffuse);
        assert_eq!(recipe.steps[1].references[0].key, Some(image));
        assert_eq!(recipe.embedded[0].key, Some(fabric));
        assert_eq!(recipe.embedded[0].recipe.steps[0].id, Some(0x9cd1_269d));
        placement.texture_recipes.remove(1);
        assert!(placement.diffuse_recipe(&rules).is_err());
        for len in 0..first.len() {
            assert!(compact_recipe(&first[..len], &rules).is_err());
        }
    }

    #[test]
    fn model_component_preserves_inline_payload_and_skips_other_links() {
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 4,
        };
        let recipe = Tgi {
            type_id: types::TXTC,
            group: 0,
            instance: 5,
        };
        let preset_key = Tgi {
            type_id: 0x044a_e110,
            group: 0,
            instance: 6,
        };
        let keys = KeyTable {
            keys: BTreeMap::from([(1, catalog), (2, recipe), (3, preset_key)]),
            tail: &[],
        };
        let mut data = vec![0; 6];
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&2u16.to_le_bytes());
        let start = data.len();
        data.extend_from_slice(&8u32.to_le_bytes());
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&[1, 2, 0]);
        let end = data.len();
        data.extend_from_slice(&[0; 2 + 37]);
        data.push(0xff);
        let mut reader = Reader::new(&data, "test model component");
        let mut found = Vec::new();
        assert!(read_model(&mut reader, 16, &keys, &mut found)
            .unwrap()
            .is_none());
        assert_eq!(found, [(recipe, &data[start..end])]);
        assert_eq!(reader.remaining(), [0xff]);

        data.truncate(end);
        data.extend_from_slice(&3u16.to_le_bytes());
        let material = [0x42, 0, 7];
        for word in [7u32, 0x80, material.len() as u32] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        data.extend_from_slice(&material);
        data.push(2);
        for reference in [2u16, 1] {
            data.extend_from_slice(&reference.to_le_bytes());
        }
        let mut truncated = Reader::new(&data[..data.len() - 1], "test truncated model preset");
        assert!(matches!(
            read_model(&mut truncated, 16, &keys, &mut Vec::new()),
            Err(Error::Truncated(_))
        ));

        let mut strict = Reader::new(&data[end + 2..], "test compositor preset");
        assert!(matches!(
            read_inline_preset(&mut strict, 3, Some(2)),
            Err(Error::Invalid("compositor preset version"))
        ));
        data.extend_from_slice(&[0; 37]);
        let model_component = 0x2954_e734;
        let mut records = 3u64.to_le_bytes().to_vec();
        for word in [10u32, 1, model_component] {
            records.extend_from_slice(&word.to_le_bytes());
        }
        records.extend_from_slice(&[0; 6]);
        records.extend_from_slice(&data);
        records.extend_from_slice(&[0; 4]);
        let placements = Placements {
            origin: [0.; 3],
            heading: 0.,
            record_count: 1,
            component_versions: BTreeMap::from([(model_component, 16)]),
            records: &records,
            model_metadata: &[],
        };
        placements
            .read_records(&keys, |placement| {
                let preset = placement.model_preset.expect("inline design preset");
                assert_eq!(preset.external_ordinal, 3);
                assert_eq!(preset.version, 7);
                assert_eq!(preset.flags, 0x80);
                assert_eq!(preset.material, material);
                assert_eq!(preset.references, [2, 1]);
                assert_eq!(placement.texture_recipes, [(recipe, &data[start..end])]);
            })
            .unwrap();
    }

    #[test]
    fn reads_cluster_transforms_and_retains_the_common_object_transform() {
        let plant = Tgi {
            type_id: speedtree::SPT,
            group: 7,
            instance: 5,
        };
        let keys = KeyTable {
            keys: BTreeMap::from([(2, plant)]),
            tail: &[],
        };
        let id = 0x0123_4567_89ab_cdefu64;
        let mut records = id.to_le_bytes().to_vec();
        let transform = 0x54cb_7ebbu32;
        let trees = 0xc602_cd31u32;
        for word in [10u32, 2, transform, trees] {
            records.extend(word.to_le_bytes());
        }
        records.extend([0; 6]);
        for component in [4f32, 1., 6., 0., 0., 0., 1.] {
            records.extend(component.to_le_bytes());
        }
        records.extend(0u64.to_le_bytes());
        records.extend(2u16.to_le_bytes());
        records.extend((id as u32).to_le_bytes());
        records.extend(2u32.to_le_bytes());
        let axes = [[0f32, 0., -1., 0.], [0., 1., 0., 0.], [1., 0., 0., 0.]];
        let positions = [[4., 1., 6., 1.], [8., 2., 3., 1.]];
        let factors = [1.25f32, 0.75];
        for (position, factor) in positions.into_iter().zip(factors) {
            for value in axes.into_iter().chain([position]).flatten().chain([factor]) {
                records.extend(value.to_le_bytes());
            }
        }
        records.extend(0u32.to_le_bytes());
        let placements = Placements {
            origin: [0.; 3],
            heading: 0.,
            record_count: 1,
            component_versions: BTreeMap::from([(transform, 3), (trees, 0)]),
            records: &records,
            model_metadata: &[],
        };
        let mut visited = 0;
        placements
            .read_records(&keys, |entry| {
                assert_eq!(entry.transform.unwrap().position, [4., 1., 6.]);
                let plants = entry.plants.unwrap();
                assert_eq!(plants.model, plant);
                assert_eq!(plants.object_id_low, id as u32);
                assert_eq!(plants.instances.len(), 2);
                for ((instance, position), factor) in
                    plants.instances.iter().zip(positions).zip(factors)
                {
                    assert_eq!(instance.columns, [axes[0], axes[1], axes[2], position]);
                    assert_eq!(instance.instance_factor, factor);
                }
                visited += 1;
            })
            .unwrap();
        assert_eq!(visited, 1);
    }
}
