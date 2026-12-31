//! World-space placement search. See docs/scriptcore/WorldPlacement.md.

use crate::route_plan::Unsupported;

#[cfg(native_stubs)]
pub(super) mod allowance;
#[cfg(native_stubs)]
pub(super) mod areas;
#[cfg(native_stubs)]
mod depth;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod interop;
mod lot;
#[cfg(native_stubs)]
pub(super) mod lot_mounted;
#[cfg(native_stubs)]
pub(super) mod mounted;
mod platform;
#[cfg(native_stubs)]
mod product;
#[cfg(native_stubs)]
mod subject;
#[cfg(native_stubs)]
pub(super) mod wall_fit;
// The hand takes its wall rules from these two. The place search does not yet.
#[cfg(native_stubs)]
mod wall_kinds;
#[cfg(native_stubs)]
mod wall_sides;
#[cfg(native_stubs)]
pub(crate) use areas::{idle_in_slot, SimBody, SimGap};
#[cfg(native_stubs)]
pub(crate) use interop::{find_at_depth, find_good_location, PlacementCall};
#[cfg(native_stubs)]
pub(crate) use platform::is_on_platform;
#[cfg(native_stubs)]
pub(super) use subject::{support_failure, PlacementSubject, PlacementTest, Refusal};
#[cfg(test)]
pub(crate) mod tests;

/// Package resources the queries of one mounted save read again and again.
/// They depend on their key until an edit or an import changes the world.
#[cfg(native_stubs)]
#[derive(Default)]
pub(crate) struct Resources {
    revision: std::cell::Cell<u64>,
    pub(crate) catalogs: crate::route_search::world_slots::CatalogCache,
    pub(crate) footprints: crate::footprints::Files,
}

#[cfg(native_stubs)]
impl Resources {
    pub(super) fn refresh(&self) {
        let revision = crate::save_resource_scope::revision();
        if self.revision.replace(revision) != revision {
            self.forget();
        }
    }

    pub(crate) fn forget(&self) {
        self.catalogs.borrow_mut().clear();
        self.footprints.clear();
    }
}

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
/// Options of a lot placement test. See `docs/scriptcore/WorldPlacement.md`,
/// section «Опции проверки на участке».
#[cfg(native_stubs)]
mod options {
    /// TemporaryPlacement: other objects are tested with their routing areas.
    pub(super) const TEMPORARY: u32 = 0x40;
    /// AllowInFrontOfDoors skips objects of the counter and door categories.
    pub(super) const IN_FRONT_OF_DOORS: u32 = 0x200;
    /// AllowTunnelPortalIntersection.
    pub(super) const TUNNELS: u32 = 0x2000;
    /// IgnoreDiscouragementFootprints.
    pub(super) const IGNORE_DISCOURAGED: u32 = 0x8000;
    /// AllowOnStairTopAndBottomTiles.
    pub(super) const STAIR_LANDINGS: u32 = 0x1_0000;
    /// AllowIntersectionWithPlatformWalls.
    pub(super) const PLATFORM_WALLS: u32 = 0x10_0000;
    /// AllowInSea.
    pub(super) const IN_SEA: u32 = 0x200_0000;
}

/// Name an unanswered placement under `OPENHOOD_QUERY_TRACE`.
#[cfg(native_stubs)]
pub(crate) fn trace(stage: &str, detail: impl FnOnce() -> String) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", trace_line(stage, &detail()));
    }
}

/// The rejected candidates of one lot search, counted by the rule that
/// rejected them. A search may test every tile and turn of a lot, so the
/// trace shows the first few and one line with the counts.
#[cfg(native_stubs)]
#[derive(Default)]
pub(super) struct Rejected {
    counts: std::collections::BTreeMap<&'static str, u32>,
    /// Rejections by a placement rule; only these have a line of their own.
    traced: u32,
}

#[cfg(native_stubs)]
thread_local! {
    /// The tally of the search that is testing candidates on this thread.
    static REJECTED: std::cell::RefCell<Option<Rejected>> = const { std::cell::RefCell::new(None) };
}

#[cfg(native_stubs)]
impl Rejected {
    const SHOWN: u32 = 8;

