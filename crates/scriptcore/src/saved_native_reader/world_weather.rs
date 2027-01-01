//! Script-controlled presentation belongs to one reader. Gathering the
//! snapshot never calls back into a managed assembly or the scene worker.
use super::{lot_roster, lot_state, Reader, READERS};
use crate::weather::{self, index};
use anyhow::{anyhow, Result};
use oh_world::lot_weather::{AreaFog, Environment, HouseLights, Room, Snapshot};
use oh_world::precipitation::Precipitation;
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod grid;
mod ground;
mod lighting;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    areas: BTreeMap<u64, AreaFog>,
    highlights: BTreeSet<u64>,
    fog_fade_ms: i32,
    elapsed: f64,
    imposter: bool,
    high_map_detail: bool,
    lighting: lighting::Transition,
    profiles: lighting::Profiles,
    strobe_default: f32,
    catalog_snow: HashMap<oh_dbpf::Tgi, bool>,
    snow_shelters: ground::objects::Shelters,
}

impl State {
    pub(super) fn advance(&mut self, seconds: f32) {
        self.elapsed += f64::from(seconds);
        self.lighting.advance(seconds);
    }

    fn select_lighting(&mut self, mode: u32, index: i32) {
        let known = matches!(
            mode,
            weather::DYSTOPIA | weather::UTOPIA | weather::ORDINARY_WORLD
        );
        let profile = known.then(|| self.profiles.get(mode, index).unwrap_or_default());
        self.lighting.set(index, profile);
    }

    fn use_shell(&self, id: u64, active: Option<u64>, force: bool) -> bool {
        !force && self.imposter && !(self.high_map_detail && active == Some(id))
    }
}

#[derive(Default)]
pub(super) struct Lot {
    hide_levels: bool,
    outside_override: Option<bool>,
    lights: HouseLights,
    highlight: Option<[f32; 3]>,
    strobes: BTreeMap<u16, f32>,
    shell_revision: u64,
    ground: ground::Cache,
    grid: grid::Cache,
}

/// What falls round the camera of the last frame.
fn precipitation(reader: &Reader, values: &[f32]) -> Precipitation {
    let ground = reader
        .applied_camera
        .zip(reader.routing.as_ref())
        .and_then(|(view, routing)| routing.heightmap.sample_height(view.eye[0], view.eye[2]));
    Precipitation {
        kind: values[index::PRECIPITATION_TYPE] as u32,
        strength: values[index::PRECIPITATION_INTENSITY],
        seconds: crate::game_time::shader_seconds(),
        // Off the heightmap no layer of rain is below the ground.
        ground: ground.unwrap_or(f32::MIN),
    }
}

fn update(action: impl FnOnce(&mut Reader)) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            action(reader);
        }
    }
}

pub(crate) fn holiday_lights(id: u64, enabled: u8, multicolored: u8, style: u16, rgb: [f32; 3]) {
    lot_state::change(id, |lot| {
        lot.weather.lights = HouseLights {
            enabled,
            multicolored,
            style: style as u8,
            rgb: rgb.map(|x| (255. * x).round_ties_even() as u8),
        };
    });
}

pub(crate) fn holiday_enabled(id: u64) -> i8 {
    lot_state::read(id, |lot| lot.weather.lights.enabled as i8)
}

pub(crate) fn visibility(id: u64, visible: bool, outside: bool) {
    lot_state::change(id, |lot| {
        if outside {
            lot.weather.outside_override = Some(visible);
        } else {
            lot.weather.hide_levels = !visible;
            lot.weather.outside_override = None;
        }
    });
}

/// An outside-only command changes the exterior scene node directly.
/// A full refresh returns that node to the normal display-level selection.
pub(crate) fn refresh_visibility(id: u64) {
    lot_state::change(id, |lot| lot.weather.outside_override = None);
}

pub(crate) fn highlight_color(id: u64, color: [f32; 3]) {
    if color.iter().all(|v| v.is_finite()) {
        // Near-white RGB disables the tint, including overbright commands.
        let tint = (color[2] + color[1] + color[0] < 3. - 0.01).then_some(color);
        lot_state::change(id, |lot| lot.weather.highlight = tint);
    }
}

pub(crate) fn highlight(owner: u64, on: bool) {
    update(|reader| {
        if !reader.world.set_object_highlight(owner, on) {
            return;
        }
        if on {
            reader.presentation.highlights.insert(owner);
        } else {
            reader.presentation.highlights.remove(&owner);
        }
    });
}

