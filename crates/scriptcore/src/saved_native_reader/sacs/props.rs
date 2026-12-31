//! Native scene side of JAZZ prop creation and retirement.

use super::super::{
    component_queries::RUNS_IN_REALTIME, destroy_dynamic_in, destroy_saved_in,
    register_created_object, scene_entry, stage_catalog_object_in, swarm, Reader,
};
use super::Origin;
use crate::{
    object_factory,
    saved_sacs::{PropOutcome, Scene},
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use oh_world::native_objects::effect::EffectCommand;

const PROP_RESOURCE: u32 = 0x139f_7591;
/// A composite definition the original also builds props from.
const COMPOSITE_RESOURCE: u32 = 0x02d6_e559;

fn object_key(mut key: Tgi, name: Option<&str>) -> Option<Tgi> {
    if let Some(name) = name {
        key = Tgi {
            instance: crate::game_locale::string_key(&name.encode_utf16().collect::<Vec<_>>()),
            type_id: types::OBJK,
            group: 0,
        };
    } else if key.type_id == PROP_RESOURCE {
        key.type_id = types::OBJK;
    }
    (key.type_id == types::OBJK).then_some(key)
}

impl Reader {
    /// Whether the object is known to have no Animation component. It stays
    /// open for a saved object whose catalog could not be asked.
    pub(in crate::saved_native_reader) fn lacks_animation(&self, guid: u64) -> bool {
        self.components
            .get(&guid)
            .is_some_and(|components| components.lacks_animation())
    }
}

/// What `SetActor` does with a non-empty object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::saved_native_reader) enum ActorBind {
    /// The role takes the object.
    Write,
    /// The role is left as it was: nothing is written and nothing destroyed.
    Skip,
    /// Whether the object has an Animation component is not known here.
    Unknown,
}

/// `SetActor` leaves the role alone for an object that has an Animation
/// component without a rig, unless it is a Sim. See the role ownership
/// section of `docs/scriptcore/SACS.md`.
pub(in crate::saved_native_reader) fn actor_bind(
    components: Option<&super::super::component_queries::SavedComponents>,
    has_rig: bool,
) -> ActorBind {
    match components {
        Some(found) if found.is_sim() => ActorBind::Write,
        Some(found) if found.has_animation_component() => {
            if has_rig {
                ActorBind::Write
            } else {
                ActorBind::Skip
            }
        }
        Some(found) if found.lacks_animation() => ActorBind::Write,
        _ => ActorBind::Unknown,
    }
}

/// Whether a lookup of the rig key opens a RIG resource.
fn rig_exists(rig: Tgi) -> bool {
    rig.type_id == types::RIG
        && (crate::manager_key::present(rig, crate::save_resource_scope::contains)
            || crate::resources::player_vfs().is_ok_and(|vfs| vfs.find(&rig).is_some()))
}

impl Reader {
    /// A rig counts only while its resource can be opened. A failed
    /// `SetRig` has already taken the key away, and a clone has the key of
    /// its source or none.
    pub(in crate::saved_native_reader) fn actor_bind(&self, guid: u64) -> ActorBind {
        let has_rig = self
            .animation_rigs
            .get(&guid)
            .is_some_and(|&(rig, _)| rig_exists(rig));
        actor_bind(self.components.get(&guid), has_rig)
    }
}

/// The scene a driver sees while it advances for `origin`.
pub(in crate::saved_native_reader) struct DriverScene<'a> {
    pub reader: &'a mut Reader,
    pub origin: &'a Origin,
}

