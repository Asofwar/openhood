//! What a script that waits inside a yielding request is waiting for.

use super::*;

/// The filters a yielding request of the managed client holds until it returns.
const REACHED: u32 = 3;
const DONE: u32 = 5;
const ONE_SHOT_STARTED: u32 = 8;
const ONE_SHOT_RETURNS: u32 = 9;

/// The place of a driver under a waiting script. Two equal places at
/// different times mean that the driver has not moved in between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// The requested state, while the client still listens for it by name.
    pub wanted: Option<u32>,
    pub actors: Vec<ActorPlace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActorPlace {
    pub actor: u32,
    pub object: u64,
    pub current: u32,
    pub pending: u32,
    /// State and flags of the request on its way.
    pub destination: Option<(u32, u32)>,
    pub control: u32,
    /// Clips the actor still waits for.
    pub clips: usize,
}

impl std::fmt::Display for ActorPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:08X}@{:016X}:current={:08X},pending={:08X},target=",
            self.actor, self.object, self.current, self.pending
        )?;
        match self.destination {
            Some((state, flags)) => write!(f, "{state:08X}/{flags:X}")?,
            None => f.write_str("none")?,
        }
        write!(f, ",control={},clips={}", self.control, self.clips)
    }
}

impl SavedDriver {
    fn listens(&self, one_shot: bool, key: [u32; 3]) -> bool {
        self.filters
            .iter()
            .any(|filter| filter.one_shot == one_shot && filter.key == key)
    }

    /// Where the driver stands while a script waits for it, or `None` when
    /// none does. A client that never handles its events by callback keeps
    /// the wildcard filters all the time and is told apart by them.
    pub(crate) fn waiting_script(&self) -> Option<Place> {
        let waits = self.listens(false, [0, DONE, GROUP_ACTOR])
            || self.listens(true, [0, ONE_SHOT_RETURNS, 0])
                && !self.listens(false, [0, DONE, 0])
                && self.listens(false, [0, REACHED, 0]);
        waits.then(|| Place {
            wanted: self
                .filters
                .iter()
                .find(|f| f.one_shot && f.key[1] == ONE_SHOT_STARTED && f.key[2] != 0)
                .map(|f| f.key[2]),
            actors: self
                .actors
                .iter()
                .filter(|(_, p)| p.current != 0 || p.pending != 0 || p.destination.is_some())
                .map(|(&actor, p)| ActorPlace {
                    actor,
                    object: self.bindings.get(&actor).copied().unwrap_or_default(),
                    current: p.current,
                    pending: p.pending,
                    destination: p.destination.map(|r| (r.state, r.flags)),
                    control: p.control,
                    clips: p.tracks.values().filter(|t| t.strong_count() != 0).count(),
                })
                .collect(),
        })
    }

    /// Whether something outside the driver may still move it.
    pub(crate) fn awaits_bridge(&self) -> bool {
        self.actors.values().any(|p| {
            p.destination
                .is_some_and(|request| request.flags & WAIT_BRIDGE != 0)
        })
    }
}
