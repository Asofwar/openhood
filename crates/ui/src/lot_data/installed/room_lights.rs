//! Object input of the lot room lighting: the lights and occluders of the
//! `LITE` resource each placed object's Lighting component names, posed in
//! the solver frame and listed by room.
//!
//! See `docs/scriptcore/World.md`, «Источники комнат из LITE».

use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lights, rcol};
use oh_vfs::Vfs;
use oh_world::lot_lighting_job::LevelInput;
use oh_world::lot_lighting_lights::{
    fill_level, object_lights, object_occluders, pose_frame, BuildReport, Frame, LightObject,
    LightingSun, PlacedLights,
};

/// What the Lighting component of a placed object stores.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::lot_data) struct LitPlacement {
    /// Key of the object's light resource.
    pub lite: Tgi,
    /// World position.
    pub position: [f32; 3],
    /// World rotation `(x, y, z, w)`.
    pub rotation: [f32; 4],
    /// Saved level, when the object has a Location.
    pub level: Option<i32>,
    /// Saved dimmer.
    pub dimmer: f32,
    /// Saved colour override.
    pub color: Option<[f32; 3]>,
    /// Visual state bit 0; objects without a saved visual state are shown.
    pub visible: bool,
    /// The object hangs in a slot of another object.
    pub attached: bool,
}

/// The outcome of looking a light resource up.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::lot_data) enum Lookup {
    Found(lights::ObjectLights),
    Missing,
    Unreadable,
}

fn parse(bytes: &[u8]) -> Lookup {
    rcol::parse(bytes)
        .ok()
        .and_then(|graph| lights::parse_lights(&graph).ok())
        .map_or(Lookup::Unreadable, Lookup::Found)
}

/// Reads a light resource from the installed game.
pub(in crate::lot_data) fn installed_lights(vfs: &Vfs, key: Tgi) -> Lookup {
    let Some(entry) = vfs.get(&key) else {
        return Lookup::Missing;
    };
    vfs.read(&entry)
        .map_or(Lookup::Unreadable, |bytes| parse(&bytes))
}

/// Counts of what happened to the lot's lit objects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::lot_data) struct RoomLightsReport {
    /// Objects whose lights were built.
    pub objects: usize,
    /// Objects in a slot of another object, whose pose is not composed yet.
    pub attached: usize,
    /// Objects without a saved Location, placed on level 0.
    pub no_level: usize,
    /// Objects whose light resource is missing.
    pub missing: usize,
    /// Objects whose light resource does not parse.
    pub unreadable: usize,
    /// Objects on a level without a solver.
    pub no_solver: usize,
    /// Light records the builder skipped or approximated.
    pub build: BuildReport,
    /// Lights listed in rooms.
    pub listed: usize,
    /// Window copies that emit.
    pub windows_on: usize,
    /// Object occluders in room clusters.
    pub occluders: usize,
    /// Disc occluders whose marker axis is undetermined.
    pub undetermined_discs: usize,
}

impl RoomLightsReport {
    /// Viewer issues for everything that makes the object input inexact.
    pub(in crate::lot_data) fn issues(&self) -> Vec<String> {
        let mut issues = vec![format!(
            "Room lighting: {} lit objects give {} room lights ({} window copies emit) and {} occluders; lights follow the object stream order, not the game's hash order; window sun is a noon placeholder",
            self.objects, self.listed, self.windows_on, self.occluders
        )];
        let mut add = |count: usize, what: &str| {
            if count != 0 {
                issues.push(format!("Room lighting: {count} {what}"));
            }
        };
        add(
            self.attached,
            "lit objects hang in slots and are not lit yet",
        );
        add(
            self.no_level,
            "lit objects have no saved level; placed on level 0",
        );
        add(self.missing, "lit objects name a missing light resource");
        add(
            self.unreadable,
            "lit objects name an unreadable light resource",
        );
        add(
            self.no_solver,
            "lit objects stand on a level without a solver",
        );
        add(
            self.build.area,
            "area lights are skipped: their record layout is not known",
        );
        add(
            self.build.circle_windows,
            "circle window lights use their radius as the unset shaft size",
        );
        add(
            self.build.other,
            "light records of unknown kinds are skipped",
        );
        add(
            self.undetermined_discs,
            "disc occluders mark cells along an assumed axis",
        );
        issues
    }
}

/// The lot's lit objects with the light resources the lot package stores.
pub(in crate::lot_data) struct RoomLights {
    objects: Vec<LitPlacement>,
    saved: BTreeMap<Tgi, Lookup>,
    to_solver: Frame,
}

/// The frame that takes world positions into lot cells: the lot origin
/// moved to zero, then turned by the lot heading.
pub(in crate::lot_data) fn world_to_lot(origin: [f32; 3], heading: f32) -> Frame {
    let turn = Quat::from_rotation_y(-heading);
    let axis = |v: Vec3| (turn * v).to_array();
    [
        axis(Vec3::X),
        axis(Vec3::Y),
        axis(Vec3::Z),
        (turn * -Vec3::from_array(origin)).to_array(),
    ]
}

/// Collects the light resources stored in the lot package for `objects`.
pub(super) fn read(package: &Package, objects: Vec<LitPlacement>, to_solver: Frame) -> RoomLights {
    let wanted: BTreeSet<_> = objects.iter().map(|o| o.lite).collect();
    let saved = package
        .entries()
        .iter()
        .filter(|entry| wanted.contains(&entry.tgi))
        .map(|entry| {
            let found = package
                .read(entry)
                .map_or(Lookup::Unreadable, |b| parse(&b));
            (entry.tgi, found)
        })
        .collect();
    RoomLights {
        objects,
        saved,
        to_solver,
    }
}

