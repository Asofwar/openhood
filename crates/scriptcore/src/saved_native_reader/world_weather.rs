//! Script-controlled presentation belongs to one reader. Gathering the
//! snapshot never calls back into a managed assembly or the scene worker.
use super::{lot_state, Reader, READERS};
use crate::weather::{self, index};
use anyhow::{anyhow, Result};
use oh_world::lot_weather::{AreaFog, Environment, HouseLights, Room, Snapshot};
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    catalog_snow: HashMap<oh_dbpf::Tgi, bool>,
}

impl State {
    pub(super) fn advance(&mut self, seconds: f32) {
        self.elapsed += f64::from(seconds);
        self.lighting.advance(seconds);
    }
}

#[derive(Default)]
pub(super) struct Lot {
    hidden: [bool; 2],
    lights: HouseLights,
    highlight: [f32; 3],
    strobes: BTreeMap<u16, f32>,
    shell_revision: u64,
    ground: ground::Cache,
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
        lot.weather.hidden[usize::from(outside)] = !visible
    });
}

/// An outside-only command changes the exterior scene node directly.
/// Refreshing the lot recalculates that node from the lot-wide gate.
pub(crate) fn refresh_visibility(id: u64) {
    lot_state::change(id, |lot| lot.weather.hidden[1] = lot.weather.hidden[0]);
}

pub(crate) fn highlight_color(id: u64, color: [f32; 3]) {
    if color.iter().all(|v| v.is_finite()) {
        lot_state::change(id, |lot| lot.weather.highlight = color);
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
        }
    });
}

pub(crate) fn visual_override(mode: u32) {
    update(|_| weather::with(|settings| settings.set_world_mode(mode)));
}

pub(crate) fn lighting(index: i32) {
    let profile = lighting::load(index);
    update(|reader| reader.presentation.lighting.set(index, profile));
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
pub(super) fn marker(reader: &mut Reader, owner: u64, kind: u32, set: bool) {
    let current = reader
        .locations
        .get(&owner)
        .and_then(|p| Some((p.lot, p.room?)));
    let previous = reader.room_markers.remove_scene_seed(kind, owner);
    if kind == 4 {
        if let Some((id, room)) = previous.filter(|&old| !set || Some(old) != current) {
            if let Some(lot) = reader.lot_state.get_mut(&id) {
                lot.weather.strobes.remove(&(room as u16));
            }
        }
    }
    if set {
        if let Some((id, room)) = current.filter(|(id, _)| reader.lot_ids.contains(id)) {
            reader.room_markers.set(kind, id, owner, room);
        }
    }
}

pub(super) fn forget(reader: &mut Reader, owner: u64) {
    reader.presentation.areas.remove(&owner);
    reader.presentation.highlights.remove(&owner);
    for kind in [0, 1, 4] {
        marker(reader, owner, kind, false);
    }
}

fn rooms(reader: &Reader, id: u64, lot: &Lot) -> Vec<Room> {
    let mut rooms = BTreeMap::<u16, Room>::new();
    for kind in [0, 4] {
        for &key in reader.room_markers.rooms(kind, id).into_iter().flatten() {
            let id = key as u16;
            let room = rooms.entry(id).or_insert_with(|| Room {
                id,
                ..Room::default()
            });
            if kind == 0 {
                room.fog = 1;
            } else {
                room.strobe = 1;
                room.delay = lot.strobes.get(&id).copied().unwrap_or_default();
            }
        }
    }
    rooms.into_values().collect()
}

pub(crate) fn snapshot(id: u64) -> Result<Snapshot> {
    let force = crate::scene_picture::force_visibility();
    let tick = i64::try_from(crate::tasks::oh_task_now()).unwrap_or_default();
    let hour = crate::ambient_world::seconds_of_day(tick) / 3600.;
    let package = crate::save_resource_scope::active_package()?;
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?;
    let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) else {
        return Ok(Snapshot::default());
    };
    let values = weather::with(|settings| settings.values());
    let snow = ground::snow_amount(&values);
    let cover = ground::cover(reader, package.as_ref(), id, snow)?;
    let models = ground::models(reader, id, snow);
    let state = &reader.presentation;
    let empty = Lot::default();
    let lot = reader.lot_state.get(&id).map_or(&empty, |s| &s.weather);
    let environment = Environment {
        show_interior: u8::from(force || !lot.hidden[0]),
        show_exterior: u8::from(force || !lot.hidden[1]),
        force_visibility: u8::from(force),
        use_shell: u8::from(
            !force && state.imposter && (!reader.camera_map || !state.high_map_detail),
        ),
        shell_revision: lot.shell_revision,
        highlight: lot.highlight,
        lights: lot.lights,
        lighting: state.lighting.current(),
        fog_fade_ms: state.fog_fade_ms,
        elapsed: state.elapsed,
        hour,
        snow,
        leaf_loss: values[index::LEAF_LOSS],
        foliage_color: values[index::FOLIAGE_COLOR],
    };
    Ok(Snapshot {
        environment,
        rooms: rooms(reader, id, lot),
        areas: state.areas.values().copied().collect(),
        models,
        cover,
    })
}
