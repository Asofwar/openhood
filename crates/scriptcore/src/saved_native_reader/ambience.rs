//! World ambient layers of the mounted save: prepared when the world
//! mounts, filled by `Audio_InitWorldImpl`, emptied by
//! `Audio_ShutdownWorldImpl`, updated with the sound clock from the world clock, the weather settings, the lunar
//! cycle, the listener probes and the tree emitters of the placed objects.

use std::{
    cell::OnceCell,
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use oh_audio::{
    ambience::{Ambience, AmbienceHost, Emitter},
    ObjectSounds,
};
use oh_dbpf::{Package, Tgi};
use oh_formats::types;

use super::{error_detail, manager_for_position, trace_silent_sound, Reader, READERS};
use crate::ambient_probes::{
    self, ListenerCurves, Listeners, ProbeWorld, Probes, View, OCEAN_CELL,
};
use crate::object_audio::{audio_position, mixer_quality, resolve_instance, Source};
use crate::saved_world_routing::SavedWorldRouting;

/// Product bits of the packs whose list variants the mixer tries.
const PETS: u32 = 0x200;
const SEASONS: u32 = 0x8000;
/// Room definition the `outside` probe reads.
const OUTSIDE_ROOMS: i32 = 0;
/// Room definition the `roomsize` probe reads.
const SIZE_ROOMS: i32 = 1;

/// The ambience of the mounted world and the state its inputs keep.
pub(crate) struct World {
    ambience: Ambience,
    /// The list name and pack suffixes `Audio_InitWorldImpl` reads layers with.
    layer_world: Option<String>,
    suffixes: Vec<&'static str>,
    /// Layer manager flag `+0x128` is set on world audio init and cleared on shutdown.
    initialized: bool,
    probes: Probes,
    curves: ListenerCurves,
    /// The saved world, for room and level lookups on lots.
    package: Option<Arc<Package>>,
    /// Hour of sunrise from the sky settings; the lunar day changes two
    /// hours later.
    sunrise: f32,
    sunset: f32,
    /// Emitter type by catalog key; zero for objects that register none.
    kinds: HashMap<Tgi, u32>,
    emitters: Vec<Emitter>,
    /// Floors of the saved lots for the scene ray, loaded on first use.
    floor_lots: OnceCell<Vec<SceneLot>>,
    /// The last scene ray.
    scene: Option<Scene>,
    /// The last ray of the window's own camera, see
    /// [`openhood_ground_in_view_v1`].
    window_scene: Option<Scene>,
}

/// Prepare the ambience of the active world without layers: the layer
/// manager reads them only when the scripts call `Audio_InitWorldImpl`.
/// `world` is the stem of the world file; `moon_day` and `world_mode` come
/// from its saved world state.
pub(crate) fn start(world: Option<&str>, moon_day: Option<u32>, world_mode: u32) {
    let flags = crate::resources::installed_product_flags();
    let suffixes: Vec<&'static str> = [(PETS, "_pets"), (SEASONS, "_seasons")]
        .into_iter()
        .filter(|(bit, _)| flags & bit != 0)
        .map(|(_, suffix)| suffix)
        .collect();
    let name = world.map(oh_formats::audio_layers::layer_world_name);
    let vfs = crate::resources::player_vfs().ok();
    let curves = vfs
        .and_then(|vfs| crate::object_audio::listener_curves(vfs).ok())
        .unwrap_or_default();
    let water = vfs
        .and_then(|vfs| crate::object_audio::area_probe(vfs, "water", ambient_probes::WATER_AREA));
    let pond =
        vfs.and_then(|vfs| crate::object_audio::area_probe(vfs, "pond", ambient_probes::POND_AREA));
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let sky =
        crate::save_resource_scope::sky_times().unwrap_or(crate::sky_time::SkyTimes::UNLOADED);
    crate::lunar_cycle::with(|moon| moon.load_day(moon_day.unwrap_or(0)));
    crate::weather::reset(world_mode);
    crate::display_levels::reset();
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.ambient_sources.clear();
            reader.ambience = Some(World {
                ambience: Ambience::new(Vec::new(), 1),
                layer_world: name,
                suffixes,
                initialized: false,
                probes: Probes::new(water, pond),
                curves,
                package,
                sunrise: sky.sunrise,
                sunset: sky.sunset,
                kinds: HashMap::new(),
                emitters: Vec::new(),
                floor_lots: OnceCell::new(),
                scene: None,
                window_scene: None,
            });
        }
    }
}

