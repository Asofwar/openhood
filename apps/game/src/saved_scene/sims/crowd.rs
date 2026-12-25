//! Keeps the composed colors of all Sims within the memory of the card. Under
//! pressure the farthest Sims lose detail first.
//!
//! The original chooses the texture size of a Sim by distance. Its best quality
//! uses the full size up to 50 m, 512 up to 100 m and 128 beyond.
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

use oh_render::{character_material::ComposedMaterial, preview::CameraView};

use super::{
    dresser::{is_full, Dresser, Work, WORKERS},
    materials::{Appearance, Colors, Outfit},
    portrait::Packed,
    *,
};

/// Longest edges of the maps. The first level keeps them as composed.
const EDGES: [u32; 4] = [u32::MAX, 512, 256, 128];
pub(super) const LEVELS: usize = EDGES.len();
/// The original draws Sims this close with its first model.
const CLOSE: f32 = 25.;
/// Room for the sources and results of one Sim in the making.
const HEADROOM: usize = 64 << 20;
/// The farthest reach of a Sim or a horse from its middle, in meters.
const REACH: f32 = 2.;
/// Pauses before a failed Sim is tried again.
const FULL_PAUSE: Duration = Duration::from_secs(1);
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(300);

/// What the choice of a level depends on.
#[derive(Clone, Copy, Debug)]
pub(super) struct Need {
    /// Bytes in each level.
    pub bytes: [usize; LEVELS],
    pub distance: f32,
    /// In view and not transparent.
    pub seen: bool,
    pub selected: bool,
}

impl Need {
    /// The level the original would use.
    fn natural(&self) -> usize {
        match self.distance {
            _ if self.selected => 0,
            _ if !self.seen => 3,
            near if near < 50. => 0,
            far if far < 100. => 1,
            _ => 3,
        }
    }
}

/// Chooses a level for each Sim so that all fit into `room`. Nothing is
/// reduced without need. First come those out of sight, then the farthest.
/// Close Sims follow when all others are at the last level, the selected one
/// after them.
pub(super) fn plan(needs: &[Need], room: usize) -> Vec<usize> {
    let mut levels = vec![0; needs.len()];
    let mut total: usize = needs.iter().map(|need| need.bytes[0]).sum();
    let mut order: Vec<usize> = (0..needs.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&needs[a], &needs[b]);
        a.seen.cmp(&b.seen).then(b.distance.total_cmp(&a.distance))
    });
    let anyone = |_: &Need| true;
    let far = |need: &Need| !need.selected && !(need.seen && need.distance < CLOSE);
    let others = |need: &Need| !need.selected;
    let groups: [&dyn Fn(&Need) -> bool; 3] = [&far, &others, &anyone];
    let passes = std::iter::once((None, groups[2])).chain(
        groups
            .into_iter()
            .flat_map(|group| (1..LEVELS).map(move |level| (Some(level), group))),
    );
    for (level, group) in passes {
        for &index in &order {
            if total <= room {
                return levels;
            }
            let need = &needs[index];
            let level = level.unwrap_or_else(|| need.natural());
            let (old, new) = (need.bytes[levels[index]], need.bytes[level]);
            if group(need) && level > levels[index] && new < old {
                total = total - old + new;
                levels[index] = level;
            }
        }
    }
    levels
}

fn halved([mut width, mut height]: [u32; 2], level: usize) -> [u32; 2] {
    while width.max(height) > EDGES[level] {
        (width, height) = ((width / 2).max(1), (height / 2).max(1));
    }
    [width, height]
}

/// The colors a resident Sim wears.
struct Look {
    appearance: Arc<Appearance>,
    colors: Colors,
    level: usize,
    /// Bytes in each level. Maps that belong to someone else count nothing.
    bytes: [usize; LEVELS],
    place: Vec3,
    shown: bool,
    distance: f32,
    seen: bool,
}

impl Look {
    fn new(appearance: Arc<Appearance>, colors: Colors, shared: bool) -> Self {
        let bytes = std::array::from_fn(|level| {
            if shared {
                return 0;
            }
            let bytes = |map: &Arc<ComposedMaterial>| {
                let size = [map.texture().width(), map.texture().height()];
                let [width, height] = halved(size, level).map(|edge| edge as usize);
                width * height * 4
            };
            colors.maps.iter().map(bytes).sum()
        });
        Self {
            appearance,
            colors,
            level: 0,
            bytes,
            place: Vec3::ZERO,
            shown: true,
            // Until a frame shows where it is, a Sim counts as close.
            distance: 0.,
            seen: true,
        }
    }
}

struct Failure {
    guid: u64,
    tries: u32,
    again: Instant,
}