impl RoomLights {
    /// Fills each level's room light lists and occluder clusters, looking
    /// light resources up in the lot package and then with `installed`.
    pub(in crate::lot_data) fn apply(
        &self,
        levels: &mut [LevelInput],
        sunny: &BTreeSet<u32>,
        mut installed: impl FnMut(Tgi) -> Lookup,
    ) -> RoomLightsReport {
        let mut report = RoomLightsReport::default();
        let sun = LightingSun {
            direction: [0.0, 1.0, 0.0],
            color: [1.0; 3],
            sky: None,
            hour: 12.0,
        };
        let mut cache = self.saved.clone();
        let solvers: BTreeSet<i32> = levels.iter().map(|l| l.level).collect();
        let mut placed = Vec::new();
        for object in &self.objects {
            if object.attached {
                report.attached += 1;
                continue;
            }
            let found = cache
                .entry(object.lite)
                .or_insert_with(|| installed(object.lite));
            let lite = match found {
                Lookup::Found(lite) => lite,
                Lookup::Missing => {
                    report.missing += 1;
                    continue;
                }
                Lookup::Unreadable => {
                    report.unreadable += 1;
                    continue;
                }
            };
            let level = object.level.unwrap_or_else(|| {
                report.no_level += 1;
                0
            });
            if !solvers.contains(&level) {
                report.no_solver += 1;
                continue;
            }
            let pose = pose_frame(object.rotation, object.position);
            let light_object = LightObject {
                pose,
                dimmer: object.dimmer,
                color: object.color,
                visible: object.visible,
            };
            let lights = object_lights(
                &lite.lights,
                &light_object,
                self.to_solver,
                &sun,
                &mut report.build,
            );
            let occluders = object_occluders(&lite.occluders(), pose, self.to_solver);
            let p = self.to_solver;
            let [x, _, z] = object.position;
            let origin = [
                (p[0][0] * x + p[3][0]) + p[2][0] * z,
                (p[0][2] * x + p[3][2]) + p[2][2] * z,
            ];
            report.objects += 1;
            placed.push(PlacedLights {
                level,
                origin,
                visible: object.visible,
                lights,
                occluders,
            });
        }
        for level in levels {
            let filled = fill_level(level, sunny, &placed, &sun);
            report.listed += filled.listed;
            report.windows_on += filled.windows_on;
            report.occluders += filled.occluders;
            report.undetermined_discs += filled.undetermined_discs;
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use oh_world::lot_lighting::LightingCell;

    fn record(kind: u32, fields: &[(usize, f32)]) -> lights::LightRecord {
        let mut words = [0u32; 31];
        for &(offset, value) in fields {
            words[offset / 4 - 1] = value.to_bits();
        }
        lights::LightRecord { kind, words }
    }

    fn key(instance: u64) -> Tgi {
        Tgi {
            type_id: 0x03B4_C61D,
            group: 0,
            instance,
        }
    }

    fn placement(instance: u64, x: f32) -> LitPlacement {
        LitPlacement {
            lite: key(instance),
            position: [x, 1.0, 0.5],
            rotation: [0.0, 0.0, 0.0, 1.0],
            level: Some(0),
            dimmer: 1.0,
            color: None,
            visible: true,
            attached: false,
        }
    }

    #[test]
    fn objects_light_the_rooms_they_stand_in_and_report_the_rest() {
        let bulb = lights::ObjectLights {
            version: 4,
            lights: vec![record(
                3,
                &[(0x10, 1.0), (0x14, 1.0), (0x18, 1.0), (0x1C, 1.0)],
            )],
            occluder_count: 0,
            occluder_words: Vec::new(),
        };
        let mut attached = placement(1, 0.5);
        attached.attached = true;
        let mut upstairs = placement(1, 0.5);
        upstairs.level = Some(3);
        let lights = RoomLights {
            objects: vec![
                placement(1, 0.5),
                placement(2, 0.5),
                attached,
                upstairs,
                placement(1, 1.5),
            ],
            saved: BTreeMap::from([(key(1), Lookup::Found(bulb))]),
            to_solver: world_to_lot([0.0; 3], 0.0),
        };
        let cell = |room| {
            Some(LightingCell {
                rooms: [room; 4],
                masks: [0; 7],
                height: 0.0,
            })
        };
        let mut levels = vec![LevelInput {
            level: 0,
            size: [2, 1],
            cells: vec![cell(7), cell(0)],
            matrix: world_to_lot([0.0; 3], 0.0),
            origin_y: 0.0,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        }];
        let report = lights.apply(&mut levels, &BTreeSet::new(), |_| Lookup::Missing);
        assert_eq!(report.objects, 2);
        assert_eq!(report.missing, 1);
        assert_eq!(report.attached, 1);
        assert_eq!(report.no_solver, 1);
        assert_eq!(levels[0].lights[&7].len(), 1);
        // The street of level 0 lists its light twice.
        assert_eq!(levels[0].lights[&0].len(), 2);
        assert_eq!(report.listed, 3);
    }

    #[test]
    fn lot_frames_move_the_origin_and_turn_by_the_heading() {
        let m = world_to_lot([10.0, 0.0, 20.0], std::f32::consts::FRAC_PI_2);
        let p = [11.0, 0.0, 20.0];
        let lot = [
            (m[0][0] * p[0] + m[3][0]) + m[2][0] * p[2],
            (m[0][2] * p[0] + m[3][2]) + m[2][2] * p[2],
        ];
        assert!((lot[0]).abs() < 1e-5 && (lot[1] - 1.0).abs() < 1e-5);
    }
}
