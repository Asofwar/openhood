//! Resolve the text and resource key of a parameterized JAZZ Play node.

use super::{text_number, SavedDriver};
use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::{ClipSource, State};
use std::collections::BTreeMap;
use std::sync::Mutex;

const X: u32 = 0x050c_5d67;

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

    /// A slot whose parameter has no text adds nothing, with or without `?`:
    /// the name is whatever the rest of the template spells, possibly empty.
    /// A template without a single character is a different case: the
    /// original requests no clip for it, which is not modelled.
    /// The error names the step that left the template without a name.
    fn expand_name(&self, mut template: &str) -> Result<String, &'static str> {
        if template.is_empty() {
            return Err("clip_template_empty_name");
        }
        let mut expanded = String::with_capacity(template.len());
        while let Some((literal, rest)) = template.split_once('{') {
            expanded.push_str(literal);
            let (slot, tail) = rest.split_once('}').ok_or("clip_template_brace")?;
            if slot.contains('{') {
                return Err("clip_template_brace");
            }
            if !slot.is_empty() {
                let key = slot.strip_suffix('?').unwrap_or(slot);
                let name = text_number(&key.encode_utf16().collect::<Vec<_>>())
                    .map_err(|_| "clip_template_parameter_name")?;
                if let Some(value) = self.text_parameters.get(&name) {
                    expanded.push_str(value);
                }
            }
            template = tail;
        }
        expanded.push_str(template);
        Ok(expanded)
    }

    fn clip_base(&mut self, template: &str) -> Result<(Tgi, bool, bool), &'static str> {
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
        let base = Tgi {
            type_id: oh_formats::types::CLIP,
            group,
            instance: crate::clip_ids::clip_instance_for_ages(&name, 0, 0)
                .ok_or("clip_name_hash")?,
        };
        Ok((base, pair, name.starts_with("o_")))
    }

    fn role(&mut self, age: u32, species: u32) -> Role {
        Role {
            age: self.param(age),
            species: self.param(species),
        }
    }

    /// The actor that drives the state is significant for plays on props.
    /// A fixed key contains the normalized base, just like an expanded template.
    /// The error names the step that found no clip.
    pub(super) fn resolve_clip(
        &mut self,
        owner: u32,
        actor: u32,
        flags: u32,
        source: &ClipSource,
        mut exists: impl FnMut(&Tgi) -> bool,
    ) -> Result<Tgi, &'static str> {
        let (mut base, pair, use_x) = match source {
            ClipSource::Key(key) => (*key, flags & 0x800 != 0, flags & 0x2000 != 0),
            ClipSource::Template(template) => self.clip_base(template)?,
        };
        let role = if matches!(actor, X | Y) { actor } else { owner };
        let bound = self.bindings.get(&role).copied().unwrap_or_default() != 0;
        let variants = if pair || matches!(role, 0x050c_5d65 | 0x050c_5d68) {
            let x = self.role(X_AGE, X_SPECIES);
            let y = self.role(Y_AGE, Y_SPECIES);
            Variants::pair(x, y, role)
        } else {
            let single = if role == Y && !use_x {
                self.role(Y_AGE, Y_SPECIES)
            } else {
                self.role(X_AGE, X_SPECIES)
            };
            Variants::single(single)
        };
        if let Some(key) = variants.lookup(base, &mut exists) {
            return Ok(key);
        }
        let missing =
            crate::clip_ids::clip_instance_from_name(MISSING_ANIMATION).ok_or("clip_name_hash")?;
        // Only a name assembled from parameters is retried in the base group,
        // and a role without an object ends the search for a name at once.
        let named = matches!(source, ClipSource::Template(_));
        if named && base.group != 0 && bound {
            base.group = 0;
            if let Some(key) = variants.lookup(base, &mut exists) {
                return Ok(key);
            }
        }
        base.instance = missing;
        if bound || !named {
            if let Some(key) = variants.lookup(base, &mut exists) {
                return Ok(key);
            }
        }
        // An animation request without a clip plays the default clip: the
        // diagnostic one of the base group, whatever the age and species.
        base.group = 0;
        exists(&base)
            .then_some(base)
            .ok_or("clip_and_missing_animation_absent")
    }

    /// Whether `selected` is the diagnostic animation and the node did not ask for it.
    fn fell_back(&self, source: &ClipSource, selected: Tgi) -> bool {
        let missing = crate::clip_ids::clip_instance_from_name(MISSING_ANIMATION);
        let is_missing = |instance| missing.is_some_and(|missing| same_clip(instance, missing));
        if !is_missing(selected.instance) {
            return false;
        }
        let asked = match source {
            ClipSource::Key(key) => Some(key.instance),
            ClipSource::Template(template) => self
                .expand_name(template)
                .ok()
                .and_then(|name| crate::clip_ids::clip_instance_for_ages(&name, 0, 0)),
        };
        !asked.is_some_and(is_missing)
    }

    /// Under `OPENHOOD_QUERY_TRACE`, names a Play that ended on the diagnostic
    /// animation: the Sim then plays it with no refusal anywhere in the log.
    /// The first few times for each graph, node, role and clip name; `state`
    /// is found and the line is built only for those.
    pub(super) fn trace_missing_animation(
        &self,
        state: &State,
        node: u32,
        actor: u32,
        object: u64,
        source: &ClipSource,
        selected: Tgi,
    ) {
        static SEEN: Mutex<BTreeMap<(u64, u32, u32, String), u32>> = Mutex::new(BTreeMap::new());
        if !crate::saved_native_reader::sacs::query_trace() || !self.fell_back(source, selected) {
            return;
        }
        let graph = self.graph_key();
        let name = match source {
            ClipSource::Key(_) => String::new(),
            ClipSource::Template(template) => self.expand_name(template).unwrap_or_default(),
        };
        let mut seen = SEEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = seen
            .entry((graph.instance, node, actor, name.clone()))
            .or_default();
        *count += 1;
        if *count > TRACE_REPEATS {
            return;
        }
        let transitions = &self.graph.transitions;
        let state = transitions
            .iter()
            .find_map(|(&id, other)| std::ptr::eq(other, state).then_some(id))
            .unwrap_or_default();
        let place = (graph, state, node, actor, object);
        eprintln!(
            "{}",
            missing_animation_line(place, source, &name, selected, *count)
        );
    }
}

