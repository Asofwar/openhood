//! Metadata requested by the original main menu for an explicitly selected save.

use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::save_metadata::{ActiveHousehold, MenuMetadata};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Globalization::{GetDateFormatEx, GetTimeFormatEx, DATE_SHORTDATE, TIME_NOSECONDS},
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
};

use crate::{
    household_thumbnails::FIRST_IMAGE, resources::task_string, save_changes::resolve,
    save_slot::IndexedSaveSlot, windows::image_services,
};

/// The host bridge consumes an owned, terminated UTF-16 string. Its native
/// adapter transfers the result to the original variant marshaller.
///
/// # Safety
/// Each non-null output must be writable as a 32-bit image handle.
pub(crate) unsafe fn get(
    slot: &std::ffi::OsStr,
    household_thumbnail: *mut u32,
    lot_thumbnail: *mut u32,
) -> *mut c_void {
    // Zero is the original UI contract for an absent thumbnail.
    for output in [household_thumbnail, lot_thumbnail] {
        if !output.is_null() {
            unsafe { output.write(0) };
        }
    }
    let Some(path) = resolve(slot) else {
        return null_mut();
    };
    match metadata_string(&path) {
        Ok((metadata, save, ids)) => {
            // If both out arguments share a location only the last image
            // can be released by the caller. Do not orphan the first handle.
            let household_thumbnail = if household_thumbnail == lot_thumbnail {
                null_mut()
            } else {
                household_thumbnail
            };
            let images = [
                (household_thumbnail, FIRST_IMAGE + 2, ids.household_id),
                (lot_thumbnail, 0xd84e_7fc6, ids.lot_id),
            ];
            for (output, type_id, instance) in images {
                if !output.is_null() {
                    let handle = thumbnail(save.active_world(), type_id, instance).unwrap_or(0);
                    unsafe { output.write(handle) };
                }
            }
            metadata.cast()
        }
        Err(error) => {
            eprintln!("Cannot read selected save menu metadata: {error:#}");
            null_mut()
        }
    }
}

pub(crate) fn is_valid_slot(slot: &std::ffi::OsStr) -> i8 {
    i8::from(resolve(slot).is_some_and(|path| {
        IndexedSaveSlot::open(&path).is_ok_and(|save| save.household_metadata().is_ok())
    }))
}

/// Use the selected NHD, which can differ from the mounted game. These are
/// the large household and lot images, with group zero and the saved IDs.
fn thumbnail(world: &Package, type_id: u32, instance: u64) -> Option<u32> {
    if instance == 0 {
        return None;
    }
    let key = Tgi {
        type_id,
        group: 0,
        instance,
    };
    let mut records = world.entries().iter().filter(|entry| entry.tgi == key);
    let record = records.next()?;
    let max = 16 << 20;
    if records.next().is_some() || record.file_size > max || record.mem_size > max {
        return None;
    }
    let bytes = world.read(record).ok()?;
    if bytes.len() != record.mem_size as usize {
        return None;
    }
    image_services::register_png(&bytes)
}

fn metadata_string(path: &Path) -> Result<(*mut u16, IndexedSaveSlot, ActiveHousehold)> {
    let save = IndexedSaveSlot::open(path)?;
    let (metadata, file) = save
        .menu_metadata()
        .context("read selected save menu metadata")?;
    let stamp = local_stamp(file.metadata()?.last_write_time())?;
    let version = crate::download_content::launcher::option("Version", "GameVersion");
    let ids = metadata.household.active_household;
    let text = menu_text(metadata, stamp, version.as_deref())?;
    let units: Vec<_> = text.encode_utf16().collect();
    Ok((task_string(&units, 0)?, save, ids))
}

/// The managed parser expects text time, text date, then a sortable signed
/// decimal. The display omits seconds, but they are significant in the key.
struct Stamp {
    time: String,
    date: String,
    sort: i64,
}

fn sort_key(local: &SYSTEMTIME) -> i64 {
    [
        local.wMonth,
        local.wDay,
        local.wHour,
        local.wMinute,
        local.wSecond,
    ]
    .into_iter()
    .fold(i64::from(local.wYear), |key, field| {
        key << 8 | i64::from(field)
    })
}

