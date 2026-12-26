//! Expand installed catalog descriptions, then select the image keys through
//! the same conversion as GetThumbnailImage.
use std::collections::VecDeque;

use oh_assets::cas_catalog;
use oh_dbpf::Tgi;
use oh_formats::{compound_blend, morphs, sim_presets, types};
use oh_vfs::Vfs;

use super::{Job, Target};
use crate::{resources, windows};

const OBJECTS: u32 = 1;
const FLOORS: u32 = 2;
const WALLS: u32 = 4;
const CAS: u32 = 8;
const BASE: u32 = 1 << 4;
pub(super) const COAT: u32 = 0xdea2_951c;

pub(super) fn selection(value: &str) -> u32 {
    let mut flags = 0;
    for token in value.split('.') {
        let token = token.to_ascii_lowercase();
        flags |= match token.as_str() {
            "objects" => OBJECTS,
            "floors" => FLOORS,
            "walls" => WALLS,
            "cas" => CAS,
            "base" | "basegame" => BASE,
            "ep1" | "ep01" => BASE << 1,
            // The command's historical EP2 alias selects product 3. Use
            // product4 for the following slot in the package group table.
            "ep2" | "ep02" => BASE << 2,
            name if name.starts_with("product") => name[7..]
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .map_or(0, |n| 1u32.wrapping_shl(n.wrapping_add(3))),
            name => resources::PRODUCT_PACKS
                .iter()
                .enumerate()
                .skip(3)
                .find(|(_, pack)| {
                    let (series, number) = pack.split_at(2);
                    name.len() == 4
                        && name
                            .get(..2)
                            .is_some_and(|s| s.eq_ignore_ascii_case(series))
                        && name[2..].trim_start_matches('0') == number
                })
                .map_or(0, |(index, _)| BASE << (index + 1)),
        };
    }
    if flags & 15 == 0 {
        flags |= 15;
    }
    if flags & !15 == 0 {
        flags |= BASE;
    }
    flags
}

fn selected(flags: u32, source: Tgi) -> bool {
    flags & 1u32.wrapping_shl((source.group >> 27) + 4) != 0
}

#[derive(Default)]
struct Description {
    replacement: Option<u64>,
    index: u32,
    age_gender: u32,
    camera: i32,
}

impl Description {
    fn append(self, source: Tgi, jobs: &mut VecDeque<Job>) {
        let sizes = if source.type_id == COAT { 3..4 } else { 0..3 };
        let mut job = Job::with_capacity(sizes.len());
        for size in sizes {
            let Some((key, extent)) = windows::pregeneration_target(
                source,
                self.index as i32,
                size,
                self.camera,
                self.replacement,
            ) else {
                continue;
            };
            job.push(Target {
                source,
                key,
                extent,
                preset: self.index as i32,
                age_gender: self.age_gender,
                camera: self.camera,
                geometry: 0,
                material: 0,
                technique: 0,
            });
        }
        if !job.is_empty() {
            jobs.push_back(job);
        }
    }
}

