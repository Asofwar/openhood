//! The DBPF contains an asset manifest. Its outer archive has a separate
//! XML directory, CRC-64/WE and zero-based offsets from the data region.
use super::{
    bins::Entries, disk, export_bin, household, launcher, lot_bin, packages::MANIFEST, relocate,
    streams,
};
use oh_dbpf::Tgi;
use std::{
    ffi::{c_void, OsStr, OsString},
    fmt::Write,
    path::Path,
    sync::Mutex,
};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
pub(crate) mod design;
pub(crate) mod items;
mod meta;
pub(crate) mod outfit;
use meta::{escape, Meta};

use crate::crc64::crc;

fn date() -> String {
    let mut t = SYSTEMTIME::default();
    // SAFETY: The caller provides complete writable SYSTEMTIME storage.
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:02}/{:02}/{:04} {:02}:{:02}:{:02}",
        t.wMonth, t.wDay, t.wYear, t.wHour, t.wMinute, t.wSecond
    )
}

fn key_string(k: Tgi) -> String {
    format!("{:08x}:{:08x}:{:x}", k.type_id, k.group, k.instance)
}

fn package_id() -> Option<String> {
    Some(format!(
        "0x{:016x}{:016x}",
        relocate::fresh_id()?,
        relocate::fresh_id()?
    ))
}

fn member(
    xml: &mut String,
    offset: usize,
    id: &str,
    kind: &str,
    bytes: &[u8],
    tags: &str,
) -> Option<()> {
    let thumb = kind == "unknown";
    let ext = if thumb { "png" } else { "package" };
    let thumbnail = if thumb { "<Thumbnail/>" } else { "" };
    let length = u32::try_from(bytes.len()).ok()?;
    let offset = u32::try_from(offset).ok()?;
    write!(xml,"<PackagedFile><Name>{id}.{ext}</Name><Length>{length}</Length><Offset>{offset}</Offset><Crc>{:016x}</Crc><Guid>{id}</Guid><ContentType>{kind}</ContentType>{thumbnail}<EPFlags>0x00000000</EPFlags><metatags>{tags}</metatags></PackagedFile>",crc(bytes)).ok()
}

fn encode(
    kind: &str,
    mut records: Entries,
    meta: &Meta,
    preset: Option<&design::Directory>,
) -> Option<Vec<u8>> {
    if records.is_empty() {
        return None;
    }
    let id = package_id()?;
    let title = escape(&meta.title);
    let description = if meta.description.is_empty() {
        title.clone()
    } else {
        escape(&meta.description)
    };
    let date = date();
    let subtype = meta.subtype;
    let tags = &meta.tags;
    let game = escape(&launcher::option("Version", "GameVersion").unwrap_or_default());
    let min = launcher::option("Version", "GameVersion")
        .filter(|v| v.split('.').count() == 4 && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .unwrap_or_else(|| "0.0.0.000000".into());
    let thumb = records
        .iter()
        .filter(|(k, data)| {
            (kind == "sim"
                || preset.is_some_and(|d| d.thumbnails.contains(k))
                || outfit::cover(kind, k.type_id)
                || matches!(k.type_id,0xd84e_7fc4..=0xd84e_7fc7|0x6b6d_837c..=0x6b6d_837f))
                && data.starts_with(b"\x89PNG")
        })
        .max_by_key(|(_, v)| v.len())
        .map(|(k, v)| (*k, v.clone()));
    let thumbnail = thumb
        .as_ref()
        .map(|(k, _)| key_string(*k))
        .unwrap_or_else(|| "00000000:00000000:0".to_owned());
    let mut links = String::new();
    let mut nested = String::new();
    let mut outer = String::new();
    let (dependencies, own, handler) = if let Some(directory) = preset {
        write!(nested, "<packageid>{id}</packageid>").ok()?;
        for &(ordinal, key) in &directory.links {
            write!(links, "<reskey>{ordinal}:{}</reskey>", key_string(key)).ok()?;
        }
        (directory.packages.as_slice(), 0, directory.handler.as_str())
    } else {
        let base = launcher::products()
            .map(|entries| &entries[..1])
            .unwrap_or_default();
        (base, base.len(), "<handler/>")
    };
    for &[low, high] in dependencies {
        let dep = format!("0x{high:016x}{low:016x}");
        write!(nested, "<packageid>{dep}</packageid>").ok()?;
        write!(outer, "<Dependency>{dep}</Dependency>").ok()?;
    }
    if preset.is_none() {
        write!(nested, "<packageid>{id}</packageid>").ok()?;
    }
    for &k in records.keys().filter(|k| **k != MANIFEST) {
        write!(links, "<reskey>{}:{}</reskey>", own, key_string(k)).ok()?;
    }
    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><manifest version="3" packagetype="{kind}" packagesubtype="0x{subtype:08x}" paidcontent="false"><gameversion>0.0.0.32</gameversion><packagedate>{date}</packagedate><packageid>{id}</packageid><packagetitle>{title}</packagetitle><packagedesc>{description}</packagedesc><assetversion>1</assetversion><mingamever>{min}</mingamever><epFlags>0x00000000</epFlags><thumbnail>{thumbnail}</thumbnail><localizednames/><localizeddescriptions/>{handler}<dependencylist>{nested}</dependencylist><keylist>{links}</keylist><metatags>{tags}</metatags></manifest>"#
    );
    records.insert(MANIFEST, manifest.into_bytes().into());
    let age_gender = preset.map_or_else(|| outfit::flags(kind, &records), |d| d.age_gender);
    let mut data = lot_bin::package(records)?;
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Sims3Package Type="{kind}" SubType="0x{subtype:08x}" AGSFlags="0x{age_gender:08x}"><ArchiveVersion>1.5</ArchiveVersion><CodeVersion>0.0.0.32</CodeVersion><GameVersion>{game}</GameVersion><DisplayName>{title}</DisplayName><Description>{description}</Description><PackageId>{id}</PackageId><Date>{date}</Date><AssetVersion>1</AssetVersion><MinReqVersion>{min}</MinReqVersion><Dependencies>{outer}</Dependencies><LocalizedNames/><LocalizedDescriptions/>"#
    );
    member(&mut xml, 0, &id, kind, &data, tags)?;
    if let Some((_, image)) = thumb {
        member(&mut xml, data.len(), &package_id()?, "unknown", &image, "")?;
        data.extend_from_slice(&image);
    }
    xml.push_str("</Sims3Package>");
    let mut output = b"\x07\0\0\0TS3Pack\x01\x05".to_vec();
    output.extend(u32::try_from(xml.len()).ok()?.to_le_bytes());
    output.extend(xml.as_bytes());
    output.extend(data);
    Some(output)
}

