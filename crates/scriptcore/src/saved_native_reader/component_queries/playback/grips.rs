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
        let mut names = chains.iter().flat_map(|chain| &chain.targets);
        if names.all(|target| Some(target.actor_hash) == own) {
            return None;
        }
        let Some(driver) = driver else {
            return found(Err("no state machine names its objects"));
        };
        if driver.mirrored {
            return found(Err("it is mirrored"));
        }
        if let Some(reason) = driver.other_ik {
            return found(Err(reason));
        }
        let roles = driver.roles(key, || {
            let source = clip::source_name(bytes).ok()?;
            Some(oh_formats::audio_layers::name_hash(source))
        });
        let holds = |name| {
            if Some(name) == own {
                return Holds::Owner;
            }
            let role = roles.get(&name).unwrap_or(&name);
            match driver.names.objects().get(role) {
                Some(&object) if object != 0 => Holds::Object(object),
                _ => Holds::Nobody,
            }
        };
        let targets = (0..).zip(&chains).flat_map(|(chain, links)| {
            links.targets.iter().map(move |target| Grip {
                chain,
                index: target.index,
                slot: target.slot_hash,
                holds: holds(target.actor_hash),
            })
        });
        found(Ok(targets.collect()))
    }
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
