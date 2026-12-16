//! Metadata for an installed world, independent of the active save mount.
use std::{
    borrow::Cow,
    ffi::{c_void, OsStr},
    ptr::null_mut,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};

use crate::{
    game_locale, resources, world_load,
    world_name::{self, WorldIdentity},
};

const NAME: u32 = 0xd9bd_0909;
const NAME_KEY: u32 = 0x022b_756c;
const DESCRIPTION: u32 = 0x0668_f628;
const DESCRIPTION_KEY: u32 = 0x35a3_3e29;
const LOT_COUNT: u32 = 0x0668_f630;
const THUMBNAIL: u32 = 0x0668_f635;

fn field(package: &Package, type_id: u32) -> Result<Option<Cow<'_, [u8]>>> {
    let key = Tgi {
        type_id,
        group: 0,
        instance: 1,
    };
    let mut entries = package.entries().iter().filter(|e| e.tgi == key);
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    ensure!(entries.next().is_none(), "duplicate world descriptor field");
    let limit = if type_id == THUMBNAIL {
        32 << 20
    } else {
        1 << 20
    };
    ensure!(
        entry.mem_size <= limit && entry.file_size <= limit,
        "oversized world descriptor"
    );
    Ok(Some(package.read(entry)?))
}

fn text(bytes: &[u8]) -> Result<Vec<u16>> {
    let (count, bytes) = bytes
        .split_first_chunk::<4>()
        .context("short world text header")?;
    let len = (u32::from_le_bytes(*count) as usize)
        .checked_mul(2)
        .context("world text overflow")?;
    let bytes = bytes.get(..len).context("short world text")?;
    let units: Vec<_> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    ensure!(!units.contains(&0), "embedded terminator in world text");
    Ok(units)
}

fn value(package: &Package, type_id: u32, key_id: u32, literal: bool) -> Result<(String, u64)> {
    let units = field(package, type_id)?
        .as_deref()
        .map(text)
        .transpose()?
        .unwrap_or_default();
    let key = match field(package, key_id)? {
        Some(data) => u64::from_le_bytes(*data.first_chunk::<8>().context("short world text key")?),
        None => game_locale::string_key(&units),
    };
    let content = if literal {
        String::from_utf16(&units)?
    } else {
        game_locale::layout_string(key)
    };
    Ok((content, key))
}

struct Metadata {
    name: String,
    key: u64,
    description: String,
    lots: u32,
    identity: WorldIdentity,
    thumbnail: Option<Vec<u8>>,
}

fn read(package: &Package, stem: &str, details: bool, image: bool) -> Result<Metadata> {
    let stored = world_name::stored_identity(package)?.unwrap_or(WorldIdentity::UNDEFINED);
    let id = if stored.name == -1 {
        world_name::legacy_name(stem)
    } else {
        stored.name
    };
    let identity = WorldIdentity {
        name: id,
        world_type: world_name::resolve_world_type(id, stored.world_type),
    };
    let literal = stored.name == 0;
    let (name, key) = value(package, NAME, NAME_KEY, literal)?;
    let description = if details {
        value(package, DESCRIPTION, DESCRIPTION_KEY, literal)?.0
    } else {
        String::new()
    };
    let lots = match field(package, LOT_COUNT)? {
        Some(data) => {
            u32::from_le_bytes(*data.first_chunk::<4>().context("short world lot count")?)
        }
        None => 0,
    };
    let thumbnail = if image {
        field(package, THUMBNAIL)
            .ok()
            .flatten()
            .filter(|bytes| {
                super::image_services::decode(oh_formats::types::IMAG_PNG, bytes).is_ok()
            })
            .map(Cow::into_owned)
    } else {
        None
    };
    Ok(Metadata {
        name,
        key,
        description,
        lots,
        identity,
        thumbnail,
    })
}

fn lookup(world: &OsStr, details: bool, image: bool) -> Result<Metadata> {
    let path = world_load::installed_world_path(world.to_str().context("invalid world name")?)?;
    let stem = path
        .file_stem()
        .and_then(OsStr::to_str)
        .context("invalid world stem")?;
    read(&Package::open(&path)?, stem, details, image)
}

fn managed(text: &str) -> *mut c_void {
    resources::task_string(&text.encode_utf16().collect::<Vec<_>>(), 0)
        .map_or(null_mut(), |p| p.cast())
}

pub(crate) fn name(world: &OsStr) -> *mut c_void {
    lookup(world, false, false).map_or(null_mut(), |metadata| managed(&metadata.name))
}

/// # Safety
/// Each non-null output points to writable storage for the corresponding
/// managed scalar. Missing worlds leave all output arguments untouched.
#[allow(unsafe_code)]
pub(crate) unsafe fn details(
    world: &OsStr,
    lots: *mut u32,
    image: *mut u32,
    key: *mut u64,
    kind: *mut u32,
    id: *mut u32,
) -> *mut c_void {
    let Ok(metadata) = lookup(world, true, !image.is_null()) else {
        return null_mut();
    };
    let description = managed(&metadata.description);
    if description.is_null() {
        return null_mut();
    }
    if !key.is_null() {
        unsafe { key.write_unaligned(metadata.key) };
    }
    if !image.is_null() {
        if let Some(bytes) = metadata.thumbnail {
            let handle = super::image_services::register(bytes);
            unsafe { image.write_unaligned(handle) };
        }
    }
    for (out, value) in [
        (lots, metadata.lots),
        (kind, metadata.identity.world_type as u32),
        (id, metadata.identity.name as u32),
    ] {
        if !out.is_null() {
            unsafe { out.write_unaligned(value) };
        }
    }
    description
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_world_strings_and_stored_key_are_independent() -> Result<()> {
        let mut writer = oh_dbpf::PackageWriter::new();
        let mut add = |type_id, bytes: &[u8]| {
            writer.add(
                Tgi {
                    type_id,
                    group: 0,
                    instance: 1,
                },
                bytes,
                false,
            )
        };
        add(0x296a_6258, &[0; 10])?;
        add(NAME, &[1, 0, 0, 0, b'A', 0])?;
        add(NAME_KEY, &88u64.to_le_bytes())?;
        add(DESCRIPTION, &[1, 0, 0, 0, b'B', 0])?;
        add(LOT_COUNT, &24u32.to_le_bytes())?;
        let package = Package::from_bytes(writer.finish()?)?;
        let meta = read(&package, "Filename", true, false)?;
        assert_eq!(
            (&*meta.name, &*meta.description, meta.key, meta.lots),
            ("A", "B", 88, 24)
        );
        assert_eq!(meta.identity.name, 0);
        assert!(meta.thumbnail.is_none());
        assert!(text(&[255; 7]).is_err());
        Ok(())
    }
}
