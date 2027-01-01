//! Keeps the composed colors of all Sims within the memory of the card. Under
//! pressure the farthest Sims lose detail first.
//!
//! The original chooses the texture size of a Sim by distance. Its best quality
//! uses the full size up to 50 m, 512 up to 100 m and 128 beyond.
use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

use oh_render::{
    character_material::{color_map_bytes, ComposedMaterial},
    preview::CameraView,
};

use super::{
    dresser::{is_full, Done, Dresser, Fetch, Work, WORKERS},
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
/// The original draws a Sim up to this distance at its best detail of Sims,
/// and those of the lot that is played at any distance.
const FARTHEST: f32 = 1000.;
/// How far outside the view a Sim of the street is still posed, in meters: its
/// shadow can reach into the picture, and it moves until the next frame.
const BESIDE: f32 = 20.;
/// Pauses before a failed Sim is tried again.
pub(super) const FULL_PAUSE: Duration = Duration::from_secs(1);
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

/// What one Sim in the making may take.
fn portion(budget: usize) -> usize {
    HEADROOM.min(budget / 4)
}

/// Whether this many Sims can be composed at once in what is free.
pub(super) fn has_room(colors: &Compositor, count: usize) -> bool {
    fits(colors.budget_bytes(), colors.resident_bytes(), count)
}

fn fits(budget: usize, resident: usize, count: usize) -> bool {
    resident + portion(budget) * count <= budget
}

/// What the looks of a crowd may take so that the next Sim still [`fits`].
/// `others` is all that is not theirs, with the work in progress. `foreign` is
/// the part that stays after that work: portraits, windows and other lots.
/// There is nothing left for the crowd if these take too much.
fn share(budget: usize, others: usize, foreign: usize) -> Option<usize> {
    let headroom = (HEADROOM * WORKERS).min(budget / 4);
    // The work in progress has the headroom.
    budget.checked_sub(others.max(foreign + headroom))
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
    /// On the street and far from what the last camera saw.
    away: bool,
}

impl Look {
    fn new(appearance: Arc<Appearance>, colors: Colors, shared: bool) -> Self {
        let bytes = std::array::from_fn(|level| {
            if shared {
                return 0;
            }
            let bytes = |map: &Arc<ComposedMaterial>| {
                let size = [map.texture().width(), map.texture().height()];
                let size = halved(size, level);
                let area = |[width, height]: [u32; 2]| width as usize * height as usize;
                // What covers the skin has half the edges and one channel.
                let garment = map.garment().map(|_| size.map(|edge| (edge / 2).max(1)));
                color_map_bytes(size, map.is_packed()) + garment.map_or(0, area)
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
            away: false,
        }
    }
}

struct Failure {
    guid: u64,
    tries: u32,
    /// When to try again; never for a resource that no package has.
    again: Option<Instant>,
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
    /// Bytes of maps that are not of this crowd, when it last had no work in
    /// progress.
    foreign: usize,
}

impl Crowd {
    /// Whether the model of this Sim, which is not resident, can be asked for
    /// now.
    pub fn lacks(&self, handle: u32, guid: u64) -> bool {
        !self.works_on(handle, guid) && !self.pauses(handle, guid)
    }

    /// Whether another Sim can be composed next to those in the making.
    /// Without room it waits until the others are reduced.
    pub fn has_room(&self, colors: &Compositor) -> bool {
        let busy = WORKERS - self.dresser.free();
        busy < WORKERS && (has_room(colors, busy + 1) || (busy == 0 && self.crammed))
    }

    /// Whether this Sim failed a short time ago.
    fn pauses(&self, handle: u32, guid: u64) -> bool {
        self.failures
            .get(&handle)
            .is_some_and(|f| f.guid == guid && f.again.map_or(true, |at| Instant::now() < at))
    }

    /// Whether another attempt cannot give this Sim more than it has.
    fn is_final(&self, handle: u32) -> bool {
        self.failures
            .get(&handle)
            .is_some_and(|f| f.again.is_none())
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
        let absent = is_absent(error);
        if self.reported.insert(handle) {
            let next = if absent { "" } else { ", trying again later" };
            eprintln!("Sim {guid:016X} cannot be dressed{next}: {error:#}");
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
                again: (!absent).then(|| Instant::now() + pause),
            },
        );
    }

    /// Reports once that a Sim cannot be posed or placed.
    pub fn misplace(&mut self, handle: u32, guid: u64, error: &anyhow::Error) {
        if self.misplaced.insert(handle) {
            eprintln!("Sim {guid:016X} keeps its last pose: {error:#}");
        }
    }

    /// Reads a new model on a worker, which then keeps its place for the
    /// colors.
    pub fn fetch(
        &mut self,
        id: (u32, u64),
        fetch: Fetch,
        lot: &OpenLot,
        gpu: Gpu<'_>,
        colors: &Arc<Compositor>,
    ) {
        self.run(id, Work::Fetch(fetch), lot, gpu, colors);
    }

    pub fn start(
        &mut self,
        id: (u32, u64),
        packed: Box<Packed>,
        lot: &OpenLot,
        gpu: Gpu<'_>,
        colors: &Arc<Compositor>,
    ) {
        let ready = packed.outfit().and_then(|(key, bytes, materials)| {
            let outfit = (key, bytes, materials.as_slice());
            let cached = tcc::lookup(outfit, [u32::MAX; 2]).map(|colors| (colors, true));
            cached.or_else(|| Some((self.worn(outfit)?, false)))
        });
        let work = Work::New(packed, ready);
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

    /// Takes the next finished work for a Sim that is still wanted.
    pub fn take(
        &mut self,
        wanted: impl Fn(u32, u64) -> bool,
    ) -> Option<((u32, u64), Result<Done>)> {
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
            look.away = old.away;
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

    /// Whether nobody would see the Sim in a new pose.
    pub fn is_away(&self, handle: u32) -> bool {
        self.looks.get(&handle).is_some_and(|look| look.away)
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
    pub fn see(&mut self, camera: &CameraView, lot: &mut OpenLot) {
        let eye = Vec3::from_array(camera.eye());
        for (&handle, look) in &mut self.looks {
            look.distance = eye.distance(look.place);
            let place = look.place.to_array();
            let street = !lot.contains(look.place);
            let far = street && look.distance > FARTHEST;
            look.away = far || street && !camera.sphere_visible(place, BESIDE);
            let drawn = look.shown && !far;
            look.seen = drawn && camera.sphere_visible(place, REACH);
            if !drawn {
                lot.set_actor_visible(handle, false);
            }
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
        if !self.dresser.busy() {
            self.foreign = others;
        }
        let share = share(colors.budget_bytes(), others, self.foreign);
        let room = share.unwrap_or(0);
        let lowest = plan(&needs, room);
        let least = |(need, &level): (&Need, &usize)| need.bytes[level];
        self.crammed =
            share.is_none() || needs.iter().zip(&lowest).map(least).sum::<usize>() > room;
        for (&handle, &level) in handles.iter().zip(&lowest) {
            self.reduce((handle, guid(handle)), level, lot, gpu, preview, colors);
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
                // The detail can return even if a map stays away for good.
                let last = self.is_final(**handle);
                let mend = self.failed(**handle) && !last;
                guid(**handle).is_some_and(|guid| {
                    (raise || mend)
                        && (last || !self.pauses(**handle, guid))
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

    /// Brings a Sim down to a level. Without memory for the smaller copy it
    /// stays as it is, and the next frame tries again after this one frees its
    /// work.
    fn reduce(
        &mut self,
        (handle, guid): (u32, Option<u64>),
        level: usize,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        colors: &Compositor,
    ) {
        let Some(look) = self.looks.get_mut(&handle).filter(|l| l.level < level) else {
            return;
        };
        let lowered = lower(&look.colors, level, gpu, colors)
            .and_then(|colors| repaint(lot, handle, &colors, gpu, preview).map(|()| colors));
        match lowered {
            Ok(colors) => (look.colors, look.level) = (colors, level),
            Err(error) if is_full(&error) => {}
            Err(error) => {
                if let Some(guid) = guid.filter(|_| !self.failed(handle)) {
                    self.fail((handle, guid), &error);
                }
            }
        }
    }

    /// Makes the Sims of a lot that is not shown small when memory is short.
    /// Their portraits still use them.
    pub fn rest(
        &mut self,
        actors: &BTreeMap<u32, Actor>,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        colors: &Compositor,
    ) {
        const LEVEL: usize = 2;
        if colors.resident_bytes() <= colors.budget_bytes() / 2 {
            return;
        }
        let handles: Vec<u32> = self.looks.keys().copied().collect();
        for handle in handles {
            let guid = actors.get(&handle).map(|actor| actor.guid);
            self.reduce((handle, guid), LEVEL, lot, gpu, preview, colors);
        }
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.dresser.busy()
    }

    /// Ends the pause of every Sim that failed.
    #[cfg(test)]
    pub fn retry_now(&mut self) {
        for failure in self.failures.values_mut() {
            failure.again = Some(Instant::now());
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
    use oh_render::{
        character_material::{Map, MaterialSlot, Recipe},
        preview::{PixelLayout, PreparedTexture},
    };

    use super::*;

    const FULL: [usize; LEVELS] = [64, 16, 4, 1];

    #[test]
    #[ignore = "requires a local wgpu adapter, no game data"]
    fn a_look_counts_all_that_its_maps_hold_in_each_level() -> Result<()> {
        let render = crate::saved_scene::SavedSceneRenderer::open()?;
        let gpu = (&render.device, &render.queue);
        let compositor = Compositor::new(gpu.0, 64 << 20);
        let resident = || -> Result<usize> {
            gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
            Ok(compositor.resident_bytes())
        };
        let base = |[width, height]: [u32; 2]| PreparedTexture {
            size: [width, height],
            row_pitch: width * 4,
            layout: PixelLayout::Rgba8,
            data: vec![255; (width * height * 4) as usize],
        };
        // The edges get odd on the way down, or too short for whole blocks.
        // The second map turns even where the full one is not.
        let bases = [[1026, 66], [1025, 64], [1024, 512], [1024, 24]].map(base);
        let appearance = Arc::new(parts_test::appearance()?);
        let slot = MaterialSlot {
            part: appearance.character.outfit_key,
            variant: None,
            map: Map::Color,
        };
        let mut maps = Vec::new();
        for base in &bases {
            let recipe = Recipe {
                slot,
                base,
                layers: &[],
            };
            maps.push(Arc::new(compositor.compose_skin(gpu.0, gpu.1, &recipe)?));
            maps.push(Arc::new(compositor.compose(gpu.0, gpu.1, &recipe)?));
        }
        let slots = vec![slot; maps.len()];
        let colors = Colors { maps, slots };
        let look = Look::new(appearance, colors.clone(), false);
        let full = resident()?;
        assert_eq!(look.bytes[0], full);
        for (level, &bytes) in look.bytes.iter().enumerate().skip(1) {
            let lower = lower(&colors, level, gpu, &compositor)?;
            assert_eq!(bytes, resident()? - full, "level {level}");
            drop(lower);
        }
        Ok(())
    }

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

    /// Whoever else holds maps, the next Sim finds room once the plan is done,
    /// or the crowd knows that it cannot give more.
    #[test]
    fn maps_of_others_never_lock_out_the_next_sim() {
        const MIB: usize = 1 << 20;
        let sim = |distance| Need {
            bytes: [20 * MIB, 5 * MIB, 5 * MIB / 4, 5 * MIB / 16],
            ..at(distance)
        };
        for budget in [256, 512, 998].map(|n| n * MIB) {
            for foreign in (0..=budget).step_by(4 * MIB) {
                for count in 0..60 {
                    let sims: Vec<Need> = (0..count).map(|n| sim(n as f32)).collect();
                    let least: usize = sims.iter().map(|sim| sim.bytes[LEVELS - 1]).sum();
                    let Some(room) = share(budget, foreign, foreign) else {
                        continue;
                    };
                    let levels = plan(&sims, room);
                    let own: usize = sims.iter().zip(levels).map(|(s, l)| s.bytes[l]).sum();
                    assert!(
                        fits(budget, foreign + own, 1) || least > room,
                        "{count} Sims next to {foreign} of {budget} bytes"
                    );
                }
            }
        }
    }

    /// Two Sims in the making fit into the headroom, so nobody gives way.
    #[test]
    fn work_in_progress_takes_no_detail_from_the_others() {
        let budget = 1 << 30;
        let calm = share(budget, 100, 100);
        assert_eq!(calm, Some(budget - 2 * HEADROOM - 100));
        assert_eq!(share(budget, 100 + 2 * HEADROOM, 100), calm);
        assert!(share(budget, 101 + 2 * HEADROOM, 100) < calm);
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

    #[test]
    fn a_resource_that_no_package_has_is_not_looked_for_again() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("empty.package");
        std::fs::write(&path, oh_dbpf::PackageWriter::new().finish()?)?;
        let vfs = Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        let key = Tgi {
            type_id: oh_formats::types::DDS,
            group: 0,
            instance: 1,
        };
        let absent = read(&vfs, key).unwrap_err().context("a map of the Sim");
        let mut crowd = Crowd::default();
        crowd.fail((1, 5), &absent);
        crowd.fail((2, 6), &anyhow::anyhow!("the card was busy"));
        assert!(crowd.is_final(1) && !crowd.is_final(2));
        assert!(!crowd.lacks(1, 5));
        // Another Sim under the same handle gets its own attempt.
        assert!(crowd.lacks(1, 7));
        Ok(())
    }

    #[test]
    fn an_outfit_that_names_absent_resources_is_not_composed_again() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("empty.package");
        std::fs::write(&path, oh_dbpf::PackageWriter::new().finish()?)?;
        let vfs = Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: 1,
        };
        let mut sim = crate::saved_scene::sims::parts_test::appearance()?.character;
        sim.outfit.appearance.skin_tone = Some(key(oh_formats::types::TONE));
        let image = key(oh_formats::types::DDS);
        let hair = oh_assets::game_character::Hair {
            diffuse: image,
            control: image,
            colors: [[0.5; 3]; 4],
        };
        let paint = oh_ui::character_material::CharacterPaint(&vfs);
        let errors = [
            ("tone", sim.skin_tone(&vfs).err()),
            (
                "part",
                sim.animal_body(&vfs, key(oh_formats::types::CASP)).err(),
            ),
            ("image", paint.prepare_hair(&hair).err()),
        ];
        for (name, error) in errors {
            let mut crowd = Crowd::default();
            crowd.fail((1, 5), &error.context(name)?);
            assert!(crowd.is_final(1), "{name}");
        }
        Ok(())
    }
}
