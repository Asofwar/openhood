//! Offline LoadSaveManager profile packages. Only the profile hash enters the path.
use super::{disk, launcher};
use crate::{crc64::crc, game_locale::string_key, resources};
use oh_dbpf::{Package, PackageWriter, Tgi};
use std::{ffi::c_void, ptr::null_mut};

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Challenge,
    Passport,
}

impl Kind {
    fn file(self) -> &'static str {
        match self {
            Self::Challenge => "ChallengeData.package",
            Self::Passport => "PassportData.package",
        }
    }

    fn key(self) -> Tgi {
        Tgi {
            type_id: match self {
                Self::Challenge => 0x0c4f_a288,
                Self::Passport => 0x0cad_1531,
            },
            group: 1,
            instance: 1,
        }
    }

    fn read(self, package: &Package) -> Option<Vec<u16>> {
        let entry = package.entries().iter().find(|e| e.tgi == self.key())?;
        let bytes = package.read(entry).ok()?;
        decode(&bytes)
    }

    pub(crate) fn load(self, profile: Option<Vec<u16>>) -> *mut c_void {
        let Some(name) = profile.filter(|v| !v.is_empty()) else {
            return null_mut();
        };
        let text = folder(&name)
            .and_then(|dir| disk::file(&dir, self.file().as_ref()))
            .and_then(|path| Package::open(path).ok())
            .and_then(|pkg| self.read(&pkg))
            .unwrap_or_else(|| "NotLoaded".encode_utf16().collect());
        resources::task_string(&text, 0).map_or(null_mut(), |p| p.cast())
    }

    pub(crate) fn save(self, text: Option<Vec<u16>>, count: u32, profile: Option<Vec<u16>>) -> u32 {
        let Some(text) = text.filter(|v| !v.is_empty()) else {
            return 0;
        };
        if text.len() != count as usize {
            return 10;
        }
        let Some(dir) = profile.filter(|v| !v.is_empty()).and_then(|v| folder(&v)) else {
            return 4;
        };
        let versions = [
            version("Game/Bin/code_version.txt"),
            version("GameData/content_version.txt"),
        ];
        let Some(bytes) = encode(&text, [&versions[0], &versions[1]]) else {
            return 10;
        };
        let mut db = PackageWriter::new();
        if db.add(self.key(), &bytes, false).is_err() {
            return 9;
        }
        let Ok(package) = db.finish() else {
            return 10;
        };
        match disk::write(&dir, self.file().as_ref(), &package) {
            Ok(()) => 0,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => 4,
            Err(_) => 17,
        }
    }
}

fn folder(profile: &[u16]) -> Option<String> {
    let base = launcher::option("CustomContent", "ImportsFolderName")
        .unwrap_or_else(|| "Downloads".to_owned());
    disk::valid(base.as_ref()).then(|| format!("{base}/{}", string_key(profile) as i64))
}

fn version(file: &str) -> String {
    resources::game_file(file)
        .and_then(|v| {
            let text = String::from_utf8_lossy(&v);
            Some(
                text.split_once("Version:")?
                    .1
                    .split_whitespace()
                    .next()?
                    .to_owned(),
            )
        })
        .unwrap_or_else(|| "Unknown".to_owned())
}

fn encode(text: &[u16], versions: [&str; 2]) -> Option<Vec<u8>> {
    let mut data = Vec::from(*b"\x01S3\0");
    data.extend(4u32.to_le_bytes());
    data.push(4);
    for version in versions {
        data.extend(u32::try_from(version.len()).ok()?.to_le_bytes());
        data.extend(version.as_bytes());
    }
    let offset = data.len();
    data.extend([0; 8]);
    data.extend(u32::try_from(text.len()).ok()?.to_le_bytes());
    data.try_reserve(text.len().checked_mul(2)?).ok()?;
    data.extend(text.iter().flat_map(|v| v.to_le_bytes()));
    let checksum = crc(&data[offset + 12..]);
    data[offset..offset + 8].copy_from_slice(&checksum.to_le_bytes());
    Some(data)
}

fn decode(mut bytes: &[u8]) -> Option<Vec<u16>> {
    fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
        let (part, remaining) = data.split_first_chunk()?;
        *data = remaining;
        Some(*part)
    }
    let [order @ (0 | 1), b'S', b'3', 0] = take(&mut bytes)? else {
        return None;
    };
    let word = if order == 1 {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let version = word(take(&mut bytes)?);
    if !(1..=4).contains(&version) {
        return None;
    }
    if version > 1 {
        take::<1>(&mut bytes)?;
        for _ in 0..2 {
            let length = word(take(&mut bytes)?) as usize;
            bytes = bytes.get(length..)?;
        }
    }
    let check = take(&mut bytes)?;
    let expected = if order == 1 {
        u64::from_le_bytes(check)
    } else {
        u64::from_be_bytes(check)
    };
    let count = word(take(&mut bytes)?) as usize;
    let payload = bytes.get(..count.checked_mul(2)?)?;
    let swapped;
    let little = if order == 1 {
        payload
    } else {
        swapped = payload
            .chunks_exact(2)
            .flat_map(|p| [p[1], p[0]])
            .collect::<Vec<_>>();
        &swapped
    };
    if crc(little) != expected {
        return None;
    }
    let text: Vec<_> = little
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect();
    (!text.contains(&0)).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_profile_records_preserve_utf16_and_check_the_whole_payload() {
        let value = "<test>\u{1f338}</test>".encode_utf16().collect::<Vec<_>>();
        let mut data = encode(&value, ["a", "b"]).unwrap();
        let mut db = PackageWriter::new();
        db.add(Kind::Passport.key(), &data, false).unwrap();
        let pkg = Package::from_bytes(db.finish().unwrap()).unwrap();
        assert_eq!(Kind::Passport.read(&pkg), Some(value));
        assert_eq!(Kind::Challenge.read(&pkg), None);
        for n in 0..data.len() {
            assert_eq!(decode(&data[..n]), None);
        }
        *data.last_mut().unwrap() ^= 1;
        assert_eq!(decode(&data), None);
    }
}
