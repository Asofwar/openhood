//! Resolve the text and resource key of a parameterized JAZZ Play node.

use super::{text_number, SavedDriver};
use anyhow::Result;
use oh_dbpf::Tgi;

const PRODUCT_VERSION: u32 = 0xa4b4_7a06;
const Y: u32 = 0x050c_5d66;
const X_AGE: u32 = 0x1dc8_5dfc;
const Y_AGE: u32 = 0x7c3e_1811;
const X_SPECIES: u32 = 0xc141_335b;
const Y_SPECIES: u32 = 0x22e3_79c2;
const CHILD: u32 = 0xfff7_5a95;

pub(super) fn decode(units: &[u16]) -> Result<String> {
    let value = units.split(|&unit| unit == 0).next().unwrap_or_default();
    Ok(String::from_utf16(value)?)
}

impl SavedDriver {
    /// Set both representations atomically. A null value only opens the slot.
    pub(crate) fn set_param_text(&mut self, name: u32, units: Option<&[u16]>) -> Result<()> {
        if !self.graph.parameters.contains_key(&name) {
            return Ok(());
        }
        let Some(units) = units else {
            self.param(name);
            return Ok(());
        };
        let number = text_number(units)?;
        let text = decode(units)?;
        self.set_param(name, number);
        self.text_parameters.insert(name, text);
        Ok(())
    }

    fn expand_name(&self, mut template: &str) -> Option<String> {
        let mut expanded = String::with_capacity(template.len());
        while let Some((literal, rest)) = template.split_once('{') {
            expanded.push_str(literal);
            let (slot, tail) = rest.split_once('}')?;
            if slot.contains('{') {
                return None;
            }
            if !slot.is_empty() {
                let key = slot.strip_suffix('?').unwrap_or(slot);
                let name = text_number(&key.encode_utf16().collect::<Vec<_>>()).ok()?;
                let value = self.text_parameters.get(&name)?;
                if value.is_empty() && !slot.ends_with('?') {
                    return None;
                }
                expanded.push_str(value);
            }
            template = tail;
        }
        expanded.push_str(template);
        (!expanded.is_empty()).then_some(expanded)
    }

    pub(super) fn named_clip(&mut self, actor: u32, template: &str) -> Option<Tgi> {
        let version = self.param(PRODUCT_VERSION);
        let name = self.expand_name(template)?;
        let group = if version.is_power_of_two() && version <= 1 << 20 {
            version.trailing_zeros() << 27
        } else {
            0
        };
        let pair = name
            .split_once('_')
            .and_then(|(prefix, _)| prefix.split_once('2'))
            .is_some_and(|(a, b)| {
                matches!(a.len(), 1 | 2) && matches!(b.len(), 1 | 2) && name.len() > a.len() + 4
            });
        let (source, target) = if pair || matches!(actor, 0x050c_5d65 | 0x050c_5d68) {
            (
                animation_age(self.param(X_AGE), self.param(X_SPECIES)),
                animation_age(self.param(Y_AGE), self.param(Y_SPECIES)),
            )
        } else if actor == Y && !name.starts_with("o_") {
            (animation_age(self.param(Y_AGE), self.param(Y_SPECIES)), 0)
        } else {
            (animation_age(self.param(X_AGE), self.param(X_SPECIES)), 0)
        };
        Some(Tgi {
            type_id: oh_formats::types::CLIP,
            group,
            instance: crate::clip_ids::clip_instance_for_ages(&name, source, target)?,
        })
    }
}

fn animation_age(age: u32, species: u32) -> u32 {
    match (species, age) {
        (0x2095_3c2d | 0x94bf_68a1, CHILD) => 0x4356_95e1, // Puppy
        (0x2095_3c2d, _) => 0x260a_22b4,                   // Dog
        (0x94bf_68a1, _) => 0x126d_9995,                   // Little dog
        (0x3a97_a3bb, CHILD) => 0x76ec_bd50,               // Kitten
        (0x3a97_a3bb, _) => 0x2410_db06,                   // Cat
        (0xe5c4_4e60, CHILD) => 0x85b7_e893,               // Foal
        (0xe5c4_4e60, _) => 0x17e2_30a1,                   // Horse
        (0x75d5_b2b9, _) => 0x940e_366e,                   // Deer
        (0x06f9_3328, _) => 0xcbaf_d7fd,                   // Raccoon
        _ => age,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip_ids::clip_instance_from_name;
    use crate::saved_sacs::tests::fixture;
    use std::sync::Arc;

    const X: u32 = 0x050c_5d67;

    #[test]
    fn numeric_and_text_writes_replace_the_same_saved_slot() -> Result<()> {
        let mut driver = fixture()?;
        assert_eq!(
            driver.expand_name("a_{0xb}_x").as_deref(),
            Some("a_Name (0x2b4)_x")
        );
        driver.set_param_text(11, Some(&"ABC\0ignored".encode_utf16().collect::<Vec<_>>()))?;
        driver.set_param_text(11, None)?;
        assert_eq!(driver.param(11), 0x439c_2f4b);
        assert_eq!(driver.expand_name("{0xb}_x").as_deref(), Some("ABC_x"));
        assert!(driver.set_param_text(11, Some(&[0xd800])).is_err());
        assert_eq!(driver.param(11), 0x439c_2f4b);
        driver.set_param(11, 77);
        assert!(driver.expand_name("{0xb}_x").is_none());
        assert!(driver.expand_name("{0xb?}_x").is_none());
        driver.set_param_text(11, Some(&[]))?;
        assert!(driver.expand_name("{0xb}_x").is_none());
        assert_eq!(driver.expand_name("a_{0xb?}x").as_deref(), Some("a_x"));
        assert!(driver.expand_name("{0xb").is_none());
        assert!(driver.expand_name("{{0xb}").is_none());
        Ok(())
    }

    #[test]
    fn resolved_key_uses_product_actor_and_species_on_every_transition() -> Result<()> {
        let mut driver = fixture()?;
        Arc::get_mut(&mut driver.graph).unwrap().parameters.extend([
            (X_AGE, CHILD),
            (Y_AGE, 0xa413_5ff7),
            (Y_SPECIES, 0x3a97_a3bb),
            (PRODUCT_VERSION, 8),
        ]);
        driver.set_param_text(11, Some(&"fixture".encode_utf16().collect::<Vec<_>>()))?;
        let initial_count = driver.num_params();
        let clip = driver.named_clip(X, "a_{0xb}_x").unwrap();
        assert_eq!(driver.num_params(), initial_count + 2);
        assert_eq!(clip.group, 3 << 27);
        assert_eq!(Some(clip.instance), clip_instance_from_name("c_fixture_x"));
        let instance = |driver: &mut SavedDriver, actor, template| {
            driver.named_clip(actor, template).map(|clip| clip.instance)
        };
        assert_eq!(
            instance(&mut driver, Y, "a_{0xb}_x"),
            clip_instance_from_name("ac_fixture_x")
        );
        assert_eq!(
            instance(&mut driver, Y, "a2a_{0xb}_x"),
            clip_instance_from_name("c2ac_fixture_x")
        );
        driver.set_param(Y_AGE, CHILD);
        driver.set_param(PRODUCT_VERSION, 3);
        assert_eq!(
            instance(&mut driver, X, "a2a_{0xb}_x"),
            clip_instance_from_name("c2cc_fixture_x")
        );
        assert_eq!(driver.named_clip(X, "a_{0xb}").unwrap().group, 0);
        Ok(())
    }
}