/// The sound manager initializes `+0x27D09` to 1. On each tool change it stores
/// whether the new tool is 300. The 3D sound update reads this flag.
static LIVE_TOOL: AtomicBool = AtomicBool::new(true);

/// Message `0x487C406` as the sound manager receives it.
pub(crate) fn tool_changed(tool: u32) {
    LIVE_TOOL.store(tool == 0x12C, Ordering::Release);
}

#[cfg(test)]
pub(crate) fn live_tool() -> bool {
    LIVE_TOOL.load(Ordering::Acquire)
}

impl World {
    /// The sound manager listens for message `0x487C406` from
    /// `Audio_InitWorldImpl` until `Audio_ShutdownWorldImpl`.
    pub(crate) fn listening(&self) -> bool {
        self.initialized
    }
}

/// `Audio_InitWorldImpl` creates layers from the world's list and preserves
/// existing layers. Repeated calls add nothing. Missing content leaves the
/// list empty and the import still returns true.
pub(crate) fn init_world() -> i8 {
    let request = READERS.lock().ok().and_then(|readers| {
        let world = readers.active.as_ref()?.ambience.as_ref()?;
        (!world.initialized).then(|| (world.layer_world.clone(), world.suffixes.clone()))
    });
    let Some((name, suffixes)) = request else {
        return 1;
    };
    let layers = crate::resources::player_vfs()
        .ok()
        .and_then(|vfs| crate::object_audio::ambient_layers(vfs, name.as_deref(), &suffixes).ok())
        .unwrap_or_default();
    if let Ok(mut readers) = READERS.lock() {
        if let Some(world) = readers
            .active
            .as_mut()
            .and_then(|reader| reader.ambience.as_mut())
            .filter(|world| !world.initialized)
        {
            world.ambience.add_layers(layers);
            world.initialized = true;
        }
    }
    1
}

/// `Audio_ShutdownWorldImpl` stops every
/// layer's voices and removes the layers until the next `InitWorld`.
pub(crate) fn shutdown_world() {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(world) = reader.ambience.as_mut() else {
        return;
    };
    let mut host = Voices {
        sounds: &mut reader.sounds,
        sources: &mut reader.ambient_sources,
    };
    world.ambience.remove_layers(&mut host);
    world.initialized = false;
}

/// One layer update of `seconds` after the sound clock advanced.
pub(super) fn update(reader: &mut Reader, seconds: f32) {
    let camera = super::camera::shown(reader);
    let Some(world) = reader.ambience.as_mut() else {
        return;
    };
    let sounds = &mut reader.sounds;
    world
        .ambience
        .release_finished(|handle| sounds.is_active(handle));

    // The season scripts send the weather; without them it stays dry summer.
    let weather = crate::weather::with(|settings| settings.audio());
    let tick = i64::try_from(crate::tasks::oh_task_now()).unwrap_or(0);
    let seconds_of_day = crate::ambient_world::seconds_of_day(tick);
    for (name, value) in crate::ambient_world::inputs(weather, seconds_of_day) {
        world.ambience.set_input(name, value);
    }
    // The sky's cloudiness drifts here; only the sky reads it.
    crate::weather::frame(seconds_of_day / 3600., seconds, world.sunrise, world.sunset);
    let installed = crate::lunar_cycle::installed();
    let sunrise = world.sunrise;
    let phase = crate::lunar_cycle::with(|moon| {
        moon.advance(seconds_of_day / 3600., sunrise);
        moon.phase(installed)
    });
    world
        .ambience
        .set_input("isfullmoon", crate::ambient_world::full_moon(phase));

    let Some(camera) = camera else {
        return;
    };
    // Only the main game camera is heard here, also while the player moves it.
    let view = View {
        eye: camera.eye,
        target: camera.target,
        zoom_range: Some(ambient_probes::ZOOM_RANGE),
    };
    let probe = Probe {
        global: reader.global_object_group,
        lots: &reader.lot_ids,
        routing: reader.routing.as_ref(),
        package: world.package.as_deref(),
        objects: &reader.world,
        footprints: &reader.footprints,
    };
    let package = world.package.clone();
    let hit = scene_hit(&mut world.scene, &world.floor_lots, package, &probe, view);
    let listeners = Listeners::new(view, &world.curves, probe.in_room(view.eye), hit);
    // Event primitives of the voices read the same listener inputs.
    for (name, value) in world.probes.update(&probe, view, listeners) {
        world.ambience.set_input(name, value);
        sounds.set_input(name, value);
    }

    gather_emitters(&reader.world, &mut world.kinds, &mut world.emitters);
    let mut host = Voices {
        sounds,
        sources: &mut reader.ambient_sources,
    };
    world
        .ambience
        .update(seconds, listeners.emitters, &world.emitters, &mut host);
}

