use std::{
    cell::{OnceCell, RefCell},
    collections::BTreeMap,
};

use oh_dbpf::Tgi;
use oh_formats::sim_presets::{Outfit, OutfitXml};
use oh_vfs::Vfs;

use super::{read, resolve_geometry_part};
use crate::{
    cas_catalog,
    cas_defaults::{Defaults, Kind},
};

/// Dresses an outfit in the game's own parts where its parts are not
/// installed, such as content of a store or a mod that was removed. The game
/// does this while it loads the outfit: the default part of the body type,
/// age and gender takes the slot with its own first material preset. A slot
/// without a default keeps its key, and nothing is drawn for it.
pub fn replace_missing_parts(vfs: &Vfs, outfit: &mut Outfit) {
    let defaults = OnceCell::new();
    // A slot without a row of its own looks at every part of the tables.
    let known = RefCell::new(BTreeMap::new());
    // Only a complete list assigns the materials to their slots.
    let complete = outfit.xml.len() + outfit.binary_presets.len() == outfit.parts.len();
    // The game asks without the species and without a clothing category.
    let ages = outfit.appearance.age_gender_species() & 0x307f;
    for index in 0..outfit.parts.len() {
        let slot = &outfit.parts[index];
        // Outfits before version 13 do not store the body type.
        let (Some(key), Some(category)) = (slot.key, slot.category) else {
            continue;
        };
        // The game knows only the parts that it could read.
        if part_facts(vfs, resolve_geometry_part(vfs, key)).is_some() {
            continue;
        }
        let part = defaults
            .get_or_init(|| Defaults::read(vfs, Kind::Parts))
            .thumbnail(ages, 0, category, |key| {
                *known
                    .borrow_mut()
                    .entry(key)
                    .or_insert_with(|| part_facts(vfs, key))
            });
        let Some((part, preset)) = part.and_then(|key| Some((key, first_preset(vfs, key)?))) else {
            continue;
        };
        outfit.parts[index].key = Some(part);
        outfit.parts[index].material_pairs.clear();
        if complete {
            outfit.binary_presets.retain(|p| p.part_index != index);
            outfit.xml.retain(|p| p.part_index != index);
            let at = outfit.xml.partition_point(|p| p.part_index < index);
            outfit.xml.insert(
                at,
                OutfitXml {
                    part_index: index,
                    marker: 0,
                    xml_utf16le: preset,
                },
            );
        }
    }
}

/// The ages, genders and species of a part and its body type.
fn part_facts(vfs: &Vfs, key: Tgi) -> Option<(u32, u32)> {
    let bytes = read(vfs, key).ok()?;
    let part = cas_catalog::load(vfs, key, &bytes).ok()?;
    Some((part.applicability, part.category.0))
}

