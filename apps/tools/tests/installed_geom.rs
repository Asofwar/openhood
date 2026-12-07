use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use oh_assets::cas_catalog;
use oh_formats::{geom, types};
use oh_vfs::{GameInstall, Vfs};

#[derive(Default, Debug)]
struct Totals {
    decoded: usize,
    with_geometry: usize,
    errors: BTreeMap<String, usize>,
    versions: BTreeMap<u32, usize>,
    index_widths: BTreeMap<u8, usize>,
    attributes: BTreeSet<(u32, u32, u8)>,
    placeholders: usize,
}

impl Totals {
    fn add(&mut self, result: &anyhow::Result<geom::Geom<'_>>) {
        match result {
            Ok(mesh) => {
                self.decoded += 1;
                self.with_geometry += usize::from(mesh.has_geometry());
                *self.versions.entry(mesh.version).or_default() += 1;
                *self.index_widths.entry(mesh.index_width).or_default() += 1;
                self.attributes.extend(
                    mesh.attributes
                        .iter()
                        .map(|attr| (attr.usage, attr.encoding, attr.width)),
                );
            }
            Err(error)
                if matches!(
                    error.downcast_ref::<geom::Error>(),
                    Some(geom::Error::Placeholder)
                ) =>
            {
                self.placeholders += 1;
            }
            Err(error) => *self.errors.entry(error.to_string()).or_default() += 1,
        }
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_body_geometry_and_cas_references_decode() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut referenced = BTreeSet::new();
    let mut unreadable_parts = 0usize;
    let mut unresolved_proxies = 0usize;
    let mut missing_proxies = 0usize;
    for entry in cas_catalog::parts(&vfs) {
        match entry.result {
            Ok(part) => {
                unresolved_proxies += part.visual_errors;
                missing_proxies += part
                    .unresolved
                    .iter()
                    .filter(|link| {
                        link.role == oh_formats::casp::Role::Visual
                            && link.target.is_some_and(|key| key.type_id == types::VPXY)
                    })
                    .count();
                referenced.extend(part.geometry.into_iter().map(|ref_| ref_.key));
            }
            Err(_) => unreadable_parts += 1,
        }
    }
    let referenced_total = referenced.len();
    let mut total = 0usize;
    let mut all = Totals::default();
    let mut catalog = Totals::default();
    for entry in vfs.iter_type(types::GEOM) {
        total += 1;
        let bytes = vfs.read(&entry);
        let result = match &bytes {
            Ok(bytes) => geom::parse(bytes).map_err(anyhow::Error::from),
            Err(_) => Err(anyhow::anyhow!("GEOM VFS read")),
        };
        all.add(&result);
        if referenced.remove(&entry.tgi()) {
            catalog.add(&result);
        }
    }
    println!("All GEOM keys: {total}; {all:?}");
    println!("CASP GEOM keys: {referenced_total}; {catalog:?}");
    println!("Missing GEOM keys: {}; unreadable CASP: {unreadable_parts}; missing VPXY links: {missing_proxies}; unreadable VPXY: {unresolved_proxies}", referenced.len());
    assert!(all.with_geometry > 0 && catalog.with_geometry > 0);
    assert_eq!(
        total,
        all.decoded + all.placeholders + all.errors.values().sum::<usize>()
    );
    assert_eq!(
        referenced_total,
        catalog.decoded
            + catalog.placeholders
            + catalog.errors.values().sum::<usize>()
            + referenced.len()
    );
    Ok(())
}