const MISSING_ANIMATION: &str = "a_missingAnimation_demo";
const TRACE_REPEATS: u32 = 4;

/// Instances that differ only in the two age bytes name the same clip.
fn same_clip(a: u64, b: u64) -> bool {
    (a ^ b) << 16 == 0
}

fn missing_animation_line(
    (graph, state, node, actor, object): (Tgi, u32, u32, u32, u64),
    source: &ClipSource,
    name: &str,
    selected: Tgi,
    count: u32,
) -> String {
    let key = |key: Tgi| {
        format!(
            "{:08X}:{:08X}:{:016X}",
            key.type_id, key.group, key.instance
        )
    };
    let asked = match source {
        ClipSource::Key(asked) => format!("key={}", key(*asked)),
        ClipSource::Template(template) => format!("template={template:?} name={name:?}"),
    };
    format!(
        "SACS_MISSING_ANIMATION graph={} state={state:08X} node={node:08X} actor={actor:08X} \
         object={object:016X} {asked} clip={} seen={count}/{TRACE_REPEATS}",
        key(graph),
        key(selected)
    )
}

#[derive(Clone, Copy)]
struct Role {
    age: u32,
    species: u32,
}

impl Role {
    const ADULT: Self = Self {
        age: 0xa413_5ff7,
        species: 0,
    };
    const RACCOON: u32 = 0x06f9_3328;
    const CAT: u32 = 0x3a97_a3bb;

    fn adult(self) -> Self {
        Self {
            age: Self::ADULT.age,
            ..self
        }
    }