/// The colors of the Sims of one lot, and those in the making.
#[derive(Default)]
pub(super) struct Crowd {
    dresser: Dresser,
    looks: BTreeMap<u32, Look>,
    failures: BTreeMap<u32, Failure>,
    /// Handles whose failure was reported.
    reported: BTreeSet<u32>,
    /// Handles whose pose or place was reported as unusable.
    misplaced: BTreeSet<u32>,
    /// Whether some Sim waits for the look it should have.
    pub waiting: bool,
    /// All Sims are at the last level and still take too much.
    crammed: bool,
}

/// Which models a frame asks for: one, so that copying it stays short, and
/// only when a worker is free.
pub(super) struct Asking<'a> {
    crowd: &'a Crowd,
    left: Cell<usize>,
    pub asked: RefCell<BTreeSet<u32>>,
}

impl Asking<'_> {
    /// Whether the model of this Sim is not needed now.
    pub fn declines(&self, handle: u32, guid: u64) -> bool {
        if self.crowd.dresser.works_on(handle, guid)
            || self.crowd.pauses(handle, guid)
            || self.left.get() == 0
        {
            return true;
        }
        self.left.set(self.left.get() - 1);
        self.asked.borrow_mut().insert(handle);
        false
    }
}

impl Crowd {
    pub fn asking(&self, colors: Option<&Compositor>) -> Asking<'_> {
        let room = colors.map_or(true, |colors| self.has_room(colors));
        Asking {
            crowd: self,
            left: Cell::new(usize::from(room)),
            asked: RefCell::default(),
        }
    }

    /// Whether another Sim can be composed next to those in the making.
    /// Without room it waits until the others are reduced.
    fn has_room(&self, colors: &Compositor) -> bool {
        let busy = WORKERS - self.dresser.free();
        let budget = colors.budget_bytes();
        let need = HEADROOM.min(budget / 4) * (busy + 1);
        busy < WORKERS && (colors.resident_bytes() + need <= budget || (busy == 0 && self.crammed))
    }

    /// Whether this Sim failed a short time ago.
    fn pauses(&self, handle: u32, guid: u64) -> bool {
        self.failures
            .get(&handle)
            .is_some_and(|f| f.guid == guid && Instant::now() < f.again)
    }

    pub fn failed(&self, handle: u32) -> bool {
        self.failures.contains_key(&handle)
    }

    pub fn works_on(&self, handle: u32, guid: u64) -> bool {
        self.dresser.works_on(handle, guid)
    }

    /// Names the Sim once and leaves it until later.
    pub fn fail(&mut self, (handle, guid): (u32, u64), error: &anyhow::Error) {
        let old = self.failures.remove(&handle).filter(|f| f.guid == guid);
        let tries = old.map_or(0, |failure| failure.tries);
        if self.reported.insert(handle) {
            eprintln!("Sim {guid:016X} cannot be dressed, trying again later: {error:#}");
        }
        let full = is_full(error);
        let pause = if full {
            FULL_PAUSE
        } else {
            (FIRST_PAUSE * 2u32.pow(tries.min(6))).min(LONGEST_PAUSE)
        };
        self.failures.insert(
            handle,
            Failure {
                guid,
                tries: tries + u32::from(!full),
                again: Instant::now() + pause,
            },
        );
    }

    /// Reports once that a Sim cannot be posed or placed.
    pub fn misplace(&mut self, handle: u32, guid: u64, error: &anyhow::Error) {
        if self.misplaced.insert(handle) {
            eprintln!("Sim {guid:016X} keeps its last pose: {error:#}");
        }
    }

    pub fn start(
        &mut self,
        id: (u32, u64),
        packed: Packed,
        lot: &OpenLot,
        gpu: Gpu<'_>,
        colors: &Arc<Compositor>,
    ) {
        let ready = packed.outfit().and_then(|(key, bytes, materials)| {
            let outfit = (key, bytes, materials.as_slice());
            let cached = tcc::lookup(outfit, [u32::MAX; 2]).map(|colors| (colors, true));
            cached.or_else(|| Some((self.worn(outfit)?, false)))
        });
        let work = Work::New(Box::new(packed), ready);
        self.run(id, work, lot, gpu, colors);
    }

    fn run(
        &mut self,
        id: (u32, u64),
        work: Work,
        lot: &OpenLot,
        gpu: Gpu<'_>,
        colors: &Arc<Compositor>,
    ) {
        let vfs = lot.character_assets().shared_vfs();
        if let Err(error) = self.dresser.start(id, work, vfs, gpu, colors) {
            self.fail(id, &error);
        }
    }

    /// Full colors that a resident Sim wears already.
    pub fn worn(&self, outfit: Outfit<'_>) -> Option<Colors> {
        self.looks
            .iter()
            .filter(|(handle, look)| look.level == 0 && !self.failures.contains_key(handle))
            .find(|(_, look)| look.appearance.outfit() == outfit)
            .map(|(_, look)| look.colors.clone())
    }

    /// Takes the next finished Sim that is still wanted.
    pub fn take(
        &mut self,
        wanted: impl Fn(u32, u64) -> bool,
    ) -> Option<((u32, u64), Result<super::dresser::Dressed>)> {
        while let Some((id, result)) = self.dresser.take() {
            if wanted(id.0, id.1) {
                return Some((id, result));
            }
        }
        None
    }

    /// Records what a Sim wears now.
    pub fn wear(
        &mut self,
        (handle, guid): (u32, u64),
        appearance: Arc<Appearance>,
        colors: Colors,
        shared: bool,
        flaw: Option<&anyhow::Error>,
    ) {
        let mut look = Look::new(appearance, colors, shared);
        if let Some(old) = self.looks.get(&handle) {
            (look.place, look.shown) = (old.place, old.shown);
            (look.distance, look.seen) = (old.distance, old.seen);
        }
        self.looks.insert(handle, look);
        match flaw {
            Some(error) => self.fail((handle, guid), error),
            None => {
                self.failures.remove(&handle);
            }
        }
    }

    pub fn appearance(&self, handle: u32) -> Option<Arc<Appearance>> {
        Some(Arc::clone(&self.looks.get(&handle)?.appearance))
    }

    pub fn place(&mut self, handle: u32, center: Vec3, shown: bool) {
        self.misplaced.remove(&handle);
        if let Some(look) = self.looks.get_mut(&handle) {
            (look.place, look.shown) = (center, shown);
        }
    }

    /// Forgets the Sims that are gone. `worn` tells which models stay on the
    /// lot, `named` which ones the frame names.
    pub fn retain(&mut self, worn: impl Fn(u32) -> bool, named: impl Fn(u32, u64) -> bool) {
        self.looks.retain(|&handle, _| worn(handle));
        self.misplaced.retain(|&handle| worn(handle));
        self.failures
            .retain(|&handle, failure| worn(handle) || named(handle, failure.guid));
        let failures = &self.failures;
        self.reported
            .retain(|handle| worn(*handle) || failures.contains_key(handle));
        self.dresser
            .retain(|handle, guid| worn(handle) || named(handle, guid));
    }

    /// Notes which Sims the camera of this frame sees.
    pub fn see(&mut self, camera: &CameraView) {
        let eye = Vec3::from_array(camera.eye());
        for look in self.looks.values_mut() {
            look.distance = eye.distance(look.place);
            look.seen = look.shown && camera.sphere_visible(look.place.to_array(), REACH);
        }
    }

    /// Brings the Sims to the levels that fit, and one of them back to more
    /// detail when there is room for it.
    pub fn balance(
        &mut self,
        actors: &BTreeMap<u32, Actor>,
        selected: Option<u64>,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        colors: &Arc<Compositor>,
    ) {
        let handles: Vec<u32> = self.looks.keys().copied().collect();
        let guid = |handle| actors.get(&handle).map(|actor: &Actor| actor.guid);
        let needs: Vec<Need> = self
            .looks
            .iter()
            .map(|(&handle, look)| Need {
                bytes: look.bytes,
                distance: look.distance,
                seen: look.seen,
                selected: selected.is_some() && guid(handle) == selected,
            })
            .collect();
        let own: usize = self.looks.values().map(|l| l.bytes[l.level]).sum();
        let others = colors.resident_bytes().saturating_sub(own);
        let budget = colors.budget_bytes();
        let headroom = (HEADROOM * WORKERS).min(budget / 4);
        // The work in progress is among the others and has the headroom.
        let room = budget.saturating_sub(others.max(headroom));
        let lowest = plan(&needs, room);
        let least = |(need, &level): (&Need, &usize)| need.bytes[level];
        self.crammed = needs.iter().zip(&lowest).map(least).sum::<usize>() > room;
        for (&handle, &level) in handles.iter().zip(&lowest) {
            let Some(look) = self.looks.get(&handle).filter(|l| l.level < level) else {
                continue;
            };
            let lowered = lower(&look.colors, level, gpu, colors)
                .and_then(|colors| repaint(lot, handle, &colors, gpu, preview).map(|()| colors));
            match lowered {
                Ok(colors) => {
                    if let Some(look) = self.looks.get_mut(&handle) {
                        (look.colors, look.level) = (colors, level);
                    }
                }
                // The next frame tries it again, after this one frees its work.
                Err(error) if is_full(&error) => {}
                Err(error) => {
                    if let Some(guid) = guid(handle).filter(|_| !self.failed(handle)) {
                        self.fail((handle, guid), &error);
                    }
                }
            }
        }
        if self.waiting || !self.has_room(colors) {
            return;
        }
        // Full detail returns only where it stays with some room to spare.
        let highest = plan(&needs, room - room / 8);
        let raised = handles
            .iter()
            .zip(needs.iter().zip(&highest))
            .filter(|(handle, (need, &level))| {
                let raise = self.looks[handle].level > level && need.seen;
                let mend = self.failed(**handle);
                guid(**handle).is_some_and(|guid| {
                    (raise || mend)
                        && !self.pauses(**handle, guid)
                        && !self.works_on(**handle, guid)
                })
            })
            .min_by(|a, b| a.1 .0.distance.total_cmp(&b.1 .0.distance));
        if let Some((&handle, _)) = raised {
            if let (Some(guid), Some(appearance)) = (guid(handle), self.appearance(handle)) {
                self.run((handle, guid), Work::Again(appearance), lot, gpu, colors);
            }
        }
    }

    /// Makes the Sims of a lot that is not drawn small when memory is short.
    /// Their portraits still use them.
    pub fn rest(
        &mut self,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        colors: &Compositor,
    ) -> Result<()> {
        const LEVEL: usize = 2;
        if colors.resident_bytes() <= colors.budget_bytes() / 2 {
            return Ok(());
        }
        for (&handle, look) in self.looks.iter_mut().filter(|(_, l)| l.level < LEVEL) {
            let lowered = lower(&look.colors, LEVEL, gpu, colors)?;
            repaint(lot, handle, &lowered, gpu, preview)?;
            (look.colors, look.level) = (lowered, LEVEL);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.dresser.busy()
    }

    /// Ends the pause of every Sim that failed.
    #[cfg(test)]
    pub fn retry_now(&mut self) {
        for failure in self.failures.values_mut() {
            failure.again = Instant::now();
        }
    }

    #[cfg(test)]
    pub fn levels(&self) -> Vec<usize> {
        self.looks.values().map(|look| look.level).collect()
    }
}

