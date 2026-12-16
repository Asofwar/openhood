//! Preserve untouched directories, rule IDs and inline bodies. Append only
//! new programs and presets, then rebuild the three section counts and sizes.

use super::{count, word, Keys, Material, EMPTY};
use crate::design::{materials, DIFFUSE, SPECULAR};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{encode_lot_step, Recipe},
    lot,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Directory {
    programs: Vec<u8>,
    presets: Vec<u8>,
    rules: Vec<u8>,
    ids: BTreeMap<u16, Vec<u8>>,
    preset_ids: BTreeSet<u16>,
    counted_empty: bool,
    rule_ids: BTreeMap<Vec<u8>, u32>,
    used: BTreeSet<u32>,
}

impl Directory {
    pub(super) fn read(bytes: &[u8], keys: &[u8]) -> Result<Self> {
        let keys = lot::parse_key_table(keys)?;
        let table = lot::parse_compositor(bytes)?;
        let originals = lot::parse_compositor_presets(bytes)?;
        let rules = lot::parse_compositor_rules(bytes, &keys)?;
        let mut offset = 12;
        let mut ids = BTreeMap::new();
        for entry in table.entries {
            let end = offset + 26 + entry.rules.len() * 4;
            let payload = bytes
                .get(offset + 2..end)
                .context("short compositor program")?;
            ensure!(
                ids.insert(entry.external_ordinal, payload.to_owned())
                    .is_none(),
                "duplicate construction program ordinal"
            );
            offset = end;
        }
        let marker = word(bytes, 4)? as usize;
        let preset_ids: BTreeSet<_> = originals.iter().map(|p| p.external_ordinal).collect();
        ensure!(
            preset_ids.len() == originals.len(),
            "duplicate construction preset ordinal"
        );
        let counted_empty = originals
            .iter()
            .any(|p| p.flags == 2 && p.material.is_empty())
            && originals
                .iter()
                .map(|p| 15 + p.material.len() + 2 * p.references.len())
                .sum::<usize>()
                == marker - offset - 4;
        let by_key: BTreeMap<_, _> = keys.keys.iter().map(|(&i, &key)| (key, i)).collect();
        let mut rule_ids = BTreeMap::new();
        for (&id, rule) in &rules {
            if let Ok(data) =
                encode_lot_step(rule, |key| by_key.get(&key.unwrap_or(EMPTY)).copied())
            {
                rule_ids.entry(data).or_insert(id);
            }
        }
        Ok(Self {
            programs: bytes[12..offset].to_vec(),
            presets: bytes[offset + 4..marker].to_vec(),
            rules: bytes[marker + 12..].to_vec(),
            ids,
            preset_ids,
            counted_empty,
            rule_ids,
            used: rules.keys().copied().collect(),
        })
    }

    fn rule(&mut self, bytes: Vec<u8>) -> u32 {
        if let Some(&id) = self.rule_ids.get(&bytes) {
            return id;
        }
        let mut id = bytes.iter().fold(0x811c9dc5u32, |a, &b| {
            a.wrapping_mul(0x01000193) ^ u32::from(b)
        });
        while id == 0 || !self.used.insert(id) {
            id = id.wrapping_add(1);
        }
        self.rules.extend(id.to_le_bytes());
        self.rules.extend_from_slice(&bytes);
        self.rule_ids.insert(bytes, id);
        id
    }

    fn program(&mut self, keys: &mut Keys, mut key: Tgi, recipe: &Recipe) -> Result<(Tgi, u16)> {
        let mut nested = BTreeMap::new();
        for child in &recipe.embedded {
            if let Some(child_key) = child.key {
                let (mapped, _) = self.program(keys, child_key, &child.recipe)?;
                nested.insert(child_key, mapped);
            }
        }
        let mut data = 8u32.to_le_bytes().to_vec();
        data.extend(count(15 + 4 * recipe.steps.len())?);
        data.push(0);
        data.extend(recipe.pattern_size.to_le_bytes());
        data.extend(recipe.part_type.to_le_bytes());
        data.push(0);
        data.extend(count(recipe.steps.len())?);
        data.push(1);
        for step in &recipe.steps {
            let encoded = encode_lot_step(step, |reference| {
                let key = reference.unwrap_or(EMPTY);
                keys.index(nested.get(&key).copied().unwrap_or(key)).ok()
            })?;
            data.extend(self.rule(encoded).to_le_bytes());
        }
        data.push(0);
        // An editor may reuse its fabric reservation for a second finish.
        // Never redirect the earlier finish to the later fabric definition.
        loop {
            let id = keys.definition(key)?;
            match self.ids.get(&id) {
                Some(old) if *old == data => return Ok((key, id)),
                Some(_) => {
                    key.instance = key.instance.wrapping_add(0x9e37_79b9_7f4a_7c15);
                }
                None => {
                    self.programs.extend(id.to_le_bytes());
                    self.programs.extend_from_slice(&data);
                    self.ids.insert(id, data);
                    return Ok((key, id));
                }
            }
        }
    }

