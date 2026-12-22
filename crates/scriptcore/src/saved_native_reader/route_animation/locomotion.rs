//! Locomotion profiles and named controllers used at route start.

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use oh_dbpf::Tgi;
use oh_formats::{
    locomotion::{self, Section},
    types,
};
use oh_vfs::Vfs;

use super::{
    clip_speed::{self, Motion},
    Unsupported,
};
use crate::clip_ids;

mod animated;
mod cycle;
mod estimate;
pub(crate) use estimate::estimated_travel_time;
mod fit;
#[cfg(test)]
mod gait_events;
mod stairs;
pub(in crate::saved_native_reader) use stairs::StairMotion;
mod timeline;
pub(super) use animated::Animated;
use animated::Member;
use cycle::Cycle;
pub(in crate::saved_native_reader) use timeline::{Ask, Heard, Request, Timeline};

#[cfg(test)]
mod tests;

const HUMAN: u32 = 0x100;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Profile {
    age: u32,
    gender: u32,
    species: u32,
}

impl Profile {
    fn requested([_, age, gender, species]: [u32; 4]) -> Self {
        // Missing masks are substituted before converting them to bit indices.
        Self {
            age: (if age == 0 { 5 } else { age }).trailing_zeros(),
            gender: (if gender == 0 { 12 } else { gender }).trailing_zeros(),
            species: if species == 0 { HUMAN } else { species },
        }
    }

    fn row(row: &locomotion::Variant) -> Self {
        Self {
            age: match row.age.as_deref() {
                Some("baby") => 0,
                Some("toddler") => 1,
                Some("child") => 2,
                Some("teen") => 3,
                Some("youngadult") => 4,
                Some("elder") => 6,
                _ => 5,
            },
            gender: if row.gender.as_deref() == Some("female") {
                13
            } else {
                12
            },
            species: match row.species.as_deref() {
                Some("horse") => 0x200,
                Some("cat") => 0x300,
                Some("dog") => 0x400,
                Some("littledog") => 0x500,
                Some("deer") => 0x600,
                Some("raccoon") => 0x700,
                Some("largebird" | "bird") => 0x800,
                Some("paddleboat") => 0xc00,
                Some("waterscooter") => 0xd00,
                Some("speedboat") => 0xe00,
                Some("rowboat") => 0xf00,
                Some("houseboatsmall") => 0x4100,
                Some("houseboatmedium") => 0x4200,
                Some("houseboatlarge") => 0x4300,
                Some("shark") => 0x4400,
                Some("sailboat") => 0x4500,
                Some("windsurfboard") => 0x4600,
                _ => HUMAN,
            },
        }
    }

    fn score(self, row: Self) -> u64 {
        let multiplier = if row.age < self.age { 4 } else { 2 };
        u64::from(self.species.abs_diff(row.species)) * 8
            + u64::from(self.age.abs_diff(row.age) * multiplier + self.gender.abs_diff(row.gender))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Start,
    Cycle,
    Stop,
    Emergency,
    Step,
    Turn,
    SpeedInto,
    SlowOutOf,
    StepLeft,
    StepRight,
    StopLeft,
    StopRight,
    TurnLeft,
    TurnRight,
    OneStep,
    TwoSteps,
}

#[derive(Clone, Debug, PartialEq)]
struct Variant {
    style: u32,
    profile: Profile,
    fixed_pose: bool,
    phases: BTreeMap<Phase, usize>,
}

#[derive(Default)]
struct Table {
    styles: BTreeMap<u32, Vec<Variant>>,
    stairs: BTreeMap<(u32, i32), Vec<stairs::Definition>>,
    cycles: Vec<Cycle>,
    progressions: Vec<Vec<Member>>,
}

fn name_hash(name: &str) -> u32 {
    name.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
        let lower = if (0x41..=0x5a).contains(&unit) {
            unit + 32
        } else {
            unit
        };
        hash.wrapping_mul(0x0100_0193) ^ u32::from(lower)
    })
}

fn group(products: u32) -> u32 {
    if products.is_power_of_two() && products <= 1 << 20 {
        products.trailing_zeros() << 27
    } else {
        0
    }
}

fn clip_key(name: &str, products: u32) -> Result<Tgi, Unsupported> {
    Ok(Tgi {
        type_id: types::CLIP,
        group: group(products),
        instance: clip_ids::clip_instance_from_name(name).ok_or(Unsupported)?,
    })
}

impl Table {
    fn variant(
        &mut self,
        style: u32,
        row: locomotion::Variant,
        names: &mut BTreeMap<u32, usize>,
        exists: &impl Fn(Tgi) -> bool,
    ) -> Variant {
        let mut variant = Variant {
            style,
            profile: Profile::row(&row),
            fixed_pose: row.disable_pose_modification,
            phases: BTreeMap::new(),
        };
        for (phase, name) in [
            (Phase::Start, row.start),
            (Phase::Cycle, row.cycle),
            (Phase::Stop, row.stop),
            (Phase::Emergency, row.emergency_stop),
            (Phase::Step, row.step),
            (Phase::Turn, row.turn),
            (Phase::SpeedInto, row.speed_into),
            (Phase::SlowOutOf, row.slow_out_of),
            (Phase::StepLeft, row.step_left),
            (Phase::StepRight, row.step_right),
            (Phase::StopLeft, row.stop_left),
            (Phase::StopRight, row.stop_right),
            (Phase::TurnLeft, row.turn_left),
            (Phase::TurnRight, row.turn_right),
            (Phase::OneStep, row.one_step),
            (Phase::TwoSteps, row.two_steps),
        ] {
            let Some(name) = name else { continue };
            let hash = name_hash(&name);
            if let Some(&index) = names.get(&hash) {
                variant.phases.insert(phase, index);
                continue;
            }
            let null = name.eq_ignore_ascii_case("null");
            let key = clip_key(&name, row.products)
                .ok()
                .filter(|&key| !null && exists(key));
            // Only the optional emergency phase lets a failed resource
            // lookup fall through to an inherited controller.
            if key.is_none() && !null && phase == Phase::Emergency {
                continue;
            }
            let index = self.cycles.len();
            self.cycles.push(Cycle::direct(key));
            variant.phases.insert(phase, index);
            if key.is_some() {
                names.insert(hash, index);
            }
        }
        variant
    }

