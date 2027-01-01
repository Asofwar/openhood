//! Object input of the lot room lighting: the lights and occluders of the
//! `LITE` resource each placed object's Lighting component names, posed in
//! the solver frame and listed by room.
//!
//! See `docs/scriptcore/World.md`, «Источники комнат из LITE».

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::{ParentSlot, SlotTable, RSLT_TYPE};
use oh_formats::{lights, rcol};
use oh_vfs::Vfs;
use oh_world::lot_lighting::{LightShape, RigLight, RoomLight};
use oh_world::lot_lighting_job::{LevelInput, LotLightingJob};
use oh_world::lot_lighting_lights::{
    applied_dimmer, fill_level, object_lights, object_occluders, outdoor_lights, pose_frame,
    BuildReport, Frame, LightObject, LightingSun, PlacedLights,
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
    /// Native object id.
    pub native_id: u64,
    /// The slot of another object the object hangs in; `position` and
    /// `rotation` are then relative to that slot.
    pub parent: Option<ParentSlot>,
}

/// The saved pose of any placed object, needed to pose the objects that
/// hang in its slots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::lot_data) struct PoseNode {
    /// Position, in the world or relative to the parent slot.
    pub position: [f32; 3],
    /// Rotation `(x, y, z, w)`, in the world or relative to the parent slot.
    pub rotation: [f32; 4],
    /// The slot of another object the object hangs in.
    pub parent: Option<ParentSlot>,
    /// The object's own slot table.
    pub slots: Option<Tgi>,
}

/// Row-major rigid transform, translation in the last column.
type Affine = [[f32; 4]; 3];

/// Why a slot child could not be posed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unposed {
    /// The link asks for a slot on a rig bone.
    Bone,
    /// The parent, its slot table or the slot is missing, or the slot
    /// needs an adjustment the static table does not give.
    Slot,
}

fn affine(rotation: [f32; 4], position: [f32; 3]) -> Affine {
    let [x, y, z, w] = rotation;
    let [px, py, pz] = position;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
            px,
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
            py,
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
            pz,
        ],
    ]
}

fn compose(parent: &Affine, local: &Affine) -> Affine {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let value = parent[row][0] * local[0][column]
                + parent[row][1] * local[1][column]
                + parent[row][2] * local[2][column];
            if column == 3 {
                value + parent[row][3]
            } else {
                value
            }
        })
    })
}

/// Rotation and translation of a rigid transform.
fn rotation_position(m: &Affine) -> ([f32; 4], [f32; 3]) {
    let column = |c: usize| Vec3::new(m[0][c], m[1][c], m[2][c]);
    let rotation = Quat::from_mat3(&glam::Mat3::from_cols(column(0), column(1), column(2)))
        .normalize()
        .to_array();
    (rotation, [m[0][3], m[1][3], m[2][3]])
}

/// The key the game tries once when a key is in no package: the same key
/// with group bit 27 flipped, for groups without any of the top four bits.
fn fallback_key(key: Tgi) -> Option<Tgi> {
    (key.group & 0xF000_0000 == 0).then_some(Tgi {
        group: key.group ^ 0x0800_0000,
        ..key
    })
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
    let Some(entry) = vfs.find(&key) else {
        return Lookup::Missing;
    };
    vfs.read(&entry)
        .map_or(Lookup::Unreadable, |bytes| parse(&bytes))
}

/// The key is the FNV-1 of the lower-case INI name without its extension.
fn installed_rigs(vfs: &Vfs) -> Result<std::borrow::Cow<'_, [u8]>> {
    let key = Tgi {
        type_id: 0x1f88_6ead,
        group: 0,
        instance: 0xb835_0818_0dd9_e97f,
    };
    let entry = vfs.get(&key).context("missing CustomLightRigging.ini")?;
    vfs.read(&entry)
}

/// NoLight is the four-direction fill for objects in dim rooms.
pub(in crate::lot_data) fn installed_no_light_rig(vfs: &Vfs) -> Result<Vec<RigLight>> {
    let bytes = installed_rigs(vfs)?;
    no_light_rig(std::str::from_utf8(&bytes)?)
}

/// The private Sim scene has its own pixel and vertex light banks.
pub fn pie_menu_lights(vfs: &Vfs) -> Result<oh_render::preview::HeadLights> {
    let bytes = installed_rigs(vfs)?;
    menu_lights(std::str::from_utf8(&bytes)?)
}

/// Resolve a per-object light rig without assuming a fixed list of
/// expansion pack profiles. A missing key leaves the camera default active.
pub fn custom_head_lights(vfs: &Vfs, id: u32) -> Result<Option<oh_render::preview::HeadLights>> {
    let bytes = installed_rigs(vfs)?;
    named_lights(std::str::from_utf8(&bytes)?, id)
}

/// Expansions add thumbnail profiles in their own resource groups.
pub fn portrait_lights(vfs: &Vfs, profile: &str) -> Result<Option<oh_render::preview::HeadLights>> {
    let id = oh_world::lot_lighting::light_rig_id(profile.encode_utf16());
    for entry in vfs.instance_matches(0x1f88_6ead, 0xb835_0818_0dd9_e97f) {
        let bytes = vfs.read(&entry)?;
        if let Some(lights) = named_lights(std::str::from_utf8(&bytes)?, id)? {
            return Ok(Some(lights));
        }
    }
    Ok(None)
}

fn named_lights(text: &str, id: u32) -> Result<Option<oh_render::preview::HeadLights>> {
    for line in text.trim_start_matches('\u{feff}').lines() {
        let section = line
            .split([';', '#', '/'])
            .next()
            .unwrap_or_default()
            .trim();
        let Some(name) = section.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            continue;
        };
        if oh_world::lot_lighting::light_rig_id(name.encode_utf16()) == id {
            return profile_lights(text, section).map(Some);
        }
    }
    Ok(None)
}

fn menu_lights(text: &str) -> Result<oh_render::preview::HeadLights> {
    profile_lights(text, "[PieMenu]")
}

