/// Version of the authored action snapshot and result contract.
pub const API_VERSION: u8 = 1;
/// Maximum value for an actor's energy or an object's care.
pub const STATE_MAX: u8 = 100;

/// Fixed-tick copy of the state visible to a script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub actor: u32,
    pub target: u32,
    pub energy: u8,
    pub care: u8,
}

/// Pending additive changes committed by the simulation at successful completion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Change {
    pub energy_delta: i16,
    pub care_delta: i16,
}

impl Change {
    /// Checks that the effect belongs to the bounded action API.
    pub fn is_valid(self) -> bool {
        let max = i16::from(STATE_MAX);
        (-max..=max).contains(&self.energy_delta) && (-max..=max).contains(&self.care_delta)
    }
}