impl Scene for DriverScene<'_> {
    fn live(&self, guid: u64) -> bool {
        self.reader.world.handle_for_guid(guid).is_some()
    }

    fn lacks_animation(&self, guid: u64) -> bool {
        self.reader.lacks_animation(guid)
    }

    fn rest(&self, guid: u64, priority: u32) -> f32 {
        let components = self.reader.components.get(&guid);
        let tracks = components.and_then(|components| components.tracks());
        tracks.map_or(0., |tracks| tracks.rest(priority))
    }

    fn has_sacs(&self, guid: u64) -> bool {
        let world = &self.reader.world;
        world
            .handle_for_guid(guid)
            .and_then(|handle| world.get(handle))
            .is_some_and(|object| object.sacs)
    }

    fn has_clip(&self, key: Tgi) -> bool {
        object_factory::clip_exists(key).unwrap_or(true)
    }

    fn random(&mut self) -> f64 {
        self.reader.sacs_random.unit()
    }

    /// The driver names the refused `Prop` node; this line adds the cause.
    fn create_prop(&mut self, owner: u64, key: Tgi, name: Option<&str>) -> PropOutcome {
        let origin = self.origin.step("create_prop");
        let created = (|| {
            let Some(key) = object_key(key, name) else {
                // The node builds a prop from three resource types and
                // creates nothing for any other. Two of the three are not
                // implemented here.
                ensure!(
                    !matches!(key.type_id, COMPOSITE_RESOURCE | types::OBJD),
                    "unsupported prop resource type"
                );
                return Ok(absent(self.reader, &origin, key));
            };
            let Some((found, data)) = object_factory::find_saved_or_catalog(key)? else {
                return Ok(absent(self.reader, &origin, key));
            };
            create(self.reader, owner, found, &data, &origin).map(PropOutcome::Created)
        })();
        created.unwrap_or_else(|error: anyhow::Error| {
            eprintln!("Cannot create JAZZ prop {key}: {error:#}");
            PropOutcome::Refused
        })
    }

    fn retire_prop(&mut self, guid: u64) {
        retire_prop(self.reader, guid, &self.origin.step("retire_prop"));
    }
}

/// Not a refusal, but a prop that never appears must leave a line in an
/// ordinary run: once for each key.
fn absent(reader: &mut Reader, origin: &Origin, key: Tgi) -> PropOutcome {
    if reader.absent_props.insert(key) {
        eprintln!("{}", super::absent_prop_line(origin, key));
    }
    PropOutcome::Absent
}

fn retire_prop(reader: &mut Reader, guid: u64, origin: &Origin) {
    reader.prop_origins.remove(&guid);
    if reader.world.effect(guid).is_some() {
        swarm::transition_in(reader, guid, EffectCommand::Stop { transition: 0 });
    }
    if reader.dynamic.contains_key(&guid) {
        // The destroyer already printed and counted its own cause.
        if destroy_dynamic_in(reader, guid).is_none() {
            super::refuse(
                reader,
                super::REQUEST,
                origin,
                format_args!("object={guid:016X} check=destroy_created_object"),
            );
        }
    } else if let Err(error) = destroy_saved_in(reader, guid) {
        eprintln!("Cannot retire JAZZ prop {guid:016x}: {error:#}");
        super::refuse(
            reader,
            super::REQUEST,
            origin,
            format_args!("object={guid:016X} check=destroy_saved_object"),
        );
    }
}

pub(in crate::saved_native_reader) fn retire(
    reader: &mut Reader,
    objects: impl IntoIterator<Item = u64>,
    origin: &Origin,
) {
    for object in objects {
        retire_prop(reader, object, origin);
    }
}