/// The text of the first preset, or an empty one. `None` without the part.
fn first_preset(vfs: &Vfs, key: Tgi) -> Option<Vec<u8>> {
    let bytes = read(vfs, key).ok()?;
    let part = cas_catalog::load(vfs, key, &bytes).ok()?;
    Some(
        part.presets
            .first()
            .map(|preset| preset.xml_utf16le.to_vec())
            .unwrap_or_default(),
    )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::{
        sim_presets::{parse_simo, BuilderOutfit, BuilderPart},
        types,
    };
    use oh_vfs::Source;

    pub const NONE: Tgi = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };

    pub fn part(instance: u64) -> Tgi {
        Tgi {
            type_id: types::CASP,
            group: 0,
            instance,
        }
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn words(data: &mut Vec<u8>, values: &[u32]) {
        data.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }

    fn casp(category: u32, preset: &str) -> Vec<u8> {
        casp_with(category, preset, &[])
    }

    pub fn casp_with(category: u32, preset: &str, keys: &[Tgi]) -> Vec<u8> {
        let preset = utf16(preset);
        let mut body = Vec::new();
        words(&mut body, &[1, preset.len() as u32 / 2]);
        body.extend(preset);
        words(&mut body, &[0]);
        body.extend([0; 6]); // Empty name, priority and reserved.
        words(&mut body, &[category, 0, 0x1020, 0]);
        body.extend([255; 6]);
        words(&mut body, &[0]);
        body.extend([0; 8]); // No visuals, lists or shoe material.
        let mut record = Vec::new();
        words(&mut record, &[18, body.len() as u32]);
        record.extend(body);
        record.push(keys.len() as u8);
        for key in keys {
            record.extend(key.instance.to_le_bytes());
            words(&mut record, &[key.group, key.type_id]);
        }
        record
    }

    /// An outfit with these slots, read from its encoded form.
    pub fn outfit(ages: u32, parts: &[BuilderPart]) -> Outfit {
        let bytes = BuilderOutfit {
            uniform_components: 0,
            age_gender_species: ages,
            skin_tone: NONE,
            skin_tone_index: 0.,
            morph_weights: [0.; 4],
            secondary_normal_map_weights: [0.; 2],
            hair_colors: [0; 3],
            num_curls: 0.,
            curl_pixel_radius: 0.,
            fur_map: NONE,
            parts,
            face_blends: &[],
        }
        .encode()
        .unwrap();
        parse_simo(&bytes).unwrap()
    }

    /// One row for an adult male per kind of table.
    fn table(kind: u32, body: u32, key: Tgi) -> Vec<u8> {
        let mut data = Vec::new();
        words(&mut data, &[1, 13, kind, 1, 0x1020_0000 | body]);
        data.extend([0, 1]);
        data.extend(key.instance.to_le_bytes());
        words(&mut data, &[key.group, key.type_id]);
        data
    }

    #[test]
    fn a_missing_part_gives_its_slot_to_the_default_of_the_body() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.package");
        let mut package = PackageWriter::new();
        let tables = [
            (1, table(0, 5, part(50))),
            (2, table(1, 5, part(51))),
            (3, table(0, 6, part(60))),
        ];
        for (instance, bytes) in tables {
            let key = Tgi {
                type_id: 0x0c37_a5b5,
                group: 0,
                instance,
            };
            package.add(key, &bytes, false).unwrap();
        }
        for (instance, body, text) in [(5, 5, "a"), (50, 5, "plain"), (51, 5, "picture")] {
            package
                .add(part(instance), &casp(body, text), false)
                .unwrap();
        }
        package.add(part(93), b"damaged", false).unwrap();
        // A patch renamed the model of this part, and no package has it.
        let patched = Tgi {
            group: 0x0100_0000,
            ..part(5)
        };
        let model = Tgi {
            type_id: types::VPXY,
            group: 0x0100_0001,
            instance: 5,
        };
        package
            .add(patched, &casp_with(5, "patched", &[model]), false)
            .unwrap();
        std::fs::write(&path, package.finish().unwrap()).unwrap();
        let vfs = Vfs::with_cache(vec![Source::new(path, 0)], &dir.path().join("index")).unwrap();

        let slot = |key, category| BuilderPart {
            key: part(key),
            category,
            preset: format!("own {key}").encode_utf16().collect(),
            materials: [[NONE; 2]; 5],
        };
        // Worn, lost with a default, lost whose default is lost as well, lost
        // in a slot that has no default, damaged, worn under a group that
        // differs in its low bytes, and patched without its model.
        let mut parts = [(5, 5), (90, 5), (91, 6), (92, 7), (93, 5), (5, 5), (5, 5)]
            .map(|(key, category)| slot(key, category));
        parts[5].key.group = 0x00ab_cdef;
        parts[6].key = patched;
        let dressed = |ages| {
            let mut outfit = outfit(ages, &parts);
            replace_missing_parts(&vfs, &mut outfit);
            let keys = outfit.parts.iter().map(|p| p.key.unwrap().instance);
            let texts = outfit.xml.iter().map(|p| p.xml_utf16le.clone());
            (keys.collect::<Vec<_>>(), texts.collect::<Vec<_>>())
        };
        let own = |key: u64| utf16(&format!("own {key}"));
        assert_eq!(
            dressed(0x1120),
            (
                vec![5, 50, 91, 92, 50, 5, 50],
                vec![
                    own(5),
                    utf16("plain"),
                    own(91),
                    own(92),
                    utf16("plain"),
                    own(5),
                    utf16("plain")
                ]
            )
        );
        // Nothing is made for a woman.
        assert_eq!(dressed(0x2120).0, [5, 90, 91, 92, 93, 5, 5]);
    }
}