    fn alternate(self, age: u32) -> Self {
        if self.species == Self::RACCOON {
            Self {
                species: Self::CAT,
                ..Self::ADULT
            }
        } else {
            Self { age, ..self }
        }
    }

    fn animation_age(self) -> u32 {
        animation_age(self.age, self.species)
    }
}

/// At most five age combinations, always in the authored X,Y order.
/// The order in which ages are relaxed depends on the selected actor.
struct Variants {
    ages: [[u32; 2]; 5],
    len: usize,
}

impl Variants {
    fn single(role: Role) -> Self {
        let mut ages = [[0; 2]; 5];
        ages[0][0] = role.animation_age();
        ages[1][0] = role.adult().animation_age();
        ages[2][0] = role.alternate(Role::ADULT.age).animation_age();
        Self {
            ages,
            len: if role.species == Role::RACCOON { 3 } else { 2 },
        }
    }

    fn pair(x: Role, y: Role, actor: u32) -> Self {
        let mut pairs = if actor == X {
            [
                [x, y],
                [x, y.adult()],
                [x, y.alternate(x.age)],
                [x.adult(), y],
                [x.alternate(Role::ADULT.age), y.alternate(Role::ADULT.age)],
            ]
        } else {
            [
                [x, y],
                [x.adult(), y],
                [x.alternate(y.age), y],
                [x, y.alternate(Role::ADULT.age)],
                [x.alternate(Role::ADULT.age), y.alternate(Role::ADULT.age)],
            ]
        };
        if matches!(actor, 0x050c_5d65 | 0x050c_5d68) {
            for pair in &mut pairs {
                for role in pair {
                    role.species = 0xe5c4_4e60;
                }
            }
        }
        Self {
            ages: pairs.map(|pair| pair.map(Role::animation_age)),
            len: 5,
        }
    }