fn create(reader: &mut Reader, owner: u64, key: Tgi, data: &[u8], origin: &Origin) -> Result<u64> {
    ensure!(
        reader.global_object_group != 0,
        "missing global object manager"
    );
    ensure!(
        !objd::objk_has_component(data, 0x2270_6EFA)?,
        "Sim prop requires an outfit"
    );
    let realtime = reader
        .components
        .get(&owner)
        .and_then(|components| components.animation_flags())
        .is_some_and(|flags| flags & RUNS_IN_REALTIME != 0);
    let (model, receivers, animation) = object_factory::catalog_parts(data, realtime, false, None)?;
    let visual = model.visual;
    let object = stage_catalog_object_in(reader, key, model, animation)?;
    // Prop creation supplies an empty script class even when the OBJK
    // names a script. It never enters the managed simulator's pending list.
    let guid = object.guid;
    reader.disabled_scripts.insert(guid);
    let registered = (|| {
        scene_entry::configure_in(reader, object, receivers)?;
        if let Some(materials) = visual.and_then(|key| object_factory::catalog_materials(key).ok())
        {
            reader.world.bind_catalog_materials(guid, materials);
        }
        register_created_object(
            reader,
            object.handle,
            guid,
            reader.global_object_group,
            None,
        )
        .context("registering the prop with the global manager")?;
        reader
            .dynamic
            .get_mut(&guid)
            .context("missing prop reservation")?
            .published = true;
        // A fresh object has no pending sounds from a prior scene exit.
        let pending = scene_entry::enter(reader, guid, super::REQUEST);
        debug_assert!(pending.is_empty());
        // An entry no receiver took is counted at the frame boundary.
        if reader.scene_entries.contains_key(&(guid, super::REQUEST)) {
            reader.prop_origins.insert(guid, *origin);
        }
        Ok(guid)
    })();
    if registered.is_err() {
        retire_prop(reader, guid, origin);
    }
    registered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_animated_object_without_a_rig_is_refused_a_role() {
        use crate::saved_native_reader::component_queries::SavedComponents;
        let outfit = Tgi {
            type_id: 1,
            group: 2,
            instance: 3,
        };
        let animated = SavedComponents::from_catalog(true);
        let sim = SavedComponents::catalog_sim(outfit, true);
        for (components, has_rig, expected) in [
            (Some(&animated), false, ActorBind::Skip),
            (Some(&animated), true, ActorBind::Write),
            (Some(&sim), false, ActorBind::Write),
            (
                Some(&SavedComponents::from_catalog(false)),
                false,
                ActorBind::Write,
            ),
            // The component list of this object is not known.
            (
                Some(&SavedComponents::created_object(false)),
                false,
                ActorBind::Unknown,
            ),
            (None, false, ActorBind::Unknown),
        ] {
            assert_eq!(actor_bind(components, has_rig), expected);
        }
    }
    use oh_formats::save_native::sacs::{self, Action};
    use std::collections::BTreeMap;

    /// Every fixed `Prop` key of the install's JAZZ graphs, looked up the
    /// way a running node does. Prints counters and keys only.
    #[test]
    #[ignore = "uses the installed game through the player mount"]
    fn installed_prop_definitions_are_looked_up_through_the_player_mount() -> Result<()> {
        let vfs = crate::resources::player_vfs()?;
        let mut props: BTreeMap<Tgi, (usize, bool)> = BTreeMap::new();
        let mut graphs = 0;
        for entry in vfs.iter_type(sacs::GRAPH_TYPE) {
            let graph = sacs::parse_graph_definitions(&vfs.read(&entry)?)?;
            graphs += 1;
            for node in graph.transitions.values().flat_map(|s| s.nodes.values()) {
                if let Action::Prop {
                    parameter,
                    resource,
                    ..
                } = node
                {
                    let seen = props.entry(*resource).or_default();
                    seen.0 += 1;
                    seen.1 |= parameter.is_some();
                }
            }
        }
        let (mut nodes, mut paired, mut absent_nodes, mut absent_keys) = (0, 0, 0, 0);
        let mut keys = 0;
        for (&resource, &(count, named)) in &props {
            let Some(key) = object_key(resource, None) else {
                eprintln!("R36P other {resource} nodes={count}");
                continue;
            };
            keys += 1;
            nodes += count;
            match object_factory::find_saved_or_catalog(key)? {
                Some((found, _)) if found == key => {}
                Some((found, _)) => {
                    paired += 1;
                    eprintln!("R36P paired {key} found={found} nodes={count}");
                }
                None => {
                    absent_keys += 1;
                    absent_nodes += count;
                    eprintln!("R36P absent {key} nodes={count} named={named}");
                }
            }
        }
        eprintln!(
            "R36P resources={} graphs={graphs} nodes={nodes} keys={keys} paired_keys={paired} \
             absent_nodes={absent_nodes} absent_keys={absent_keys}",
            vfs.len()
        );
        ensure!(nodes != 0, "the install has no Prop nodes");
        Ok(())
    }
    /// How much of the install a lookup reaches only through the paired key:
    /// the fixed clip keys of `Play` nodes, and for every type the resources
    /// kept in a bit-27 group that some base request reaches only through
    /// the pair. Prints counters and keys only.
    #[test]
    #[ignore = "uses the installed game through the player mount"]
    fn installed_keys_found_only_through_the_paired_key_are_counted() -> Result<()> {
        use crate::manager_key::paired_key;
        use oh_formats::save_native::sacs::ClipSource;
        use std::collections::BTreeSet;

        let vfs = crate::resources::player_vfs()?;
        let mut clips: BTreeMap<Tgi, usize> = BTreeMap::new();
        for entry in vfs.iter_type(sacs::GRAPH_TYPE) {
            let graph = sacs::parse_graph_definitions(&vfs.read(&entry)?)?;
            for node in graph.transitions.values().flat_map(|s| s.nodes.values()) {
                if let Action::Animate {
                    clip: Some(ClipSource::Key(key)),
                    ..
                } = node
                {
                    *clips.entry(*key).or_default() += 1;
                }
            }
        }
        let (mut exact, mut paired, mut absent) = ([0; 2], [0; 2], [0; 2]);
        for (&key, &nodes) in &clips {
            let count = match vfs.find(&key).map(|found| found.tgi()) {
                Some(under) if under == key => &mut exact,
                Some(under) => {
                    eprintln!("R37P clip paired {key} found={under} nodes={nodes}");
                    &mut paired
                }
                None => &mut absent,
            };
            count[0] += 1;
            count[1] += nodes;
        }
        eprintln!(
            "R37P play keys={} exact={exact:?} paired={paired:?} absent_base={absent:?} \
             (keys, nodes)",
            clips.len()
        );
        // Every stored key in a bit-27 group, by type: how many of them have
        // a base request no package answers exactly, so that only the paired
        // lookup reaches them. A model type pairs the instance as well.
        let bit = u64::from(0x0800_0000_u32);
        let keys: BTreeSet<Tgi> = vfs.iter().map(|entry| entry.tgi()).collect();
        let mut types_seen: BTreeMap<u32, [usize; 3]> = BTreeMap::new();
        for stored in &keys {
            let count = types_seen.entry(stored.type_id).or_default();
            count[0] += 1;
            if stored.group & 0xf800_0000 != 0x0800_0000 {
                continue;
            }
            count[1] += 1;
            let request = |instance| Tgi {
                group: stored.group ^ 0x0800_0000,
                instance,
                ..*stored
            };
            let requests = [stored.instance, stored.instance ^ bit].map(request);
            if requests
                .iter()
                .any(|asked| paired_key(*asked) == Some(*stored) && !keys.contains(asked))
            {
                count[2] += 1;
            }
        }
        for (type_id, [all, pair_group, only_paired]) in &types_seen {
            if *only_paired != 0 {
                eprintln!(
                    "R37P type {type_id:08X} keys={all} pair_group={pair_group} \
                     only_through_pair={only_paired}"
                );
            }
        }
        // The fixed keys OpenHood checks for existence and then reads.
        let asked = [
            ("thumbnail sizes", 0x1f88_6ead, 0, 0x03f6_2529_d665_a8df),
            (
                "deck floor",
                oh_formats::catalog_wall::FINISH_TYPE,
                0,
                crate::clip_ids::name_hash(b"Floor_wood_Planks"),
            ),
        ];
        for (name, type_id, group, instance) in asked {
            let key = Tgi {
                type_id,
                group,
                instance,
            };
            eprintln!(
                "R37P fixed {name} {key} exact={} found={}",
                vfs.get(&key).is_some(),
                vfs.find(&key).is_some()
            );
        }
        ensure!(!clips.is_empty(), "the install has no fixed Play keys");
        Ok(())
    }
}
