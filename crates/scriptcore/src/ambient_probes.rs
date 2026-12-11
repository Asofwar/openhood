//! Listener inputs of the world ambient layers: values the mixer samples
//! from the world and the camera around the listeners, some every update
//! and some every few updates.

#![cfg_attr(not(native_stubs), allow(dead_code))]

/// Updates between two samples of the inputs that query the world area.
pub(crate) const AREA_PERIOD: u32 = 5;
/// Radius of the ocean sample around the focus point.
pub(crate) const OCEAN_RADIUS: f32 = 100.;
/// Side of one ocean sample cell.
pub(crate) const OCEAN_CELL: f32 = 4.;
/// Radius of the ring the `outside` input samples.
pub(crate) const OUTSIDE_RADIUS: f32 = 1.;
/// Camera distance from the focus point beyond which the view is outside.
pub(crate) const OUTSIDE_DISTANCE: f32 = 100.;
/// Radius of the ring the `outsidelot` input samples.
pub(crate) const OUTSIDE_LOT_RADIUS: f32 = 2.;
/// Depth under the sea surface at which `undersea` reaches one.
pub(crate) const UNDERSEA_DEPTH: f32 = 0.1;
/// Zoom range of a camera that has no own settings.
pub(crate) const ZOOM_RANGE: [f32; 2] = [2.5, 350.];
/// `zoomlevel` while a camera other than the game cameras is active.
pub(crate) const OTHER_CAMERA_ZOOM: f32 = 0.5;
/// Points of one sample ring: the centre and twelve on the circle.
pub(crate) const RING_POINTS: usize = 13;

/// What the probes ask of the world.
pub(crate) trait ProbeWorld {
    /// A basement level of the active lot is on screen.
    fn basement_shown(&self) -> bool;
    /// The point is in a room or under the ground.
    fn inside(&self, point: [f32; 3]) -> bool;
    /// The point lies on any lot.
    fn on_lot(&self, point: [f32; 3]) -> bool;
    /// Area in tiles of the room under the point; zero outdoors or off lots.
    fn room_size(&self, point: [f32; 3]) -> f32;
    /// Whether the ocean sample marks the cell centred on `x`, `z`.
    fn ocean_cell(&self, x: f32, z: f32) -> bool;
    /// Terrain height under a point, when the world has one there.
    fn ground(&self, x: f32, z: f32) -> Option<f32>;
    /// Height of the sea surface, when the world has a sea.
    fn sea_level(&self) -> Option<f32>;
    /// The point lies in a pond: the pond grid of the lot that holds it, or
    /// any world pond off lots.
    fn pond(&self, point: [f32; 3]) -> bool;
}

/// A circle of points around the focus listener, sampled every few
/// updates (the mixer's `water` and `pond` records).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area {
    /// Updates from one sample to the next; zero samples every update.
    pub(crate) period: u32,
    pub(crate) radius: f32,
    pub(crate) points: u32,
}

/// `water` as the installed records set it.
pub(crate) const WATER_AREA: Area = Area {
    period: 5,
    radius: 30.,
    points: 30,
};
/// `pond` as the installed records set it.
pub(crate) const POND_AREA: Area = Area {
    period: 5,
    radius: 5.,
    points: 20,
};

impl Area {
    /// The record's settings over the installed values for those it lacks.
    pub(crate) fn from_record(
        record: oh_formats::audio_layers::AreaProbe,
        installed: Area,
    ) -> Self {
        Self {
            period: record.update_period.unwrap_or(installed.period),
            radius: record.radius.unwrap_or(installed.radius),
            points: record.points.unwrap_or(installed.points),
        }
    }

    /// Share of the circle's points that pass `test`. The circle holds
    /// `points / 2` pairs, each pair at angles `i·step` and `(i + ½)·step`
    /// with `step = 2π / pairs`, at the centre's height; an odd point count
    /// loses its last point but still divides by the full count.
    pub(crate) fn share(&self, center: [f32; 3], test: impl Fn([f32; 3]) -> bool) -> f32 {
        let pairs = self.points / 2;
        if self.points == 0 || pairs == 0 {
            return 0.;
        }
        let step = std::f32::consts::TAU / pairs as f32;
        let at = |angle: f32| {
            [
                center[0] + self.radius * angle.cos(),
                center[1],
                center[2] + self.radius * angle.sin(),
            ]
        };
        let hits = (0..pairs)
            .flat_map(|i| [i as f32 * step, (i as f32 + 0.5) * step])
            .filter(|&angle| test(at(angle)))
            .count();
        hits as f32 / self.points as f32
    }
}

