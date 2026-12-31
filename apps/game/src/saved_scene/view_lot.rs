//! Chooses the lot that the window shows in full.
//!
//! The rule is the one TS3W uses to pick its detailed lots, for a profile with
//! `MaxActiveLots = 1`: the renderer shows one lot in full and draws the others
//! with their distance models. See `docs/scriptcore/World.md`.

use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Write as _},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use oh_scriptcore::{
    lot_focus::PointOnHouseboatV1, saved_camera::SavedCameraView, SavedLotSelection,
};

use super::{
    device::DeviceLoss, photo_queue, window, LiveSceneSources, LotDetails, SavedSceneRenderer,
    Status,
};

/// Distance from the camera's target within which a lot without a priority is
/// a candidate.
const NEAR: f32 = 70.;
/// Taken off the squared distance of the lot that is shown already.
const KEEP: f32 = 8.;
/// Metres per second above which the choice stays as it is, when the rules of
/// the game do not name the speed for one active lot.
const SPEED_THRESHOLD: f32 = 1.;
/// World updates whose camera speeds are averaged.
const SPEEDS: usize = 10;
/// Priority of the lot under the camera's target, above those the scripts set.
const CAMERA: u32 = 3;
/// Priority of an active lot that is being edited or is a houseboat.
const ACTIVE: u32 = 4;

/// How long an open lot may load models and light its rooms before the window
/// shows it as it is.
const SETTLE: Duration = Duration::from_secs(5);

/// The ground of one lot.
#[derive(Clone, Copy, Debug)]
struct Place {
    origin: [f32; 3],
    heading: f32,
    size: [f32; 2],
    houseboat: bool,
}

impl Place {
    /// How far a point lies outside the lot along the lot's own axes.
    fn outside(&self, [x, _, z]: [f32; 3]) -> f32 {
        let (sin, cos) = self.heading.sin_cos();
        let (x, z) = (x - self.origin[0], z - self.origin[2]);
        let local = [cos * x - sin * z, sin * x + cos * z];
        let over = |axis: usize| (-local[axis]).max(local[axis] - self.size[axis]);
        over(0).max(over(1)).max(0.)
    }
}

/// Reads where the lots of the saved world lie. A lot that cannot be read is
/// named and never chosen for its place.
fn places(selections: &BTreeMap<u64, SavedLotSelection>) -> Result<BTreeMap<u64, Place>> {
    let Some(first) = selections.values().next() else {
        return Ok(BTreeMap::new());
    };
    let package = oh_dbpf::Package::open(&first.world)?;
    let mut places = BTreeMap::new();
    for entry in package.entries() {
        let lot = entry.tgi.instance;
        if !selections
            .get(&lot)
            .is_some_and(|selection| selection.key == entry.tgi)
        {
            continue;
        }
        let place = package
            .read(entry)
            .context("read the lot description")
            .and_then(|bytes| {
                let lot = oh_formats::lot::parse_description(&bytes)?;
                Ok(Place {
                    origin: lot.origin,
                    heading: lot.heading,
                    size: lot.dimensions.map(|cells| cells as f32),
                    houseboat: lot.houseboat,
                })
            });
        match place {
            Ok(place) => {
                places.insert(lot, place);
            }
            Err(error) => eprintln!("Saved lot {lot:016X} has no known place: {error:#}"),
        }
    }
    Ok(places)
}

/// What one live frame knows about the view.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Seen {
    /// Seconds since the previous frame.
    pub seconds: f32,
    pub pose: SavedCameraView,
    /// The point that the camera looks at, see [`looked_at`]. Without one the
    /// window keeps its lot.
    pub target: Option<[f32; 3]>,
    /// The scripts' active lot, or zero.
    pub active: u64,
    /// Whether the active lot is in Build, Buy or Blueprint mode.
    pub editing: bool,
}

/// Where a camera looks. The camera of the scripts moves with its target. The
/// window's own one keeps a target at a fixed distance, which tells nothing,
/// unless it is on a Sim: then the place of the Sim counts. Above the horizon
/// the ray would meet a far hill, while the target of the game stays near its
/// camera. There the place of the camera itself counts when it is `over_lot`.
/// From the street no lot follows: the scripts' priority would call for the
/// home, however far away it is.
fn looked_at(
    own: Option<(SavedCameraView, Option<[f32; 3]>)>,
    scripted: Option<SavedCameraView>,
    ground: impl Fn(&SavedCameraView) -> Option<[f32; 3]>,
    over_lot: impl Fn([f32; 3]) -> bool,
) -> Option<(SavedCameraView, Option<[f32; 3]>)> {
    match own {
        Some((pose, sim)) => {
            let ground = || {
                if pose.target[1] < pose.eye[1] {
                    ground(&pose)
                } else {
                    Some(pose.eye).filter(|&eye| over_lot(eye))
                }
            };
            Some((pose, sim.or_else(ground)))
        }
        None => scripted.map(|pose| (pose, Some(pose.target))),
    }
}

/// The next lot of the window since it is open.
struct Settling {
    lot: u64,
    since: Instant,
    /// The device that it is open on. After a loss it loads anew.
    device: DeviceLoss,
}