fn cas(vfs: &Vfs, key: Tgi, data: &[u8], jobs: &mut VecDeque<Job>) {
    let mut add = |index, age_gender| {
        Description {
            index,
            age_gender,
            camera: if key.type_id == COAT { 2 } else { 0 },
            ..Default::default()
        }
        .append(key, jobs)
    };
    match key.type_id {
        types::CASP => {
            // The game pictures only the parts that it loads.
            let Ok(part) = cas_catalog::load(vfs, key, data) else {
                return;
            };
            let mut ages = part.applicability;
            if part.category.0 == 53 {
                if part.clothing_flags & 0x1e00_0000 == 0 {
                    ages |= 0x2000;
                } else {
                    ages &= !0x2000;
                }
            }
            add(0, ages);
            let installed = part.presets.into_iter().map(|preset| preset.marker);
            let presets = resources::user_presets::for_part(key);
            let custom = presets.iter().map(|preset| preset.id);
            for id in installed.chain(custom) {
                if id != 0 {
                    add(id, ages);
                }
            }
        }
        types::SKIN_TONE_PRESET => add(0, 0x1120),
        types::COMPOUND_BLEND => {
            let Ok(blend) = compound_blend::parse(data) else {
                return;
            };
            let (species, group) = if key.group >> 27 < 7 {
                (0x100, 0x1_0000)
            } else {
                let species = blend.age_gender & 0xcf00;
                (species, species)
            };
            for gender in [0x1000, 0x2000] {
                for age in [2, 4, 8, 16, 32, 64] {
                    if species == 0x100 || matches!(age, 4 | 32 | 64) {
                        add(group | gender | age, species | gender | age);
                    }
                }
            }
        }
        types::FUR_BLEND => {
            let Ok(blend) = morphs::parse_blend(data) else {
                return;
            };
            for species in [0x200, 0x300, 0x400, 0x500] {
                for age in [4, 32] {
                    let flags = species | age | 0x1000;
                    if crate::facial_blend::matches_flags(&blend, flags) {
                        add(species | age, flags);
                    }
                }
            }
        }
        COAT => {
            let Ok(coat) = sim_presets::parse_simo(data) else {
                return;
            };
            match coat.appearance.age_gender_species() & 0xcf00 {
                species @ (0x200 | 0x300) => add(species | 32, species | 32),
                0x400 | 0x500 => {
                    add(0x420, 0x420);
                    add(0x520, 0x520);
                }
                _ => {}
            }
        }
        _ => {}
    }
}

pub(super) fn jobs(vfs: &Vfs, flags: u32) -> VecDeque<Job> {
    let mut jobs = VecDeque::new();
    for (section, category) in [
        (OBJECTS, 4),
        (OBJECTS, 19),
        (OBJECTS, 8),
        (OBJECTS, 16),
        (OBJECTS, 17),
        (FLOORS, 1),
        (FLOORS, 18),
        (WALLS, 2),
    ] {
        if flags & section != 0 {
            crate::catalog_products::lists::visit_thumbnails(category, |key, replacement| {
                if selected(flags, key) {
                    Description {
                        replacement,
                        ..Default::default()
                    }
                    .append(key, &mut jobs);
                }
            });
        }
    }
    if flags & CAS == 0 {
        return jobs;
    }
    for kind in [
        types::CASP,
        types::SKIN_TONE_PRESET,
        types::COMPOUND_BLEND,
        types::FUR_BLEND,
        COAT,
    ] {
        for row in vfs.iter_type(kind) {
            let key = row.tgi();
            if !selected(flags, key) {
                continue;
            }
            let Ok(data) = vfs.read(&row) else { continue };
            cas(vfs, key, &data, &mut jobs);
        }
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_and_product_defaults_are_independent() {
        assert_eq!(selection(""), 31);
        assert_eq!(selection("WALLS.floors"), BASE | 6);
        assert_eq!(selection("CAS.EP05"), CAS | (1 << 13));
        assert_eq!(
            selection("objects.basegame.product10"),
            OBJECTS | BASE | (1 << 13)
        );
        assert_eq!(selection("ep2"), selection("product3"));
        assert_eq!(selection("product4"), (1 << 7) | 15);
        assert_eq!(selection("not-a-product"), 31);
    }

    #[test]
    fn group_low_bits_do_not_change_the_product() {
        let key = Tgi {
            type_id: types::OBJD,
            group: (9 << 27) | 7,
            instance: 1,
        };
        assert!(selected(selection("objects.ep05"), key));
        assert!(!selected(selection("objects.base"), key));
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_parts_that_do_not_load_get_no_pictures() -> anyhow::Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        // The table of picture sizes is read from the mounted packages.
        resources::oh_xml_enable(Some(no_xml));
        let vfs = resources::player_vfs()?;
        // The parts of every product.
        let sources: std::collections::BTreeSet<_> = jobs(vfs, CAS | !15)
            .into_iter()
            .flatten()
            .map(|target| target.source)
            .filter(|key| key.type_id == types::CASP)
            .collect();
        let mut refused = 0;
        for &key in &sources {
            let row = vfs.get(&key).expect("a listed part");
            refused += usize::from(cas_catalog::load(vfs, key, &vfs.read(&row)?).is_err());
        }
        eprintln!("PICTURES parts={} refused={refused}", sources.len());
        assert!(!sources.is_empty());
        assert_eq!(refused, 0);
        Ok(())
    }
}