/// Share of the water circle whose terrain lies below the sea surface.
pub(crate) fn water(world: &impl ProbeWorld, area: Area, focus: [f32; 3]) -> f32 {
    let Some(sea) = world.sea_level() else {
        return 0.;
    };
    area.share(focus, |point| {
        world
            .ground(point[0], point[2])
            .is_some_and(|ground| sea > ground)
    })
}

/// Share of the pond circle that lies in ponds.
pub(crate) fn pond(world: &impl ProbeWorld, area: Area, focus: [f32; 3]) -> f32 {
    area.share(focus, |point| world.pond(point))
}

/// The active camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub(crate) eye: [f32; 3],
    pub(crate) target: [f32; 3],
    /// Zoom range of the active camera; `None` for a camera that is not one
    /// of the game cameras.
    pub(crate) zoom_range: Option<[f32; 2]>,
}

/// Curves of the mixer's `listener` record, by camera distance. A curve
/// the record lacks rises from (0, 0) to (1, 1).
#[derive(Clone, Debug)]
pub(crate) struct ListenerCurves {
    /// How far ahead of the eye the emitter listener sits.
    pub(crate) forward: oh_audio::ResponseCurve,
    /// Height of the emitter listener above the camera target.
    pub(crate) height: oh_audio::ResponseCurve,
    /// Shift of the focus listener along the view while the eye is not in a
    /// room.
    pub(crate) focus_shift: oh_audio::ResponseCurve,
}

/// The curve of a listener property the record does not define.
pub(crate) fn unit_curve() -> oh_audio::ResponseCurve {
    oh_audio::ResponseCurve::new(&[0., 0., 1., 1.]).expect("valid unit curve")
}

impl Default for ListenerCurves {
    fn default() -> Self {
        Self {
            forward: unit_curve(),
            height: unit_curve(),
            focus_shift: unit_curve(),
        }
    }
}

/// Points the ambience samples around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Listeners {
    /// Distributed layers gather their emitters around this point.
    pub(crate) emitters: [f32; 3],
    /// The camera eye.
    pub(crate) eye: [f32; 3],
    /// The point the camera looks at.
    pub(crate) focus: [f32; 3],
}

impl Listeners {
    /// Place the listeners for a camera. The emitter listener sits a curve
    /// distance ahead of the eye along the view, at the target height plus a
    /// curve; the focus listener is the target, moved along the view by a
    /// curve unless the eye is in a room. The focus starts where the scene
    /// ray along the view first meets the ground (`hit`), or at the target
    /// when it meets nothing.
    pub(crate) fn new(
        view: View,
        curves: &ListenerCurves,
        eye_in_room: bool,
        hit: Option<[f32; 3]>,
    ) -> Self {
        let offset: [f32; 3] = std::array::from_fn(|i| view.target[i] - view.eye[i]);
        let d = distance(view.eye, view.target);
        let v = if d > 0. {
            offset.map(|value| value / d)
        } else {
            [0.; 3]
        };
        let at = |curve: &oh_audio::ResponseCurve| curve.evaluate(d);
        let ahead = at(&curves.forward);
        let emitters = [
            view.eye[0] + ahead * v[0],
            view.target[1] + at(&curves.height),
            view.eye[2] + ahead * v[2],
        ];
        let shift = if eye_in_room {
            0.
        } else {
            at(&curves.focus_shift)
        };
        let base = hit.unwrap_or(view.target);
        let focus = std::array::from_fn(|i| base[i] + shift * v[i]);
        Self {
            emitters,
            eye: view.eye,
            focus,
        }
    }
}

/// The listener inputs between updates.
#[derive(Clone, Debug, Default)]
pub(crate) struct Probes {
    updates: u32,
    ocean: f32,
    outside_lot: f32,
    undersea: f32,
    /// `None` where the mixer has no such record: the input stays zero.
    water_area: Option<Area>,
    pond_area: Option<Area>,
    water: f32,
    pond: f32,
}

impl Probes {
    pub(crate) fn new(water_area: Option<Area>, pond_area: Option<Area>) -> Self {
        Self {
            water_area,
            pond_area,
            ..Self::default()
        }
    }

