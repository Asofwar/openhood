//! Paint that is ready and changes nothing until it is installed, so that its
//! price is known before. See `docs/scriptcore/UserToolCommands.md`.
use super::{
    changed, geometry::SavedFinishes, preset, surfaces, Edit, Finish, FinishChange, Map, Piece,
};
use crate::{
    design::{native, EMPTY},
    saved_native_reader::tool_edit::{RETURNED, SECTOR},
};
use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::catalog_wall;
use std::collections::BTreeMap;

pub(crate) struct Paint {
    pub(super) lot: u64,
    pub(super) finishes: Map,
}

/// The text of a design. A surface without one shows the first design of its
/// product.
fn text(product: Tgi, xml: Option<Vec<u16>>) -> Option<Vec<u16>> {
    let xml = xml.filter(|xml| !xml.is_empty());
    xml.or_else(|| preset(3, product, u32::MAX)?.1)
}

fn design(finish: &Finish) -> Tgi {
    finish.material.as_ref().map_or(EMPTY, |m| m.key)
}

/// One wall side. The old covering is lost under a new one. It returns a part
/// only when the side gets back the covering that its wall has from the start.
fn side(bare: Tgi, old: Tgi, new: Tgi, cost: impl Fn(Tgi) -> f32) -> f32 {
    let price = |key| if key == EMPTY { 0. } else { cost(key) };
    let returned = if new == bare { price(old) } else { 0. };
    price(new) - returned * RETURNED
}

/// One floor sector. The old covering is lost, unless it is only taken away.
fn sector(old: Option<Tgi>, new: Option<Tgi>, cost: impl Fn(Tgi) -> f32) -> f32 {
    SECTOR * new.map_or_else(|| -old.map_or(0., &cost) * RETURNED, &cost)
}

impl Paint {
    /// What the paint costs over the surfaces as they are now. `built` has
    /// the walls to paint, which can wait for the same command.
    pub(crate) fn price(&self, built: &Package, cost: &dyn Fn(Tgi) -> f32) -> Result<f32> {
        let package = crate::save_resource_scope::active_package()?.context("missing save")?;
        let mut saved = SavedFinishes::read(&package, self.lot).context("missing finishes")?;
        let walls = SavedFinishes::read(built, self.lot).context("missing walls")?;
        let current = surfaces();
        // A flood has few designs and products over many surfaces.
        let mut same = BTreeMap::new();
        let mut bares = BTreeMap::new();
        let mut sum = 0.;
        for (target, finish) in &self.finishes {
            let painted = current.get(target);
            let (old, before) = match painted {
                Some(finish) => (finish.product, design(finish)),
                None => saved.get(target.piece).unwrap_or((EMPTY, EMPTY)),
            };
            let wall_side = matches!(target.piece, Piece::Edge { .. }) && target.kind == 3;
            let mut bare = EMPTY;
            if let (Piece::Edge { edge, .. }, true) = (target.piece, wall_side) {
                let wall = walls.wall(edge);
                let read = || wall.map_or_else(Bare::default, Bare::read);
                let wall = bares.entry(wall).or_insert_with(read);
                if wall.attic {
                    continue;
                }
                bare = wall.covering.unwrap_or(EMPTY);
            }
            // A side that names no covering shows the one of its wall.
            let [old, new] = [old, finish.product].map(|key| if key == EMPTY { bare } else { key });
            if old == new {
                let equal = *same
                    .entry((new, before, design(finish)))
                    .or_insert_with(|| {
                        let xml =
                            |finish: &Finish| finish.material.as_ref().map(|m| m.xml.to_vec());
                        let before = painted.map_or_else(|| saved.xml(before), xml);
                        text(new, before) == text(new, xml(finish))
                    });
                if equal {
                    continue;
                }
            }
            sum += match target.piece {
                _ if wall_side => side(bare, old, new, cost),
                Piece::Tile { .. } if target.kind == 2 => {
                    let [old, new] = [old, new].map(|key| (key != EMPTY).then_some(key));
                    sector(old, new, cost)
                }
                _ => 0.,
            };
        }
        Ok(sum)
    }

    pub(crate) fn install(self) -> Option<FinishChange> {
        let Self { lot, finishes } = self;
        if finishes.is_empty() {
            return None;
        }
        let mut map = surfaces();
        let edits = finishes
            .into_iter()
            .map(|(target, after)| {
                let before = map.insert(target, after.clone());
                (target, Edit { before, after })
            })
            .collect();
        changed();
        drop(map);
        native::lot_state::mark_worth_dirty(lot);
        crate::save_resource_scope::mark_lot(lot);
        Some(FinishChange {
            lot,
            kind: 0,
            edits,
        })
    }
}

/// What a wall product says about its sides.
#[derive(Default)]
struct Bare {
    /// The walls under a roof are covered for nothing.
    attic: bool,
    /// The covering of a side that nobody painted.
    covering: Option<Tgi>,
}

impl Bare {
    fn read(wall: Tgi) -> Self {
        const ATTIC: u32 = 2;
        if wall.type_id != catalog_wall::TYPE {
            return Self::default();
        }
        let Ok(data) = crate::resources::read_installed_resource(wall) else {
            return Self::default();
        };
        Self {
            attic: catalog_wall::parse(&data).is_ok_and(|wall| wall.kind == ATTIC),
            covering: catalog_wall::default_finish(&data).ok().flatten(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: Tgi = Tgi {
        type_id: catalog_wall::FINISH_TYPE,
        group: 0,
        instance: 10,
    };
    const NEW: Tgi = Tgi { instance: 4, ..OLD };

    fn cost(key: Tgi) -> f32 {
        key.instance as f32
    }

    #[test]
    fn a_wall_side_returns_its_covering_only_for_the_one_of_the_wall() {
        const BARE: Tgi = Tgi { instance: 1, ..OLD };
        assert_eq!(side(BARE, BARE, NEW, cost), 4.);
        assert_eq!(side(BARE, OLD, NEW, cost), 4.);
        assert_eq!(side(BARE, OLD, BARE, cost), -7.);
        // A wall without a covering of its own.
        assert_eq!(side(EMPTY, OLD, NEW, cost), 4.);
        assert_eq!(side(EMPTY, OLD, EMPTY, cost), -8.);
    }

    #[test]
    fn a_floor_returns_nothing_for_a_covering_under_a_new_one() {
        assert_eq!(sector(None, Some(NEW), cost), 1.);
        assert_eq!(sector(Some(OLD), Some(NEW), cost), 1.);
        assert_eq!(sector(Some(OLD), None, cost), -2.);
    }
}