    /// Counts what `run` rejects. Managed code never runs inside.
    pub(super) fn during<T>(&mut self, run: impl FnOnce() -> T) -> T {
        REJECTED.set(Some(std::mem::take(self)));
        let result = run();
        *self = REJECTED.take().unwrap_or_default();
        result
    }

    pub(super) fn count(&mut self, stage: &'static str) {
        *self.counts.entry(stage).or_default() += 1;
    }

    pub(super) fn line(&self, about: &str) -> String {
        let counts: String = self
            .counts
            .iter()
            .map(|(stage, count)| format!(" {stage}={count}"))
            .collect();
        format!("PLACEMENT_SEARCH {about}{counts}")
    }

    /// Prints the counts of a search that rejected anything.
    pub(super) fn report(&self, about: impl FnOnce() -> String) {
        if !self.counts.is_empty() && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            eprintln!("{}", self.line(&about()));
        }
    }
}

/// Counts a rejected candidate and tells whether to print it. Outside a
/// search every rejection is printed.
#[cfg(native_stubs)]
fn shown(stage: &'static str) -> bool {
    REJECTED.with_borrow_mut(|tally| {
        tally.as_mut().map_or(true, |tally| {
            tally.count(stage);
            tally.traced += 1;
            tally.traced <= Rejected::SHOWN
        })
    })
}

/// Counts a rejection that has no line of its own.
#[cfg(native_stubs)]
fn count_rejected(stage: &'static str) {
    REJECTED.with_borrow_mut(|tally| {
        if let Some(tally) = tally {
            tally.count(stage);
        }
    });
}

/// Name the rule that rejected one position.
#[cfg(native_stubs)]
pub(super) fn trace_rejected(stage: &'static str, detail: impl FnOnce() -> String) {
    if shown(stage) {
        trace(stage, detail);
    }
}

#[cfg(native_stubs)]
fn trace_line(stage: &str, detail: &str) -> String {
    format!("PLACEMENT_FAIL stage={stage} {detail}")
}

/// Whether a refusal is final. While a question to the script waits for its
/// answer the caller asks it and tests the place again, which one search does
/// a thousand times; that is nothing to name.
#[cfg(native_stubs)]
fn refused_for_good() -> bool {
    !allowance::waiting()
}

/// Leave an unsupported placement rule diagnosable, then refuse it.
#[cfg(native_stubs)]
pub(super) fn refuse<T>(stage: &str, detail: impl FnOnce() -> String) -> Result<T, Unsupported> {
    #[cfg(test)]
    let detail = {
        let text = detail();
        REFUSED.with(|refused| *refused.borrow_mut() = Some(stage.to_owned()));
        REFUSED_DETAIL.with(|refused| refused.borrow_mut().clone_from(&text));
        || text
    };
    NAMED.set(NAMED.get() + 1);
    if refused_for_good() {
        trace(stage, detail);
    }
    Err(Unsupported)
}

/// Passes on a value that a placement rule reads, naming a refusal by `stage`.
#[cfg(native_stubs)]
fn answered<T>(
    stage: &str,
    result: Result<T, Unsupported>,
    detail: impl FnOnce() -> String,
) -> Result<T, Unsupported> {
    result.or_else(|_| refuse(stage, detail))
}