    /// Sample the world for one layer update and return every listener input.
    pub(crate) fn update(
        &mut self,
        world: &impl ProbeWorld,
        view: View,
        listeners: Listeners,
    ) -> [(&'static str, f32); 8] {
        if self.updates % AREA_PERIOD == 0 {
            self.ocean = ocean(world, listeners.focus);
            self.outside_lot = outside_lot(world, listeners.focus);
            self.undersea = undersea(world, listeners.eye);
        }
        let due = |area: Area| self.updates % area.period.max(1) == 0;
        if let Some(area) = self.water_area.filter(|&area| due(area)) {
            self.water = water(world, area, listeners.focus);
        }
        if let Some(area) = self.pond_area.filter(|&area| due(area)) {
            self.pond = pond(world, area, listeners.focus);
        }
        self.updates = self.updates.wrapping_add(1);
        [
            ("ocean", self.ocean),
            ("outside", outside(world, listeners)),
            ("outsidelot", self.outside_lot),
            ("roomsize", world.room_size(listeners.focus)),
            ("undersea", self.undersea),
            ("zoomlevel", zoom_level(view)),
            ("water", self.water),
            ("pond", self.pond),
        ]
    }
}

/// The centre and twelve points evenly spaced on a horizontal circle.
pub(crate) fn ring(center: [f32; 3], radius: f32) -> [[f32; 3]; RING_POINTS] {
    let mut points = [center; RING_POINTS];
    for (index, point) in points.iter_mut().enumerate().skip(1) {
        let angle = (index - 1) as f32 * std::f32::consts::TAU / 12.;
        point[0] += radius * angle.cos();
        point[2] += radius * angle.sin();
    }
    points
}

fn fraction_not(points: &[[f32; 3]], test: impl Fn([f32; 3]) -> bool) -> f32 {
    let hits = points.iter().filter(|&&point| test(point)).count();
    1. - hits as f32 / points.len() as f32
}

/// Share of the focus ring that is out of doors: zero while a basement is
/// shown, one when the camera is far from the focus point.
pub(crate) fn outside(world: &impl ProbeWorld, camera: Listeners) -> f32 {
    if world.basement_shown() {
        return 0.;
    }
    if distance(camera.eye, camera.focus) > OUTSIDE_DISTANCE {
        return 1.;
    }
    fraction_not(&ring(camera.focus, OUTSIDE_RADIUS), |point| {
        world.inside(point)
    })
}

/// Share of the focus ring that lies on no lot.
pub(crate) fn outside_lot(world: &impl ProbeWorld, focus: [f32; 3]) -> f32 {
    fraction_not(&ring(focus, OUTSIDE_LOT_RADIUS), |point| {
        world.on_lot(point)
    })
}

/// Share of the cells within the ocean radius of the focus point that the
/// world marks.
pub(crate) fn ocean(world: &impl ProbeWorld, focus: [f32; 3]) -> f32 {
    let steps = (OCEAN_RADIUS / OCEAN_CELL).ceil() as i32;
    let (mut cells, mut marked) = (0u32, 0u32);
    for i in -steps..=steps {
        for j in -steps..=steps {
            let (dx, dz) = (i as f32 * OCEAN_CELL, j as f32 * OCEAN_CELL);
            if dx * dx + dz * dz > OCEAN_RADIUS * OCEAN_RADIUS {
                continue;
            }
            cells += 1;
            marked += u32::from(world.ocean_cell(focus[0] + dx, focus[2] + dz));
        }
    }
    if cells == 0 {
        0.
    } else {
        marked as f32 / cells as f32
    }
}

/// Depth of the eye under the sea surface over [`UNDERSEA_DEPTH`], clamped
/// to `0..=1`, where the terrain under the eye lies below the sea.
pub(crate) fn undersea(world: &impl ProbeWorld, eye: [f32; 3]) -> f32 {
    let (Some(sea), Some(ground)) = (world.sea_level(), world.ground(eye[0], eye[2])) else {
        return 0.;
    };
    if ground >= sea {
        return 0.;
    }
    ((sea - eye[1]) / UNDERSEA_DEPTH).clamp(0., 1.)
}

/// One minus the camera distance over the zoom range. The minimum is not
/// subtracted and the result is not clamped, so the value stays just under
/// one when fully zoomed in and just under zero when fully zoomed out.
pub(crate) fn zoom_level(camera: View) -> f32 {
    let Some([min, max]) = camera.zoom_range else {
        return OTHER_CAMERA_ZOOM;
    };
    let range = max - min;
    if range == 0. {
        return OTHER_CAMERA_ZOOM;
    }
    1. - distance(camera.eye, camera.target) / range
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Flat {
        basement: bool,
        /// Points with `x` below this are in a room and on a lot.
        indoor_below_x: f32,
        sea_below_x: f32,
        ground: f32,
        sea: Option<f32>,
    }

    impl ProbeWorld for Flat {
        fn basement_shown(&self) -> bool {
            self.basement
        }
        fn inside(&self, point: [f32; 3]) -> bool {
            point[0] < self.indoor_below_x
        }
        fn on_lot(&self, point: [f32; 3]) -> bool {
            point[0] < self.indoor_below_x
        }
        fn room_size(&self, point: [f32; 3]) -> f32 {
            if self.inside(point) {
                12.
            } else {
                0.
            }
        }
        fn ocean_cell(&self, x: f32, _: f32) -> bool {
            x < self.sea_below_x
        }
        fn ground(&self, _: f32, _: f32) -> Option<f32> {
            Some(self.ground)
        }
        fn sea_level(&self) -> Option<f32> {
            self.sea
        }
        fn pond(&self, point: [f32; 3]) -> bool {
            point[0] < self.sea_below_x
        }
    }

    fn camera(eye: [f32; 3], focus: [f32; 3]) -> Listeners {
        Listeners {
            emitters: eye,
            eye,
            focus,
        }
    }

    fn view(eye: [f32; 3], target: [f32; 3]) -> View {
        View {
            eye,
            target,
            zoom_range: Some(ZOOM_RANGE),
        }
    }

    #[test]
    fn the_ring_holds_the_centre_and_twelve_points_on_the_circle() {
        let points = ring([1., 2., 3.], 2.);
        assert_eq!(points[0], [1., 2., 3.]);
        for point in &points[1..] {
            let r = ((point[0] - 1.).powi(2) + (point[2] - 3.).powi(2)).sqrt();
            assert!((r - 2.).abs() < 1e-5);
            assert_eq!(point[1], 2.);
        }
    }

    #[test]
    fn outside_counts_indoor_ring_points_unless_a_basement_shows_or_the_camera_is_far() {
        let world = Flat {
            indoor_below_x: 0.4,
            ..Default::default()
        };
        // Centre and the points with cos(angle) < 0.4: 1 + 7 of 13 inside.
        let near = camera([0., 10., 0.], [0., 0., 0.]);
        assert!((outside(&world, near) - 5. / 13.).abs() < 1e-6);
        let far = camera([0., 150., 0.], [0., 0., 0.]);
        assert_eq!(outside(&world, far), 1.);
        let basement = Flat {
            basement: true,
            ..Default::default()
        };
        assert_eq!(outside(&basement, far), 0.);
    }

    #[test]
    fn outside_lot_is_one_off_lots_and_zero_inside_one() {
        let off = Flat {
            indoor_below_x: -100.,
            ..Default::default()
        };
        assert_eq!(outside_lot(&off, [0.; 3]), 1.);
        let on = Flat {
            indoor_below_x: 100.,
            ..Default::default()
        };
        assert_eq!(outside_lot(&on, [0.; 3]), 0.);
    }

    #[test]
    fn ocean_is_the_marked_share_of_the_cells_in_the_radius() {
        let world = Flat {
            sea_below_x: 0.,
            ..Default::default()
        };
        let half = ocean(&world, [0.; 3]);
        assert!(half > 0.45 && half < 0.5, "{half}");
        let all = Flat {
            sea_below_x: 1e6,
            ..Default::default()
        };
        assert_eq!(ocean(&all, [0.; 3]), 1.);
    }

    #[test]
    fn undersea_needs_sea_floor_under_the_eye() {
        let world = Flat {
            ground: -5.,
            sea: Some(0.),
            ..Default::default()
        };
        assert_eq!(undersea(&world, [0., 1., 0.]), 0.);
        assert!((undersea(&world, [0., -0.05, 0.]) - 0.5).abs() < 1e-5);
        assert_eq!(undersea(&world, [0., -3., 0.]), 1.);
        let land = Flat {
            ground: 2.,
            sea: Some(0.),
            ..Default::default()
        };
        assert_eq!(undersea(&land, [0., -3., 0.]), 0.);
    }

    #[test]
    fn zoom_level_divides_by_the_range_without_subtracting_the_minimum() {
        let near = view([0., 2.5, 0.], [0.; 3]);
        assert!((zoom_level(near) - (1. - 2.5 / 347.5)).abs() < 1e-6);
        let far = view([0., 350., 0.], [0.; 3]);
        assert!(zoom_level(far) < 0. && zoom_level(far) > -0.01);
        let other = View {
            zoom_range: None,
            ..near
        };
        assert_eq!(zoom_level(other), OTHER_CAMERA_ZOOM);
    }

    #[test]
    fn area_inputs_are_sampled_every_fifth_update() {
        let mut probes = Probes::default();
        let mut world = Flat {
            sea_below_x: 1e6,
            ..Default::default()
        };
        let (v, l) = (view([0., 10., 0.], [0.; 3]), camera([0., 10., 0.], [0.; 3]));
        assert_eq!(probes.update(&world, v, l)[0], ("ocean", 1.));
        world.sea_below_x = -1e6;
        for _ in 1..AREA_PERIOD {
            assert_eq!(probes.update(&world, v, l)[0].1, 1.);
        }
        assert_eq!(probes.update(&world, v, l)[0].1, 0.);
    }

    #[test]
    fn listeners_follow_the_curves_of_the_camera_distance() {
        let curve = |points: &[f32]| oh_audio::ResponseCurve::new(points).unwrap();
        let curves = ListenerCurves {
            forward: curve(&[1., 1., 100., 40.]),
            height: curve(&[1., 1., 100., 90.]),
            focus_shift: curve(&[0., 0., 3., -6., 4., 0.]),
        };
        // Looking straight down the x axis from 3 m.
        let camera = view([3., 5., 0.], [0., 5., 0.]);
        let placed = Listeners::new(camera, &curves, false, None);
        let ahead = 1. + (3. - 1.) * 39. / 99.;
        let up = 1. + (3. - 1.) * 89. / 99.;
        assert!((placed.emitters[0] - (3. - ahead)).abs() < 1e-5);
        assert!((placed.emitters[1] - (5. + up)).abs() < 1e-5);
        assert_eq!(placed.eye, camera.eye);
        assert!((placed.focus[0] - 6.).abs() < 1e-5, "{:?}", placed.focus);
        let indoors = Listeners::new(camera, &curves, true, None);
        assert_eq!(indoors.focus, camera.target);
        // A scene hit replaces the target as the start of the focus.
        let hit = Listeners::new(camera, &curves, true, Some([1., 0., 2.]));
        assert_eq!(hit.focus, [1., 0., 2.]);
        // Missing curves give one metre ahead, one up and one beyond.
        let bare = Listeners::new(camera, &ListenerCurves::default(), false, None);
        assert_eq!(bare.emitters, [2., 6., 0.]);
        assert_eq!(bare.focus, [-1., 5., 0.]);
    }

    #[test]
    fn area_circles_count_pairs_of_points_and_divide_by_the_full_count() {
        let area = Area {
            period: 5,
            radius: 30.,
            points: 30,
        };
        // Points with x below zero: half of the circle around the origin.
        let world = Flat {
            sea_below_x: 0.,
            ..Default::default()
        };
        let share = pond(&world, area, [0.; 3]);
        assert!((share - 15. / 30.).abs() < 1e-6, "{share}");
        // An odd count keeps its last pair only but divides by itself.
        let odd = Area { points: 3, ..area };
        assert_eq!(odd.share([0.; 3], |_| true), 2. / 3.);
        assert_eq!(Area { points: 1, ..area }.share([0.; 3], |_| true), 0.);
    }

    #[test]
    fn water_is_the_share_of_the_circle_over_terrain_below_the_sea() {
        let mut world = Flat {
            ground: 5.,
            sea: Some(10.),
            ..Default::default()
        };
        assert_eq!(water(&world, WATER_AREA, [0.; 3]), 1.);
        world.sea = None;
        assert_eq!(water(&world, WATER_AREA, [0.; 3]), 0.);
        world.sea = Some(5.);
        assert_eq!(water(&world, WATER_AREA, [0.; 3]), 0.);
    }

    #[test]
    fn water_and_pond_are_sampled_by_their_own_period() {
        let area = Area {
            period: 2,
            radius: 1.,
            points: 4,
        };
        let mut probes = Probes::new(Some(area), None);
        let mut world = Flat {
            ground: 0.,
            sea: Some(1.),
            ..Default::default()
        };
        let (v, l) = (view([0., 10., 0.], [0.; 3]), camera([0., 10., 0.], [0.; 3]));
        let input = |values: [(&str, f32); 8], name: &str| {
            values.iter().find(|(n, _)| *n == name).unwrap().1
        };
        assert_eq!(input(probes.update(&world, v, l), "water"), 1.);
        world.sea = None;
        assert_eq!(input(probes.update(&world, v, l), "water"), 1.);
        let values = probes.update(&world, v, l);
        assert_eq!(input(values, "water"), 0.);
        assert_eq!(input(values, "pond"), 0.);
    }
}
