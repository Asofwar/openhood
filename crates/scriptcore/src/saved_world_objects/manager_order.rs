use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::managers::{self, Manager};

#[cfg(any(native_stubs, test))]
mod edits;
#[cfg(native_stubs)]
pub(crate) use edits::edit_lot_manager;

pub(super) const ROOT_LIST: Tgi = Tgi {
    type_id: 0x9062_0000,
    group: 1,
    instance: 1,
};
pub(super) const GLOBAL_LAYER: Tgi = Tgi {
    type_id: 0x0498_da7e,
    ..ROOT_LIST
};
pub(super) const LAYER: u32 = 0x03d8_6ea4;

pub(super) struct Order {
    pub(super) placements: Vec<u64>,
    pub(super) lot_added: Vec<u64>,
}

/// Lot construction publishes OnLotAdded. Placement loading is a separate pass.
pub(super) fn read(package: &Package) -> Result<Order> {
    traverse(package, true, |_, _| {})
}

/// Layers reached from the root managers. The independent global layer
/// and ordinary lots have no world footprints in the water pass.
#[cfg(any(native_stubs, test))]
pub(crate) fn world_layers(package: &Package) -> Result<HashSet<u64>> {
    let order = traverse(package, false, |_, _| {})?;
    let mut layers: HashSet<_> = order.placements.into_iter().collect();
    for lot in order.lot_added {
        layers.remove(&lot);
    }
    Ok(layers)
}

fn traverse(
    package: &Package,
    include_global: bool,
    mut visit_list: impl FnMut(Tgi, &[Manager]),
) -> Result<Order> {
    let mut index = HashMap::new();
    for entry in package.entries().iter().filter(|e| {
        e.tgi == ROOT_LIST || e.tgi == GLOBAL_LAYER || (e.tgi.type_id == LAYER && e.tgi.group == 0)
    }) {
        ensure!(
            index.insert(entry.tgi, entry).is_none(),
            "duplicate native manager resource"
        );
    }
    let roots = managers::roots(
        &package.read(
            index
                .get(&ROOT_LIST)
                .context("missing world manager list")?,
        )?,
    )?;
    let mut lot_added = Vec::new();
    let mut register_lots = |entries: &[Manager]| {
        lot_added.extend(entries.iter().filter_map(|entry| match entry {
            Manager::Lot(id) => Some(*id),
            Manager::Layer(_) => None,
        }));
    };
    register_lots(&roots);
    visit_list(ROOT_LIST, &roots);
    let mut open_layer = |id| -> Result<Vec<Manager>> {
        let key = Tgi {
            type_id: LAYER,
            group: 0,
            instance: id,
        };
        let entry = index
            .get(&key)
            .with_context(|| format!("missing layer descriptor {key}"))?;
        let children = managers::children(&package.read(entry)?)?;
        register_lots(&children);
        visit_list(key, &children);
        Ok(children)
    };
    // The world reads every root layer descriptor before loading any root's objects.
    let mut root_children = HashMap::new();
    for manager in &roots {
        if let Manager::Layer(id) = manager {
            ensure!(
                root_children.insert(*id, open_layer(*id)?).is_none(),
                "repeated root layer"
            );
        }
    }
    enum Visit {
        Load(Manager),
        Finish(u64),
    }
    let mut pending = Vec::new();
    if let Some(entry) = index.get(&GLOBAL_LAYER).filter(|_| include_global) {
        let bytes = package.read(entry)?;
        let id = u64::from_le_bytes(
            bytes
                .as_ref()
                .try_into()
                .context("invalid global layer ID")?,
        );
        if id != 0 {
            pending.push(Visit::Load(Manager::Layer(id)));
        }
    }
    pending.extend(roots.into_iter().rev().map(Visit::Load));
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    while let Some(visit) = pending.pop() {
        match visit {
            Visit::Finish(id) => order.push(id),
            Visit::Load(manager) => {
                let (Manager::Lot(id) | Manager::Layer(id)) = manager;
                ensure!(
                    seen.insert(id),
                    "cyclic or repeated native manager {id:016X}"
                );
                if let Manager::Layer(_) = manager {
                    let children = match root_children.remove(&id) {
                        Some(children) => children,
                        None => open_layer(id)?,
                    };
                    pending.push(Visit::Finish(id));
                    pending.extend(children.into_iter().rev().map(Visit::Load));
                } else {
                    order.push(id);
                }
            }
        }
    }
    Ok(Order {
        placements: order,
        lot_added,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    fn list(rows: &[(u64, u32)], layer: bool) -> Vec<u8> {
        let mut bytes = if layer {
            [4, 0, 1, 0, 0, 0, 65, 0].to_vec()
        } else {
            2u32.to_le_bytes().to_vec()
        };
        bytes.extend((rows.len() as u32).to_le_bytes());
        for (id, kind) in rows {
            bytes.extend(id.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
        }
        bytes
    }

    pub(super) fn hierarchy(grandchild: u64) -> Result<Package> {
        let mut writer = PackageWriter::new();
        writer.add(ROOT_LIST, &list(&[(30, 2), (10, 1)], false), false)?;
        writer.add(GLOBAL_LAYER, &50u64.to_le_bytes(), false)?;
        for (id, rows) in [
            (50, vec![]),
            (80, vec![(grandchild, 1)]),
            (30, vec![(90, 1), (80, 2)]),
        ] {
            writer.add(
                Tgi {
                    type_id: LAYER,
                    group: 0,
                    instance: id,
                },
                &list(&rows, true),
                false,
            )?;
        }
        Ok(Package::from_bytes(writer.finish()?)?)
    }

    #[test]
    fn water_obstacles_only_come_from_root_layers_and_their_nested_layers() -> Result<()> {
        assert_eq!(world_layers(&hierarchy(7)?)?, HashSet::from([30, 80]));
        assert!(world_layers(&hierarchy(30)?).is_err());
        Ok(())
    }

    #[test]
    fn visits_nested_children_before_owners_then_global() -> Result<()> {
        let order = read(&hierarchy(7)?)?;
        assert_eq!(order.placements, [90, 7, 80, 30, 10, 50]);
        assert_eq!(order.lot_added, [10, 90, 7]);
        assert!(read(&hierarchy(30)?).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the P01 Aurora Skies save"]
    fn follows_every_saved_aurora_manager() -> Result<()> {
        let path =
            std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing Aurora Skies NHD")?;
        let package = Package::open(path)?;
        let order = read(&package)?;
        let placements: HashSet<_> = package
            .entries()
            .iter()
            .filter(|e| e.tgi.type_id == super::super::OBJN && e.tgi.group == 0)
            .map(|e| e.tgi.instance)
            .collect();
        assert_eq!(order.placements.len(), 96);
        assert_eq!(
            order.placements.iter().copied().collect::<HashSet<_>>(),
            placements
        );
        assert_eq!(
            &order.placements[..2],
            &[0xae66_004f_aaff_14d0, 0xae66_0050_4969_05d0]
        );
        assert_eq!(order.placements.last(), Some(&0xeb58_004f_9f9f_e770));
        assert_eq!(order.lot_added.len(), 84);
        assert_eq!(order.lot_added.first(), Some(&0xae66_0050_4969_05d0));
        assert_eq!(order.lot_added.last(), Some(&0xae66_0050_4969_08c0));
        Ok(())
    }
}