fn local_stamp(modified: u64) -> Result<Stamp> {
    let file = FILETIME {
        dwLowDateTime: modified as u32,
        dwHighDateTime: (modified >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Both output buffers are fixed-size values. A null zone selects
    // the machine's time zone, including the date's daylight-saving offset.
    let converted = unsafe {
        FileTimeToSystemTime(&file, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) != 0
    };
    ensure!(converted, "invalid save modification time");
    let locale: Vec<_> = crate::game_locale::configured()
        .replace('_', "-")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut time = [0u16; 128];
    let mut date = [0u16; 128];
    // SAFETY: locale is terminated. Each buffer is writable for the count
    // passed in UTF-16 units. A failed localized field is left empty.
    let (nt, nd) = unsafe {
        (
            GetTimeFormatEx(
                locale.as_ptr(),
                TIME_NOSECONDS,
                &local,
                null(),
                time.as_mut_ptr(),
                time.len() as i32,
            ),
            GetDateFormatEx(
                locale.as_ptr(),
                DATE_SHORTDATE,
                &local,
                null(),
                date.as_mut_ptr(),
                date.len() as i32,
                null(),
            ),
        )
    };
    fn display(units: &[u16], count: i32) -> String {
        let end = (count as usize).saturating_sub(1);
        String::from_utf16_lossy(units.get(..end).unwrap_or_default())
    }
    Ok(Stamp {
        time: display(&time, nt),
        date: display(&date, nd),
        sort: sort_key(&local),
    })
}

/// Only the compatibility sequence in the last version component matters.
/// The legacy five-digit form has a different decimal layout. An unknown
/// or all-zero version does not establish an incompatibility.
fn compatibility(version: &str) -> Option<u32> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts.next()?.parse::<u32>().ok()?;
    let last = parts.next()?;
    if parts.next().is_some() || last.len() < 5 || !last.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut build = last.parse::<u32>().ok()?;
    if last.len() == 5 {
        build = (build / 100) * 10 + (build / 10000) * 100 + build % 10;
    }
    (major | minor | patch | build != 0).then_some(build / 1000)
}

fn menu_text(metadata: MenuMetadata, stamp: Stamp, installed: Option<&str>) -> Result<String> {
    let [code, content, expansion, game] = metadata.versions;
    let incompatible = installed
        .and_then(compatibility)
        .zip(compatibility(&game))
        .is_some_and(|(available, saved)| saved > available);
    let info = metadata.household;
    let fields = [
        info.world_name,
        info.household_name,
        info.household_bio,
        stamp.time,
        stamp.date,
        stamp.sort.to_string(),
        code,
        content,
        expansion,
        game,
        u8::from(incompatible).to_string(),
        metadata.home_world,
    ];
    ensure!(
        !fields.iter().any(|value| value.contains(['|', '\0'])),
        "save metadata contains an unsupported string separator"
    );
    Ok(fields.join("|"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::save_metadata::HouseholdMetadata;

    fn record(game: &str) -> MenuMetadata {
        MenuMetadata {
            household: HouseholdMetadata {
                world_name: "Away".into(),
                household_name: "Семья".into(),
                household_bio: "Биография".into(),
                active_household: ActiveHousehold {
                    household_id: 4,
                    lot_id: 8,
                },
            },
            versions: ["code", "content", "expansion", game].map(String::from),
            home_world: "Home".into(),
        }
    }

    fn stamp() -> Stamp {
        Stamp {
            time: "11:22".into(),
            date: "02/03".into(),
            sort: 12345,
        }
    }

    #[test]
    fn sort_key_keeps_local_year_and_seconds_in_chronological_order() {
        let local = SYSTEMTIME {
            wYear: 2025,
            wMonth: 12,
            wDay: 31,
            wHour: 23,
            wMinute: 59,
            wSecond: 58,
            wMilliseconds: 999,
            ..Default::default()
        };
        assert_eq!(sort_key(&local), 0x0007_e90c_1f17_3b3a);
        let next = SYSTEMTIME {
            wYear: 2026,
            wMonth: 1,
            wDay: 1,
            ..Default::default()
        };
        assert!(sort_key(&next) > sort_key(&local));
    }

    #[test]
    fn menu_columns_match_the_managed_split_with_both_numeric_fields() {
        let text = menu_text(record("3.1.2.017002"), stamp(), Some("1.2.3.016099")).unwrap();
        assert_eq!(
            text,
            "Away|Семья|Биография|11:22|02/03|12345|code|content|expansion|3.1.2.017002|1|Home"
        );
        let mut missing = record("");
        missing.versions = Default::default();
        missing.home_world.clear();
        let text = menu_text(missing, stamp(), None).unwrap();
        assert_eq!(text.split('|').count(), 12);
        assert!(text.ends_with("|12345|||||0|"));
        let mut invalid = record("");
        invalid.household.household_bio.push('|');
        assert!(menu_text(invalid, stamp(), None).is_err());
    }

    #[test]
    fn only_a_newer_known_compatibility_sequence_sets_the_error_flag() {
        assert_eq!(compatibility("2.0.0.020099"), Some(20));
        assert_eq!(compatibility("2.0.0.10304"), Some(1));
        assert_eq!(compatibility("0.0.0.000000"), None);
        assert_eq!(compatibility("not a version"), None);
        for installed in [Some("1.0.0.017001"), Some("1.0.0.018001"), None] {
            let text = menu_text(record("3.0.9.017999"), stamp(), installed).unwrap();
            assert!(text.ends_with("|0|Home"));
        }
    }
}