pub(crate) fn snow_update(id: u64) {
    lot_state::change(id, |lot| lot.weather.ground.invalidate());
}

pub(crate) fn imposter(enable: bool) {
    update(|reader| reader.presentation.imposter = enable);
}

pub(crate) fn map_detail(allow_high: bool) {
    update(|reader| reader.presentation.high_map_detail = allow_high);
}

pub(crate) fn regenerate(id: u64) {
    update(|reader| {
        reader.presentation.imposter = true;
        if reader.lot_ids.contains(&id) {
            let lot = &mut reader.lot_state.entry(id).or_default().weather;
            lot.shell_revision = lot.shell_revision.wrapping_add(1);
            lot.ground.invalidate();
            crate::save_resource_scope::mark_lot(id);
        }
    });
}

pub(crate) fn visual_override(mode: u32) {
    update(|_| weather::with(|settings| settings.set_world_mode(mode)));
}

pub(crate) fn lighting(index: i32) {
    let mode = weather::with(|w| w.world_mode());
    update(|reader| reader.presentation.select_lighting(mode, index));
}

/// Saved worlds usually omit the shared lighting INIs. Resolve the base
/// world once while it is mounted, outside the reader lock. The world's own
/// profile applies from here on, before any script selects one.
pub(crate) fn load_profiles(
    handle: u32,
    world: &oh_dbpf::Package,
    base: Option<&oh_dbpf::Package>,
) {
    let profiles = lighting::Profiles::load(world, base);
    let strobe_default = lighting::strobe_default().unwrap_or_default();
    let mode = weather::with(|w| w.world_mode());
    update(|reader| {
        if reader.handle == handle {
            reader.presentation.profiles = profiles;
            reader.presentation.select_lighting(mode, 0);
            reader.presentation.strobe_default = strobe_default;
        }
    });
}

pub(crate) fn fog_fade(seconds: f32) {
    let milliseconds = (seconds * (1. / 0.001_f32)).round_ties_even() as i32;
    update(|reader| reader.presentation.fog_fade_ms = milliseconds);
}

pub(crate) fn area_fog(owner: u64, planes: [f32; 2], radii: [f32; 2], hours: [f32; 2]) {
    update(|reader| {
        if radii.iter().any(|&radius| radius < 0.01) {
            reader.presentation.areas.remove(&owner);
            return;
        }
        if !planes
            .iter()
            .chain(&radii)
            .chain(&hours)
            .all(|v| v.is_finite())
        {
            return;
        }
        if let Some(pose) = reader.world.world_pose(owner) {
            reader.presentation.areas.insert(
                owner,
                AreaFog {
                    position: pose.position,
                    planes,
                    radii,
                    hours,
                },
            );
        }
    });
}

pub(crate) fn strobe(id: u64, room: i32, delay: f32) {
    update(|reader| {
        if delay.is_finite()
            && reader.lot_ids.contains(&id)
            && reader
                .room_markers
                .rooms(4, id)
                .is_some_and(|set| set.contains(&(room as i16)))
        {
            reader
                .lot_state
                .entry(id)
                .or_default()
                .weather
                .strobes
                .insert(room as u16, delay);
        }
    });
}

/// Remove the old registration by owner before publishing a move.
///
/// A seed keeps the tile of its owner's Location. Public rooms (3) are rooms
/// of definition 2, like the Location's. The other kinds mark the rooms the
/// scene draws, which are those of definition 0.
pub(super) fn marker(reader: &mut Reader, owner: u64, kind: u32, set: bool) {
    let mut unread = false;
    let current = set
        .then(|| {
            let object = reader.world.get(reader.world.handle_for_guid(owner)?)?;
            let mut location = object.location?;
            let (lot, level, room) = reader.resolved_location(owner, location)?;
            if !reader.lot_ids.contains(&lot) {
                return None;
            }
            location.level = level;
            let room = if kind == 3 {
                room as i16
            } else {
                let room = super::slot_links::own_room(reader, object, lot, location, 0);
                unread = room.is_none();
                room?
            };
            Some((lot, room))
        })
        .flatten();
    if unread {
        super::record_unimplemented_in(reader, "World_SetRoomMarkerSeed");
    }
    let previous = reader.room_markers.remove_scene_seed(kind, owner);
    if let Some((id, room)) = current {
        reader.room_markers.set(kind, id, owner, room);
    }
    // A move can change the chargeable rooms on both sides of a lot boundary.
    if kind == 3 && previous != current {
        let old = previous.map(|(id, _)| id);
        let new = current.map(|(id, _)| id);
        if let Some(id) = old {
            super::lot_state::worth::invalidate(reader, id);
        }
        if let Some(id) = new.filter(|_| new != old) {
            super::lot_state::worth::invalidate(reader, id);
        }
    }
    if kind == 4 {
        if let Some((id, room)) = previous.filter(|&(id, room)| {
            !reader
                .room_markers
                .rooms(kind, id)
                .is_some_and(|rooms| rooms.contains(&room))
        }) {
            if let Some(lot) = reader.lot_state.get_mut(&id) {
                lot.weather.strobes.remove(&(room as u16));
            }
        }
    }
}

