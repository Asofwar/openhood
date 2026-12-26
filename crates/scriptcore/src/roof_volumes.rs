//! Saved roofs and the catalog products they are built from.

pub(crate) mod outline;

#[cfg(native_stubs)]
use {
    anyhow::{ensure, Context, Result},
    oh_dbpf::{Package, Tgi},
    oh_formats::{lot, objd, types},
    oh_world::lot_roof::{current_style_key, missing_style_key},
    std::{
        borrow::Cow,
        collections::{BTreeMap, BTreeSet, HashMap},
        sync::{Mutex, PoisonError},
    },
};

#[cfg(native_stubs)]
pub(crate) fn saved_resource(package: &Package, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    let mut entries = package
        .entries()
        .iter()
        .filter(|entry| entry.tgi == key && entry.has_stream());
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    ensure!(
        entries.next().is_none(),
        "duplicate saved roof resource {key}"
    );
    Ok(Some(package.read(entry)?))
}

#[cfg(native_stubs)]
fn read_style(package: &Package, key: Tgi) -> Result<Option<(u32, u32)>> {
    let resource = match saved_resource(package, key)? {
        Some(resource) => resource,
        None => {
            let vfs = crate::resources::player_vfs()?;
            let Some(entry) = vfs.get(&key) else {
                return Ok(None);
            };
            vfs.read(&entry)?
        }
    };
    let style = objd::parse_roof_style(&resource)?;
    Ok(Some((style.kind, style.flags)))
}

/// The catalog kinds of one lot's roofs, each looked up when first asked.
///
/// A piece whose product cannot be found is built from the `Gable` product.
/// Without that one either it is not built and has kind 0.
#[cfg(native_stubs)]
pub(crate) struct Kinds {
    lot: u64,
    keys: Option<BTreeMap<u16, Tgi>>,
    known: HashMap<u16, u32>,
}

#[cfg(native_stubs)]
impl Kinds {
    pub(crate) fn new(lot: u64) -> Self {
        Self {
            lot,
            keys: None,
            known: HashMap::new(),
        }
    }

    /// Of a lot under edit, whose key table differs from the saved one.
    pub(crate) fn with_keys(lot: u64, keys: BTreeMap<u16, Tgi>) -> Self {
        Self {
            keys: Some(keys),
            ..Self::new(lot)
        }
    }

    /// `package` holds the lot and stays the same between calls.
    pub(crate) fn kind(&mut self, package: &Package, ordinal: u16) -> u32 {
        if let Some(&kind) = self.known.get(&ordinal) {
            return kind;
        }
        let lot = self.lot;
        let keys = self.keys.get_or_insert_with(|| {
            read_keys(package, lot).unwrap_or_else(|error| {
                name_failure(lot, &error);
                BTreeMap::new()
            })
        });
        let own = keys
            .get(&ordinal)
            .with_context(|| format!("roof product {ordinal} has no key"))
            .and_then(|key| product_kind(package, current_style_key(*key)));
        let kind = match own {
            Ok(kind) => kind,
            Err(missing) => match product_kind(package, missing_style_key()) {
                Ok(gable) => {
                    name_failure(lot, &missing);
                    gable
                }
                Err(error) => {
                    name_failure(lot, &missing.context(format!("not built, {error:#}")));
                    0
                }
            },
        };
        self.known.insert(ordinal, kind);
        kind
    }
}

#[cfg(native_stubs)]
fn read_keys(package: &Package, lot: u64) -> Result<BTreeMap<u16, Tgi>> {
    let key = Tgi {
        type_id: types::LOT_KEYS,
        group: 0,
        instance: lot,
    };
    let bytes = saved_resource(package, key)?.context("missing roof keys")?;
    Ok(lot::parse_key_table(&bytes)?.keys)
}

#[cfg(native_stubs)]
fn product_kind(package: &Package, key: Tgi) -> Result<u32> {
    ensure!(
        key.type_id == types::ROOF_STYLE,
        "{key} is not a roof product"
    );
    let style = read_style(package, key).with_context(|| format!("roof product {key}"))?;
    let (kind, _) = style.with_context(|| format!("roof product {key} is not installed"))?;
    Ok(kind)
}

/// Every roof failure named so far. Queries read a lot anew each time, so
/// each reason is named once per lot.
#[cfg(native_stubs)]
pub(crate) static FAILURES: Mutex<BTreeSet<(u64, String)>> = Mutex::new(BTreeSet::new());

#[cfg(native_stubs)]
pub(crate) fn name_failure(lot: u64, error: &anyhow::Error) {
    let reason = format!("{error:#}");
    let mut named = FAILURES.lock().unwrap_or_else(PoisonError::into_inner);
    if named.insert((lot, reason.clone())) {
        eprintln!("LOT_FAIL check=roofs lot={lot:016X}: {reason}");
    }
}

#[cfg(all(test, native_stubs))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the installed game, P01 save, and boot scratch"]
    fn p01_aurora_roof_coverage_resolves_saved_edges_and_floor_gaps() -> Result<()> {
        use crate::save_slot::IndexedSaveSlot;

        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing P01 save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&save))?;
        let package = slot.active_world();
        let lot_id = 0xae66_0050_4969_0af0;
        let lot_key = slot.active_lot_key(lot_id).context("missing P01 lot key")?;
        let bytes = saved_resource(package, lot_key)?.context("missing P01 lot description")?;
        let lot = lot::parse_description(&bytes)?;
        let roof = saved_resource(
            package,
            Tgi {
                type_id: types::LOT_ROOF,
                group: 0,
                instance: lot_id,
            },
        )?
        .context("missing P01 lot roof")?;
        assert_eq!(roof.len(), 604);
        assert_eq!(lot::parse_roof(&roof)?.pieces.len(), 17);
        let mut roofs = outline::Roofs::read(package, lot_id, lot.dimensions)?;
        let mut check = |point, level| roofs.covers(package, point, level, false);
        assert!(check([14.0, 33.0], 1));
        assert!(!check([29.5, 33.0], 1));
        assert!(check([14.0, 11.0], 2));
        assert!(!check([13.75, 11.0], 2));
        assert!(check([18.0, 32.0], 2));
        assert!(!check([18.0, 32.0], 3));
        assert!(check([29.0, 33.0], 3));
        assert!(!check([29.5, 33.0], 3));
        assert!(check([40.0, 33.0], 3));
        assert!(!check([40.0, 33.0], 4));
        Ok(())
    }
}
