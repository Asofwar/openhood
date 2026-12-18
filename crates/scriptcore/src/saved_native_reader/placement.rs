//! World-space placement search. See docs/scriptcore/WorldPlacement.md.

use crate::route_plan::Unsupported;

#[cfg(native_stubs)]
pub(super) mod allowance;
#[cfg(native_stubs)]
mod areas;
#[cfg(native_stubs)]
mod depth;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod interop;
mod lot;
#[cfg(native_stubs)]
mod lot_mounted;
#[cfg(native_stubs)]
pub(super) mod mounted;
mod platform;
#[cfg(native_stubs)]
mod subject;
#[cfg(native_stubs)]
pub(crate) use interop::{find_at_depth, find_good_location, PlacementCall};
#[cfg(native_stubs)]
pub(crate) use platform::is_on_platform;
#[cfg(native_stubs)]
pub(super) use subject::{support_failure, PlacementSubject, PlacementTest, Refusal};
#[cfg(test)]
mod tests;

const DIRECTIONS: [[i32; 2]; 8] = [
    [1, 0],
    [1, -1],
    [0, -1],
    [-1, -1],
    [-1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

pub(super) const ROUTABLE: u32 = 0x10;
/// Lets a placement outline extend past the lot rectangle. See WorldPlacementPQI.md.
#[cfg(native_stubs)]
pub(super) const ALLOW_OFF_LOT: u32 = 0x4_0000;

/// Name an unanswered placement under `OPENHOOD_QUERY_TRACE`.
#[cfg(native_stubs)]
pub(super) fn trace(stage: &str, detail: impl FnOnce() -> String) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("PLACEMENT_FAIL stage={stage} {}", detail());
    }
}

/// Leave an unsupported placement rule diagnosable, then refuse it.
#[cfg(native_stubs)]
pub(super) fn refuse<T>(stage: &str, detail: impl FnOnce() -> String) -> Result<T, Unsupported> {
    #[cfg(test)]
    REFUSED.with(|refused| *refused.borrow_mut() = Some(stage.to_owned()));
    trace(stage, detail);
    Err(Unsupported)
}

#[cfg(all(native_stubs, test))]
thread_local! {
    /// The stage of the last refusal on this thread, for tests.
    pub(super) static REFUSED: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}
const STREETS: u32 = 0x80;
const SIDEWALKS: u32 = 0x100;
const BRIDGES: u32 = 0x400;

type Pose = ([f32; 3], f32);

/// A failed first orientation starts seven relative trials. Every success
/// changes the base for subsequent offsets, including the final one.
fn slope_facing(
    initial: u32,
    mut flat: impl FnMut(u32) -> Result<bool, Unsupported>,
) -> Result<Option<u32>, Unsupported> {
    if flat(initial)? {
        return Ok(Some(initial));
    }
    let mut accepted = None;
    for offset in 1..8 {
        let facing = (accepted.unwrap_or(initial) + offset) & 7;
        if flat(facing)? {
            accepted = Some(facing);
        }
    }
    Ok(accepted)
}

/// Filters are ordered so that an earlier rejection need not query the index.
struct Candidate {
    position: [f32; 3],
    routable: bool,
}

impl Candidate {
    /// An object permitted on pond water can float above an unroutable floor.
    /// A required route (including its bridge exception) never uses this lift.
    fn apply_pond_height(
        &mut self,
        flags: u32,
        catalog: impl FnOnce() -> Result<u32, Unsupported>,
        pond: impl FnOnce() -> Result<Option<f32>, Unsupported>,
    ) -> Result<(), Unsupported> {
        if !self.routable && flags & ROUTABLE == 0 && catalog()? & 0x8_0000 != 0 {
            if let Some(surface) = pond()? {
                self.position[1] = surface;
            }
        }
        Ok(())
    }

    fn available(
        &self,
        flags: u32,
        slope: impl FnOnce() -> Result<bool, Unsupported>,
        bridge: impl FnOnce() -> Result<bool, Unsupported>,
        road: impl FnOnce() -> bool,
        sidewalk: impl FnOnce() -> bool,
        occupied: impl FnOnce([f32; 3]) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let deck = !self.routable && flags & BRIDGES != 0 && bridge()?;
        if !self.routable && !deck && flags & ROUTABLE != 0 {
            return Ok(false);
        }
        if !slope()? {
            return Ok(false);
        }
        if (flags & STREETS == 0 && road()) || (flags & SIDEWALKS == 0 && sidewalk()) {
            return Ok(false);
        }
        Ok(deck || !occupied(self.position)?)
    }
}

/// Search progress is independent of the reader lock across managed callbacks.
struct Search {
    center: [f32; 2],
    direction: i32,
    initial: u32,
    radius: f32,
    next: u32,
    end: u32,
    ring: u32,
}

impl Search {
    fn new(
        [x, _, z]: [f32; 3],
        direction: i32,
        initial: i32,
        radius: f32,
        side: u32,
    ) -> Result<Self, Unsupported> {
        if !(-1..8).contains(&direction) || !x.is_finite() || !z.is_finite() {
            return Err(Unsupported);
        }
        Ok(Self {
            center: [x, z],
            direction,
            initial: initial.max(0) as u32,
            radius,
            next: 0,
            end: side.checked_mul(8).ok_or(Unsupported)?,
            ring: 0,
        })
    }

    fn offset(&mut self, index: u32) -> [i32; 2] {
        if index == 0 {
            return [0; 2];
        }
        if self.direction >= 0 {
            let distance = index.div_ceil(2) as i32;
            let step = if index & 1 == 0 { -distance } else { distance };
            return DIRECTIONS[self.direction as usize].map(|axis| axis * step);
        }
        if self.initial >= 8 {
            return [0; 2];
        }
        // Each ring starts immediately after the previous odd square.
        if u64::from(index) >= u64::from(2 * self.ring + 1).pow(2) {
            self.ring += 1;
        }
        let side = 2 * self.ring;
        let start = self.initial.div_ceil(2) * side - (self.initial & 1);
        let edge = (index - (side - 1).pow(2) + start) % (4 * side);
        let r = self.ring as i32;
        let along = (edge % side) as i32 + 1;
        match edge / side {
            0 => [r, r - along],
            1 => [r - along, -r],
            2 => [-r, along - r],
            _ => [along - r, r],
        }
    }

    fn find_placement<T>(
        &mut self,
        mut next_free: impl FnMut(&mut Self) -> Result<Option<T>, Unsupported>,
        mut finish: impl FnMut(T) -> Result<Option<Pose>, Unsupported>,
    ) -> Result<Option<Pose>, Unsupported> {
        while let Some(probe) = next_free(self)? {
            if let Some(point) = finish(probe)? {
                return Ok(Some(point));
            }
        }
        Ok(None)
    }
}

impl Iterator for Search {
    type Item = [f32; 2];

    fn next(&mut self) -> Option<Self::Item> {
        while self.next < self.end {
            let [i, j] = self.offset(self.next);
            self.next += 1;
            let [x, z] = self.center;
            let point = [x + i as f32, z + j as f32];
            if self.radius > 1_000_000. {
                return Some(point);
            }
            let dx = point[0] - x;
            let dz = point[1] - z;
            if dx.abs() > self.radius + 2. || dz.abs() > self.radius + 2. {
                self.next = self.end;
                break;
            }
            if dx * dx + dz * dz <= self.radius * self.radius {
                return Some(point);
            }
        }
        None
    }
}