fn profile_lights(text: &str, section: &str) -> Result<oh_render::preview::HeadLights> {
    let mut lights = oh_render::preview::HeadLights::default();
    for (base, prefix) in [(0, ""), (4, "vertex")] {
        for (i, light) in light_rig(text, section, prefix)?.into_iter().enumerate() {
            let [x, y, z] = light.direction;
            let [r, g, b] = light.color;
            lights.directions[base + i] = [x, y, z, 0.];
            lights.colors[base + i] = [r, g, b, 0.];
        }
    }
    Ok(lights)
}

fn no_light_rig(text: &str) -> Result<Vec<RigLight>> {
    let rig = light_rig(text, "[NoLight]", "")?;
    ensure!(!rig.is_empty(), "empty [NoLight] rig");
    Ok(rig)
}

fn light_rig(text: &str, section: &str, prefix: &str) -> Result<Vec<RigLight>> {
    let mut fields = BTreeMap::new();
    let mut selected = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line
            .split([';', '#', '/'])
            .next()
            .unwrap_or_default()
            .trim();
        if line.starts_with('[') {
            selected = line.eq_ignore_ascii_case(section);
        } else if selected {
            if let Some((key, value)) = line.split_once('=') {
                fields.insert(key.trim().to_ascii_lowercase(), value.trim());
            }
        }
    }
    ensure!(!fields.is_empty(), "missing {section} lighting profile");
    let vector = |s: &str| -> Result<Vec3> {
        let components = s
            .strip_prefix('(')
            .and_then(|v| v.strip_suffix(')'))
            .context("expected a vector in parentheses")?;
        let mut values = components.split(',');
        let mut next = || -> Result<f32> {
            Ok(values
                .next()
                .context("missing vector component")?
                .trim()
                .parse()?)
        };
        let vector = Vec3::new(next()?, next()?, next()?);
        ensure!(
            values.next().is_none() && vector.is_finite(),
            "invalid light vector"
        );
        Ok(vector)
    };
    let mut rig = Vec::new();
    for i in 0..4 {
        let Some(color) = fields.get(&format!("{prefix}color{i}")) else {
            continue;
        };
        let intensity: f32 = fields
            .get(&format!("{prefix}intensity{i}"))
            .copied()
            .unwrap_or("1")
            .parse()?;
        let color = vector(color)? * intensity;
        ensure!(color.is_finite(), "invalid light intensity");
        if color == Vec3::ZERO {
            continue;
        }
        let direction = vector(
            fields
                .get(&format!("{prefix}direction{i}"))
                .context("missing light direction")?,
        )?
        .try_normalize()
        .context("invalid light direction")?;
        rig.push(RigLight {
            direction: direction.to_array(),
            color: color.to_array(),
        });
    }
    Ok(rig)
}

/// Counts of what happened to the lot's lit objects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::lot_data) struct RoomLightsReport {
    /// Objects whose lights were built.
    pub objects: usize,
    /// Objects in a slot of another object whose pose could not be made.
    pub attached: usize,
    /// Objects in a rig bone slot.
    pub bone_slots: usize,
    /// Objects in a slot of another object, posed through it.
    pub slotted: usize,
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
            "Room lighting: {} lit objects give {} room lights ({} window copies emit) and {} occluders; lights follow object stream order; windows use the daytime rule",
            self.objects, self.listed, self.windows_on, self.occluders
        )];
        let mut add = |count: usize, what: &str| {
            if count != 0 {
                issues.push(format!("Room lighting: {count} {what}"));
            }
        };
        add(
            self.slotted,
            "lit objects hang in slots of other objects and are posed through them",
        );
        add(
            self.bone_slots,
            "lit objects hang in rig bone slots, which are not posed yet; not lit",
        );
        add(
            self.attached,
            "lit objects hang in slots that could not be resolved (missing parent, slot table or slot, or a slot that needs an adjustment); not lit",
        );
        add(
            self.no_level,
            "lit objects have no saved level; placed on level 0",
        );
        add(
            self.missing,
            "lit objects name a light resource that is in no installed package (content not in the install, such as store downloads in the user folder, which is not read)",
        );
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
    /// Saved poses of all placed objects, by native id.
    nodes: BTreeMap<u64, PoseNode>,
    /// Slot tables stored in the lot package.
    saved_slots: BTreeMap<Tgi, Option<SlotTable>>,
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
pub(super) fn read(
    package: &Package,
    objects: Vec<LitPlacement>,
    nodes: BTreeMap<u64, PoseNode>,
    to_solver: Frame,
) -> RoomLights {
    let wanted: BTreeSet<_> = objects
        .iter()
        .flat_map(|o| std::iter::once(o.lite).chain(fallback_key(o.lite)))
        .collect();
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
    let slot_keys: BTreeSet<Tgi> = nodes.values().filter_map(|node| node.slots).collect();
    let saved_slots = package
        .entries()
        .iter()
        .filter(|entry| slot_keys.contains(&entry.tgi))
        .map(|entry| {
            let table = package
                .read(entry)
                .ok()
                .and_then(|bytes| oh_formats::lot::parse_slot_table(&bytes).ok());
            (entry.tgi, table)
        })
        .collect();
    RoomLights {
        objects,
        saved,
        to_solver,
        nodes,
        saved_slots,
    }
}

/// Reads a slot table from the installed game.
pub(in crate::lot_data) fn installed_slots(vfs: &Vfs, key: Tgi) -> Option<SlotTable> {
    if key.type_id != RSLT_TYPE {
        return None;
    }
    let entry = vfs.find(&key)?;
    let bytes = vfs.read(&entry).ok()?;
    oh_formats::lot::parse_slot_table(&bytes).ok()
}

/// Poses objects in the world: a root object by its saved transform, a
/// slot child by its parent's world pose, then the parent's static slot
/// matrix, then its own saved transform. A link that asks for a rig bone
/// slot is not posed.
struct Poser<'a, F> {
    nodes: &'a BTreeMap<u64, PoseNode>,
    saved_slots: &'a BTreeMap<Tgi, Option<SlotTable>>,
    installed: F,
    tables: BTreeMap<Tgi, Option<SlotTable>>,
    poses: BTreeMap<u64, Result<Affine, Unposed>>,
}

