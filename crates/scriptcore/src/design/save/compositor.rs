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
            ids.insert(entry.external_ordinal, payload.to_owned());
            offset = end;
        }
        let marker = word(bytes, 4)? as usize;
        let preset_ids = originals.iter().map(|p| p.external_ordinal).collect();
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