/// What the render worker remembers about the camera between live frames.
pub(super) struct View {
    lots: ViewLot,
    last_frame: Instant,
    settling: Option<Settling>,
}

impl View {
    pub(super) fn open(
        game: &Path,
        selections: &BTreeMap<u64, SavedLotSelection>,
        sources: LiveSceneSources,
        home: u64,
    ) -> Self {
        let mut view = Self::with_places(game, selections, home);
        view.lots.on_houseboat = Some(sources.point_on_houseboat);
        view
    }

    fn with_places(game: &Path, selections: &BTreeMap<u64, SavedLotSelection>, home: u64) -> Self {
        let places = places(selections).unwrap_or_else(|error| {
            eprintln!("The window keeps its lot, the lots of the world have no places: {error:#}");
            BTreeMap::new()
        });
        let threshold =
            oh_assets::camera_profile::one_lot_camera_speed(game).unwrap_or_else(|error| {
                eprintln!("Could not select the camera speed threshold: {error:#}");
                None
            });
        Self {
            lots: ViewLot::new(places, threshold.unwrap_or(SPEED_THRESHOLD), home),
            last_frame: Instant::now(),
            settling: None,
        }
    }

    /// Whether each live frame draws the lot: the window shows it or is about
    /// to. Any other draw would lack the live state and hide its Sims.
    pub(super) fn draws(&self, lot: u64, shown: u64) -> bool {
        lot == shown || self.settling.as_ref().is_some_and(|next| next.lot == lot)
    }

    /// Since when `lot`, the next one of the window, is open on `device`.
    fn settle(&mut self, lot: u64, device: &DeviceLoss) -> Instant {
        let settling = self
            .settling
            .take()
            .filter(|next| next.lot == lot && next.device.same_device(device));
        self.settling
            .insert(settling.unwrap_or_else(|| Settling {
                lot,
                since: Instant::now(),
                device: device.clone(),
            }))
            .since
    }

    /// What the camera of the window or of the scripts looks at. Nothing while
    /// a Sim is being made, which happens outside the world, and while the
    /// scripts hold the detailed lots as they are.
    pub(super) fn seen(
        &mut self,
        renderer: &SavedSceneRenderer,
        sources: LiveSceneSources,
    ) -> Result<Option<Seen>> {
        let seconds = self.last_frame.elapsed().as_secs_f32();
        self.last_frame = Instant::now();
        let window = renderer.window.as_ref().map(window::Surface::lock);
        let own = window.and_then(|window| Some((window.own_pose()?, window.on_sim())));
        let camera = sources.applied_camera()?.map(|scene| scene.view);
        if camera.is_some_and(|camera| camera.cas != 0) || (sources.lots_frozen)() != 0 {
            return Ok(None);
        }
        let scripted = camera.map(|camera| camera.optics.pose);
        let ground = |pose: &SavedCameraView| {
            let mut point = [0.; 3];
            ((sources.ground_in_view)(Some(pose), Some(&mut point)) == 1).then_some(point)
        };
        let Some((pose, target)) = looked_at(own, scripted, ground, |eye| self.lots.cover(eye))
        else {
            return Ok(None);
        };
        let edited = (sources.edited_lot)();
        Ok(Some(Seen {
            seconds,
            pose,
            target,
            active: match edited {
                0 => sources.lot_focus()?.map_or(0, |focus| focus.active),
                lot => lot,
            },
            editing: edited != 0,
        }))
    }