impl<F: FnMut(Tgi) -> Option<SlotTable>> Poser<'_, F> {
    fn slot(&mut self, key: Tgi, name: u32) -> Option<[[f32; 4]; 3]> {
        if let Some(table) = self.saved_slots.get(&key) {
            return table.as_ref()?.static_placement_matrix(name);
        }
        let installed = &mut self.installed;
        self.tables
            .entry(key)
            .or_insert_with(|| installed(key))
            .as_ref()?
            .static_placement_matrix(name)
    }

    fn world(&mut self, id: u64, depth: usize) -> Result<Affine, Unposed> {
        if let Some(pose) = self.poses.get(&id) {
            return *pose;
        }
        let pose = match self.nodes.get(&id).copied() {
            None => Err(Unposed::Slot),
            Some(node) => self.compose_node(node, depth),
        };
        self.poses.insert(id, pose);
        pose
    }

    fn compose_node(&mut self, node: PoseNode, depth: usize) -> Result<Affine, Unposed> {
        let local = affine(node.rotation, node.position);
        let Some(link) = node.parent else {
            return Ok(local);
        };
        if link.flags[1] != 0 {
            return Err(Unposed::Bone);
        }
        // Saved parent chains are short; a longer one is a cycle.
        if depth > 64 {
            return Err(Unposed::Slot);
        }
        let parent = self
            .world(link.object_id, depth + 1)
            .map_err(|_| Unposed::Slot)?;
        let key = self
            .nodes
            .get(&link.object_id)
            .and_then(|parent| parent.slots)
            .ok_or(Unposed::Slot)?;
        let slot = self.slot(key, link.slot_hash).ok_or(Unposed::Slot)?;
        let world = compose(&compose(&parent, &slot), &local);
        if world.iter().flatten().all(|v| v.is_finite()) {
            Ok(world)
        } else {
            Err(Unposed::Slot)
        }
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
        installed_slots: impl FnMut(Tgi) -> Option<SlotTable>,
    ) -> RoomLightsReport {
        let mut report = RoomLightsReport::default();
        let mut cache = self.saved.clone();
        let solvers: BTreeSet<i32> = levels.iter().map(|l| l.level).collect();
        let mut placed = Vec::new();
        let mut poser = Poser {
            nodes: &self.nodes,
            saved_slots: &self.saved_slots,
            installed: installed_slots,
            tables: BTreeMap::new(),
            poses: BTreeMap::new(),
        };
        for object in &self.objects {
            let (rotation, position) = match object.parent {
                None => (object.rotation, object.position),
                Some(_) => {
                    let node = PoseNode {
                        position: object.position,
                        rotation: object.rotation,
                        parent: object.parent,
                        slots: None,
                    };
                    match poser.compose_node(node, 0) {
                        Ok(world) => {
                            report.slotted += 1;
                            rotation_position(&world)
                        }
                        Err(Unposed::Bone) => {
                            report.bone_slots += 1;
                            continue;
                        }
                        Err(Unposed::Slot) => {
                            report.attached += 1;
                            continue;
                        }
                    }
                }
            };
            let lite = match lite(&mut cache, object.lite, &mut installed) {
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
            let light_object = LightObject {
                pose: pose_frame(rotation, position),
                dimmer: applied_dimmer(1.0, object.dimmer),
                color: object.color,
                visible: object.visible,
            };
            report.objects += 1;
            placed.push(place(
                lite,
                (object.native_id, level),
                &light_object,
                self.to_solver,
                &mut report.build,
            ));
        }
        for level in levels {
            let filled = fill_level(level, sunny, &placed, &NOON);
            report.listed += filled.listed;
            report.windows_on += filled.windows_on;
            report.occluders += filled.occluders;
            report.undetermined_discs += filled.undetermined_discs;
        }
        report
    }
}

/// The daylight of the windows is set in every frame.
const NOON: LightingSun = LightingSun {
    direction: [0.0, 1.0, 0.0],
    color: [1.0; 3],
    sky: None,
    hour: 12.0,
};

/// Looks a light resource up, once more in the flipped group.
fn lite(
    cache: &mut BTreeMap<Tgi, Lookup>,
    key: Tgi,
    mut installed: impl FnMut(Tgi) -> Lookup,
) -> &Lookup {
    let mut missing =
        |key: Tgi| *cache.entry(key).or_insert_with(|| installed(key)) == Lookup::Missing;
    let other = fallback_key(key).filter(|_| missing(key));
    let found = other.filter(|&other| !missing(other)).unwrap_or(key);
    cache.entry(found).or_insert_with(|| installed(found))
}

/// The lights and occluders of one object where it stands.
fn place(
    lite: &lights::ObjectLights,
    (owner, level): (u64, i32),
    object: &LightObject,
    to_solver: Frame,
    report: &mut BuildReport,
) -> PlacedLights {
    let [x, _, z] = object.pose[3];
    let p = to_solver;
    PlacedLights {
        owner: Some(owner),
        level,
        origin: [
            (p[0][0] * x + p[3][0]) + p[2][0] * z,
            (p[0][2] * x + p[3][2]) + p[2][2] * z,
        ],
        visible: object.visible,
        lights: object_lights(&lite.lights, object, to_solver, &NOON, report),
        occluders: object_occluders(&lite.occluders(), object.pose, to_solver),
    }
}

/// An object with lights or occluders as the game has it now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveLight {
    pub guid: u64,
    /// Key of its light resource.
    pub lite: Tgi,
    /// Lot level.
    pub level: i32,
    /// Right, up, forward and translation columns in the world.
    pub world: [[f32; 3]; 4],
    pub dimmer: f32,
    /// Replaces the colours of the resource unless a channel is below zero.
    pub color: [f32; 3],
    pub visible: bool,
}