/// The point that a camera of the window looks at. A free camera has only a
/// direction, so it takes the scene ray of the listener.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_ground_in_view_v1(
    view: Option<&crate::saved_camera::SavedCameraView>,
    out: Option<&mut [f32; 3]>,
) -> i32 {
    let (Some(view), Some(out)) = (view, out) else {
        return 0;
    };
    let hit = READERS.lock().ok().and_then(|mut readers| {
        let reader = readers.active.as_mut()?;
        let world = reader.ambience.as_mut()?;
        let package = world.package.clone();
        let probe = Probe {
            global: reader.global_object_group,
            lots: &reader.lot_ids,
            routing: reader.routing.as_ref(),
            package: package.as_deref(),
            objects: &reader.world,
            footprints: &reader.footprints,
        };
        let view = View {
            eye: view.eye,
            target: view.target,
            zoom_range: None,
        };
        scene_hit(
            &mut world.window_scene,
            &world.floor_lots,
            package.clone(),
            &probe,
            view,
        )
    });
    let [_, farthest] = ambient_probes::ZOOM_RANGE;
    let distance = |hit: [f32; 3]| glam::Vec3::from(hit).distance(view.eye.into());
    match hit.filter(|&hit| distance(hit) <= farthest) {
        Some(hit) => {
            *out = hit;
            1
        }
        None => 0,
    }
}

/// The bounds of the window's own camera: the limits of distance and slope,
/// the wheel and the clearance of the main camera's tuning, and the ground under the eye.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_camera_bounds_v5(
    view: Option<&crate::saved_camera::SavedCameraView>,
    out: Option<&mut crate::saved_camera::CameraBoundsV5>,
) -> i32 {
    let (Some(view), Some(out)) = (view, out) else {
        return 0;
    };
    let bounds = READERS.read().ok().and_then(|readers| {
        let reader = readers.active.as_ref()?;
        let mut bounds = crate::saved_camera::CameraBoundsV5::default();
        let mut clearance = MIN_EYE_HEIGHT;
        if let Some(tuning) = reader.camera_tuning.get(&0) {
            let distance = glam::Vec3::from(view.eye).distance(view.target.into());
            if let Some(distances) =
                super::camera::motion::distances(reader, &tuning.values, distance)
            {
                bounds.distances = distances;
            }
            if let Some(pitch) = super::camera::pitch_limits(tuning, view) {
                bounds.pitch = pitch;
            }
            if let Some(wheel) = super::camera::motion::wheel(&tuning.values) {
                bounds.wheel = wheel;
            }
            if let Some((walk, edge)) = super::camera::motion::walk(&tuning.values, distance)
                .filter(|_| reader.camera_controller_type == super::camera::MAIN_CONTROLLER)
            {
                bounds.walk = walk;
                bounds.main = 1;
                if super::camera::inverted("EdgeScrolling") != 0 {
                    bounds.edge = edge;
                }
            }
            if let Some(&height) = tuning.values.get(46).filter(|v| v.is_finite()) {
                clearance = height;
            }
        }
        if let Some(ground) = eye_ground(reader, view) {
            bounds.lowest = ground + clearance;
        }
        bounds.roof = super::camera::roof::needed(reader, view);
        if let Some(spring) = super::camera::roof::spring(reader) {
            bounds.spring = spring;
        }
        Some(bounds)
    });
    match bounds {
        Some(bounds) => {
            *out = bounds;
            1
        }
        None => 0,
    }
}

/// What the eye of a view must stay above in the active world.
pub(super) fn eye_ground(
    reader: &Reader,
    view: &crate::saved_camera::SavedCameraView,
) -> Option<f32> {
    let routing = reader.routing.as_ref();
    let world = reader.ambience.as_ref();
    let package = world.and_then(|world| world.package.as_deref());
    let lots = world.map_or(&[][..], |world| {
        world.floor_lots.get_or_init(|| {
            read_floors(
                world.package.clone(),
                &reader.lot_ids,
                reader.global_object_group,
                routing.and_then(|r| r.sea_level),
            )
        })
    });
    let shown = lots
        .iter()
        .filter(|(_, floors, _)| over_lot(floors, view.eye))
        .map(|(lot, floors, _)| Shown {
            floors,
            top: shown_level(package, *lot),
        });
    ground_below(view, routing.map(|routing| &routing.heightmap), shown)
}