/// Copies of the maps in a lower level.
fn lower(colors: &Colors, level: usize, gpu: Gpu<'_>, compositor: &Compositor) -> Result<Colors> {
    let maps = colors.maps.iter().map(|map| {
        let mut map = Arc::clone(map);
        while map.texture().width().max(map.texture().height()) > EDGES[level] {
            map = Arc::new(compositor.downsample(gpu.0, gpu.1, &map)?);
        }
        Ok(map)
    });
    Ok(Colors {
        maps: maps.collect::<Result<_>>()?,
        slots: colors.slots.clone(),
    })
}

/// Puts the maps on the model of a Sim.
pub(super) fn repaint(
    lot: &mut OpenLot,
    handle: u32,
    colors: &Colors,
    gpu: Gpu<'_>,
    preview: &PreviewRenderer,
) -> Result<()> {
    let (materials, images) = colors.bind(gpu, preview)?;
    lot.actor_mesh_mut(handle)
        .context("missing Sim GPU geometry")?
        .set_character_colors(materials, images)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: [usize; LEVELS] = [64, 16, 4, 1];

    fn at(distance: f32) -> Need {
        Need {
            bytes: FULL,
            distance,
            seen: true,
            selected: false,
        }
    }

    #[test]
    fn detail_goes_from_far_to_near_and_only_as_far_as_needed() {
        let sims = [at(10.), at(120.), at(30.), at(60.)];
        assert_eq!(plan(&sims, 4 * 64), [0; 4]);
        // The farthest takes the size it has in the original at once.
        assert_eq!(plan(&sims, 4 * 64 - 1), [0, 3, 0, 0]);
        assert_eq!(plan(&sims, 3 * 64), [0, 3, 0, 1]);
        assert_eq!(plan(&sims, 64 + 16 + 16 + 1), [0, 3, 1, 1]);
        assert_eq!(plan(&sims, 64 + 3), [0, 3, 3, 3]);
        assert_eq!(plan(&sims, 0), [3; 4]);
        assert!(plan(&[], 0).is_empty());
    }

    #[test]
    fn hidden_sims_go_first_and_the_selected_one_last() {
        let hidden = Need {
            seen: false,
            ..at(5.)
        };
        let selected = Need {
            selected: true,
            ..at(200.)
        };
        let sims = [selected, at(20.), hidden, at(40.)];
        assert_eq!(plan(&sims, 4 * 64 - 1), [0, 0, 3, 0]);
        assert_eq!(plan(&sims, 2 * 64 + 2), [0, 0, 3, 3]);
        assert_eq!(plan(&sims, 64 + 3), [0, 3, 3, 3]);
    }

    /// Maps of the texture cache are not ours to release.
    #[test]
    fn maps_that_cost_nothing_keep_their_detail() {
        let foreign = Need {
            bytes: [0; LEVELS],
            ..at(500.)
        };
        assert_eq!(plan(&[foreign, at(1.)], 0), [0, 3]);
    }
}