/// A lamp as the ground takes its light: whatever room it stands in, and
/// without a look at walls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::lot_data) struct GroundLamp {
    /// Place in the lot frame.
    pub position: [f32; 3],
    pub color: [f32; 3],
    /// Light at a distance of one metre.
    pub strength: f32,
}

/// The part of the strength of a lamp that the ground takes.
const GROUND_SHARE: f32 = 0.2;

/// The kind of a light that reaches the ground.
const GROUND_KIND: u32 = 11;

/// The lights of `objects` that are for the ground.
fn ground_lamps<'a>(objects: impl Iterator<Item = &'a PlacedLights>) -> Vec<GroundLamp> {
    objects
        .flat_map(|object| &object.lights)
        .filter(|entry| entry.light.state.kind == GROUND_KIND)
        .map(|entry| GroundLamp {
            position: entry.light.light.position,
            color: entry.light.state.raw_color,
            strength: entry.light.light.intensity * entry.light.light.gain * GROUND_SHARE,
        })
        .filter(|lamp| lamp.strength > 0.)
        .collect()
}

/// Lists the lights of an open lot from the state of the game. The streams of
/// the lot only tell how they were when it was saved.
#[derive(Clone)]
pub(in crate::lot_data) struct LiveLights {
    lites: BTreeMap<Tgi, Lookup>,
    to_solver: Frame,
    sunny: BTreeSet<u32>,
    /// The dimmer each object's lights have.
    dimmers: BTreeMap<u64, f32>,
    /// The state that the job lists, unless it still has the saved one.
    shown: Option<Vec<LiveLight>>,
    /// Game hour of that state.
    hour: f32,
    /// The lamps on the ground floor of the open lot that light the ground.
    ground: Vec<GroundLamp>,
    /// The other lamps of the town that do, once they are known.
    town_ground: Option<TownGround>,
    /// The lamps outside every lot, those outdoors on other lots and the
    /// dimmers they have.
    town: Vec<LiveLight>,
    town_dimmers: BTreeMap<u64, f32>,
    outdoors: OutdoorLights,
}

/// The lamps outside the open lot that light the ground.
#[derive(Clone, Default)]
struct TownGround {
    shown: Vec<LiveLight>,
    dimmers: BTreeMap<u64, f32>,
    lamps: Vec<GroundLamp>,
}

/// The lights outdoors, which reach the objects there.
#[derive(Clone, Debug, Default)]
pub(in crate::lot_data) struct OutdoorLights {
    /// Those of the open lot.
    pub lights: Vec<RoomLight>,
    /// Those outside every lot and outdoors on other lots, by grid cell.
    pub town: BTreeMap<[i32; 2], Vec<RoomLight>>,
    /// Counts the changes.
    pub change: u64,
}

impl OutdoorLights {
    fn cell([x, _, z]: [f32; 3]) -> [i32; 2] {
        // Metres along a side of a cell.
        const CELL: f32 = 32.;
        [x, z].map(|v| (v / CELL).floor() as i32)
    }

    /// The lights that may reach `center`: a town has too many to try them all
    /// for each object.
    pub fn near(&self, center: [f32; 3]) -> impl Iterator<Item = &RoomLight> {
        let [x, z] = Self::cell(center);
        let cells = (-1..=1).flat_map(move |dx| {
            (-1..=1).map(move |dz| [x.saturating_add(dx), z.saturating_add(dz)])
        });
        let town = cells.filter_map(|cell| self.town.get(&cell)).flatten();
        self.lights.iter().chain(town)
    }
}

impl LiveLights {
    pub(super) fn new(lights: &RoomLights, sunny: &BTreeSet<u32>) -> Self {
        Self {
            lites: lights.saved.clone(),
            to_solver: lights.to_solver,
            sunny: sunny.clone(),
            dimmers: BTreeMap::new(),
            shown: None,
            hour: NOON.hour,
            ground: Vec::new(),
            town_ground: None,
            town: Vec::new(),
            town_dimmers: BTreeMap::new(),
            outdoors: OutdoorLights::default(),
        }
    }

    pub(in crate::lot_data) fn outdoors(&self) -> &OutdoorLights {
        &self.outdoors
    }

    /// The lamps of the whole town that light the ground, or `None` while only
    /// those of the open lot are known.
    pub(in crate::lot_data) fn ground(&self) -> Option<impl Iterator<Item = &GroundLamp>> {
        let town = self.town_ground.as_ref()?;
        Some(self.ground.iter().chain(&town.lamps))
    }

    /// Takes the lamps outside the open lot that light the ground.
    pub(in crate::lot_data) fn show_ground(
        &mut self,
        now: &[LiveLight],
        installed: impl FnMut(Tgi) -> Lookup,
    ) {
        let old = self.town_ground.take();
        if old.as_ref().is_some_and(|old| old.shown == now) {
            self.town_ground = old;
            return;
        }
        let before = old.unwrap_or_default().dimmers;
        let (placed, dimmers) = self.place_all(now, &before, installed);
        self.town_ground = Some(TownGround {
            shown: now.to_vec(),
            dimmers,
            lamps: ground_lamps(placed.iter()),
        });
    }

    /// Lists `now` in the rooms of `job`. The game hour tells whether it is the
    /// indoor or the outdoor side of a window that gives light. Returns how
    /// many rooms have to be solved for it, or `None` while nothing changed.
    pub(in crate::lot_data) fn show(
        &mut self,
        (now, hour): (&[LiveLight], f32),
        job: &mut LotLightingJob,
        installed: impl FnMut(Tgi) -> Lookup,
    ) -> Option<usize> {
        let night = |hour| LightingSun { hour, ..NOON }.night();
        let turned = night(hour) != night(self.hour);
        self.hour = hour;
        if !turned && self.shown.as_deref() == Some(now) {
            return None;
        }
        self.shown = Some(now.to_vec());
        Some(self.list(job, installed))
    }

