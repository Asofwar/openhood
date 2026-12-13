//! Materialize per-play actor and slot names while the driver's bindings are current.

use super::SavedDriver;
use oh_formats::{
    clip::IkChain,
    save_native::sacs::{PlayBindings, SlotAssignment},
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    assignments: Vec<SlotAssignment>,
    actors: Vec<(u32, u64)>,
    suffixes: Vec<(u64, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub chain: usize,
    pub index: u32,
    pub object: u64,
    pub slot: u32,
    suffixes: Vec<String>,
}

fn hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |acc: u32, byte| {
        acc.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

impl Plan {
    pub(super) fn new(driver: &SavedDriver, bindings: &PlayBindings) -> Self {
        Self {
            assignments: bindings.assignments.clone(),
            actors: driver
                .bindings
                .iter()
                .filter(|(_, id)| **id != 0)
                .map(|(&actor, &id)| (actor, id))
                .collect(),
            suffixes: bindings
                .suffixes
                .iter()
                .filter_map(|(name, parameter)| {
                    let id = *driver.bindings.get(name)?;
                    let text = driver.text_parameters.get(parameter)?;
                    (id != 0 && !text.is_empty()).then(|| (id, text.clone()))
                })
                .collect(),
        }
    }

    pub(crate) fn resolve(&self, chains: &[IkChain<'_>]) -> Vec<Target> {
        let mut targets = Vec::new();
        for (chain, row) in chains.iter().enumerate() {
            for (ordinal, item) in row.targets.iter().enumerate() {
                let (actor, slot) = self
                    .assignments
                    .iter()
                    .find(|a| usize::from(a.chain) == chain && a.target as usize == ordinal)
                    .map_or((item.actor_hash, item.slot_hash), |a| (a.actor, a.slot));
                let Some(&(_, object)) = self.actors.iter().find(|(name, _)| *name == actor) else {
                    continue;
                };
                targets.push(Target {
                    object,
                    chain,
                    index: item.index,
                    slot,
                    suffixes: self
                        .suffixes
                        .iter()
                        .filter(|(id, _)| *id == object)
                        .map(|(_, s)| s.clone())
                        .collect(),
                });
            }
        }
        targets
    }
}

impl Target {
    /// The rig must actually contain the suffixed joint. A parameter that
    /// matches only the ending of a different joint leaves this slot alone.
    pub(crate) fn resolve_slot<'a>(&self, names: impl Iterator<Item = &'a str> + Clone) -> u32 {
        let mut slot = self.slot;
        for suffix in &self.suffixes {
            let tail = suffix.as_bytes();
            for name in names.clone() {
                let bytes = name.as_bytes();
                if bytes.len() <= tail.len() {
                    continue;
                }
                let (head, end) = bytes.split_at(bytes.len() - tail.len());
                if end.eq_ignore_ascii_case(tail) && hash(head) == slot {
                    slot = hash(bytes);
                }
            }
        }
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::clip::IkTarget;

    #[test]
    fn chain_and_ordinal_select_assignment_control_index_survives() {
        let mut driver = super::super::tests::fixture().unwrap();
        driver.set_actor(23, 802);
        driver.text_parameters.insert(11, "_up".into());
        let data = PlayBindings {
            assignments: vec![SlotAssignment {
                chain: 1,
                reserved: 0,
                target: 0,
                actor: 23,
                slot: hash(b"grip"),
            }],
            suffixes: vec![(23, 11)],
        };
        let input = Plan::new(&driver, &data);
        driver.set_actor(23, 0);
        driver.text_parameters.clear();
        let target = || IkTarget {
            index: 7,
            actor: "",
            slot: "",
            actor_hash: 22,
            slot_hash: hash(b"other"),
        };
        let result = input.resolve(&[
            IkChain {
                targets: vec![target()],
            },
            IkChain {
                targets: vec![target(), target()],
            },
        ]);
        assert_eq!(
            result
                .iter()
                .map(|x| (x.chain, x.object, x.index))
                .collect::<Vec<_>>(),
            [(0, 801, 7), (1, 802, 7), (1, 801, 7)]
        );
        let names = ["other_up", "handle_Up", "gRiP_Up"];
        assert_eq!(result[1].resolve_slot(names.into_iter()), hash(b"grip_up"));
        assert_eq!(
            result[1].resolve_slot(["handle_Up"].into_iter()),
            hash(b"grip")
        );
        assert_eq!(result[0].resolve_slot(names.into_iter()), hash(b"other"));
    }
}
