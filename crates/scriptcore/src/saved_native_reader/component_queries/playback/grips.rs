//! What the IK chains of a clip hold on to, as far as its driver says.
use std::sync::Arc;

use oh_dbpf::Tgi;
use oh_formats::clip;

use super::AnimationTracks;
use crate::saved_sacs::ActiveClip;

/// One target of a chain of the clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::saved_native_reader) struct Grip {
    pub chain: u32,
    pub index: u32,
    pub slot: u32,
    pub holds: Holds,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::saved_native_reader) enum Holds {
    /// The object that plays the clip.
    Owner,
    Object(u64),
    /// A name without an object when the clip started.
    Nobody,
}

/// Only clips that reach for another object have these.
#[derive(Debug, PartialEq)]
pub(in crate::saved_native_reader) struct Grips {
    pub clip: Tgi,
    /// The targets, or why the clip plays without them.
    pub targets: Result<Vec<Grip>, &'static str>,
}

impl Grips {
    pub(super) fn read(key: Tgi, bytes: &[u8], driver: Option<&ActiveClip>) -> Option<Arc<Self>> {
        let found = |targets| Some(Arc::new(Self { clip: key, targets }));
        let Ok(chains) = clip::parse_ik_chains(bytes) else {
            return found(Err("its IK table cannot be read"));
        };
        let own = clip::actor_hash(bytes).ok().flatten();
        let changed = driver.map_or(&[][..], |driver| &driver.ik_slots);
        let mut targets: Vec<_> = (0..)
            .zip(&chains)
            .flat_map(|(chain, links)| links.targets.iter().map(move |target| (chain, target)))
            .map(|(chain, target)| {
                let at = |row: &&[u32; 4]| row[..2] == [chain, target.index];
                match changed.iter().find(at) {
                    Some(&[.., role, slot]) => (chain, target.index, role, slot),
                    None => (chain, target.index, target.actor_hash, target.slot_hash),
                }
            })
            .collect();
        if targets.iter().all(|&(_, _, actor, _)| Some(actor) == own) {
            return None;
        }
        let Some(driver) = driver else {
            return found(Err("no state machine names its objects"));
        };
        if driver.mirrored {
            return found(Err("it is mirrored"));
        }
        if let Some(reason) = driver.unknown_ik {
            return found(Err(reason));
        }
        let roles = driver.roles(key, || {
            let source = clip::source_name(bytes).ok()?;
            Some(oh_formats::audio_layers::name_hash(source))
        });
        let role_of = |name| roles.get(&name).copied().unwrap_or(name);
        for (_, _, actor, slot) in &mut targets {
            let endings = &driver.ik_endings;
            if let Some((_, end)) = endings.iter().find(|(role, _)| *role == role_of(*actor)) {
                *slot = name_hash_after(*slot, end);
            }
        }
        let holds = |name| {
            if Some(name) == own {
                return Holds::Owner;
            }
            match driver.names.objects().get(&role_of(name)) {
                Some(&object) if object != 0 => Holds::Object(object),
                _ => Holds::Nobody,
            }
        };
        let grips = targets.into_iter().map(|(chain, index, actor, slot)| Grip {
            chain,
            index,
            slot,
            holds: holds(actor),
        });
        found(Ok(grips.collect()))
    }
}

/// The hash of a name that goes on with `end`, from the hash of its start.
fn name_hash_after(start: u32, end: &str) -> u32 {
    end.bytes().fold(start, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

impl AnimationTracks {
    /// The grips of the clips that play or hold their last pose, by priority.
    pub(in crate::saved_native_reader) fn grips(&self) -> impl Iterator<Item = (u32, &Grips)> {
        self.playback
            .tracks
            .iter()
            .filter_map(|(&priority, track)| {
                if track.route.is_some() || track.random.is_some() {
                    return None;
                }
                let ended = || track.ended.as_ref().map(|ended| ended.actor());
                let actor = track.current.as_ref().or_else(ended)?;
                Some((priority, actor.grips.as_deref()?))
            })
    }
}