    fn load(vfs: &Vfs, products: u32) -> Result<Self, Unsupported> {
        let entry = vfs.get(&locomotion::KEY).ok_or(Unsupported)?;
        let bytes = vfs.read(&entry).map_err(|_| Unsupported)?;
        Self::read(&bytes, products, |key| vfs.get(&key).is_some())
    }

    fn read(
        bytes: &[u8],
        products: u32,
        exists: impl Fn(Tgi) -> bool,
    ) -> Result<Self, Unsupported> {
        let mut table = Self::default();
        let mut names = BTreeMap::new();
        for section in locomotion::parse(bytes).map_err(|_| Unsupported)? {
            match section {
                Section::Controller(mut controller) if controller.products & products != 0 => {
                    let rig = Tgi {
                        type_id: types::RIG,
                        group: 0,
                        instance: clip_ids::name_hash(controller.rig.as_bytes()),
                    };
                    if exists(rig)
                        || exists(Tgi {
                            group: group(controller.products),
                            ..rig
                        })
                    {
                        controller.clips.retain(|clip| {
                            clip_key(&clip.name, clip.products).map_or(true, &exists)
                        });
                        names.insert(name_hash(&controller.name), table.cycles.len());
                        table.cycles.push(Cycle::controller(controller));
                    }
                }
                Section::Style(style) if style.products & products != 0 => {
                    let style_id = style.name.as_deref().map_or(0, name_hash);
                    let mut rows = Vec::new();
                    for row in style.variants {
                        let Some(direction) = row.direction.as_deref() else {
                            rows.push(table.variant(style_id, row, &mut names, &exists));
                            continue;
                        };
                        let direction = match direction {
                            "down" => 0,
                            "up" => 1,
                            "downExitLeft" => 2,
                            "downExitRight" => 3,
                            _ => continue,
                        };
                        let flags = [row.skip_one_step, row.skip_two_steps, row.mirror_stop];
                        let variant = table.variant(style_id, row, &mut names, &exists);
                        table
                            .stairs
                            .entry((style_id, direction))
                            .or_default()
                            .push(stairs::Definition { variant, flags });
                    }
                    table.styles.insert(style_id, rows);
                }
                Section::Progression(chain) => table
                    .progressions
                    .push(chain.into_iter().map(Member::from).collect()),
                _ => {}
            }
        }
        Ok(table)
    }

    fn choose(&self, style: u32, requested: Profile) -> Option<&Variant> {
        self.styles
            .get(&style)?
            .iter()
            .min_by_key(|row| requested.score(row.profile))
    }

    fn speed(
        &self,
        spec: [u32; 4],
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<f32, Unsupported> {
        let requested = Profile::requested(spec);
        let select = |style| self.choose(style, requested)?.phases.get(&Phase::Cycle);
        let cycle = select(spec[0]).or_else(|| select(0));
        cycle.map_or(Ok(5.), |&index| self.cycles[index].speed(measure))
    }
}

#[cfg(test)]
thread_local! {
    /// A synthetic table for reader tests on this thread.
    static TEST_TABLE: std::cell::Cell<Option<&'static Arc<Table>>> =
        const { std::cell::Cell::new(None) };
}

/// Use a synthetic locomotion table and clips on this thread, or restore the installed ones.
#[cfg(test)]
pub(in crate::saved_native_reader) fn use_test_table(xml: Option<&[u8]>) {
    let table =
        xml.map(|xml| &*Box::leak(Box::new(Arc::new(Table::read(xml, 1, |_| true).unwrap()))));
    TEST_TABLE.with(|cell| cell.set(table));
    clip_speed::use_test_clips(table.is_some());
}

/// The product mask and the player's VFS are fixed for a mounted process.
fn table() -> Result<&'static Arc<Table>, Unsupported> {
    #[cfg(test)]
    if let Some(table) = TEST_TABLE.with(std::cell::Cell::get) {
        return Ok(table);
    }
    static TABLE: OnceLock<Result<Arc<Table>, Unsupported>> = OnceLock::new();
    let products = crate::resources::installed_product_flags();
    if products == 0 {
        return Err(Unsupported);
    }
    let vfs = crate::resources::player_vfs().map_err(|_| Unsupported)?;
    TABLE
        .get_or_init(|| Table::load(vfs, products).map(Arc::new))
        .as_ref()
        .map_err(|_| Unsupported)
}

pub(super) fn can_transition(from: u32, to: u32, mask: u32) -> Result<bool, Unsupported> {
    Ok(table()?.connects(from, to, mask))
}

pub(super) fn minimum_distance(spec: [u32; 4]) -> Result<f32, Unsupported> {
    table()?.minimum_distance(spec, clip_speed::motion)
}

pub(super) fn speed(spec: [u32; 4]) -> Result<f32, Unsupported> {
    table()?.speed(spec, clip_speed::motion)
}

pub(super) fn animated(
    spec: [u32; 4],
    flags: u32,
    rear: f32,
    previous: Option<&Animated>,
) -> Result<Animated, Unsupported> {
    table()?.animated(spec, flags, rear, previous, clip_speed::motion)
}