    fn lookup(&self, base: Tgi, exists: &mut impl FnMut(&Tgi) -> bool) -> Option<Tgi> {
        let mut tried = [0; 5];
        for (index, &[x, y]) in self.ages[..self.len].iter().enumerate() {
            let instance = crate::clip_ids::instance_for_ages(base.instance, x, y);
            if tried[..index].contains(&instance) {
                continue;
            }
            tried[index] = instance;
            let key = Tgi { instance, ..base };
            if exists(&key) {
                return Some(key);
            }
        }
        None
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

    fn named(driver: &mut SavedDriver, actor: u32, template: &str) -> Option<Tgi> {
        driver
            .resolve_clip(
                actor,
                actor,
                0,
                &ClipSource::Template(template.to_owned()),
                |_| true,
            )
            .ok()
    }

    #[test]
    fn fixed_pair_tries_the_other_actors_age_first() -> Result<()> {
        let mut driver = fixture()?;
        let other = 0x9f42_02b7;
        Arc::get_mut(&mut driver.graph)
            .unwrap()
            .parameters
            .extend([(X_AGE, CHILD), (Y_AGE, other)]);
        let mut key = Tgi {
            type_id: oh_formats::types::CLIP,
            instance: clip_instance_from_name("a2a_fixture").unwrap(),
            group: 5,
        };
        let source = ClipSource::Key(key);
        for (actor, names) in [
            (
                X,
                [
                    "c2p_fixture",
                    "c2a_fixture",
                    "c2c_fixture",
                    "a2p_fixture",
                    "a2a_fixture",
                ],
            ),
            (
                Y,
                [
                    "c2p_fixture",
                    "a2p_fixture",
                    "p2p_fixture",
                    "c2a_fixture",
                    "a2a_fixture",
                ],
            ),
        ] {
            let mut seen = Vec::new();
            let selected = driver.resolve_clip(X, actor, 0x800, &source, |clip| {
                assert_eq!(clip.group, 5);
                seen.push(clip.instance);
                seen.len() == 5
            });
            assert_eq!(
                seen,
                names.map(|name| clip_instance_from_name(name).unwrap())
            );
            assert_eq!(selected, Ok(key));
        }
        key.instance = clip_instance_from_name("a_fixture").unwrap();
        let source = ClipSource::Key(key);
        for (owner, actor, flags, name) in [
            (X, Y, 0, "p_fixture"),
            (X, Y, 0x2000, "c_fixture"),
            (Y, 42, 0, "p_fixture"),
        ] {
            let clip = driver
                .resolve_clip(owner, actor, flags, &source, |_| true)
                .unwrap();
            assert_eq!(Some(clip.instance), clip_instance_from_name(name));
        }
        Ok(())
    }

    #[test]
    fn missing_product_variant_retries_the_name_in_the_base_group() -> Result<()> {
        let mut driver = fixture()?;
        Arc::get_mut(&mut driver.graph)
            .unwrap()
            .parameters
            .extend([(X_AGE, CHILD), (PRODUCT_VERSION, 4)]);
        driver.set_actor(22, 0);
        Arc::get_mut(&mut driver.graph).unwrap().actors.insert(X);
        driver.set_actor(X, 801);
        let mut seen = Vec::new();
        let template = ClipSource::Template("a_fixture".to_owned());
        let selected = driver
            .resolve_clip(X, X, 0, &template, |key| {
                seen.push(key.group);
                key.group == 0
            })
            .unwrap();
        assert_eq!(seen, [2 << 27, 2 << 27, 0]);
        assert_eq!(
            Some(selected.instance),
            clip_instance_from_name("c_fixture")
        );
        let fixed = ClipSource::Key(Tgi {
            group: 7,
            ..selected
        });
        assert_eq!(
            driver.resolve_clip(X, X, 0, &fixed, |_| false),
            Err("clip_and_missing_animation_absent")
        );
        Ok(())
    }

    #[test]
    fn only_a_play_that_fell_back_to_the_missing_animation_is_named() -> Result<()> {
        let mut driver = fixture()?;
        let clip = |name| Tgi {
            type_id: oh_formats::types::CLIP,
            group: 0,
            instance: clip_instance_from_name(name).unwrap(),
        };
        let (child, adult) = (
            clip("c_missingAnimation_demo"),
            clip("a_missingAnimation_demo"),
        );
        let template = ClipSource::Template("{AnimationName}".to_owned());
        assert!(driver.fell_back(&template, child));
        assert!(driver.fell_back(&template, adult));
        assert!(driver.fell_back(&ClipSource::Key(clip("a_fixture")), child));
        assert!(!driver.fell_back(&template, clip("c_fixture")));
        // A node that names the diagnostic clip itself did not fall back.
        assert!(!driver.fell_back(&ClipSource::Key(adult), child));
        // Neither did a template whose text spells that name.
        let named = ClipSource::Template("{0xb}".to_owned());
        assert!(driver.fell_back(&named, adult));
        let text = MISSING_ANIMATION.encode_utf16().collect::<Vec<_>>();
        driver.set_param_text(11, Some(&text))?;
        assert!(!driver.fell_back(&named, child));
        assert!(!driver.fell_back(&named, adult));
        let graph = Tgi {
            type_id: 0x02d5_df13,
            group: 0,
            instance: 0xe9a2_077e_d456_29ff,
        };
        let place = (graph, 0xc9fb_4bdd, 0x1000_013a, X, 0xf000_0000_0000_7830);
        assert_eq!(
            missing_animation_line(place, &template, "a_sing_overlay_x", child, 2),
            "SACS_MISSING_ANIMATION graph=02D5DF13:00000000:E9A2077ED45629FF state=C9FB4BDD \
             node=1000013A actor=050C5D67 object=F000000000007830 \
             template=\"{AnimationName}\" name=\"a_sing_overlay_x\" \
             clip=6B20C4F3:00000000:CAE0E4C3BF24BFFB seen=2/4"
        );
        Ok(())
    }

    #[test]
    fn a_clip_absent_with_its_diagnostic_variants_falls_to_the_default_clip() -> Result<()> {
        let mut driver = fixture()?;
        let graph = Arc::get_mut(&mut driver.graph).unwrap();
        graph.parameters.insert(X_AGE, CHILD);
        graph.actors.insert(X);
        driver.set_actor(X, 801);
        let fixed = ClipSource::Key(Tgi {
            type_id: oh_formats::types::CLIP,
            group: 7,
            instance: clip_instance_from_name("a_fixture").unwrap(),
        });
        let mut seen = Vec::new();
        let selected = driver.resolve_clip(X, X, 0, &fixed, |key| {
            seen.push((key.group, key.instance));
            key.group == 0
        });
        let expected = [
            (7, "c_fixture"),
            (7, "a_fixture"),
            (7, "c_missingAnimation_demo"),
            (7, "a_missingAnimation_demo"),
            (0, "a_missingAnimation_demo"),
        ]
        .map(|(group, name)| (group, clip_instance_from_name(name).unwrap()));
        assert_eq!(seen, expected);
        assert_eq!(
            selected.map(|key| (key.group, key.instance)),
            Ok(expected[4])
        );
        Ok(())
    }

    #[test]
    fn a_role_without_an_object_also_falls_to_the_default_clip() -> Result<()> {
        let mut driver = fixture()?;
        Arc::get_mut(&mut driver.graph)
            .unwrap()
            .parameters
            .extend([(X_AGE, CHILD), (PRODUCT_VERSION, 4)]);
        assert_eq!(driver.bindings.get(&X).copied().unwrap_or_default(), 0);
        let group = 2 << 27;
        let fixed = ClipSource::Key(Tgi {
            type_id: oh_formats::types::CLIP,
            group,
            instance: clip_instance_from_name("a_fixture").unwrap(),
        });
        let named = ClipSource::Template("a_fixture".to_owned());
        let default = (0, "a_missingAnimation_demo");
        // A name needs the object for the base group and the diagnostic
        // variants, a ready key does not.
        for (source, expected) in [
            (
                &fixed,
                &[
                    (group, "c_fixture"),
                    (group, "a_fixture"),
                    (group, "c_missingAnimation_demo"),
                    (group, "a_missingAnimation_demo"),
                    default,
                ][..],
            ),
            (
                &named,
                &[(group, "c_fixture"), (group, "a_fixture"), default],
            ),
        ] {
            let expected = expected
                .iter()
                .map(|&(group, name)| (group, clip_instance_from_name(name).unwrap()))
                .collect::<Vec<_>>();
            let mut seen = Vec::new();
            let selected = driver.resolve_clip(X, X, 0, source, |key| {
                seen.push((key.group, key.instance));
                key.group == 0
            });
            assert_eq!(seen, expected);
            assert_eq!(
                selected.map(|key| (key.group, key.instance)).ok(),
                expected.last().copied()
            );
        }
        Ok(())
    }

    #[test]
    fn a_raccoon_retries_the_cat_variant_after_its_own() {
        let role = Role {
            age: CHILD,
            species: Role::RACCOON,
        };
        let base = Tgi {
            type_id: oh_formats::types::CLIP,
            instance: clip_instance_from_name("a_fixture").unwrap(),
            group: 0,
        };
        let mut seen = Vec::new();
        let key = Variants::single(role).lookup(base, &mut |key| {
            seen.push(key.instance);
            false
        });
        assert_eq!(key, None);
        assert_eq!(
            seen,
            ["ar_fixture", "ac_fixture"].map(|s| clip_instance_from_name(s).unwrap())
        );
    }

    #[test]
    fn numeric_and_text_writes_replace_the_same_saved_slot() -> Result<()> {
        let mut driver = fixture()?;
        assert_eq!(
            driver.expand_name("a_{0xb}_x").as_deref(),
            Ok("a_Name (0x2b4)_x")
        );
        driver.set_param_text(11, Some(&"ABC\0ignored".encode_utf16().collect::<Vec<_>>()))?;
        driver.set_param_text(11, None)?;
        assert_eq!(driver.param(11), 0x439c_2f4b);
        assert_eq!(driver.expand_name("{0xb}_x").as_deref(), Ok("ABC_x"));
        assert!(driver.set_param_text(11, Some(&[0xd800])).is_err());
        assert_eq!(driver.param(11), 0x439c_2f4b);
        // A numeric write drops the text; the slot then adds nothing.
        driver.set_param(11, 77);
        assert_eq!(driver.expand_name("{0xb}_x").as_deref(), Ok("_x"));
        assert_eq!(driver.expand_name("a_{0xb?}_x").as_deref(), Ok("a__x"));
        assert_eq!(driver.expand_name("a_{0x7777}").as_deref(), Ok("a_"));
        driver.set_param_text(11, Some(&[]))?;
        assert_eq!(driver.expand_name("{0xb}_x").as_deref(), Ok("_x"));
        assert_eq!(driver.expand_name("a_{0xb?}x").as_deref(), Ok("a_x"));
        assert_eq!(driver.expand_name("{0xb"), Err("clip_template_brace"));
        assert_eq!(driver.expand_name("{{0xb}"), Err("clip_template_brace"));
        assert_eq!(driver.expand_name("{0xb?}").as_deref(), Ok(""));
        assert_eq!(driver.expand_name(""), Err("clip_template_empty_name"));
        Ok(())
    }

    #[test]
    fn a_name_left_empty_by_its_parameter_is_looked_up_as_the_empty_name() -> Result<()> {
        // FNV-1 64 of no bytes, without the bit that marks an age variant.
        const EMPTY: u64 = 0x4bf2_9ce4_8422_2325;
        let mut driver = fixture()?;
        Arc::get_mut(&mut driver.graph)
            .unwrap()
            .parameters
            .extend([(X_AGE, CHILD), (PRODUCT_VERSION, 4)]);
        driver.set_param(11, 77);
        let template = ClipSource::Template("{0xb}".to_owned());
        let mut seen = Vec::new();
        let absent = |key: &Tgi| {
            seen.push((key.group, key.instance));
            false
        };
        assert_eq!(
            driver.resolve_clip(X, X, 0, &template, absent),
            Err("clip_and_missing_animation_absent")
        );
        let child = crate::clip_ids::instance_for_ages(EMPTY, CHILD, 0);
        let family = [(2 << 27, child), (2 << 27, EMPTY), (0, child), (0, EMPTY)];
        // Without an object only the default clip follows the product group.
        let default = clip_instance_from_name(MISSING_ANIMATION).unwrap();
        assert_eq!(seen, [family[0], family[1], (0, default)]);
        // A bound actor ends on the installed diagnostic animation.
        driver.set_actor(22, 0);
        Arc::get_mut(&mut driver.graph).unwrap().actors.insert(X);
        driver.set_actor(X, 801);
        let missing = clip_instance_from_name("c_missingAnimation_demo").unwrap();
        let mut tried = 0;
        let selected = driver.resolve_clip(X, X, 0, &template, |key| {
            tried += 1;
            key.instance == missing
        });
        assert_eq!(tried, family.len() + 1);
        assert_eq!(
            selected.map(|key| (key.group, key.instance)),
            Ok((0, missing))
        );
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
        let clip = named(&mut driver, X, "a_{0xb}_x").unwrap();
        assert_eq!(driver.num_params(), initial_count + 2);
        assert_eq!(clip.group, 3 << 27);
        assert_eq!(Some(clip.instance), clip_instance_from_name("c_fixture_x"));
        let instance = |driver: &mut SavedDriver, actor, template| {
            named(driver, actor, template).map(|clip| clip.instance)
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
        assert_eq!(named(&mut driver, X, "a_{0xb}").unwrap().group, 0);
        Ok(())
    }
}
