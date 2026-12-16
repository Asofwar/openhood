//! Per-owner TXTF reservations and the TXTC programs that reference them.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{encode_recipe, parse_recipe, EmbeddedRecipe, Recipe},
    types,
};

use super::{fresh_key, images, materials::Texture, read_data};

#[derive(Clone)]
pub(super) struct Program {
    pub(super) key: Tgi,
    pub(super) recipe: Arc<Recipe>,
    pub(super) bytes: Arc<[u8]>,
}

impl Program {
    fn parse(key: Tgi, data: &[u8]) -> Option<Self> {
        let recipe = Arc::new(parse_recipe(data).ok()?);
        let bytes = if recipe.version < 6 {
            encode_recipe(&recipe).ok()?.into()
        } else {
            data.into()
        };
        Some(Self { key, recipe, bytes })
    }
}

#[derive(Clone, Default)]
pub(super) struct Programs {
    keys: BTreeMap<u32, Tgi>,
    patterns: BTreeMap<Tgi, Program>,
    pub(super) channels: BTreeMap<u32, Program>,
}

impl Programs {
    pub(super) fn reserve(&mut self, id: u32) -> Option<Tgi> {
        if let Some(key) = self.keys.get(&id) {
            return Some(*key);
        }
        let key = fresh_key(types::TXTF)?;
        self.keys.insert(id, key);
        Some(key)
    }

    pub(super) fn pattern(&mut self, id: u32, bytes: &[u8]) -> bool {
        let Some(key) = self.keys.get(&id).copied() else {
            return false;
        };
        let Some(program) = Program::parse(key, bytes) else {
            return false;
        };
        self.patterns.insert(key, program);
        true
    }

    pub(super) fn channel(&mut self, id: u32, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        self.channels.remove(&id);
        let Some(program) = fresh_key(types::TXTC).and_then(|k| Program::parse(k, bytes)) else {
            return false;
        };
        self.channels.insert(id, program);
        true
    }

    pub(super) fn image(&mut self, hash: u32, key: Tgi) -> Option<()> {
        use oh_formats::character_materials::{PropertyReference, Step};
        let recipe = Recipe {
            version: 8,
            part_type: 4,
            pattern_size: 0,
            embedded: Vec::new(),
            steps: vec![Step {
                id: Some(0xa152_00b1),
                references: vec![PropertyReference {
                    property: 0xf6cc_8471,
                    key: Some(key),
                }],
                parameters: Vec::new(),
            }],
        };
        self.channels.insert(
            hash,
            Program {
                key: fresh_key(types::TXTC)?,
                bytes: encode_recipe(&recipe).ok()?.into(),
                recipe: Arc::new(recipe),
            },
        );
        Some(())
    }

    pub(super) fn from_xml(xml: &[u16]) -> Option<Self> {
        let outputs =
            crate::sim_builder::apply_preset::design_programs(xml, || fresh_key(types::TXTF))?;
        let mut programs = Self::default();
        for (id, fabric, mut recipe) in outputs {
            // Object channels share the 4-bit material target used by saved
            // lot recipes. Their nested fabrics retain their own part flags.
            if fabric.is_none() && recipe.part_type == 0 {
                recipe.part_type = 4;
            }
            let key = match fabric {
                Some(key) => key,
                None => fresh_key(types::TXTC)?,
            };
            let program = Program {
                key,
                bytes: encode_recipe(&recipe).ok()?.into(),
                recipe: Arc::new(recipe),
            };
            if fabric.is_some() {
                programs.keys.insert(id, key);
                programs.patterns.insert(key, program);
            } else {
                programs.channels.insert(id, program);
            }
        }
        Some(programs)
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = &Program> {
        self.channels.values().chain(self.patterns.values())
    }

    /// Each nested fabric is resolved before rasterization. The recursive
    /// budget covers both inline children and separately mounted programs.
    fn resolve(&self, recipe: &mut Recipe, depth: usize, remaining: &mut usize) -> Option<()> {
        if depth >= 32 {
            return None;
        }
        *remaining = remaining.checked_sub(1)?;
        let mut keys = BTreeSet::new();
        for step in &recipe.steps {
            for field in &step.references {
                if let Some(key) = field.key.filter(|key| key.type_id == types::TXTF) {
                    keys.insert(key);
                }
            }
        }
        for key in keys {
            if recipe.embedded.iter().any(|e| e.key == Some(key)) {
                continue;
            }
            let program = match self.patterns.get(&key) {
                Some(p) => p.recipe.as_ref().clone(),
                None => parse_recipe(&read_data(key)?).ok()?,
            };
            recipe.embedded.push(EmbeddedRecipe {
                key: Some(key),
                recipe: program,
            });
        }
        for entry in &mut recipe.embedded {
            self.resolve(&mut entry.recipe, depth + 1, remaining)?;
        }
        Some(())
    }

    pub(super) fn resolved(&self, program: &Program) -> Option<Recipe> {
        let mut recipe = program.recipe.as_ref().clone();
        self.resolve(&mut recipe, 0, &mut 256)?;
        Some(recipe)
    }

    pub(super) fn render(&self, program: &Program) -> Option<Arc<Texture>> {
        let recipe = self.resolved(program)?;
        let raster =
            images::render(&recipe, None).or_else(|| images::render(&recipe, Some([1024; 2])))?;
        Some(Arc::new(Texture {
            key: fresh_key(types::IMAG_PNG)?,
            raster,
        }))
    }

    pub(super) fn build(&self) -> Option<BTreeMap<u32, Arc<Texture>>> {
        self.channels
            .iter()
            .map(|(&id, program)| Some((id, self.render(program)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program() -> Vec<u8> {
        [1u32, 1, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    #[test]
    fn a_fabric_update_needs_a_reservation_and_does_not_replace_its_key() {
        let mut a = Programs::default();
        let mut b = Programs::default();
        assert!(!a.pattern(7, &program()));
        let key = a.reserve(7).unwrap();
        assert_eq!(key.type_id, types::TXTF);
        assert_ne!(b.reserve(7), Some(key));
        assert!(a.pattern(7, &program()));
        assert!(!a.pattern(7, &[0]));
        assert_eq!(a.reserve(7), Some(key));
        assert!(a.patterns.contains_key(&key));
        assert!(a.channel(7, &program()));
        assert!(!a.channel(7, &[0]));
        assert!(a.channels.is_empty());
        assert!(a.patterns.contains_key(&key));
    }
}