    /// Returns the lot the window shows from this frame on: the one the camera
    /// has chosen as soon as it is open and ready to be seen, until then
    /// `shown`. A lot that nobody needs any more is closed.
    pub(super) fn follow(
        &mut self,
        renderer: &mut SavedSceneRenderer,
        (seen, shown): (Seen, u64),
        (details, kept): (&Mutex<LotDetails>, &photo_queue::Kept),
        (game, selections, sources): (
            &Path,
            &BTreeMap<u64, SavedLotSelection>,
            Option<LiveSceneSources>,
        ),
    ) -> u64 {
        let details = || details.lock().unwrap_or_else(|error| error.into_inner());
        let close = |renderer: &mut SavedSceneRenderer, lot: Option<u64>| {
            if let Some(lot) = lot.filter(|&lot| !kept.holds(lot)) {
                renderer.close_lot(lot);
            }
        };
        let (wanted, unused) = {
            let mut details = details();
            let wanted = self.lots.choose(seen, shown, |lot| details.priority(lot));
            (wanted, details.bring(wanted))
        };
        close(renderer, unused);
        if wanted == shown {
            self.settling = None;
            return shown;
        }
        // The lot loads as in a frame, but nobody sees it: drawing it as well would
        // double the time of every frame until the switch. It looks from the
        // window's place, so that the models seen from there load first.
        let live = sources.map(|sources| (sources, None));
        let start = renderer.lots.get_mut(&wanted).map(|(_, lot, _)| {
            let local = |point| {
                lot.particle_position(point, false)
                    .map(glam::Vec3::from_array)
            };
            let pose = local(seen.pose.eye).zip(local(seen.pose.target));
            let start = lot.start;
            if let Some((eye, target)) = pose {
                lot.start.aim_at(eye, target);
            }
            start
        });
        renderer.unseen = true;
        let frame = selections
            .get(&wanted)
            .context("the lot is not in the saved world")
            .and_then(|selection| renderer.draw_other_lot(game, selection, sources, live));
        renderer.unseen = false;
        if let Some((start, (_, lot, _))) = start.zip(renderer.lots.get_mut(&wanted)) {
            lot.start = start;
        }
        let switched = frame.and_then(|frame| {
            let Some(frame) = frame else {
                return Ok(false);
            };
            let since = self.settle(wanted, &renderer.loss);
            let ready = frame.status.pending_resources == 0
                && frame.pending_nodes == 0
                && frame.room_lighting != Status::Pending;
            if !ready {
                if since.elapsed() < SETTLE {
                    return Ok(false);
                }
                eprintln!(
                    "Lot {wanted:016X} is shown before it is ready: {} resources, nodes {:X}, room light {:?}",
                    frame.status.pending_resources, frame.pending_nodes, frame.room_lighting
                );
            }
            show(renderer, shown, wanted).map(|()| true)
        });
        let (now, unused) = match switched {
            Ok(false) => return shown,
            Ok(true) => {
                let _ = writeln!(
                    io::stdout().lock(),
                    "BOOT_STAGE\tLive window shows lot {wanted:016X} instead of {shown:016X}"
                );
                (wanted, details().show(wanted))
            }
            Err(error) => {
                eprintln!("Live window cannot show lot {wanted:016X}: {error:#}");
                self.lots.refuse(wanted);
                (shown, details().bring(shown))
            }
        };
        self.settling = None;
        close(renderer, unused);
        now
    }
}

/// Gives the window another open lot. Its camera stays where it is in the world.
fn show(renderer: &mut SavedSceneRenderer, old: u64, new: u64) -> Result<()> {
    if let Some(window) = &mut renderer.window {
        let (from, to) = (renderer.lots.get(&old), renderer.lots.get(&new));
        let (_, to, _) = to.context("the next lot of the window is not open")?;
        window.lock().change_lot(from.map(|(_, lot, _)| lot), to)?;
        window.lot = new;
    }
    for (lot, watched) in [(old, false), (new, true)] {
        if let Some((_, lot, _)) = renderer.lots.get_mut(&lot) {
            lot.set_watched(watched);
        }
    }
    renderer.last_view = None;
    Ok(())
}

struct ViewLot {
    places: BTreeMap<u64, Place>,
    /// A houseboat moves, while its place is the one the simulation keeps.
    on_houseboat: Option<PointOnHouseboatV1>,
    /// Metres per second above which the choice stays as it is.
    speed_limit: f32,
    last_target: Option<[f32; 3]>,
    speeds: VecDeque<f32>,
    choice: u64,
    /// A chosen lot that could not be shown, until another lot is chosen.
    refused: Option<u64>,
}

impl ViewLot {
    fn new(places: BTreeMap<u64, Place>, speed_limit: f32, home: u64) -> Self {
        Self {
            places,
            on_houseboat: None,
            speed_limit,
            last_target: None,
            speeds: VecDeque::new(),
            choice: home,
            refused: None,
        }
    }

    /// How far a point lies outside a lot, for a houseboat where it is now.
    fn outside(&self, lot: u64, place: &Place, mut point: [f32; 3]) -> f32 {
        if let Some(on_houseboat) = self.on_houseboat.filter(|_| place.houseboat) {
            on_houseboat(lot, Some(&mut point));
        }
        place.outside(point)
    }

    /// Whether a point is above or below any lot.
    fn cover(&self, point: [f32; 3]) -> bool {
        (self.places.iter()).any(|(&lot, place)| self.outside(lot, place, point) == 0.)
    }

    /// The lot to show. `shown` is shown now, `priority` is what the scripts
    /// asked for each lot.
    fn choose(&mut self, seen: Seen, shown: u64, priority: impl Fn(u64) -> u32) -> u64 {
        if self.moving(seen) {
            return self.wanted(shown);
        }
        let mut best: Option<(u32, f32, u64)> = None;
        for (&lot, place) in &self.places {
            let held = lot == seen.active && (seen.editing || place.houseboat);
            let outside = match seen.target {
                Some(target) => self.outside(lot, place, target),
                None if held => 0.,
                None => continue,
            };
            let priority = if held {
                ACTIVE
            } else if outside == 0. {
                CAMERA
            } else {
                priority(lot)
            };
            let distance = outside * outside - if lot == shown { KEEP } else { 0. };
            if (priority > 0 || distance < NEAR * NEAR)
                && best.map_or(true, |(most, least, _)| {
                    priority > most || (priority == most && distance < least)
                })
            {
                best = Some((priority, distance, lot));
            }
        }
        if let Some((.., lot)) = best {
            if lot != self.choice {
                self.refused = None;
            }
            self.choice = lot;
        }
        self.wanted(shown)
    }

