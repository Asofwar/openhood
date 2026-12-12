//! The unblended cycle queried before starting a Sim follower.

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

mod cycle;
use cycle::Cycle;

#[cfg(test)]
mod tests;

const HUMAN: u32 = 0x100;

#[derive(Clone, Copy, Debug)]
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

struct Variant {
    profile: Profile,
    cycle: Option<Arc<Cycle>>,
}

#[derive(Default)]
struct Table {
    styles: BTreeMap<u32, Vec<Variant>>,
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

fn resolve(
    cycles: &mut BTreeMap<u32, Arc<Cycle>>,
    name: &str,
    products: u32,
    exists: &impl Fn(Tgi) -> bool,
) -> Arc<Cycle> {
    let hash = name_hash(name);
    if let Some(cycle) = cycles.get(&hash) {
        return Arc::clone(cycle);
    }
    let key = clip_key(name, products)
        .ok()
        .filter(|&key| !name.eq_ignore_ascii_case("null") && exists(key));
    let cycle = Arc::new(Cycle::direct(key));
    // A successful direct lookup also registers the name for later variants.
    if key.is_some() {
        cycles.insert(hash, Arc::clone(&cycle));
    }
    cycle
}

impl Table {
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
        let mut cycles = BTreeMap::<u32, Arc<Cycle>>::new();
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
                        cycles.insert(
                            name_hash(&controller.name),
                            Arc::new(Cycle::controller(controller)),
                        );
                    }
                }
                Section::Style(style) if style.products & products != 0 => {
                    let mut rows = Vec::new();
                    for row in style.variants.into_iter().filter(|v| v.direction.is_none()) {
                        let cycle = row
                            .cycle
                            .as_deref()
                            .map(|name| resolve(&mut cycles, name, row.products, &exists));
                        rows.push(Variant {
                            profile: Profile::row(&row),
                            cycle,
                        });
                    }
                    table
                        .styles
                        .insert(style.name.as_deref().map_or(0, name_hash), rows);
                }
                _ => {}
            }
        }
        Ok(table)
    }

    fn speed(
        &self,
        spec: [u32; 4],
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<f32, Unsupported> {
        let requested = Profile::requested(spec);
        let select = |style| {
            self.styles
                .get(&style)?
                .iter()
                .min_by_key(|row| requested.score(row.profile))?
                .cycle
                .as_ref()
        };
        let cycle = select(spec[0]).or_else(|| select(0));
        cycle.map_or(Ok(5.), |cycle| cycle.speed(measure))
    }
}

/// The product mask and the player's VFS are fixed for a mounted process.
pub(super) fn speed(spec: [u32; 4]) -> Result<f32, Unsupported> {
    static TABLE: OnceLock<Result<Table, Unsupported>> = OnceLock::new();
    let products = crate::resources::installed_product_flags();
    if products == 0 {
        return Err(Unsupported);
    }
    let vfs = crate::resources::player_vfs().map_err(|_| Unsupported)?;
    TABLE
        .get_or_init(|| Table::load(vfs, products))
        .as_ref()
        .map_err(|_| Unsupported)?
        .speed(spec, clip_speed::motion)
}