/// `kMainMinPosHeight` of the scripts.
const MIN_EYE_HEIGHT: f32 = 0.5;

/// Where a point is in the frame of a lot.
fn in_lot(lot: &impl crate::scene_ray::FloorLot, point: [f32; 3]) -> [f32; 3] {
    let ray = crate::scene_ray::Ray {
        origin: point,
        direction: [0., -1., 0.],
        length: 1.,
    };
    ray.in_frame(lot.frame()).origin
}

fn over_lot(lot: &impl crate::scene_ray::FloorLot, point: [f32; 3]) -> bool {
    let [x, _, z] = in_lot(lot, point);
    let [width, depth] = lot.dimensions().map(|cells| cells as f32);
    (0. ..=width).contains(&x) && (0. ..=depth).contains(&z)
}

/// World height that the eye of a camera must stay above: the terrain, or a
/// shown floor that carries the target. A lot that shows a basement is open
/// down to that level. `lots` are those under the eye.
fn ground_below<L: crate::scene_ray::FloorLot>(
    view: &crate::saved_camera::SavedCameraView,
    terrain: Option<&impl crate::scene_ray::Terrain>,
    lots: impl IntoIterator<Item = L>,
) -> Option<f32> {
    use crate::scene_ray::{lot_hit_where, terrain_hit, Ray, RAY_LENGTH};

    let [x, _, z] = view.eye;
    let down = |top: f32| Ray::view([x, top, z], [x, top - 1., z]);
    let above = view.eye[1] + 0.9 * RAY_LENGTH;
    let mut ground = terrain
        .and_then(|terrain| Some((down(above)?, terrain)))
        .and_then(|(ray, terrain)| Some(ray.at(terrain_hit(ray, terrain)?)[1]));
    for lot in lots {
        let [_, top] = lot.levels();
        if top < 0 {
            let [x, _, z] = in_lot(&lot, view.eye);
            if let Some(floor) = lot.floor(top, [x, z]) {
                ground = Some(floor as f32 + lot.frame().0[1]);
            }
            continue;
        }
        // Floors above the target do not carry what the camera looks at.
        let floor = down(view.target[1]).and_then(|ray| {
            let hit = lot_hit_where(ray, &lot, |level, _, _, _| level >= 0)?;
            Some(ray.at(hit)[1])
        });
        ground = match (ground, floor) {
            (Some(ground), Some(floor)) => Some(ground.max(floor)),
            (ground, floor) => ground.or(floor),
        };
    }
    ground
}

/// The floors and walls of the saved lots.
fn read_floors(
    package: Option<Arc<Package>>,
    lots: &std::collections::BTreeSet<u64>,
    global: u64,
    sea: Option<f32>,
) -> Vec<SceneLot> {
    let Some(package) = package else {
        return Vec::new();
    };
    let mut modes = HashMap::new();
    lots.iter()
        .filter(|&&lot| lot != global)
        .filter_map(|&lot| {
            let floors = crate::save_handles::puddle_lot(package.clone(), lot, sea).ok()??;
            // Audio keeps the floors when the walls cannot be read.
            let walls = floors.wall_boxes(&mut modes).unwrap_or_else(|error| {
                if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                    eprintln!("AMBIENCE_WALLS_FAIL lot={lot:016X} error={error:#}");
                }
                Vec::new()
            });
            Some((lot, floors, walls))
        })
        .collect()
}

/// The level that a lot shows. The floors above it are switched off.
fn shown_level(package: Option<&Package>, lot: u64) -> Option<i32> {
    package.and_then(|package| {
        crate::display_levels::with_lot(
            lot,
            || super::display_level::load(package, lot),
            |levels| levels.current,
        )
    })
}