/// Where a placement search stands when a rule below it refuses. The step
/// names the refusal in the trace; the answer stays a refusal.
#[cfg(native_stubs)]
macro_rules! steps {
    ($($variant:ident => $name:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub(super) enum Step {
            $($variant,)*
        }

        impl Step {
            #[cfg(test)]
            pub(super) const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub(super) fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
        }
    };
}

#[cfg(native_stubs)]
steps! {
    IgnoredArray => "search_ignored_array",
    ValidatorLease => "search_validator_lease",
    WorldReaderLock => "search_world_reader_lock",
    WorldNoReader => "search_world_no_reader",
    WorldReaderChanged => "search_world_reader_changed",
    WorldPackage => "search_world_package",
    WorldLotQueries => "search_world_lot_queries",
    WorldStartLot => "search_world_start_lot",
    WorldExtents => "search_world_extents",
    WorldSearch => "search_world_offsets",
    WorldMap => "search_world_map",
    WorldFailure => "search_world_failure",
    WorldGround => "search_world_ground",
    WorldRoutable => "search_world_routable",
    WorldPondHeight => "search_world_pond_height",
    WorldRouting => "search_world_routing",
    WorldBounds => "search_world_bounds",
    WorldOnPond => "search_world_on_pond",
    WorldOcean => "search_world_ocean",
    WorldSlopeLimit => "search_world_slope_limit",
    WorldSlope => "search_world_slope",
    WorldDepth => "search_world_depth",
    WorldDepthFit => "search_world_depth_fit",
    WorldBridge => "search_world_bridge",
    WorldWideOccupancy => "search_world_wide_occupancy",
    WorldOccupancy => "search_world_occupancy",
    WorldCrossing => "search_world_crossing",
    WorldMaterial => "search_world_material",
    WorldValidator => "search_world_validator",
    WorldCrossedLot => "search_world_crossed_lot",
    LotStartLevel => "search_lot_start_level",
    LotFrame => "search_lot_frame",
    LotTiles => "search_lot_tiles",
    LotStartRoom => "search_lot_start_room",
    LotSubject => "search_lot_subject",
    LotBounds => "search_lot_bounds",
    LotAngle => "search_lot_angle",
    LotReaderLock => "search_lot_reader_lock",
    LotNoReader => "search_lot_no_reader",
    LotReaderChanged => "search_lot_reader_changed",
    LotMap => "search_lot_map",
    LotFailure => "search_lot_failure",
    LotMissing => "search_lot_missing",
    LotStorey => "search_lot_storey",
    LotWalls => "search_lot_walls",
    LotSight => "search_lot_sight",
    LotTileBlocked => "search_lot_tile_blocked",
    LotRoom => "search_lot_room",
    LotFloor => "search_lot_floor",
    LotCentreClear => "search_lot_centre_clear",
    LotLevelFloor => "search_lot_level_floor",
    LotRoof => "search_lot_roof",
    LotTileCentre => "search_lot_tile_centre",
    LotDepth => "search_lot_depth",
    LotOcean => "search_lot_ocean",
    LotDepthFit => "search_lot_depth_fit",
    LotContour => "search_lot_contour",
    LotFountain => "search_lot_fountain",
    LotMaterial => "search_lot_material",
    LotValidator => "search_lot_validator",
}

#[cfg(native_stubs)]
thread_local! {
    /// Refusals named on this thread so far.
    static NAMED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(native_stubs)]
impl Step {
    /// Passes the result on, tracing a refusal under this step's name.
    pub(super) fn named<T>(
        self,
        result: Result<T, Unsupported>,
        about: impl FnOnce() -> String,
    ) -> Result<T, Unsupported> {
        if result.is_err() {
            self.report(about);
        }
        result
    }

    /// Names a refusal of `run` unless a rule inside it already did, so
    /// the last line before the final one is the innermost.
    pub(super) fn covering<T>(
        self,
        run: impl FnOnce() -> Result<T, Unsupported>,
        about: impl FnOnce() -> String,
    ) -> Result<T, Unsupported> {
        let mark = Self::mark();
        self.named_since(mark, run(), about)
    }

    /// The count of refusals named so far, for [`Self::named_since`].
    pub(super) fn mark() -> u64 {
        NAMED.get()
    }

    /// Names a refusal that no rule has named since `mark`.
    pub(super) fn named_since<T>(
        self,
        mark: u64,
        result: Result<T, Unsupported>,
        about: impl FnOnce() -> String,
    ) -> Result<T, Unsupported> {
        if result.is_err() && NAMED.get() == mark {
            self.report(about);
        }
        result
    }

    /// Traces a refusal that has no result to pass on.
    pub(super) fn report(self, about: impl FnOnce() -> String) {
        NAMED.set(NAMED.get() + 1);
        #[cfg(test)]
        STEPS.with(|steps| steps.borrow_mut().push(self));
        trace(self.name(), about);
    }
}

/// The level in a trace line, or `none` before it is known.
#[cfg(native_stubs)]
pub(super) fn level_text(level: Option<i32>) -> String {
    level.map_or_else(|| "none".to_owned(), |level| level.to_string())
}

#[cfg(all(native_stubs, test))]
thread_local! {
    /// The steps that refused on this thread, for tests.
    pub(super) static STEPS: std::cell::RefCell<Vec<Step>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The stage of the last refusal on this thread, for tests.
    pub(super) static REFUSED: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// What that refusal said, for tests.
    pub(super) static REFUSED_DETAIL: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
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
