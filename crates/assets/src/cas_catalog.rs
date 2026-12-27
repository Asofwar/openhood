use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use oh_formats::{casp, objd, types};
use oh_vfs::Vfs;

/// The group bit of custom content, which also marks the parts of a patch.
const CUSTOM: u32 = 0x0100_0000;

/// Reads a CAS part as the game does. A part of custom content is refused as a
/// whole when a model, texture or bone delta of its key table is in no package.
/// The game replaces none of these keys: a patched part that names them under
/// the custom group stays out, and the store's part of the same number remains.
pub fn load<'a>(vfs: &Vfs, key: Tgi, bytes: &'a [u8]) -> Result<casp::CasPart<'a>> {
    let part = casp::parse(bytes)?;
    if key.group & CUSTOM != 0 {
        let missing = part.keys.iter().find(|key| {
            matches!(
                key.type_id,
                types::VPXY | types::TXTC | types::DDS | types::BONE_DELTA
            ) && key.instance != 0
                && vfs.find(key).is_none()
        });
        ensure!(
            missing.is_none(),
            "custom part {key} needs {}, which is in no package",
            missing.map(Tgi::to_string).unwrap_or_default()
        );
    }
    Ok(part)
}

/// Counts of validated resource indices, grouped by availability.
#[derive(Debug, Default)]
pub struct Links {
    pub absent: usize,
    pub available: usize,
    pub missing: usize,
    pub unknown_type: usize,
}

impl Links {
    /// Number of slots containing a resource key, including unresolved keys.
    pub fn referenced(&self) -> usize {
        self.available + self.missing + self.unknown_type
    }
}

/// A geometry reference from the part itself or one of its visual proxies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeometryLink {
    pub level: Option<u8>,
    pub key: Tgi,
    pub available: bool,
}

/// Information for listing one parsed CAS part.
#[derive(Debug)]
pub struct PartSummary {
    pub category: casp::Category,
    pub lod_count: usize,
    pub links: Links,
    /// Nonempty links with a missing key or an unrecognized type for their role.
    pub unresolved: Vec<casp::Link>,
    pub geometry: Vec<GeometryLink>,
    pub visual_errors: usize,
}

/// One indexed part with a summary or the reason the game would not load it.
#[derive(Debug)]
pub struct Entry {
    pub key: Tgi,
    pub version: Option<u32>,
    pub result: Result<PartSummary>,
}

/// Lists the winning CASP resource for each TGI in VFS order.
pub fn parts(vfs: &Vfs) -> impl Iterator<Item = Entry> + '_ {
    vfs.iter_type(types::CASP).map(move |resource| {
        let key = resource.tgi();
        let mut version = None;
        let result = vfs.read(&resource).and_then(|bytes| {
            version = bytes.first_chunk::<4>().copied().map(u32::from_le_bytes);
            let part = load(vfs, key, &bytes)?;
            Ok(summarize(vfs, &part))
        });
        Entry {
            key,
            version,
            result,
        }
    })
}

fn summarize(vfs: &Vfs, part: &casp::CasPart<'_>) -> PartSummary {
    let mut summary = PartSummary {
        category: part.category,
        lod_count: part.lods.len(),
        links: Links::default(),
        unresolved: Vec::new(),
        geometry: Vec::new(),
        visual_errors: 0,
    };
    for link in &part.links {
        let Some(key) = link.target else {
            summary.links.absent += 1;
            continue;
        };
        if !link.role.recognizes(key.type_id) {
            summary.links.unknown_type += 1;
            summary.unresolved.push(*link);
            continue;
        }
        let resource = vfs.find(&key);
        if resource.is_some() {
            summary.links.available += 1;
        } else {
            summary.links.missing += 1;
            summary.unresolved.push(*link);
        }
        if link.role != casp::Role::Visual {
            continue;
        }
        if key.type_id == types::GEOM {
            summary.geometry.push(GeometryLink {
                level: None,
                key,
                available: resource.is_some(),
            });
        } else if let Some(resource) = resource {
            let result = vfs
                .read(&resource)
                .and_then(|bytes| Ok(objd::parse_vpxy_references(&bytes)?));
            match result {
                Ok(references) => summary.geometry.extend(
                    references
                        .into_iter()
                        .filter(|reference| reference.key.type_id == types::GEOM)
                        .map(|reference| GeometryLink {
                            level: reference.level,
                            key: reference.key,
                            available: vfs.find(&reference.key).is_some(),
                        }),
                ),
                Err(_) => summary.visual_errors += 1,
            }
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_vfs::Source;

    const fn key(type_id: u32, group: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            group,
            instance,
        }
    }

    /// A part with no slots in use, only a key table.
    fn part(keys: &[Tgi]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut body = vec![0; 4 + 1 + 4 + 1 + 16]; // No presets, no name.
        body.extend([255; 6]);
        body.extend([0; 4 + 8]);
        data.extend(18u32.to_le_bytes());
        data.extend((body.len() as u32).to_le_bytes());
        data.extend(body);
        data.push(keys.len() as u8);
        for key in keys {
            data.extend(key.instance.to_le_bytes());
            data.extend(key.group.to_le_bytes());
            data.extend(key.type_id.to_le_bytes());
        }
        data
    }

    #[test]
    fn a_custom_part_loads_only_with_all_its_models_textures_and_bone_deltas() {
        const PLAIN: Tgi = key(types::CASP, 0, 1);
        const PATCHED: Tgi = key(types::CASP, CUSTOM, 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.package");
        let mut package = PackageWriter::new();
        // The store has the model under its own group, and a second one that
        // only the paired key reaches.
        let stored = key(types::VPXY, 1, 0x1bd_26e0);
        let paired = key(types::VPXY, 0x0800_0001, 0x0800_0007);
        for key in [stored, paired] {
            package.add(key, b"model", false).unwrap();
        }
        std::fs::write(&path, package.finish().unwrap()).unwrap();
        let vfs = Vfs::with_cache(vec![Source::new(path, 0)], &dir.path().join("index")).unwrap();
        let loads = |part_key, table: &[Tgi]| load(&vfs, part_key, &part(table)).is_ok();

        let renamed = key(types::VPXY, CUSTOM | 1, stored.instance);
        assert!(!loads(PATCHED, &[stored, renamed]));
        let error = load(&vfs, PATCHED, &part(&[renamed])).unwrap_err();
        assert!(error.to_string().contains(&renamed.to_string()), "{error}");
        for type_id in [types::VPXY, types::TXTC, types::DDS, types::BONE_DELTA] {
            assert!(!loads(PATCHED, &[key(type_id, 0, 9)]), "{type_id:08X}");
            assert!(loads(PATCHED, &[key(type_id, 0, 0)]), "an empty reference");
        }

        assert!(loads(PATCHED, &[stored, key(types::VPXY, 1, 7)]));
        // Other types may be absent, and an ordinary part may lack anything.
        assert!(loads(PATCHED, &[key(types::BLEND_INFO, 0, 9)]));
        assert!(loads(PLAIN, &[renamed]));
    }
}