/// Where the view ray first meets the terrain or a lot floor. The ray is
/// cast again only when the camera moves; otherwise the last hit holds.
fn scene_hit(
    scene: &mut Option<Scene>,
    floor_lots: &OnceCell<Vec<SceneLot>>,
    package: Option<Arc<Package>>,
    probe: &Probe<'_>,
    view: View,
) -> Option<[f32; 3]> {
    use crate::scene_ray::{self, MOVE_TOLERANCE};

    let lots = floor_lots.get_or_init(|| {
        let sea = probe.routing.and_then(|routing| routing.sea_level);
        read_floors(package, probe.lots, probe.global, sea)
    });
    // Each lot's floors above its shown level are switched off.
    let shown: Vec<Shown<'_>> = lots
        .iter()
        .map(|(lot, floors, _)| Shown {
            floors,
            top: shown_level(probe.package, *lot),
        })
        .collect();
    // The ray is cast again when the camera moves, a lot changes the level
    // it shows or the walls go up or down.
    let tops: Vec<Option<i32>> = shown.iter().map(|lot| lot.top).collect();
    let walls_up = LIVE_TOOL.load(Ordering::Acquire);
    let moved = |a: [f32; 3], b: [f32; 3]| (0..3).any(|i| (a[i] - b[i]).abs() > MOVE_TOLERANCE);
    if let Some(last) = scene.as_ref() {
        if !moved(last.view.eye, view.eye)
            && !moved(last.view.target, view.target)
            && last.tops == tops
            && last.walls_up == walls_up
        {
            return last.hit;
        }
    }
    let walls: Vec<scene_ray::WallLot<'_>> = lots
        .iter()
        .zip(&tops)
        .filter(|_| walls_up)
        .map(|((_, floors, walls), &top)| scene_ray::WallLot {
            frame: scene_ray::FloorLot::frame(floors),
            walls,
            top,
        })
        .collect();
    let terrain = probe.routing.map(|routing| &routing.heightmap);
    let hit = cast_view(view, terrain, &shown, &walls);
    *scene = Some(Scene {
        view,
        tops,
        walls_up,
        hit,
    });
    hit
}

fn cast_view(
    view: View,
    terrain: Option<&impl crate::scene_ray::Terrain>,
    floors: &[impl crate::scene_ray::FloorLot],
    walls: &[crate::scene_ray::WallLot<'_>],
) -> Option<[f32; 3]> {
    use crate::scene_ray::{cast, wall_hit, Ray, MOVE_TOLERANCE};

    let hit = Ray::view(view.eye, view.target)
        .and_then(|ray| cast(ray, terrain, floors).map(|t| ray.at(t)));
    // With the walls up, the first wall between the eye and that point
    // (or the target, when the ray met nothing) takes its place.
    let end = hit.unwrap_or(view.target);
    if (0..3).all(|i| (view.eye[i] - end[i]).abs() <= MOVE_TOLERANCE) {
        return hit;
    }
    wall_hit(view.eye, end, walls)
        .map(|t| std::array::from_fn(|i| view.eye[i] + (end[i] - view.eye[i]) * t))
        .or(hit)
}

/// A lot's floors and wall boxes for the scene ray.
type SceneLot = (
    u64,
    crate::save_handles::PuddleLot,
    Vec<crate::scene_ray::WallBox>,
);

/// The camera and shown levels of the last scene ray, and where it met the
/// ground.
pub(crate) struct Scene {
    view: View,
    tops: Vec<Option<i32>>,
    walls_up: bool,
    hit: Option<[f32; 3]>,
}

/// A lot's floors up to its shown level.
pub(super) struct Shown<'a> {
    pub(super) floors: &'a crate::save_handles::PuddleLot,
    /// The shown level; `None` leaves every level on.
    pub(super) top: Option<i32>,
}

impl crate::scene_ray::FloorLot for Shown<'_> {
    fn dimensions(&self) -> [u32; 2] {
        crate::scene_ray::FloorLot::dimensions(self.floors)
    }

    fn levels(&self) -> [i32; 2] {
        let [low, high] = crate::scene_ray::FloorLot::levels(self.floors);
        [low, self.top.map_or(high, |top| top.min(high))]
    }

    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64> {
        crate::scene_ray::FloorLot::floor(self.floors, level, point)
    }

    fn has_floor(&self, level: i32, tile: [i32; 2], sector: u8) -> bool {
        crate::scene_ray::FloorLot::has_floor(self.floors, level, tile, sector)
    }

    fn frame(&self) -> ([f32; 3], f32) {
        crate::scene_ray::FloorLot::frame(self.floors)
    }
}