    /// The chosen lot cannot be shown. It is not tried again before the camera
    /// has chosen another one.
    fn refuse(&mut self, lot: u64) {
        self.refused = Some(lot);
        self.choice = lot;
    }

    fn wanted(&self, shown: u64) -> u64 {
        if self.refused == Some(self.choice) {
            shown
        } else {
            self.choice
        }
    }

    fn moving(&mut self, seen: Seen) -> bool {
        let last = std::mem::replace(&mut self.last_target, seen.target);
        if let Some((last, target)) = last.zip(seen.target) {
            let travel = glam::Vec3::from_array(last).distance(target.into());
            if travel.is_finite() && seen.seconds > 0. {
                if self.speeds.len() == SPEEDS {
                    self.speeds.pop_front();
                }
                self.speeds.push_back(travel / seen.seconds);
            }
        }
        let count = self.speeds.len().max(1) as f32;
        self.speeds.iter().sum::<f32>() / count > self.speed_limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::ensure;

    const HOME: u64 = 1;
    const NEXT: u64 = 2;
    const FAR: u64 = 3;

    /// Three lots of 20 by 30 m along x: at 0, at 40 and at 1000.
    fn town(speed_limit: f32) -> ViewLot {
        let place = |x| Place {
            origin: [x, 0., 0.],
            heading: 0.,
            size: [20., 30.],
            houseboat: false,
        };
        let places = BTreeMap::from([(HOME, place(0.)), (NEXT, place(40.)), (FAR, place(1000.))]);
        ViewLot::new(places, speed_limit, HOME)
    }

    fn at(x: f32) -> Seen {
        Seen {
            seconds: 0.02,
            target: Some([x, 5., 10.]),
            ..Default::default()
        }
    }

    #[test]
    fn the_wheel_brings_the_house_nearer_and_the_window_keeps_it() {
        // Flat ground at 0 m, the eye 45 degrees above it.
        let ground = |pose: &SavedCameraView| {
            let fall = pose.eye[1] - pose.target[1];
            let part = pose.eye[1] / fall;
            (fall > 0.).then(|| {
                std::array::from_fn(|i| pose.eye[i] + (pose.target[i] - pose.eye[i]) * part)
            })
        };
        let mut view = town(f32::MAX);
        for height in [21., 10., 4., 2.] {
            // The window's own camera keeps its target 30 m away.
            let eye = [15. - height, height, 10.];
            let pose = SavedCameraView {
                eye,
                target: [eye[0] + 21.2, eye[1] - 21.2, eye[2]],
            };
            let (pose, target) =
                looked_at(Some((pose, None)), None, ground, |eye| view.cover(eye)).unwrap();
            let seen = Seen {
                seconds: 0.02,
                pose,
                target,
                ..Default::default()
            };
            assert_eq!(view.choose(seen, HOME, |_| 0), HOME, "{height} m");
        }
        // Between the houses the player looks up at a hill behind the next lot.
        let uphill = SavedCameraView {
            eye: [15., 5., 10.],
            target: [44., 12., 10.],
        };
        let hill = |_: &SavedCameraView| Some([50., 13., 10.]);
        let (pose, target) =
            looked_at(Some((uphill, None)), None, hill, |eye| view.cover(eye)).unwrap();
        let seen = Seen {
            seconds: 0.02,
            pose,
            target,
            ..Default::default()
        };
        assert_eq!(view.choose(seen, HOME, |_| 0), HOME);
        // On the next lot he looks straight ahead at the wall of its house.
        let level = SavedCameraView {
            eye: [41., 1.7, 10.],
            target: [71., 1.7, 10.],
        };
        let wall = |_: &SavedCameraView| Some([48., 1.7, 10.]);
        let (pose, target) =
            looked_at(Some((level, None)), None, wall, |eye| view.cover(eye)).unwrap();
        let seen = Seen {
            pose,
            target,
            ..seen
        };
        assert_eq!(view.choose(seen, HOME, |_| 0), NEXT);
        // The scripts move their target themselves.
        let scripted = SavedCameraView {
            eye: [0., 20., 0.],
            target: [50., 0., 10.],
        };
        let (_, target) = looked_at(None, Some(scripted), ground, |_| true).unwrap();
        assert_eq!(target, Some(scripted.target));
        // The window on a Sim goes by the Sim's place.
        let sim = Some([49., 3., 10.]);
        let (_, target) = looked_at(Some((scripted, sim)), None, ground, |_| true).unwrap();
        assert_eq!(target, sim);
    }

    #[test]
    fn a_level_look_or_one_at_the_sky_from_the_street_keeps_the_house_and_not_the_home() {
        let mut view = town(f32::MAX);
        assert_eq!(view.choose(at(50.), HOME, home_only), NEXT);
        // The camera stands 5 m in front of the next lot, over no lot at all.
        let eye = [35., 1.7, 10.];
        for (rise, hit) in [(0., Some([48., 1.7, 10.])), (12., None)] {
            let pose = SavedCameraView {
                eye,
                target: [65., 1.7 + rise, 10.],
            };
            let own = Some((pose, None));
            let (pose, target) = looked_at(own, None, |_| hit, |eye| view.cover(eye)).unwrap();
            let seen = Seen {
                seconds: 0.02,
                pose,
                target,
                ..Default::default()
            };
            assert_eq!(view.choose(seen, NEXT, home_only), NEXT, "{rise} m up");
        }
    }

    #[test]
    fn a_look_at_the_sky_changes_nothing_but_an_edited_lot_still_holds() {
        let mut view = town(f32::MAX);
        assert_eq!(view.choose(at(50.), HOME, home_only), NEXT);
        let sky = Seen {
            seconds: 0.02,
            ..Default::default()
        };
        assert_eq!(view.choose(sky, NEXT, home_only), NEXT);
        let edited = Seen {
            active: HOME,
            editing: true,
            ..sky
        };
        assert_eq!(view.choose(edited, NEXT, home_only), HOME);
    }

    #[test]
    fn a_houseboat_is_found_where_it_is_now() {
        /// The hull has carried the next lot 500 m along x.
        extern "system" fn moved(lot: u64, point: Option<&mut [f32; 3]>) {
            assert_eq!(lot, NEXT);
            point.unwrap()[0] -= 500.;
        }
        let mut view = town(f32::MAX);
        view.places.get_mut(&NEXT).unwrap().houseboat = true;
        view.on_houseboat = Some(moved);
        assert!(view.cover([550., 5., 10.]) && !view.cover([50., 5., 10.]));
        assert_eq!(view.choose(at(550.), HOME, home_only), NEXT);
        assert_eq!(view.choose(at(50.), NEXT, home_only), HOME);
    }

    #[test]
    fn only_the_shown_and_the_next_lot_are_left_to_the_live_frames() {
        let mut view = View {
            lots: town(1.),
            last_frame: Instant::now(),
            settling: None,
        };
        assert!(view.draws(HOME, HOME) && !view.draws(NEXT, HOME));
        let device = DeviceLoss::default();
        let since = view.settle(NEXT, &device);
        assert!(view.draws(NEXT, HOME) && !view.draws(FAR, HOME));
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(view.settle(NEXT, &device), since);
        // It loads anew on the device after a loss, with the whole limit.
        assert!(view.settle(NEXT, &DeviceLoss::default()) > since);

        // A request for such a lot leaves it pending for the next live frame.
        let details = Mutex::new(LotDetails::new([HOME, NEXT, FAR], HOME));
        let claim = |lot| details.lock().unwrap().next_frame(lot);
        let left = |view, request| super::super::left_to_live_frames(view, &details, request, HOME);
        let request = claim(HOME).unwrap();
        assert_eq!(claim(HOME), None);
        assert!(left(Some(&view), request));
        let request = claim(HOME).unwrap();
        // Before the first live frame there is nothing to leave it to.
        assert!(!left(None, request));
        assert_eq!(claim(HOME), None);
        details
            .lock()
            .unwrap()
            .finish_frame(request, Status::Complete);
        details.lock().unwrap().set_priority(FAR, 1);
        assert!(!left(Some(&view), claim(FAR).unwrap()));
    }

    fn home_only(lot: u64) -> u32 {
        if lot == HOME {
            2
        } else {
            0
        }
    }

    #[test]
    fn the_lot_under_the_camera_is_shown_and_the_street_belongs_to_home() {
        let mut view = town(f32::MAX);
        assert_eq!(view.choose(at(10.), HOME, home_only), HOME);
        assert_eq!(view.choose(at(41.), HOME, home_only), NEXT);
        assert_eq!(view.choose(at(39.), NEXT, home_only), HOME);
        assert_eq!(view.choose(at(1010.), HOME, home_only), FAR);
        // A household Sim's lot counts less than the home.
        let sims = |lot| [0, 2, 0, 1][lot as usize];
        assert_eq!(view.choose(at(500.), FAR, sims), HOME);
    }

    #[test]
    fn after_a_move_the_old_home_gives_way() {
        let mut view = town(f32::MAX);
        let moved = |lot| if lot == FAR { 2 } else { 0 };
        assert_eq!(view.choose(at(-5.), HOME, moved), FAR);
    }

    #[test]
    fn without_priorities_the_nearest_lot_in_range_is_shown_or_nothing_changes() {
        let mut view = town(f32::MAX);
        assert_eq!(view.choose(at(29.), HOME, |_| 0), HOME);
        assert_eq!(view.choose(at(32.), HOME, |_| 0), NEXT);
        // 30.1 m lies 0.2 m nearer to the next lot, which the shown one outweighs.
        assert_eq!(view.choose(at(30.1), HOME, |_| 0), HOME);
        assert_eq!(view.choose(at(30.1), NEXT, |_| 0), NEXT);
        assert_eq!(view.choose(at(500.), NEXT, |_| 0), NEXT);
    }

    #[test]
    fn an_edited_lot_or_an_active_houseboat_stays_whatever_the_camera_sees() {
        let mut view = town(f32::MAX);
        let mut seen = Seen {
            active: HOME,
            editing: true,
            ..at(50.)
        };
        assert_eq!(view.choose(seen, HOME, home_only), HOME);
        seen.editing = false;
        assert_eq!(view.choose(seen, HOME, home_only), NEXT);
        view.places.get_mut(&HOME).unwrap().houseboat = true;
        assert_eq!(view.choose(seen, NEXT, home_only), HOME);
    }

    #[test]
    fn a_flight_changes_nothing_until_the_camera_slows_down() {
        let mut view = town(1.);
        assert_eq!(view.choose(at(10.), HOME, home_only), HOME);
        for step in 1..=99 {
            let x = 10. + 10. * step as f32;
            assert_eq!(view.choose(at(x), HOME, home_only), HOME, "{x}");
        }
        for _ in 1..SPEEDS {
            assert_eq!(view.choose(at(1000.), HOME, home_only), HOME);
        }
        assert_eq!(view.choose(at(1000.), HOME, home_only), FAR);
        // The start of the next flight keeps the lot that is still loading.
        assert_eq!(view.choose(at(900.), HOME, home_only), FAR);
    }

    #[test]
    fn a_refused_lot_is_not_tried_again_before_another_choice() {
        let mut view = town(f32::MAX);
        assert_eq!(view.choose(at(50.), HOME, home_only), NEXT);
        view.refuse(NEXT);
        assert_eq!(view.choose(at(50.), HOME, home_only), HOME);
        assert_eq!(view.choose(at(10.), HOME, home_only), HOME);
        assert_eq!(view.choose(at(50.), HOME, home_only), NEXT);
    }

    /// Flies the window over the lots of the saved world and stops above each
    /// of them. Prints times and memory; `OPENHOOD_VIEW_LOT_IMAGES` names a
    /// directory for the pictures of the window before and after each switch.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE, OPENHOOD_DETAIL_LOTS (hex instances) and a GPU"]
    fn a_flight_shows_each_lot_the_camera_stops_at() -> Result<()> {
        use super::super::{sims::portrait::readback, LastView, INSTALLED_SCENE_TEST};
        use oh_render::preview::{RenderTarget, SceneLight};
        use oh_ui::lot_data::structures::RoofVisibility;
        use std::thread;

        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        const PACE: Duration = Duration::from_millis(16);
        const SIZE: [u32; 2] = [1280, 720];
        let _test = INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let stops = std::env::var("OPENHOOD_DETAIL_LOTS").context("set OPENHOOD_DETAIL_LOTS")?;
        let images = std::env::var_os("OPENHOOD_VIEW_LOT_IMAGES").map(std::path::PathBuf::from);
        let game = Path::new(&game);
        let start = SavedLotSelection::open(Path::new(&save))?;
        let home = start.key.instance;
        let selections: BTreeMap<_, _> = start
            .world_lots()?
            .into_iter()
            .map(|key| {
                let world = start.world.clone();
                (key.instance, SavedLotSelection { world, key })
            })
            .collect();
        let mut gpu = SavedSceneRenderer::open()?;
        gpu.open_now(game, &start, None)?;
        while gpu.draw(game, &start, None)?.status.pending_resources != 0 {}
        let surface = window::Surface::new(home, display);
        surface.lock().image = Some((
            RenderTarget::new(&gpu.device, SIZE),
            eframe::egui::TextureId::default(),
        ));
        gpu.window = Some(surface.clone());
        gpu.detail_target = None;

        let mut view = View::with_places(game, &selections, home);
        let details = Mutex::new(LotDetails::new(selections.keys().copied(), home));
        assert!(details.lock().unwrap().set_priority(home, 2));
        let kept = photo_queue::Kept::default();
        let center = |view: &View, lot: u64| {
            let place = view.lots.places[&lot];
            let (sin, cos) = place.heading.sin_cos();
            let [x, z] = place.size.map(|side| side * 0.5);
            [
                place.origin[0] + cos * x + sin * z,
                place.origin[1],
                place.origin[2] - sin * x + cos * z,
            ]
        };
        let memory = |gpu: &SavedSceneRenderer, what: &str| -> Result<()> {
            let process = crate::process_memory::ProcessMemory::sample()?;
            let gpu_bytes = gpu.device.generate_allocator_report();
            eprintln!(
                "{what}: {} lots open, process {} MiB, GPU {} MiB",
                gpu.lots.len(),
                process.private_commit_bytes >> 20,
                gpu_bytes.map_or(0, |report| report.total_allocated_bytes) >> 20,
            );
            Ok(())
        };
        let mut shown = home;
        let mut from = center(&view, home);
        memory(&gpu, "home")?;
        let stops = stops
            .split_whitespace()
            .map(|lot| u64::from_str_radix(lot, 16));
        for stop in [Ok(home)].into_iter().chain(stops).chain([Ok(home)]) {
            let stop = stop?;
            let to = center(&view, stop);
            // Before the switch, the frame of the switch, after it.
            let mut frames: [Vec<Duration>; 3] = Default::default();
            let mut switched = None;
            let mut before = None;
            let mut arrived = None;
            for step in 1.. {
                let begin = Instant::now();
                // Two seconds of flight, then the camera rests.
                let part = (step as f32 / 120.).min(1.);
                let target: [f32; 3] =
                    std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * part);
                if part == 1. {
                    arrived.get_or_insert(begin);
                }
                let eye = [target[0] + 34., target[1] + 26., target[2] + 34.];
                let seen = Seen {
                    seconds: PACE.as_secs_f32(),
                    pose: SavedCameraView { eye, target },
                    target: Some(target),
                    ..Default::default()
                };
                gpu.advance_loading(game, &selections, None);
                let was = shown;
                shown = view.follow(
                    &mut gpu,
                    (seen, shown),
                    (&details, &kept),
                    (game, &selections, None),
                );
                // The window's own camera, in the coordinates of its lot. After
                // a switch it must have been carried over.
                let (_, lot, _) = &gpu.lots[&shown];
                let local = |point: [f32; 3]| {
                    let point = lot.particle_position(point, false);
                    point
                        .map(glam::Vec3::from_array)
                        .context("place the camera")
                };
                let mut camera = lot.start;
                camera.aim_at(local(eye)?, local(target)?);
                {
                    let mut viewport = surface.lock();
                    if was != shown {
                        let carried = viewport.camera.context("the camera was lost")?;
                        ensure!(
                            carried.eye.distance(camera.eye) < 0.05,
                            "the camera moved from {:?} to {:?}",
                            camera.eye,
                            carried.eye
                        );
                    }
                    viewport.camera = Some(camera);
                    viewport.free_camera = true;
                }
                gpu.last_view = Some(LastView {
                    lot: shown,
                    door_rule: 0,
                    camera: None,
                    focus: None,
                    live_view: None,
                    roofs: RoofVisibility::ExteriorOnly,
                    light: SceneLight::default(),
                    settings: Default::default(),
                });
                ensure!(gpu.redraw()?, "the window was not drawn");
                ensure!(gpu.detail_target.is_none(), "drew a lot nobody sees");
                let phase = match (was == shown, switched) {
                    (false, _) => 1,
                    (true, None) => 0,
                    (true, Some(_)) => 2,
                };
                frames[phase].push(begin.elapsed());
                let picture = |gpu: &SavedSceneRenderer| -> Result<Vec<u8>> {
                    let viewport = surface.lock();
                    let (target, _) = viewport.image.as_ref().context("no window image")?;
                    readback((&gpu.device, &gpu.queue), target)
                };
                if part == 1. && before.is_none() {
                    before = Some((shown, picture(&gpu)?));
                }
                if let Some(arrived) = arrived.filter(|_| shown == stop) {
                    let &mut (at, left) = switched.get_or_insert((arrived.elapsed(), 400));
                    switched = Some((at, left - 1));
                    if left > 0 {
                        thread::sleep(PACE.saturating_sub(begin.elapsed()));
                        continue;
                    }
                    let (first, before) = before.context("no picture at the arrival")?;
                    let after = picture(&gpu)?;
                    ensure!(
                        first == stop || before != after,
                        "the picture did not change"
                    );
                    eprintln!("{stop:016X} shown {at:.1?} after the arrival");
                    for (what, frames) in ["before", "switch", "after"].iter().zip(&mut frames) {
                        frames.sort_unstable();
                        eprintln!(
                            "  {what}: {} frames, median {:.1?}, longest {:.1?}",
                            frames.len(),
                            frames.get(frames.len() / 2),
                            &frames[frames.len().saturating_sub(4)..],
                        );
                    }
                    if let Some(images) = &images {
                        for (name, pixels) in [("before", before), ("after", after)] {
                            image::save_buffer(
                                images.join(format!("{stop:016X}-{name}.png")),
                                &pixels,
                                SIZE[0],
                                SIZE[1],
                                image::ColorType::Rgba8,
                            )?;
                        }
                    }
                    break;
                }
                ensure!(
                    arrived.map_or(true, |at| at.elapsed() < Duration::from_secs(120)),
                    "{stop:016X} is not shown"
                );
                thread::sleep(PACE.saturating_sub(begin.elapsed()));
            }
            memory(&gpu, "  there")?;
            // The home is kept by its priority, every other lot is given back.
            ensure!(
                gpu.lots.keys().all(|&lot| lot == home || lot == shown),
                "lots left open: {:X?}",
                gpu.lots.keys()
            );
            from = to;
        }

        // An edit of the shown home takes its reflection again.
        let budget = gpu.object_budget;
        for bytes in [super::super::ASSET_BUDGET as u64, budget] {
            let (_, lot, _) = gpu.lots.get_mut(&shown).context("no lot is shown")?;
            lot.set_object_gpu_budget(bytes);
            let mut rounds = Vec::new();
            for _ in 0..4 {
                let (_, lot, _) = gpu.lots.get_mut(&shown).context("no lot is shown")?;
                let mut hidden = oh_world::lot_weather::Snapshot::default();
                hidden.environment.show_exterior = 0;
                lot.set_weather(hidden);
                lot.set_weather(Default::default());
                let mut frames = Vec::new();
                for _ in 0..60 {
                    let begin = Instant::now();
                    ensure!(gpu.redraw()?, "the window was not drawn");
                    frames.push(begin.elapsed());
                    thread::sleep(PACE.saturating_sub(begin.elapsed()));
                }
                rounds.push(frames);
            }
            // The first round also changes the budget.
            for mut frames in rounds.into_iter().skip(1) {
                frames.sort_unstable();
                eprintln!(
                    "reflection again, {} MiB: median {:.1?}, longest {:.1?}",
                    bytes >> 20,
                    frames[frames.len() / 2],
                    &frames[frames.len() - 7..],
                );
            }
            memory(&gpu, "  after it")?;
        }

        // The followed Sim is on another lot: the window's camera goes there.
        let other = *selections.keys().find(|&&lot| lot != home).unwrap();
        let place = center(&view, other);
        surface.lock().follow_away(1, place);
        for _ in 0..2 {
            ensure!(gpu.redraw()?, "the window was not drawn");
            let viewport = surface.lock();
            ensure!(viewport.on_sim() == Some(place));
            let (_, lot, _) = &gpu.lots[&shown];
            let camera = viewport.camera.context("the camera was lost")?;
            let (_, target) = lot
                .camera_world_pose(&camera.view(SIZE)?)
                .context("place the camera in the world")?;
            let middle = glam::Vec3::from(place) + glam::Vec3::Y * window::BODY_MIDDLE;
            ensure!(
                middle.distance(target.into()) < 0.05,
                "the camera looks at {target:?} instead of {middle}"
            );
        }

        // The Sim stands inside that lot at its edge, the middle of its model
        // outside. The lot is shown and stays, although the model is there now.
        let edge = {
            let place = view.lots.places[&other];
            let (sin, cos) = place.heading.sin_cos();
            move |x: f32| {
                let z = place.size[1] * 0.5;
                let [x0, y0, z0] = place.origin;
                [x0 + cos * x + sin * z, y0, z0 - sin * x + cos * z]
            }
        };
        surface.lock().follow_away(1, edge(0.02));
        let mut model = None;
        let mut stays = 0;
        let begin = Instant::now();
        while stays < 200 {
            ensure!(
                begin.elapsed() < Duration::from_secs(120),
                "{other:016X} is not shown"
            );
            gpu.last_view = Some(LastView {
                lot: shown,
                door_rule: 0,
                camera: None,
                focus: model,
                live_view: None,
                roofs: RoofVisibility::ExteriorOnly,
                light: SceneLight::default(),
                settings: Default::default(),
            });
            ensure!(gpu.redraw()?, "the window was not drawn");
            let (pose, sim) = {
                let viewport = surface.lock();
                let (_, lot, _) = &gpu.lots[&shown];
                let camera = viewport.camera.context("the camera was lost")?;
                let (eye, target) = lot
                    .camera_world_pose(&camera.view(SIZE)?)
                    .context("place the camera in the world")?;
                (SavedCameraView { eye, target }, viewport.on_sim())
            };
            let (pose, target) = looked_at(Some((pose, sim)), None, |_| None, |_| false).unwrap();
            let seen = Seen {
                seconds: PACE.as_secs_f32(),
                pose,
                target,
                ..Default::default()
            };
            gpu.advance_loading(game, &selections, None);
            shown = view.follow(
                &mut gpu,
                (seen, shown),
                (&details, &kept),
                (game, &selections, None),
            );
            if stays > 0 {
                ensure!(shown == other, "the window left the lot of the Sim");
            }
            stays += usize::from(shown == other);
            model = if shown == other {
                let (_, lot, _) = &gpu.lots[&shown];
                let center = lot.particle_position(edge(-0.05), false);
                Some(super::super::sims::Focus {
                    center: glam::Vec3::from(center.context("place the model")?),
                    level: lot.levels[0].id,
                })
            } else {
                None
            };
            thread::sleep(PACE);
        }

        // On its way again and then gone: the view of the game comes back,
        // although the game's own camera has not moved.
        for (place, follows) in [(Some(edge(0.02)), true), (None, false), (None, false)] {
            surface.lock().sim_place = place;
            if let Some(last) = &mut gpu.last_view {
                (last.lot, last.focus) = (shown, None);
            }
            ensure!(gpu.redraw()?, "the window was not drawn");
            let viewport = surface.lock();
            ensure!((viewport.free_camera, viewport.on_sim()) == (follows, place));
        }
        let (_, lot, _) = &gpu.lots[&shown];
        let camera = surface.lock().camera.context("the camera was lost")?;
        ensure!(camera.eye == lot.start.eye, "the window kept its own view");
        Ok(())
    }

    #[test]
    fn a_turned_lot_is_measured_along_its_own_axes() {
        let place = Place {
            origin: [100., 0., 50.],
            heading: std::f32::consts::FRAC_PI_2,
            size: [10., 30.],
            houseboat: false,
        };
        // Local x runs along world -z, local z along world x.
        assert!(place.outside([129., 0., 41.]) < 1e-3);
        assert!((place.outside([133., 0., 45.]) - 3.).abs() < 1e-3);
        assert!((place.outside([110., 0., 54.]) - 4.).abs() < 1e-3);
    }
}
