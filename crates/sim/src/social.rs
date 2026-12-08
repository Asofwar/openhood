use crate::interactions::Ticket;

/// An authored action between two household members.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SocialAction {
    Greet,
    Disagree,
}

impl SocialAction {
    pub(crate) fn delta(self) -> i16 {
        match self {
            Self::Greet => 8,
            Self::Disagree => -5,
        }
    }

    pub(crate) fn ticks(self) -> u64 {
        match self {
            Self::Greet => 60,
            Self::Disagree => 90,
        }
    }
}

/// Terminal outcome of a requested social action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocialOutcome {
    Completed,
    Cancelled,
    Unavailable,
    Busy,
    Unreachable,
}

/// One relationship result recorded at the simulation tick that resolved the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocialEvent {
    pub tick: u64,
    pub ticket: Ticket,
    pub actor: u32,
    pub peer: u32,
    pub action: SocialAction,
    pub outcome: SocialOutcome,
    pub value: i16,
}

/// Order-independent key for the symmetric relationship of two distinct actors.
pub(crate) fn pair(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}