/// The placed objects whose catalog record names an emitter type, at their
/// world positions.
fn gather_emitters(
    objects: &oh_world::native_objects::NativeObjects,
    kinds: &mut HashMap<Tgi, u32>,
    emitters: &mut Vec<Emitter>,
) {
    emitters.clear();
    let vfs = crate::resources::player_vfs().ok();
    for object in objects.iter() {
        let Some(catalog) = object.catalog.filter(|key| key.type_id == types::OBJD) else {
            continue;
        };
        if !object.audio {
            continue;
        }
        let kind = *kinds.entry(catalog).or_insert_with(|| {
            vfs.and_then(|vfs| vfs.get(&catalog))
                .and_then(|resource| vfs?.read(&resource).ok())
                .and_then(|bytes| oh_formats::objd::ambience(&bytes).ok())
                .unwrap_or(0)
        });
        if kind == 0 {
            continue;
        }
        let Some(position) = object.world_position() else {
            continue;
        };
        emitters.push(Emitter {
            kind,
            position,
            hidden: false,
        });
    }
}

/// World queries of the probes over the mounted save.
struct Probe<'a> {
    global: u64,
    lots: &'a std::collections::BTreeSet<u64>,
    routing: Option<&'a SavedWorldRouting>,
    package: Option<&'a Package>,
    objects: &'a oh_world::native_objects::NativeObjects,
    footprints: &'a HashMap<u64, super::footprints::ObjectFootprint>,
}

impl Probe<'_> {
    fn lot(&self, point: [f32; 3]) -> Option<u64> {
        manager_for_position(self.global, self.lots, self.routing, 0, point)
            .filter(|&lot| lot != self.global)
    }

    /// The point is in a room (any but room 0) of the given definition on a lot.
    fn room(&self, point: [f32; 3], definition: i32) -> Option<(i32, i16)> {
        let lot = self.lot(point)?;
        let (_, level, room) =
            crate::save_handles::lot_location_on_lot(self.package?, lot, point, definition).ok()?;
        Some((level, room))
    }

    fn in_room(&self, point: [f32; 3]) -> bool {
        self.room(point, OUTSIDE_ROOMS)
            .is_some_and(|(_, room)| room != 0)
    }
}

impl ProbeWorld for Probe<'_> {
    /// The active lot shows a level below the ground.
    fn basement_shown(&self) -> bool {
        let (Some(lot), Some(package)) = (crate::display_levels::active(), self.package) else {
            return false;
        };
        crate::display_levels::with_lot(
            lot,
            || super::display_level::load(package, lot),
            |levels| levels.basement_shown(),
        )
        .unwrap_or(false)
    }

    fn inside(&self, point: [f32; 3]) -> bool {
        if let Some((level, room)) = self.room(point, OUTSIDE_ROOMS) {
            return room != 0 || level < 0;
        }
        self.ground(point[0], point[2])
            .is_some_and(|ground| point[1] < ground)
    }

    fn on_lot(&self, point: [f32; 3]) -> bool {
        self.lot(point).is_some()
    }

    fn room_size(&self, point: [f32; 3]) -> f32 {
        let (Some(lot), Some(package)) = (self.lot(point), self.package) else {
            return 0.;
        };
        crate::save_handles::room_area_on_lot(package, lot, point, SIZE_ROOMS).unwrap_or(0.)
    }

    fn ocean_cell(&self, x: f32, z: f32) -> bool {
        let Some(routing) = self.routing else {
            return false;
        };
        // Every metre of the cell lies under the sea or in a world pond.
        let water = super::ponds::SavedWater {
            global: self.global,
            lots: self.lots,
            routing,
            package: self.package,
            objects: self.objects,
            footprints: self.footprints,
        };
        let [x0, z0] = [x, z].map(|value| (value / OCEAN_CELL).floor() * OCEAN_CELL);
        let side = OCEAN_CELL as i32;
        (0..side).all(|i| {
            (0..side)
                .all(|j| crate::pond_water::wet(&water, [x0 + i as f32 + 0.5, z0 + j as f32 + 0.5]))
        })
    }

    fn ground(&self, x: f32, z: f32) -> Option<f32> {
        self.routing?.heightmap.sample_height(x, z)
    }

    fn sea_level(&self) -> Option<f32> {
        self.routing?.sea_level
    }

    fn pond(&self, point: [f32; 3]) -> bool {
        let [x, _, z] = point;
        if let Some(lot) = self.lot(point) {
            return self.package.is_some_and(|package| {
                crate::save_handles::lot_pond_at(package, lot, [x, z]).is_ok_and(|id| id != 0)
            });
        }
        let Some(routing) = self.routing else {
            return false;
        };
        let water = super::ponds::SavedWater {
            global: self.global,
            lots: self.lots,
            routing,
            package: self.package,
            objects: self.objects,
            footprints: self.footprints,
        };
        crate::pond_water::pond_at(&water, [x, z], false).is_some()
    }
}

