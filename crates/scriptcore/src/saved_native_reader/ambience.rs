//! World ambient layers of the mounted save: prepared when the world
//! mounts, filled by `Audio_InitWorldImpl`, emptied by
//! `Audio_ShutdownWorldImpl`, updated with the sound clock from the world clock, the weather settings, the lunar
//! cycle, the listener probes and the tree emitters of the placed objects.

use std::{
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
    floor_lots: Option<Vec<SceneLot>>,
    /// The last scene ray.
    scene: Option<Scene>,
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
                floor_lots: None,
                scene: None,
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

    let Some(camera) = reader.applied_camera else {
        return;
    };
    // Only the main game camera is driven by the scripts here.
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
    let hit = scene_hit(
        &mut world.scene,
        &mut world.floor_lots,
        package,
        &probe,
        view,
    );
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

/// Where the view ray first meets the terrain or a lot floor. The ray is
/// cast again only when the camera moves; otherwise the last hit holds.
fn scene_hit(
    scene: &mut Option<Scene>,
    floor_lots: &mut Option<Vec<SceneLot>>,
    package: Option<Arc<Package>>,
    probe: &Probe<'_>,
    view: View,
) -> Option<[f32; 3]> {
    use crate::scene_ray::{self, Ray, MOVE_TOLERANCE};

    let lots = floor_lots.get_or_insert_with(|| {
        let Some(package) = package else {
            return Vec::new();
        };
        let sea = probe.routing.and_then(|routing| routing.sea_level);
        let mut modes = HashMap::new();
        probe
            .lots
            .iter()
            .filter(|&&lot| lot != probe.global)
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
    });
    // Each lot's floors above its shown level are switched off.
    let shown: Vec<Shown<'_>> = lots
        .iter()
        .map(|(lot, floors, _)| Shown {
            floors,
            top: probe.package.and_then(|package| {
                crate::display_levels::with_lot(
                    *lot,
                    || super::display_level::load(package, *lot),
                    |levels| levels.current,
                )
            }),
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
    let hit = Ray::view(view.eye, view.target).and_then(|ray| {
        let terrain = probe.routing.map(|routing| &routing.heightmap);
        scene_ray::cast(ray, terrain, shown.iter()).map(|t| ray.at(t))
    });
    // With the walls up, the first wall between the eye and that point
    // (or the target, when the ray met nothing) takes its place.
    let hit = if walls_up {
        let end = hit.unwrap_or(view.target);
        let walls: Vec<scene_ray::WallLot<'_>> = lots
            .iter()
            .zip(&tops)
            .map(|((_, floors, walls), &top)| scene_ray::WallLot {
                frame: scene_ray::FloorLot::frame(floors),
                walls,
                top,
            })
            .collect();
        if moved(view.eye, end) {
            scene_ray::wall_hit(view.eye, end, walls.iter())
                .map(|t| std::array::from_fn(|i| view.eye[i] + (end[i] - view.eye[i]) * t))
                .or(hit)
        } else {
            hit
        }
    } else {
        hit
    };
    *scene = Some(Scene {
        view,
        tops,
        walls_up,
        hit,
    });
    hit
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

fn trace_sample_error(name: &str, error: Option<anyhow::Error>) {
    if let Some(error) = error {
        trace_silent_sound(ENTRY, "sample", name, &error_detail(&error));
    }
}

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
                    Ok(Some((clip, gain))) => {
                        self.sounds
                            .play_spatial(None, handle, clip, gain, spatial, None);
                    }
                    silent => {
                        trace_sample_error(&name, silent.err());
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
                    Ok(Some((clip, gain))) => {
                        self.sounds.play_global(handle, clip, gain);
                    }
                    silent => {
                        trace_sample_error(&name, silent.err());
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