    /// Lists in the job of a rebuilt lot what the `old` one showed.
    pub(in crate::lot_data) fn follow(
        &mut self,
        old: Self,
        job: &mut LotLightingJob,
        mut installed: impl FnMut(Tgi) -> Lookup,
    ) {
        self.dimmers = old.dimmers;
        self.shown = old.shown;
        self.hour = old.hour;
        self.outdoors.change = old.outdoors.change + 1;
        if self.shown.is_some() {
            self.list(job, &mut installed);
        }
        self.town_ground = old.town_ground;
        self.town = old.town;
        self.town_dimmers = old.town_dimmers;
        self.list_town(installed);
    }

    /// Takes the lamps outside every lot and outdoors on other lots, which light
    /// what stands outdoors. Returns how many lights they have, or `None` while
    /// nothing changed.
    pub(in crate::lot_data) fn show_town(
        &mut self,
        now: &[LiveLight],
        installed: impl FnMut(Tgi) -> Lookup,
    ) -> Option<usize> {
        if self.town == now {
            return None;
        }
        self.town = now.to_vec();
        Some(self.list_town(installed))
    }

    fn list_town(&mut self, installed: impl FnMut(Tgi) -> Lookup) -> usize {
        let before = std::mem::take(&mut self.town_dimmers);
        let shown = std::mem::take(&mut self.town);
        let (placed, dimmers) = self.place_all(&shown, &before, installed);
        (self.town, self.town_dimmers) = (shown, dimmers);
        let mut town = BTreeMap::<_, Vec<_>>::new();
        for object in placed.iter().filter(|object| object.visible) {
            for entry in &object.lights {
                let mut light = entry.light;
                // Which side of a window gives light is a matter of its room.
                if light.state.on && !matches!(light.shape, LightShape::Window(..)) {
                    light.state.owner = object.owner;
                    let cell = OutdoorLights::cell(light.origin());
                    town.entry(cell).or_default().push(light);
                }
            }
        }
        if self.outdoors.town != town {
            self.outdoors.town = town;
            self.outdoors.change += 1;
        }
        self.outdoors.town.values().map(Vec::len).sum()
    }

    /// The lights of `objects` in the lot frame, and the dimmers they have
    /// after those of `before`.
    fn place_all(
        &mut self,
        objects: &[LiveLight],
        before: &BTreeMap<u64, f32>,
        mut installed: impl FnMut(Tgi) -> Lookup,
    ) -> (Vec<PlacedLights>, BTreeMap<u64, f32>) {
        let mut installed = |key| {
            let found = installed(key);
            if found == Lookup::Unreadable {
                eprintln!("ROOM_LIGHTS unreadable={key}");
            }
            found
        };
        let (mut placed, mut dimmers) = (Vec::new(), BTreeMap::new());
        for light in objects {
            let Lookup::Found(lite) = lite(&mut self.lites, light.lite, &mut installed) else {
                continue;
            };
            let applied = before.get(&light.guid).copied().unwrap_or(1.0);
            let dimmer = applied_dimmer(applied, light.dimmer);
            dimmers.insert(light.guid, dimmer);
            let object = LightObject {
                pose: light.world,
                dimmer,
                color: Some(light.color),
                visible: light.visible,
            };
            placed.push(place(
                lite,
                (light.guid, light.level),
                &object,
                self.to_solver,
                &mut BuildReport::default(),
            ));
        }
        (placed, dimmers)
    }