pub(super) struct Voices<'a> {
    pub(super) sounds: &'a mut ObjectSounds,
    pub(super) sources: &'a mut HashMap<u64, Source>,
}

/// The name an ambient voice is reserved under: its event's number.
fn event_name(event: u64) -> String {
    format!("{event:016X}")
}

/// The event of a voice named by [`event_name`]; no script names a sound so.
pub(super) fn event_number(name: &str) -> Option<u64> {
    let number = u64::from_str_radix(name, 16).ok()?;
    (event_name(number) == name).then_some(number)
}

/// The event of an ambient voice, from the world's cache or the packages.
pub(super) fn source(sources: &mut HashMap<u64, Source>, event: u64) -> Source {
    let resolved = || {
        crate::resources::player_vfs()
            .and_then(|vfs| resolve_instance(vfs, event, mixer_quality()))
            .unwrap_or_else(|error| {
                trace_silent_sound(
                    ENTRY,
                    "resolve_error",
                    &event_name(event),
                    &error_detail(&error),
                );
                Source::Unsupported("resolve_error")
            })
    };
    sources.entry(event).or_insert_with(resolved).clone()
}

const ENTRY: &str = "Ambience";

impl AmbienceHost for Voices<'_> {
    fn start(&mut self, event: u64, position: Option<[f32; 3]>) -> Option<u32> {
        let Source::Resident(voice) = source(self.sources, event) else {
            return None;
        };
        let name = event_name(event);
        let handle = match position {
            Some(position) => {
                let spatial = voice.spatial.clone()?;
                let handle = self
                    .sounds
                    .reserve_ambient(&name, Some(audio_position(position)));
                if handle == 0 {
                    return None;
                }
                voice.declare(self.sounds, None, handle);
                match voice.next_voice() {
                    Some((clip, gain)) => {
                        self.sounds
                            .play_spatial(None, handle, clip, gain, spatial, None);
                    }
                    None => {
                        self.sounds.submit_positioned_unavailable(handle);
                    }
                }
                handle
            }
            None => {
                let handle = self.sounds.reserve_ambient(&name, None);
                if handle == 0 {
                    return None;
                }
                voice.declare(self.sounds, None, handle);
                match voice.next_voice() {
                    Some((clip, gain)) => {
                        self.sounds.play_global(handle, clip, gain);
                    }
                    None => {
                        self.sounds.submit_positioned_unavailable(handle);
                    }
                }
                handle
            }
        };
        Some(handle)
    }

    fn stop(&mut self, handle: u32) {
        self.sounds.stop_handle(handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_stays_above_a_hill_the_floor_of_the_target_and_a_shown_basement() {
        use crate::saved_camera::SavedCameraView;
        use crate::scene_ray::{FloorLot, Terrain};
        /// Ground at 5 m that rises by half a metre a metre from x = 50 on.
        struct Hill;
        impl Terrain for Hill {
            fn spacing(&self) -> f32 {
                10.
            }
            fn vertices(&self) -> [usize; 2] {
                [11, 11]
            }
            fn height(&self, column: usize, _: usize) -> Option<f32> {
                Some(5. + (column as f32 * 10. - 50.).max(0.) / 2.)
            }
        }
        /// Levels of 3 m, the ground floor 1 m above the ground.
        struct House {
            top: i32,
        }
        impl FloorLot for House {
            fn dimensions(&self) -> [u32; 2] {
                [20, 20]
            }
            fn levels(&self) -> [i32; 2] {
                [-1, self.top]
            }
            fn floor(&self, level: i32, _: [f32; 2]) -> Option<f64> {
                Some(f64::from(1 + 3 * level))
            }
            fn has_floor(&self, _: i32, [x, _]: [i32; 2], _: u8) -> bool {
                x < 10
            }
            fn frame(&self) -> ([f32; 3], f32) {
                ([10., 5., 10.], 0.)
            }
        }
        let ground = |eye, target, lots: Vec<House>| {
            assert!(lots.iter().all(|lot| over_lot(lot, eye)));
            let view = SavedCameraView { eye, target };
            ground_below(&view, Some(&Hill), lots).unwrap()
        };
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} is not {b}");
        // The eye may already be in the hill.
        for y in [40., 8.] {
            near(ground([72.3, y, 50.4], [50., 6., 50.], Vec::new()), 16.15);
        }
        let house = |top| vec![House { top }];
        let inside = [14.3, 7., 14.4];
        near(ground(inside, [15., 10., 14.], house(1)), 9.);
        near(ground(inside, [15., 7., 14.], house(1)), 6.);
        // No floor here, only the garden.
        near(ground([24.3, 7., 14.4], [15., 10., 14.], house(1)), 5.);
        near(ground(inside, [15., 4., 14.], house(-1)), 3.);
        assert!(!over_lot(&House { top: 0 }, [9., 7., 14.]));
    }

    #[test]
    fn the_view_ray_stops_at_the_ground_or_the_wall_in_front_of_it() {
        use crate::scene_ray::{Terrain, WallBox, WallLot};
        /// Flat ground at 5 m, 100 m on a side.
        struct Flat;
        impl Terrain for Flat {
            fn spacing(&self) -> f32 {
                10.
            }
            fn vertices(&self) -> [usize; 2] {
                [11, 11]
            }
            fn height(&self, _: usize, _: usize) -> Option<f32> {
                Some(5.)
            }
        }
        let wall = WallBox {
            a: [20., 40.],
            b: [20., 60.],
            bottom: 5.,
            top: 8.,
            level: 0,
            exact_top: true,
        };
        let house = WallLot {
            frame: ([0.; 3], 0.),
            walls: &[wall],
            top: None,
        };
        let floors: [Shown<'_>; 0] = [];
        let look = |target, walls: &[WallLot<'_>]| {
            let view = View {
                eye: [12., 15., 50.],
                target,
                zoom_range: None,
            };
            cast_view(view, Some(&Flat), &floors, walls)
        };
        let near = |point: Option<[f32; 3]>, x: f32, y: f32| {
            let point = point.expect("the ray meets the scene");
            let off = [point[0] - x, point[1] - y, point[2] - 50.];
            assert!(off.iter().all(|v| v.abs() < 0.2), "{point:?}");
        };
        // The distance of the given target does not matter.
        near(look([13., 14., 50.], &[]), 22., 5.);
        near(look([52., -25., 50.], &[]), 22., 5.);
        near(look([13., 14., 50.], &[house]), 20., 7.);
        assert_eq!(look([13., 15.5, 50.], &[]), None);
        assert_eq!(look([13., 15., 50.], &[]), None);
    }

    #[test]
    fn the_surroundings_are_heard_from_the_view_of_the_player() -> anyhow::Result<()> {
        use crate::saved_camera::SavedCameraView;
        use crate::saved_native_reader::{camera, SavedNativeReader, TEST_WORLD};
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = oh_world::native_objects::NativeObjects::from_saved([])?;
        let _mount =
            SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None)?;
        super::start(None, None, 0);
        let heard_from = || {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            update(reader, 0.);
            let scene = reader.ambience.as_ref().unwrap().scene.as_ref();
            scene.map(|scene| (scene.view.eye, scene.view.target))
        };
        camera::set_position_and_target([0., 9., 8.], [0.; 3]);
        assert_eq!(heard_from(), Some(([0., 9., 8.], [0.; 3])));
        let (eye, target) = ([500., 9., 8.], [500., 0., 0.]);
        camera::tests::publish(Some(SavedCameraView { eye, target }));
        assert_eq!(heard_from(), Some((eye, target)));
        camera::tests::publish(None);
        assert_eq!(heard_from(), Some(([0., 9., 8.], [0.; 3])));
        Ok(())
    }

    #[test]
    fn the_tool_message_marks_whether_the_live_tool_is_active() {
        tool_changed(0x12D);
        assert!(!live_tool());
        tool_changed(0x12C);
        assert!(live_tool());
    }

    #[test]
    fn a_layer_voice_is_numbered_with_the_object_sounds() {
        let mut sounds = ObjectSounds::default();
        let mut sources = HashMap::from([(
            7,
            Source::Resident(crate::object_audio::Resident::silent(None)),
        )]);
        let mut host = Voices {
            sounds: &mut sounds,
            sources: &mut sources,
        };
        assert_eq!(host.start(7, None), Some(1));
        assert_eq!(sounds.reserve(1, "object"), 2);
        assert_eq!(sounds.reserve_global("script"), 1001);
    }
}
