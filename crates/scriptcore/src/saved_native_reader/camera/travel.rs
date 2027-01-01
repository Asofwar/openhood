//! Main controller eye and target movement. A long pan uses a second
//! trajectory for the minimum eye elevation. Orbit changes have their
//! own timer and keep following the moving centre.
use super::{
    super::{ground_height, lot_queries, Reader},
    apply_pose, disable_object_follow, map, roof, transition, SavedCameraView, READERS,
};
use crate::saved_camera::CameraRaise;

fn horizontal(a: [f32; 3], b: [f32; 3]) -> f32 {
    let x = a[0] - b[0];
    let z = a[2] - b[2];
    (x * x + z * z).sqrt()
}

fn ease(fraction: f32, power: f32) -> f32 {
    (1. - (1. - f64::from(fraction.clamp(0., 1.))).powf(f64::from(power))) as f32
}

#[derive(Debug, Clone, Copy)]
struct Lift {
    height: f32,
    up_until: f32,
    down_from: f32,
    rise: f32,
    fall: f32,
}

impl Lift {
    fn new(start: f32, end: f32, excess: f32, duration: f32, settings: &[f32]) -> Option<Self> {
        let height = (settings[81] + excess * settings[82]).min(settings[83]);
        if settings[84] <= 0. || settings[85] <= 0. {
            return None;
        }
        let rise = (height - start).max(0.) / settings[84];
        let fall = (height - end).max(0.) / settings[85];
        let scale = if rise + fall > duration {
            duration / (rise + fall)
        } else {
            1.
        };
        Some(Self {
            height: height * scale,
            up_until: rise * scale,
            down_from: duration - fall * scale,
            rise: settings[86],
            fall: settings[87],
        })
    }
    fn at(self, elapsed: f32, duration: f32, start: f32, end: f32) -> f32 {
        if elapsed <= self.up_until && self.up_until > 0. {
            start + (self.height - start) * ease(elapsed / self.up_until, self.rise)
        } else if elapsed > self.down_from && self.down_from < duration {
            self.height
                + (end - self.height)
                    * ease(
                        (elapsed - self.down_from) / (duration - self.down_from),
                        self.fall,
                    )
        } else {
            self.height
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(in crate::saved_native_reader) struct Travel {
    from: SavedCameraView,
    to: SavedCameraView,
    elapsed: f32,
    duration: f32,
    lift: Option<Lift>,
    /// The request placed the eye too, or the move goes over the terrain.
    /// Otherwise the eye only keeps its offset from the target.
    carries_eye: bool,
    /// What `from` and `to` contain for a roof below them.
    raised: [CameraRaise; 2],
    /// How far the player's view of the sky has its target from the orbit
    /// centre. `from` and `to` contain it.
    sky: [f32; 3],
}

impl Travel {
    /// A request for the orbit during a move ends together with the move.
    pub(super) fn remaining(&self) -> f32 {
        self.duration - self.elapsed
    }

    pub(super) fn carries_eye(&self) -> bool {
        self.carries_eye
    }

    /// The player has turned or zoomed the view to `pose`. The target goes on to
    /// its end, and the eye stays beside it as it is now.
    pub(super) fn keep_orbit(&mut self, pose: SavedCameraView, centre: [f32; 3]) {
        let shown = self.sample(0.).target;
        let shift: [f32; 3] = std::array::from_fn(|i| pose.target[i] - shown[i]);
        for view in [&mut self.from, &mut self.to] {
            view.target = std::array::from_fn(|i| view.target[i] + shift[i]);
            view.eye = std::array::from_fn(|i| view.target[i] + (pose.eye[i] - pose.target[i]));
        }
        self.sky = std::array::from_fn(|i| pose.target[i] - centre[i]);
        self.lift = None;
        self.carries_eye = false;
    }

    /// The end with the orbit centre as its target.
    fn end_orbit(&self) -> SavedCameraView {
        SavedCameraView {
            eye: self.to.eye,
            target: std::array::from_fn(|i| self.to.target[i] - self.sky[i]),
        }
    }

    fn amount(&self) -> f32 {
        if self.elapsed >= self.duration || self.duration <= 0. {
            1.
        } else {
            ease(self.elapsed / self.duration, 3.)
        }
    }

    /// What the last sample contains for a roof.
    fn raise(&self) -> CameraRaise {
        let [from, to] = self.raised;
        let amount = self.amount();
        if amount >= 1. {
            return to;
        }
        CameraRaise {
            height: from.height + (to.height - from.height) * amount,
            speed: 0.,
        }
    }

    fn sample(&mut self, seconds: f32) -> SavedCameraView {
        self.elapsed += seconds;
        if self.elapsed >= self.duration || self.duration <= 0. {
            return self.to;
        }
        let amount = self.amount();
        let interpolate = |a: [f32; 3], b: [f32; 3]| {
            std::array::from_fn::<_, 3, _>(|i| a[i] + (b[i] - a[i]) * amount)
        };
        let mut eye = interpolate(self.from.eye, self.to.eye);
        if let Some(lift) = self.lift {
            eye[1] = eye[1].max(lift.at(
                self.elapsed,
                self.duration,
                self.from.eye[1],
                self.to.eye[1],
            ));
        }
        SavedCameraView {
            eye,
            target: interpolate(self.from.target, self.to.target),
        }
    }
}

fn elevation(reader: &Reader, package: Option<&oh_dbpf::Package>, p: [f32; 3]) -> Option<f32> {
    let ground = package
        .and_then(|data| ground_height(reader, data, p[0], p[2]))
        .or_else(|| reader.routing.as_ref()?.heightmap.sample_height(p[0], p[2]))?;
    let sea = reader.routing.as_ref()?.sea_level;
    Some(sea.map_or(ground, |sea| sea.max(ground)))
}

fn over_lot(reader: &Reader, package: Option<&oh_dbpf::Package>, eye: [f32; 3]) -> bool {
    lot_queries::with_world(reader, package, |world| {
        Ok(world.lot_containing(eye[0], eye[2])?.is_some())
    })
    .unwrap_or(false)
}

/// How far a view goes up to keep `floor` under it. `ratio` is the part that
/// the target has in the height that is compared.
fn rise(floor: f32, ratio: f32, view: &SavedCameraView) -> f32 {
    let y = (view.target[1] * ratio + view.eye[1] * (1. - ratio)).min(view.eye[1]);
    (floor - y).max(0.)
}

fn clamp_view(
    reader: &Reader,
    package: Option<&oh_dbpf::Package>,
    t: &[f32],
    align_target: bool,
    view: &mut SavedCameraView,
) -> Option<bool> {
    let distance = transition::separation(view.eye, view.target);
    if distance <= 0. || !distance.is_finite() {
        return None;
    }
    let map = distance + 2. > t[52];
    let zoom = if reader.camera_controls.plop {
        distance.min(t[52])
    } else if map {
        t[52]
    } else {
        distance.min(t[51])
    };
    for i in 0..3 {
        view.eye[i] = view.target[i] - (view.target[i] - view.eye[i]) * (zoom / distance);
    }
    let floor = elevation(reader, package, view.eye);
    if align_target {
        if let Some(height) = elevation(reader, package, view.target) {
            let delta = height + t[45] - view.target[1];
            view.target[1] += delta;
            view.eye[1] += delta;
        }
    }
    if let Some(height) = floor {
        // `kMainTargetToPositionHeightRatioLot` and `…Terrain`. Water does not
        // count as a lot.
        let ratio = if map {
            0.
        } else {
            t[if over_lot(reader, package, view.eye) {
                89
            } else {
                88
            }]
        };
        let correction = rise(height + t[46], ratio, view);
        view.eye[1] += correction;
        view.target[1] += correction;
    }
    Some(map)
}

/// The centre of a view of an object that is followed. `sight` leads from the
/// centre to the eye. As in the original, a camera that is not locked looks
/// above the origin of the object, and the ground raises eye and centre together.
/// It starts from the object each time, so a hill leaves no trace. The height
/// for a roof comes on top. What a lot under the eye adds goes on by `seconds`,
/// so the view does not jump at the edge of the lot.
pub(super) fn follow_centre(
    reader: &mut Reader,
    object: [f32; 3],
    sight: [f32; 3],
    seconds: f32,
) -> [f32; 3] {
    let Some(t) = reader
        .camera_tuning
        .get(&0)
        .map(|t| t.values.as_slice())
        .filter(|t| t.len() == 95)
    else {
        return object;
    };
    let free = !reader.camera_controls.locked;
    let mut target = object;
    if free {
        target[1] += t[45];
    }
    let eye = std::array::from_fn(|i| target[i] + sight[i]);
    // The floors that are shown count, so that a Sim in a basement stays in view.
    let view = SavedCameraView { eye, target };
    let ground = super::super::ambience::eye_ground(reader, &view);
    let floor = ground.map_or(f32::NEG_INFINITY, |ground| ground + t[46]);
    // The map and a locked camera do not ask for a lot. What the lot has added
    // goes away by the same spring there, and comes back by it.
    let lots = free && !reader.camera_map;
    let terrain = rise(floor, if lots { t[88] } else { 0. }, &view);
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let more = if lots && over_lot(reader, package.as_deref(), eye) {
        rise(floor, t[89], &view) - terrain
    } else {
        0.
    };
    let spring = [t[71], t[72], t[90]];
    target[1] += terrain;
    if let Some(follow) = reader.camera_follow.as_mut() {
        let lot = match follow.lot {
            Some(lot) => lot.toward(more, spring, seconds),
            None => CameraRaise {
                height: more,
                speed: 0.,
            },
        };
        follow.lot = Some(lot);
        target[1] += lot.height;
    }
    target
}

/// Moves the end of a running move to where the followed object is now. The
/// view does not jump to an object that walks on during the move.
pub(super) fn redirect_to(reader: &mut Reader, target: [f32; 3], seconds: f32) -> bool {
    let Some(mut travel) = reader.camera_travel else {
        return false;
    };
    let mut end = travel.end_orbit();
    let sight = std::array::from_fn(|i| end.eye[i] - end.target[i]);
    end.target = follow_centre(reader, target, sight, seconds);
    end.eye = std::array::from_fn(|i| end.target[i] + sight[i]);
    let raise = roof::go_on(reader, travel.raised[1], &end, seconds);
    end.eye[1] += raise.height;
    end.target[1] += raise.height;
    end.target = std::array::from_fn(|i| end.target[i] + travel.sky[i]);
    travel.to = end;
    travel.raised[1] = raise;
    reader.camera_travel = Some(travel);
    true
}

pub(super) fn step_follow(
    reader: &mut Reader,
    [from, to]: [SavedCameraView; 2],
    raised: [CameraRaise; 2],
) -> bool {
    let Some(&duration) = reader.camera_tuning.get(&0).and_then(|t| t.values.get(93)) else {
        return false;
    };
    if !duration.is_finite() || duration <= 0. {
        return false;
    }
    if reader.camera_travel.is_some_and(|p| {
        [0, 2]
            .into_iter()
            .all(|i| (p.to.target[i] - to.target[i]).abs() <= 1. / 65536.)
    }) {
        return true;
    }
    reader.camera_travel = Some(Travel {
        from,
        to,
        duration,
        elapsed: 0.,
        lift: None,
        carries_eye: false,
        raised,
        sky: [0.; 3],
    });
    true
}

#[cfg(all(test, native_stubs))]
pub(super) fn end(reader: &Reader) -> Option<SavedCameraView> {
    reader.camera_travel.map(|travel| travel.to)
}

/// Changes where a move of the eye ends instead of starting an orbit curve.
/// `None` when the running move does not carry the eye.
pub(super) fn redirect(
    reader: &mut Reader,
    package: Option<&oh_dbpf::Package>,
    [zoom, pitch, yaw]: [f32; 3],
) -> Option<bool> {
    let mut travel = reader.camera_travel.filter(|t| t.carries_eye)?;
    let tuning = reader
        .camera_tuning
        .get(&0)
        .filter(|t| t.values.len() == 95)?;
    let mut end = transition::Transition::default();
    let to = &mut travel.to;
    let raised = travel.raised[1].height;
    to.eye[1] -= raised;
    to.target[1] -= raised;
    if !end.lerp(*to, tuning, reader.camera_map, [zoom, pitch, yaw, 0.]) {
        return None;
    }
    to.eye = end.take_end(to.target)?;
    let t = tuning.values.as_slice();
    let map = clamp_view(reader, package, t, !reader.camera_controls.locked, to)?;
    travel.raised[1] = if map {
        Default::default()
    } else {
        roof::raise_end(reader, t, to)
    };
    if travel.lift.is_some() {
        let extra = horizontal(travel.from.eye, to.eye) - t[78];
        travel.duration = t[79] + extra * t[80];
        travel.lift = Lift::new(travel.from.eye[1], to.eye[1], extra, travel.duration, t);
    }
    reader.camera_travel = Some(travel);
    Some(map)
}

pub(crate) fn request(eye: Option<[f32; 3]>, target: [f32; 3], duration: f32, swing: bool) {
    schedule(eye, target, duration, swing, false)
}
pub(super) fn to_follow(target: [f32; 3], duration: f32) {
    schedule(None, target, duration, true, true)
}

fn schedule(eye: Option<[f32; 3]>, target: [f32; 3], duration: f32, swing: bool, following: bool) {
    if !duration.is_finite()
        || !target
            .iter()
            .chain(eye.iter().flatten())
            .all(|v| v.is_finite())
    {
        return;
    }
    let places_eye = eye.is_some();
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let (handle, from, to) = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        if reader.camera_controls.locked {
            return;
        }
        // The follow that the player may have left ends below in any case.
        super::take_player_view(reader);
        let Some(current) = reader.applied_camera else {
            return;
        };
        super::count_request(reader);
        let centre = reader.camera_transition.centre(current);
        let prior = reader.camera_travel.map_or(
            SavedCameraView {
                eye: current.eye,
                target: centre,
            },
            |travel| travel.end_orbit(),
        );
        if reader.camera_travel.is_some()
            && [0, 2]
                .into_iter()
                .all(|i| (prior.target[i] - target[i]).abs() <= 1. / 65536.)
        {
            return;
        }
        let from = SavedCameraView {
            eye: current.eye,
            target: if swing { current.target } else { centre },
        };
        let eye = eye.unwrap_or_else(|| {
            std::array::from_fn(|i| (target[i] + prior.eye[i]) - prior.target[i])
        });
        (reader.handle, from, SavedCameraView { eye, target })
    };
    // A stop notification can replace the active world or the follow target.
    if !following {
        disable_object_follow();
    }
    let changed = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut().filter(|r| r.handle == handle) else {
            return;
        };
        let Some(t) = reader
            .camera_tuning
            .get(&0)
            .map(|t| t.values.as_slice())
            .filter(|t| t.len() == 95)
        else {
            return;
        };
        let mut to = to;
        let Some(mode) = clamp_view(reader, package.as_deref(), t, !following, &mut to) else {
            return;
        };
        let raise = if mode || following && reader.camera_map {
            Default::default()
        } else {
            roof::raise_end(reader, t, &mut to)
        };
        let mut duration = duration;
        let (mut lift, mut carries_eye) = (None, places_eye);
        if !reader.camera_map && horizontal(from.target, to.target) > t[78] {
            let extra = horizontal(from.eye, to.eye) - t[78];
            duration = t[79] + extra * t[80];
            carries_eye = true;
            if duration > 0. {
                lift = Lift::new(from.eye[1], to.eye[1], extra, duration, t);
            }
        }
        if duration < 0. || !duration.is_finite() {
            return;
        }
        reader.camera_travel = Some(Travel {
            from,
            to,
            elapsed: 0.,
            duration,
            lift,
            carries_eye,
            raised: [roof::held(reader), raise],
            sky: [0.; 3],
        });
        reader.camera_transition.clear_sky();
        // A follow leaves the mode to the orbit, which can be on its way down.
        let mode = if following { reader.camera_map } else { mode };
        let changed = reader.camera_map != mode;
        reader.camera_map = mode;
        changed.then_some(mode)
    };
    if let Some(enabled) = changed {
        map::notify_mode(enabled);
    }
}

pub(crate) fn finish() {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            if let Some(travel) = reader.camera_travel.as_mut() {
                if travel.duration > 0. {
                    travel.elapsed = travel.duration - 0.001;
                }
            }
            reader.camera_transition.finish();
        }
    }
}