    pub(super) fn add(&mut self, keys: &mut Keys, material: &Material) -> Result<[u16; 3]> {
        let mut channels = [keys.index(EMPTY)?; 2];
        for (out, hash) in channels.iter_mut().zip([DIFFUSE, SPECULAR]) {
            if let Some(program) = material.programs.channels.get(&hash) {
                let recipe = material
                    .programs
                    .resolved(program)
                    .context("unresolved construction pattern")?;
                *out = self.program(keys, program.key, &recipe)?.1;
            } else {
                ensure!(hash != DIFFUSE, "missing construction diffuse program");
            }
        }
        let preset = keys.definition(material.key)?;
        if self.preset_ids.insert(preset) {
            self.presets.extend(preset.to_le_bytes());
            if material.xml.is_empty() {
                for value in [2u32, 2, 0] {
                    self.presets.extend(value.to_le_bytes());
                }
                if self.counted_empty {
                    self.presets.push(0);
                }
            } else {
                let flags = materials::material_subsort(material.key).unwrap_or(material.subsort);
                let (body, refs) = materials::inline_xml(&material.xml, flags)?;
                self.presets.extend(body);
                self.presets.push(u8::try_from(refs.len())?);
                for key in refs {
                    self.presets.extend(keys.index(key)?.to_le_bytes());
                }
            }
        }
        Ok([channels[0], channels[1], preset])
    }

    pub(super) fn finish(self) -> Result<Vec<u8>> {
        let mut out = 5u32.to_le_bytes().to_vec();
        out.extend(count(16 + self.programs.len() + self.presets.len())?);
        out.extend(count(self.ids.len())?);
        out.extend(self.programs);
        out.extend(count(self.preset_ids.len())?);
        out.extend(self.presets);
        out.extend(2u32.to_le_bytes());
        out.extend(count(4 + self.rules.len())?);
        out.extend(count(self.used.len())?);
        out.extend(self.rules);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::{
        character_materials::{PropertyReference, Step},
        types,
    };

    fn empty_directory() -> Vec<u8> {
        [5u32, 16, 0, 0, 2, 4, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    #[test]
    fn reused_pattern_id_does_not_recolor_an_earlier_surface() {
        let table = [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut keys = Keys::read(&table).unwrap();
        let mut directory = Directory::read(&empty_directory(), &table).unwrap();
        let pattern = Tgi {
            type_id: types::TXTF,
            instance: 5,
            ..EMPTY
        };
        let image = |instance| Tgi {
            type_id: types::DDS,
            instance,
            ..EMPTY
        };
        let recipe = |source| Recipe {
            version: 8,
            pattern_size: 4,
            part_type: 4,
            embedded: vec![],
            steps: vec![Step {
                id: Some(0xa152_00b1),
                parameters: vec![],
                references: vec![PropertyReference {
                    property: 0xf6cc_8471,
                    key: Some(source),
                }],
            }],
        };

        let first = directory
            .program(&mut keys, pattern, &recipe(image(6)))
            .unwrap();
        let second = directory
            .program(&mut keys, pattern, &recipe(image(7)))
            .unwrap();
        assert_ne!(first.0, second.0);
        assert_ne!(first.1, second.1);
        assert_eq!(
            first,
            directory
                .program(&mut keys, pattern, &recipe(image(6)))
                .unwrap()
        );

        let data = directory.finish().unwrap();
        let table = keys.finish().unwrap();
        let parsed = lot::parse_key_table(&table).unwrap();
        let rules = lot::parse_compositor_rules(&data, &parsed).unwrap();
        let programs = lot::parse_compositor(&data).unwrap().entries;
        assert_eq!(programs.len(), 2);
        for (index, (key, ordinal)) in [first, second].into_iter().enumerate() {
            let program = &programs[index];
            assert_eq!(program.external_ordinal, ordinal);
            assert_eq!(parsed.keys[&ordinal], key);
            let rule = &rules[&program.rules[0]];
            assert_eq!(rule.references[0].key, Some(image(6 + index as u64)));
        }
        // Loading and writing the same directory again preserves raw bytes.
        assert_eq!(
            Directory::read(&data, &table).unwrap().finish().unwrap(),
            data
        );
    }

    #[test]
    fn empty_preset_layout_is_preserved_across_loads() {
        let keys = [3, 0, 0, 0, 0, 0, 0];
        for counted in [false, true] {
            let mut data = empty_directory();
            let mut item = 1u16.to_le_bytes().to_vec();
            for value in [2u32, 2, 0] {
                item.extend(value.to_le_bytes());
            }
            if counted {
                item.push(0);
            }
            data[4..8].copy_from_slice(&((16 + item.len()) as u32).to_le_bytes());
            data[12..16].copy_from_slice(&1u32.to_le_bytes());
            data.splice(16..16, item);
            let directory = Directory::read(&data, &keys).unwrap();
            assert_eq!(directory.counted_empty, counted);
            assert_eq!(directory.finish().unwrap(), data);
        }
    }
}