fn output(kind: &str, records: Entries, meta: Meta, fallback: &str) -> Option<()> {
    output_archive(kind, records, meta, fallback, None)
}

fn output_archive(
    kind: &str,
    records: Entries,
    mut meta: Meta,
    fallback: &str,
    preset: Option<&design::Directory>,
) -> Option<()> {
    if meta.title.is_empty() {
        meta.title = fallback.to_owned();
    }
    let name = meta
        .title
        .trim()
        .trim_end_matches(['.', ' '])
        .replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_");
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    let bytes = encode(kind, records, &meta, preset)?;
    static PUBLISH: Mutex<()> = Mutex::new(());
    let _guard = PUBLISH.lock().ok()?;
    for n in 0..=u32::MAX {
        let file = if n == 0 {
            format!("{name}.Sims3Pack")
        } else {
            format!("{name} ({n}).Sims3Pack")
        };
        let file = OsStr::new(&file);
        if disk::file("Exports", file).is_none() {
            return disk::write("Exports", file, &bytes).ok();
        }
    }
    None
}

fn library(name: OsString, lot: bool, meta: Meta) -> Option<()> {
    let pkg = export_bin::package(&name)?;
    let ty = if lot {
        oh_formats::types::LDES
    } else {
        household::HOUSEHOLD
    };
    if !pkg
        .entries()
        .iter()
        .any(|e| e.has_stream() && e.tgi.type_id == ty)
    {
        return None;
    }
    let mut records = Entries::new();
    for e in pkg.entries().iter().filter(|e| e.has_stream()) {
        let bytes = pkg.read(e).ok()?;
        if e.tgi == MANIFEST {
            if super::archive::describe(&bytes)?.paid {
                return None;
            }
        } else {
            records.insert(e.tgi, bytes.into_owned().into());
        }
    }
    let fallback = Path::new(&name).file_stem()?.to_str()?;
    output(
        if lot { "lot" } else { "household" },
        records,
        meta,
        fallback,
    )
}

/// # Safety
/// The managed adapter pins the metadata stream until return.
pub(crate) unsafe fn share(name: Option<OsString>, tags: *const c_void, lot: bool) -> i8 {
    // SAFETY: The metadata pointer is the pinned descriptor above.
    let input = unsafe { streams::copy_bytes(tags) };
    share_data(name, input, lot)
}

pub(super) fn share_data(name: Option<OsString>, input: Option<Vec<u8>>, lot: bool) -> i8 {
    let result = name.and_then(|name| library(name, lot, Meta::read(input.as_deref()?)?));
    i8::from(result.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_checksum_uses_the_non_reflected_polynomial() {
        assert_eq!(crc(b"123456789"), 0x62ec_59e3_f1a4_f00a);
        assert_eq!(crc(b""), 0);
    }
    #[test]
    fn member_offset_is_measured_from_the_payload() {
        let mut xml = String::new();
        member(&mut xml, 17, "0x12", "lot", b"abc", "").unwrap();
        assert!(xml.contains("<Length>3</Length><Offset>17</Offset>"));
        assert!(xml.contains("<Guid>0x12</Guid>"));
    }
}