pub(in crate::saved_native_reader) fn advance(reader: &mut Reader, seconds: f32) -> Option<bool> {
    let mut path = reader.camera_travel.take()?;
    let previous = reader.applied_camera?;
    let next = path.sample(seconds);
    if !apply_pose(reader, next.eye, next.target) {
        return None;
    }
    roof::hold(reader, path.raise());
    if path.elapsed < path.duration {
        reader.camera_travel = Some(path);
    }
    let max = *reader.camera_tuning.get(&0)?.values.get(51)?;
    let at_limit =
        |view: SavedCameraView| (transition::separation(view.eye, view.target) - max).abs() <= 0.01;
    let now = at_limit(next);
    (at_limit(previous) != now).then_some(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eye_and_target_share_a_clock_and_end_at_the_requested_pose() {
        let from = SavedCameraView {
            eye: [0., 2., 0.],
            target: [0.; 3],
        };
        let to = SavedCameraView {
            eye: [8., 2., 0.],
            target: [8., 0., 0.],
        };
        let mut path = Travel {
            from,
            to,
            elapsed: 0.,
            duration: 2.,
            lift: None,
            carries_eye: true,
            raised: Default::default(),
            sky: [0.; 3],
        };
        let sample = path.sample(1.);
        assert_eq!(sample.eye, [7., 2., 0.]);
        assert_eq!(sample.target, [7., 0., 0.]);
        assert_eq!(path.sample(1.).eye, to.eye);
    }
    #[test]
    fn elevation_envelope_does_not_move_the_aim_point() {
        let from = SavedCameraView {
            eye: [0., 2., 0.],
            target: [0.; 3],
        };
        let to = SavedCameraView {
            eye: [80., 2., 0.],
            target: [80., 0., 0.],
        };
        let lift = Lift {
            height: 10.,
            up_until: 1.,
            down_from: 3.,
            rise: 2.,
            fall: 2.,
        };
        let mut travel = Travel {
            from,
            to,
            duration: 4.,
            elapsed: 0.,
            lift: Some(lift),
            carries_eye: true,
            raised: Default::default(),
            sky: [0.; 3],
        };
        assert_eq!(travel.sample(0.5).eye[1], 8.);
        assert_eq!(travel.sample(1.5).target, [70., 0., 0.]);
        assert_eq!(travel.sample(2.).eye, to.eye);
    }
}
