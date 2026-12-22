//! Clips name the objects of their events in their own way. The graph and
//! the parameters of its driver say which roles these names mean.

use super::SavedDriver;
use oh_dbpf::Tgi;
use oh_formats::{audio_layers::name_hash, save_native::sacs::GraphDefinitions};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// What a driver knows of such names when it starts a clip.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct EventNames {
    graph: Option<Arc<GraphDefinitions>>,
    /// Roles that had an object by then. The others are passed over.
    assigned: BTreeSet<u32>,
    /// Names and roles from the parameters, in their order.
    pairs: Vec<(u32, u32)>,
}

impl EventNames {
    /// Whether the graph has this role and it had an object by then.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub fn is_assigned(&self, role: u32) -> bool {
        self.assigned.contains(&role)
    }

    /// The roles of a clip by its names. A name that is not here is the name
    /// of a role itself. The table of the graph comes before the parameters
    /// and has the clip by its key or else by the name of its `source` file.
    // Only the mounted world plays clips.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub fn roles(&self, clip: Tgi, source: impl FnOnce() -> Option<u32>) -> BTreeMap<u32, u32> {
        let mut names = BTreeMap::new();
        if let Some(graph) = &self.graph {
            let rows = |clip| graph.clip_names.range((clip, 0)..=(clip, u32::MAX));
            let key = (clip.instance ^ (clip.instance >> 32)) as u32;
            let mut found = rows(key);
            if found.clone().next().is_none() {
                if let Some(source) = source() {
                    found = rows(source);
                }
            }
            names.extend(found.map(|(&(_, name), &role)| (name, role)));
            names.retain(|_, role| self.assigned.contains(role));
        }
        for &(name, role) in &self.pairs {
            names.entry(name).or_insert(role);
        }
        names
    }
}

impl SavedDriver {
    /// Roles count as `assigned` when they had an object, even a former one.
    pub(super) fn event_names(&self, assigned: impl Fn(u32) -> bool) -> EventNames {
        let value = |index: u32, end: &str| {
            let parameter = name_hash(&format!("NamespaceMap{index}{end}"));
            let default = self.graph.parameters.get(&parameter)?;
            let value = self.parameters.get(&parameter).filter(|&&value| value != 0);
            Some(*value.unwrap_or(default))
        };
        // The first gap in the numbers ends the pairs.
        let pairs = (0..)
            .map_while(|index| Some((value(index, "From")?, value(index, "To"))))
            .filter_map(|(name, role)| Some((name, role.filter(|&role| assigned(role))?)))
            .collect();
        let roles = self.graph.actors.iter().copied();
        EventNames {
            graph: Some(Arc::clone(&self.graph)),
            assigned: roles.filter(|&role| assigned(role)).collect(),
            pairs,
        }
    }
}
