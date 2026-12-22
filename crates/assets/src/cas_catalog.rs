use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{casp, objd, types};
use oh_vfs::Vfs;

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

/// One indexed part with a summary or the reason it could not be parsed.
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
            let part = casp::parse(&bytes)?;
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