pub(super) fn forget(reader: &mut Reader, owner: u64) {
    reader.presentation.areas.remove(&owner);
    reader.presentation.highlights.remove(&owner);
    for kind in crate::room_markers::MODELLED_KINDS {
        marker(reader, owner, kind, false);
    }
}

fn rooms(reader: &Reader, id: u64, lot: &Lot) -> Vec<Room> {
    let mut rooms = BTreeMap::<u16, Room>::new();
    for kind in [0, 2, 4] {
        for &key in reader.room_markers.rooms(kind, id).into_iter().flatten() {
            let id = key as u16;
            let room = rooms.entry(id).or_insert_with(|| Room {
                id,
                ..Room::default()
            });
            if kind == 0 {
                room.fog = 1;
            } else if kind == 2 {
                room.black_light = 1;
            } else {
                room.strobe = 1;
                room.delay = lot
                    .strobes
                    .get(&id)
                    .copied()
                    .unwrap_or(reader.presentation.strobe_default);
            }
        }
    }
    rooms.into_values().collect()
}

pub(crate) fn snapshot(id: u64) -> Result<Snapshot> {
    let force = crate::scene_picture::force_visibility();
    let active = crate::display_levels::active();
    let tick = i64::try_from(crate::tasks::oh_task_now()).unwrap_or_default();
    let hour = crate::ambient_world::seconds_of_day(tick) / 3600.;
    let package = crate::save_resource_scope::active_package()?;
    let display = crate::display_levels::with_lot(
        id,
        || crate::save_handles::lot_display_levels(package.as_deref()?, id).ok(),
        |levels| *levels,
    );
    let basement = display.is_some_and(|levels| levels.basement_shown());
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?;
    let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) else {
        return Ok(Snapshot::default());
    };
    let values = weather::with(|settings| settings.values());
    let snow = super::snow::snow_amount(&values);
    let grid = match (display, package.as_ref()) {
        (Some(levels), Some(package))
            if !force && active == Some(id) && reader.play_mode.editor() =>
        {
            grid::visible(reader, package, id, levels.current)?
        }
        _ => Vec::new(),
    };
    let owners = if snow > 0. || !reader.presentation.highlights.is_empty() {
        lot_roster::contents(reader, id)
    } else {
        Vec::new()
    };
    let cover = ground::cover(reader, package.as_ref(), id, snow, &owners)?;
    let models = ground::models(reader, &owners, snow);
    let state = &reader.presentation;
    let empty = Lot::default();
    let lot = reader.lot_state.get(&id).map_or(&empty, |s| &s.weather);
    let scene = weather::sky(hour, &values);
    let environment = Environment {
        show_interior: u8::from(force || !lot.hide_levels),
        show_exterior: u8::from(force || lot.outside_override.unwrap_or(!basement)),
        force_visibility: u8::from(force),
        use_shell: u8::from(state.use_shell(id, active, force)),
        shell_revision: lot.shell_revision,
        highlight: lot.highlight.unwrap_or([1.; 3]),
        lights: lot.lights,
        lighting: state.lighting.current(),
        fog_fade_ms: state.fog_fade_ms,
        elapsed: state.elapsed,
        hour,
        snow,
        leaf_loss: values[index::LEAF_LOSS],
        foliage_color: values[index::FOLIAGE_COLOR],
        precipitation: precipitation(reader, &values),
        haze: scene.haze,
        water: scene.water,
        sky: scene.sky,
        light_day: scene.light_day,
    };
    Ok(Snapshot {
        environment,
        rooms: rooms(reader, id, lot),
        grid,
        areas: state.areas.values().copied().collect(),
        models,
        cover,
    })
}