    fn list(&mut self, job: &mut LotLightingJob, installed: impl FnMut(Tgi) -> Lookup) -> usize {
        let before = std::mem::take(&mut self.dimmers);
        let shown = self.shown.take();
        let (placed, dimmers) =
            self.place_all(shown.as_deref().unwrap_or_default(), &before, installed);
        (self.shown, self.dimmers) = (shown, dimmers);
        self.ground = ground_lamps(placed.iter().filter(|object| object.level == 0));
        let sun = LightingSun {
            hour: self.hour,
            ..NOON
        };
        let rooms = job.relist(|level| {
            fill_level(level, &self.sunny, &placed, &sun);
        });
        let outdoors =
            job.outdoor_lights(|level| outdoor_lights(level, &self.sunny, &placed, &sun));
        if self.outdoors.lights != outdoors {
            self.outdoors.lights = outdoors;
            self.outdoors.change += 1;
        }
        rooms
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use oh_world::lot_lighting::LightingCell;

    #[test]
    fn menu_lights_use_only_their_own_profile_and_keep_the_two_banks_distinct() {
        let source = "[NoLight]\nColor0=(9,9,9)\n[PieMenu]\n\
            direction1=(0,4,0)\nColor1=(1,0,0)\nIntensity1=0.25\n\
            VertexDirection2=(0,0,-2)\nVertexColor2=(0,0,1)\n\
            VertexIntensity2=2\n[Other]\nColor0=(2,2,2)";
        let lights = menu_lights(source).unwrap();
        assert_eq!(lights.directions[0], [0., 1., 0., 0.]);
        assert_eq!(lights.directions[4], [0., 0., -1., 0.]);
        assert_eq!(lights.colors[0], [0.25, 0., 0., 0.]);
        assert_eq!(lights.colors[4], [0., 0., 2., 0.]);
        assert!(menu_lights("[NoLight]").is_err());
        let selected = named_lights(source, 0x8ed0_d624).unwrap().unwrap();
        assert_eq!(selected.colors, lights.colors);
        assert!(named_lights(source, 0x3a97_a3bc).unwrap().is_none());
    }

    #[test]
    fn no_light_rig_normalizes_the_four_numbered_directions_and_applies_intensity() {
        let text = "[Another]\nDirection0=(1,0,0)\n[NoLight]\n\
            Direction0 = (0, 2, 0)\nColor0 = (0.5,0.75,1)\nIntensity0=2\n\
            Direction3 = (0,0,-4)\nColor3 = (0.25,0.5,0.5) ; note\n\
            [Other]\nColor0=(0,0,0)";
        let rig = no_light_rig(text).unwrap();
        assert_eq!(rig.len(), 2);
        assert_eq!(rig[0].direction, [0., 1., 0.]);
        assert_eq!(rig[0].color, [1., 1.5, 2.]);
        assert_eq!(rig[1].direction, [0., 0., -1.]);
        assert_eq!(rig[1].color, [0.25, 0.5, 0.5]);
        assert!(no_light_rig("[Other]").is_err());
        assert!(no_light_rig(&text.replace("(0, 2, 0)", "(0,0,0)")).is_err());
        assert!(no_light_rig(&text.replace("Intensity0=2", "Intensity0=NaN")).is_err());
    }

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
            native_id: instance,
            parent: None,
        }
    }

    fn bulb() -> lights::ObjectLights {
        lights::ObjectLights {
            version: 4,
            lights: vec![record(
                3,
                &[(0x10, 1.0), (0x14, 1.0), (0x18, 1.0), (0x1C, 1.0)],
            )],
            occluder_count: 0,
            occluder_words: Vec::new(),
        }
    }

    fn one_level(rooms: [u32; 2]) -> Vec<LevelInput> {
        let cell = |room| {
            Some(LightingCell {
                rooms: [room; 4],
                masks: [0; 7],
                height: 0.0,
            })
        };
        vec![LevelInput {
            level: 0,
            size: [2, 1],
            cells: vec![cell(rooms[0]), cell(rooms[1])],
            matrix: world_to_lot([0.0; 3], 0.0),
            origin_y: 0.0,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        }]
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
        attached.parent = Some(ParentSlot {
            object_id: 99,
            slot_hash: 1,
            flags: [0, 0],
        });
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
            nodes: BTreeMap::new(),
            saved_slots: BTreeMap::new(),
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
        let report = lights.apply(&mut levels, &BTreeSet::new(), |_| Lookup::Missing, |_| None);
        assert_eq!(report.objects, 2);
        assert_eq!(report.missing, 1);
        assert_eq!(report.attached, 1);
        assert_eq!(report.no_solver, 1);
        assert_eq!(levels[0].lights[&7].len(), 1);
        // The street of level 0 lists its light twice.
        assert_eq!(levels[0].lights[&0].len(), 2);
        assert_eq!(report.listed, 3);
    }

    fn live(guid: u64, x: f32) -> LiveLight {
        LiveLight {
            guid,
            lite: key(1),
            level: 0,
            world: pose_frame([0.0, 0.0, 0.0, 1.0], [x, 1.0, 0.5]),
            dimmer: 1.0,
            color: [-1.0; 3],
            visible: true,
        }
    }

    /// Rooms 7 and 8 side by side, lit by the lamps 21 and 22 of the save.
    fn open_lot() -> (LotLightingJob, LiveLights) {
        let mut lamps = [placement(1, 0.5), placement(1, 1.5)];
        lamps[0].native_id = 21;
        lamps[1].native_id = 22;
        let lights = RoomLights {
            objects: lamps.to_vec(),
            saved: BTreeMap::from([(key(1), Lookup::Found(bulb()))]),
            to_solver: world_to_lot([0.0; 3], 0.0),
            nodes: BTreeMap::new(),
            saved_slots: BTreeMap::new(),
        };
        let mut levels = one_level([7, 8]);
        lights.apply(&mut levels, &BTreeSet::new(), |_| Lookup::Missing, |_| None);
        let detail = oh_world::lot_lighting::GLOBAL_DETAIL;
        let mut job = LotLightingJob::new(levels, &BTreeSet::new(), 0, true, detail);
        job.settle();
        (job, LiveLights::new(&lights, &BTreeSet::new()))
    }

    #[test]
    fn the_lamps_of_the_game_replace_those_of_the_save() {
        let [first, second] = [live(21, 0.5), live(22, 1.5)];
        let off = LiveLight {
            dimmer: 0.0,
            ..first
        };
        let red = LiveLight {
            color: [1.0, 0.0, 0.0],
            ..first
        };
        let hidden = LiveLight {
            visible: false,
            ..first
        };
        let upstairs = LiveLight { level: 3, ..first };
        let bought = live(23, 1.25);
        for (name, now, rooms) in [
            ("as saved", vec![first, second], 0),
            ("off", vec![off, second], 1),
            ("colour", vec![red, second], 1),
            ("hidden", vec![hidden, second], 1),
            ("moved in the room", vec![live(21, 0.25), second], 1),
            ("moved to the other room", vec![live(21, 1.25), second], 2),
            ("moved off the level", vec![upstairs, second], 1),
            ("bought", vec![first, second, bought], 1),
            ("sold", vec![second], 1),
        ] {
            let (mut job, mut lamps) = open_lot();
            let ambient = |job: &LotLightingJob| [7, 8].map(|room| job.room_ambient(0, room));
            let before = ambient(&job);
            let mut show = |now: &[LiveLight], job: &mut LotLightingJob| {
                lamps.show((now, 12.), job, |_| Lookup::Missing)
            };
            assert_eq!(show(&now, &mut job), Some(rooms), "{name}");
            assert_eq!(job.settled(), rooms == 0, "{name}");
            assert_eq!(show(&now, &mut job), None, "{name}: the next frame");
            job.settle();
            assert_eq!(ambient(&job) == before, rooms == 0, "{name}");
            // Back again, as an undo does it.
            show(&[first, second], &mut job);
            job.settle();
            assert!(ambient(&job) == before, "{name}");
        }
    }

    /// A house of 60 rooms with 400 lamps on four levels.
    #[test]
    #[ignore = "a measurement"]
    fn cost_of_a_frame_and_of_one_change() {
        let cells: Vec<_> = (0..64 * 64)
            .map(|at| {
                let [x, z] = [at % 64, at / 64];
                let indoors = (8..56).contains(&x) && (8..48).contains(&z);
                Some(LightingCell {
                    rooms: [if indoors { 1 + x / 8 + 8 * (z / 8) } else { 0 }; 4],
                    masks: [0; 7],
                    height: 0.0,
                })
            })
            .collect();
        let levels = (0..4).map(|level| LevelInput {
            level,
            size: [64, 64],
            cells: cells.clone(),
            ..one_level([0, 0]).remove(0)
        });
        let lights = RoomLights {
            objects: Vec::new(),
            saved: BTreeMap::from([(key(1), Lookup::Found(bulb()))]),
            to_solver: world_to_lot([0.0; 3], 0.0),
            nodes: BTreeMap::new(),
            saved_slots: BTreeMap::new(),
        };
        let detail = oh_world::lot_lighting::GLOBAL_DETAIL;
        let mut job = LotLightingJob::new(levels.collect(), &BTreeSet::new(), 0, true, detail);
        let mut lamps = LiveLights::new(&lights, &BTreeSet::new());
        let mut now: Vec<_> = (0..400)
            .map(|at| {
                let [x, z] = [8.5 + (at % 48) as f32, 8.5 + (at / 48 * 4) as f32];
                LiveLight {
                    level: at % 4,
                    world: pose_frame([0.0, 0.0, 0.0, 1.0], [x, 2.0, z]),
                    ..live(at as u64 + 1, 0.0)
                }
            })
            .collect();
        lamps.show((&now, 12.), &mut job, |_| Lookup::Missing);
        job.settle();
        let average = |name: &str, mut run: Box<dyn FnMut() + '_>| {
            let begin = std::time::Instant::now();
            (0..100).for_each(|_| run());
            println!("{name}: {:?}", begin.elapsed() / 100);
        };
        average(
            "unchanged frame",
            Box::new(|| {
                assert_eq!(lamps.show((&now, 12.), &mut job, |_| Lookup::Missing), None);
                job.rest();
                assert!(job.work().is_none());
            }),
        );
        let begin = std::time::Instant::now();
        now[0].dimmer = 0.0;
        let rooms = lamps.show((&now, 12.), &mut job, |_| Lookup::Missing);
        println!("one change, {rooms:?} rooms: {:?}", begin.elapsed());
        (0..5).for_each(|_| job.rest());
        let begin = std::time::Instant::now();
        let mut work = job.work().unwrap();
        println!("the copy for the thread: {:?}", begin.elapsed());
        let begin = std::time::Instant::now();
        work.settle();
        println!("the solve on the thread: {:?}", begin.elapsed());
        let begin = std::time::Instant::now();
        job.adopt(work);
        println!("taking it back: {:?}", begin.elapsed());
    }

    #[test]
    fn a_dimmer_counts_its_step_from_the_light_that_is_on() {
        let (mut job, mut lamps) = open_lot();
        let mut show = |dimmer| {
            let now = LiveLight {
                dimmer,
                ..live(21, 0.5)
            };
            lamps.show((&[now, live(22, 1.5)], 12.), &mut job, |_| Lookup::Missing)
        };
        assert_eq!(show(0.5), Some(1));
        for small in [0.505, 0.509] {
            assert_eq!(show(small), Some(0), "{small}");
        }
        assert_eq!(show(0.52), Some(1));
        assert_eq!(show(1.0), Some(1));
    }

    #[test]
    fn the_ground_takes_the_lamps_of_the_ground_floor_that_are_on() {
        let (mut job, mut lamps) = open_lot();
        let half = LiveLight {
            dimmer: 0.5,
            color: [0.2, 0.4, 0.6],
            ..live(21, 0.5)
        };
        let off = LiveLight {
            dimmer: 0.,
            ..live(22, 1.5)
        };
        let upstairs = LiveLight {
            level: 1,
            ..live(23, 1.5)
        };
        // Only a light of kind 11 is for the ground. Lamps often have both.
        let mut both = bulb();
        both.lights.push(both.lights[0].clone());
        both.lights[1].kind = 11;
        let now = [half, off, upstairs].map(|lamp| LiveLight {
            lite: key(2),
            ..lamp
        });
        let now = [now[0], now[1], now[2], live(24, 1.5)];
        lamps.show((&now, 21.), &mut job, |_| Lookup::Found(both.clone()));
        let lamp = GroundLamp {
            position: [0.5, 1., 0.5],
            color: [0.2, 0.4, 0.6],
            strength: 0.1,
        };
        assert!(lamps.ground().is_none(), "the town is not known yet");
        // The engine picks these, so their floor does not matter here.
        let street = LiveLight {
            lite: key(2),
            level: 1,
            ..live(31, 40.5)
        };
        let indoors = live(32, 50.5);
        lamps.show_ground(&[street, indoors], |_| Lookup::Found(both.clone()));
        let places = |lamps: &LiveLights| -> Vec<_> {
            (lamps.ground().unwrap().map(|lamp| lamp.position[0])).collect()
        };
        assert_eq!(lamps.ground().unwrap().next(), Some(&lamp));
        assert_eq!(places(&lamps), [0.5, 40.5]);
        let (mut job, mut rebuilt) = open_lot();
        rebuilt.follow(lamps, &mut job, |_| Lookup::Found(both.clone()));
        assert_eq!(places(&rebuilt), [0.5, 40.5]);
        rebuilt.show_ground(&[], |_| Lookup::Missing);
        assert_eq!(places(&rebuilt), [0.5]);
    }

    #[test]
    fn objects_outdoors_take_each_light_of_the_street_once() {
        let (mut job, mut lamps) = open_lot();
        // The second resource has a light of kind 3 and one of kind 11.
        let mut pair = bulb();
        pair.lights.push(pair.lights[0].clone());
        pair.lights[1].kind = 11;
        let both = LiveLight {
            lite: key(2),
            ..live(23, 6.)
        };
        let hidden = LiveLight {
            visible: false,
            ..live(24, 7.)
        };
        let now = [live(21, 0.5), live(22, 5.), both, hidden];
        lamps.show((&now, 21.), &mut job, |_| Lookup::Found(pair.clone()));
        let lights = lamps.outdoors().lights.iter();
        let found: Vec<_> = lights
            .map(|light| (light.state.owner, light.state.kind))
            .collect();
        assert_eq!(found, [(Some(22), 3), (Some(23), 3), (Some(23), 11)]);
    }

    #[test]
    fn lamps_outside_the_lots_light_only_what_stands_outdoors_near_them() {
        let (mut job, mut lamps) = open_lot();
        let missing = |_| Lookup::Missing;
        let home = [live(21, 0.5), live(22, 5.)];
        lamps.show((&home, 21.), &mut job, missing);
        job.settle();
        let (ground, change) = (lamps.ground.clone(), lamps.outdoors().change);
        let owners = |lamps: &LiveLights, x| -> Vec<_> {
            let near = lamps.outdoors().near([x, 1., 0.]);
            near.map(|light| light.state.owner.unwrap()).collect()
        };
        assert_eq!(owners(&lamps, 40.), [22]);

        let hidden = LiveLight {
            visible: false,
            ..live(33, 41.)
        };
        // The floor of a street lamp is none of the lot.
        let bridge = LiveLight {
            level: 9,
            ..live(32, -40.)
        };
        let town = [live(31, 40.), bridge, hidden, live(34, 400.)];
        assert_eq!(lamps.show_town(&town, missing), Some(3));
        assert_eq!(lamps.outdoors().change, change + 1);
        assert_eq!(owners(&lamps, 40.), [22, 31]);
        assert_eq!(owners(&lamps, -33.), [22, 32]);
        assert_eq!(owners(&lamps, 200.), [22]);
        assert_eq!(lamps.ground, ground);
        assert!(job.settled(), "no room takes their light");

        assert_eq!(lamps.show_town(&town, missing), None);
        assert_eq!(lamps.show((&home, 21.), &mut job, missing), None);
        assert_eq!(lamps.outdoors().change, change + 1);

        let (mut rebuilt, mut new) = open_lot();
        new.follow(lamps, &mut rebuilt, missing);
        assert_eq!(owners(&new, 40.), [22, 31]);
        assert_eq!(new.show_town(&town[..1], missing), Some(1));
        assert_eq!(owners(&new, -33.), [22]);
    }

    #[test]
    fn a_rebuilt_building_has_the_lamps_of_the_game() {
        let (mut job, mut lamps) = open_lot();
        let now = [live(22, 1.5), live(23, 0.25)];
        lamps.show((&now, 12.), &mut job, |_| Lookup::Missing);
        job.settle();
        let (mut rebuilt, mut new) = open_lot();
        new.follow(lamps, &mut rebuilt, |_| Lookup::Missing);
        assert!(!rebuilt.settled());
        rebuilt.settle();
        for room in [7, 8] {
            assert_eq!(rebuilt.room_ambient(0, room), job.room_ambient(0, room));
        }
        assert_eq!(
            new.show((&now, 12.), &mut rebuilt, |_| Lookup::Missing),
            None
        );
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

    #[test]
    fn slot_children_are_posed_through_their_parent_and_bone_slots_are_not() {
        let slot_key = Tgi {
            type_id: RSLT_TYPE,
            group: 0,
            instance: 5,
        };
        // A table whose only slot moves children 1 m along x.
        let parent = PoseNode {
            position: [0.25, 0.0, 0.5],
            rotation: [0.0, 0.0, 0.0, 1.0],
            parent: None,
            slots: Some(slot_key),
        };
        let link = |flags| ParentSlot {
            object_id: 10,
            slot_hash: 0x1234,
            flags,
        };
        let mut child = placement(1, 0.0);
        child.position = [0.0, 0.0, 0.0];
        child.parent = Some(link([1, 0]));
        let mut bone = placement(1, 0.0);
        bone.parent = Some(link([0, 1]));
        let lights = RoomLights {
            objects: vec![child, bone],
            saved: BTreeMap::from([(key(1), Lookup::Found(bulb()))]),
            to_solver: world_to_lot([0.0; 3], 0.0),
            nodes: BTreeMap::from([(10, parent)]),
            saved_slots: BTreeMap::new(),
        };
        let mut levels = one_level([3, 7]);
        let mut asked = Vec::new();
        let report = lights.apply(
            &mut levels,
            &BTreeSet::new(),
            |_| Lookup::Missing,
            |key| {
                asked.push(key);
                None
            },
        );
        // Without a slot table the child cannot be posed.
        assert_eq!(asked, vec![slot_key]);
        assert_eq!(
            (report.attached, report.bone_slots, report.slotted),
            (1, 1, 0)
        );

        let mut poser = Poser {
            nodes: &lights.nodes,
            saved_slots: &BTreeMap::new(),
            installed: |_| None,
            tables: BTreeMap::new(),
            poses: BTreeMap::new(),
        };
        let slot = [
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let world = compose(
            &compose(&poser.world(10, 0).unwrap(), &slot),
            &affine([0.0, 0.0, 0.0, 1.0], [0.0; 3]),
        );
        let (_, position) = rotation_position(&world);
        assert_eq!(position, [1.25, 0.0, 0.5]);
    }

    #[test]
    fn missing_light_resources_are_retried_once_in_the_flipped_group() {
        assert_eq!(
            fallback_key(key(1)),
            Some(Tgi {
                group: 0x0800_0000,
                ..key(1)
            })
        );
        let high = Tgi {
            group: 0x8000_0000,
            ..key(1)
        };
        assert_eq!(fallback_key(high), None);
        let alt = fallback_key(key(1)).unwrap();
        let lights = RoomLights {
            objects: vec![placement(1, 0.5)],
            saved: BTreeMap::new(),
            to_solver: world_to_lot([0.0; 3], 0.0),
            nodes: BTreeMap::new(),
            saved_slots: BTreeMap::new(),
        };
        let mut levels = one_level([7, 0]);
        let report = lights.apply(
            &mut levels,
            &BTreeSet::new(),
            |k| {
                if k == alt {
                    Lookup::Found(bulb())
                } else {
                    Lookup::Missing
                }
            },
            |_| None,
        );
        assert_eq!((report.objects, report.missing), (1, 0));
        assert_eq!(levels[0].lights[&7].len(), 1);
    }
}
