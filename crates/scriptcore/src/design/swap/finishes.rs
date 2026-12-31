//! Runtime building finishes and their reversible edits. An absent binding
//! means the mounted lot's original palette should be read.

use crate::model_frame::materials::SurfaceMaterialV1;
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{catalog_wall, objd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use super::geometry::{self, Piece, Source, Target};
use crate::design::{
    materials::{Material, Texture},
    native, read_data, world, EMPTY,
};

mod floor;
mod paint;
pub(crate) use floor::{first_designs, floor_paint};
pub(crate) use paint::Paint;

#[derive(Clone)]
struct Finish {
    product: Tgi,
    material: Option<Arc<Material>>,
}

type Map = BTreeMap<Target, Finish>;

static SURFACES: LazyLock<Mutex<Map>> = LazyLock::new(Default::default);
static REVISION: AtomicU64 = AtomicU64::new(1);

/// The scene reads all finishes again.
pub(crate) fn changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn snapshot(lot: u64, previous: u64) -> (u64, Vec<SurfaceMaterialV1>) {
    let lift = crate::saved_native_reader::tool_edit::preview::lift(lot);
    let map = surfaces();
    let revision = REVISION.load(Ordering::Relaxed);
    if previous == revision {
        return (revision, Vec::new());
    }
    let rows = map
        .iter()
        .filter(|(t, _)| t.lot == lot)
        .map(|(target, finish)| {
            let key = finish.material.as_ref().map_or(EMPTY, |m| m.diffuse.key);
            let mut row = SurfaceMaterialV1 {
                instance: key.instance,
                group: key.group,
                type_id: key.type_id,
                kind: target.kind,
                ..Default::default()
            };
            match target.piece {
                Piece::Stilts { group } => row.edge = group,
                Piece::Tile {
                    layer,
                    tile: [x, z],
                    sector,
                } => {
                    row.layer = layer + lift;
                    row.x = x;
                    row.z = z;
                    row.side = sector as u32;
                }
                Piece::Edge { edge, side } => {
                    row.edge = edge;
                    row.side = side as u32;
                }
                Piece::Flight {
                    owner,
                    flight,
                    rail,
                } => {
                    row.owner = owner;
                    row.edge = flight;
                    row.side = rail;
                }
            }
            row
        })
        .collect();
    (revision, rows)
}

fn surfaces() -> MutexGuard<'static, Map> {
    SURFACES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Follows a lot that got `by` levels below its lowest one or lost them again:
/// the layers of its floors and ceilings are counted from there.
pub(crate) fn lift_tiles(lot: u64, by: i32) {
    let mut map = surfaces();
    let lifted = std::mem::take(&mut *map).into_iter();
    *map = lifted
        .filter_map(|(mut target, finish)| {
            if let (true, Piece::Tile { layer, .. }) = (target.lot == lot, &mut target.piece) {
                // A level that is gone takes its floors along.
                *layer = layer.checked_add_signed(by)?;
            }
            Some((target, finish))
        })
        .collect();
    changed();
}

pub(super) fn reset() {
    let mut map = surfaces();
    map.clear();
    changed();
}

pub(crate) fn has_finish(target: Target) -> bool {
    surfaces().contains_key(&target)
}

pub(crate) fn finish_key(target: Target) -> Option<Tgi> {
    Some(
        surfaces()
            .get(&target)?
            .material
            .as_ref()
            .map_or(EMPTY, |m| m.key),
    )
}

pub(crate) fn pick(kind: u32, point: [f32; 3]) -> Option<(Tgi, Tgi, Option<Vec<u16>>)> {
    let source = geometry::locate(kind, point, false, false)?;
    if let Some(finish) = surfaces().get(&source.target).cloned() {
        let Some(material) = finish.material else {
            return (finish.product != EMPTY).then_some((finish.product, EMPTY, None));
        };
        let xml = (!material.xml.is_empty()).then(|| material.xml.to_vec());
        return Some((finish.product, material.key, xml));
    }
    let xml = source
        .xml()
        .or_else(|| crate::design::material_xml(source.preset));
    Some((source.product, source.preset, xml))
}

pub(in crate::design) fn applied(key: Tgi) -> Option<Arc<Material>> {
    surfaces()
        .values()
        .filter_map(|v| v.material.as_ref())
        .find(|v| v.key == key)
        .cloned()
}

pub(in crate::design) fn texture(key: Tgi) -> Option<Arc<Texture>> {
    surfaces()
        .values()
        .filter_map(|v| v.material.as_ref())
        .find(|v| v.diffuse.key == key)
        .map(|v| v.diffuse.clone())
}

pub(crate) fn has_floor_changes(lot: u64) -> bool {
    surfaces().keys().any(|t| t.lot == lot && t.kind == 2)
}

pub(crate) fn floor_product(lot: u64, layer: u32, tile: [i32; 2], sector: usize) -> Option<Tgi> {
    let target = Target {
        lot,
        kind: 2,
        piece: Piece::Tile {
            layer,
            tile,
            sector,
        },
    };
    Some(surfaces().get(&target)?.product)
}

/// The product of a floor laid in this session and the first pattern of its
/// design.
pub(crate) fn floor_finish(
    lot: u64,
    layer: u32,
    tile: [i32; 2],
    sector: usize,
) -> Option<(Tgi, Option<Tgi>)> {
    let piece = Piece::Tile {
        layer,
        tile,
        sector,
    };
    let finish = surfaces()
        .get(&Target {
            lot,
            kind: 2,
            piece,
        })?
        .clone();
    let pattern = finish.material.and_then(|material| {
        let data = objd::encode_design_resource(&material.xml, 0).ok()?;
        // The first template is the material itself.
        objd::design_inputs(&data).ok()?.templates.get(1).copied()
    });
    Some((finish.product, pattern))
}

/// Lays a product with the text of its design, or takes the floor back.
#[cfg(test)]
pub(crate) fn lay_floor(
    lot: u64,
    layer: u32,
    tile: [i32; 2],
    sector: usize,
    floor: Option<(Tgi, Option<String>)>,
) {
    let piece = Piece::Tile {
        layer,
        tile,
        sector,
    };
    let target = Target {
        lot,
        kind: 2,
        piece,
    };
    let mut map = surfaces();
    let Some((product, xml)) = floor else {
        map.remove(&target);
        return;
    };
    let material = xml.map(|xml| tests::material(1, xml.encode_utf16().collect()));
    map.insert(target, Finish { product, material });
}

pub(crate) fn wall_product(lot: u64, edge: u32, side: usize) -> Option<Tgi> {
    let target = Target {
        lot,
        kind: 3,
        piece: Piece::Edge { edge, side },
    };
    Some(surfaces().get(&target)?.product)
}

struct Edit {
    before: Option<Finish>,
    after: Finish,
}

pub(crate) struct FinishChange {
    lot: u64,
    kind: u32,
    edits: BTreeMap<Target, Edit>,
}

impl FinishChange {
    pub(super) fn same_operation(&self, other: &Self) -> bool {
        (self.lot, self.kind) == (other.lot, other.kind)
    }

    /// When a drag crosses the same surface more than once the undo state
    /// is still the first value, and the redo state is the last value.
    pub(crate) fn extend(&mut self, other: Self) {
        for (target, edit) in other.edits {
            match self.edits.entry(target) {
                std::collections::btree_map::Entry::Occupied(mut old) => {
                    old.get_mut().after = edit.after
                }
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert(edit);
                }
            }
        }
    }

    /// Called while the tool history already holds the saved reader.
    pub(crate) fn apply(&self, reader: &mut native::Reader, redo: bool) -> bool {
        if !world::invalidate_finish(reader, self.lot) {
            return false;
        }
        let mut surfaces = surfaces();
        for (key, edit) in &self.edits {
            let value = if redo {
                Some(&edit.after)
            } else {
                edit.before.as_ref()
            };
            if let Some(value) = value {
                surfaces.insert(*key, value.clone());
            } else {
                surfaces.remove(key);
            }
        }
        changed();
        crate::save_resource_scope::mark_lot(self.lot);
        true
    }

    pub(crate) fn replace_object(&mut self, old: u64, new: u64) {
        // A blueprint is a mixed operation and can also own flights.
        if old == new || !matches!(self.kind, 0 | 5 | 6) {
            return;
        }
        let mut surfaces = surfaces();
        for (mut target, edit) in std::mem::take(&mut self.edits) {
            if let Piece::Flight {
                owner,
                flight,
                rail,
            } = target.piece
            {
                if owner == old {
                    let previous = target;
                    target.piece = Piece::Flight {
                        owner: new,
                        flight,
                        rail,
                    };
                    if let Some(value) = surfaces.remove(&previous) {
                        surfaces.insert(target, value);
                        changed();
                    }
                }
            }
            self.edits.insert(target, edit);
        }
    }
}

pub(super) fn commit(
    source: Source,
    product: Option<Tgi>,
    material: Option<Arc<Material>>,
) -> Option<FinishChange> {
    let mut edits = BTreeMap::new();
    {
        let mut map = surfaces();
        for target in source.targets {
            let before = map.get(&target);
            let product = product
                .or_else(|| before.map(|v| v.product))
                .unwrap_or(source.product);
            if (before.is_none()
                && material.is_none()
                && source.product == EMPTY
                && source.preset == EMPTY)
                || before.is_some_and(|v| {
                    v.product == product
                        && v.material.as_ref().map(|m| m.key) == material.as_ref().map(|m| m.key)
                })
            {
                continue;
            }
            let after = Finish {
                product,
                material: material.clone(),
            };
            let before = map.insert(target, after.clone());
            edits.insert(target, Edit { before, after });
        }
        if !edits.is_empty() {
            changed();
        }
    }
    if edits.is_empty() {
        return None;
    }
    let Target { lot, kind, .. } = source.target;
    native::lot_state::mark_worth_dirty(lot);
    crate::save_resource_scope::mark_lot(lot);
    Some(FinishChange { lot, kind, edits })
}

type PaintPreset = ([Tgi; 3], Option<Vec<u16>>);

/// A style ID is not a position in the catalog list. Preserve the XML
/// until compilation so pattern references retain their input overrides.
pub(crate) fn preset(kind: u32, product: Tgi, preset_id: u32) -> Option<PaintPreset> {
    if product.type_id != crate::design::product_type(kind)? {
        return None;
    }
    let data = read_data(product)?;
    let entries = if product.type_id == catalog_wall::FINISH_TYPE {
        objd::finish_presets_xml(&data).ok()?
    } else {
        objd::build::presets_xml(product.type_id, &data).ok()?
    };
    let user = crate::resources::user_presets::for_product(product);
    let xml = user
        .iter()
        .find(|p| p.id == preset_id)
        .map(|p| p.xml.clone())
        .or_else(|| {
            entries
                .iter()
                .find(|(id, _)| *id == preset_id)
                .and_then(|(_, xml)| xml.clone())
        })
        .or_else(|| {
            if preset_id == u32::MAX {
                entries.into_iter().find_map(|(_, xml)| xml)
            } else {
                None
            }
        })?;
    Some(([product, EMPTY, EMPTY], Some(xml)))
}

pub(in crate::design) fn saved() -> Vec<(Target, Tgi, Option<Arc<Material>>)> {
    surfaces()
        .iter()
        .map(|(&target, finish)| (target, finish.product, finish.material.clone()))
        .collect()
}

fn paint_material(kind: u32, keys: [Tgi; 3], xml: Option<Vec<u16>>) -> Option<Finish> {
    let [product, diffuse, specular] = keys;
    if matches!(kind, 2 | 3 | 8) && keys == [EMPTY; 3] && xml.is_none() {
        return Some(Finish {
            product,
            material: None,
        });
    }
    if product.type_id != crate::design::product_type(kind)? {
        return None;
    }
    let data = read_data(product)?;
    if product.type_id == catalog_wall::FINISH_TYPE {
        let finish = catalog_wall::parse_finish(&data).ok()?;
        if (kind == 3 && finish.kind != 2) || (matches!(kind, 2 | 8) && finish.kind != 1) {
            return None;
        }
    } else {
        let style = objd::build::product(product.type_id, &data).ok()?;
        if xml.as_ref().map_or(true, Vec::is_empty)
            && diffuse == EMPTY
            && specular == EMPTY
            && style.preset_ids.is_empty()
        {
            // A fixed-material style uses the textures on its own model.
            return Some(Finish {
                product,
                material: None,
            });
        }
    }
    let xml = xml
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if diffuse != EMPTY {
                return None;
            }
            preset(kind, product, u32::MAX)?.1
        })
        .unwrap_or_default();
    Some(Finish {
        product,
        material: Some(Arc::new(Material::paint(xml, [diffuse, specular])?)),
    })
}

pub(crate) fn paint(
    kind: u32,
    point: [f32; 3],
    keys: [Tgi; 3],
    xml: Option<Vec<u16>>,
    flood: bool,
) -> Result<()> {
    let source = geometry::locate(kind, point, flood, true).context("no such surface there")?;
    let finish = paint_material(kind, keys, xml).context("the material cannot be made")?;
    let package = crate::save_resource_scope::active_package()?.context("no saved world")?;
    let targets = source.targets.iter();
    let paint = Paint {
        lot: source.target.lot,
        finishes: targets.map(|&target| (target, finish.clone())).collect(),
    };
    let paid = crate::user_tools::funds::charge(point, |cost| paint.price(&package, cost))
        .context("the family cannot pay for the finish")?;
    let change = commit(source, Some(keys[0]), finish.material)
        .context("the surface has this material already")?;
    ensure!(
        crate::user_tools::submit_finish(change, paid),
        "no saved world takes the change"
    );
    Ok(())
}

type BlueprintFace = (u32, [f32; 3], [Tgi; 3], Option<Vec<u16>>);

/// Prepare the faces of a blueprint on the walls of `package`, which can wait
/// to be mounted. A duplicate face keeps the last paint but its original value
/// appears only once in the blueprint's undo command.
pub(crate) fn blueprint_paint(
    package: &Package,
    lot: u64,
    faces: Vec<BlueprintFace>,
) -> Option<Paint> {
    let mut materials = BTreeMap::new();
    let mut painted = Map::new();
    for (kind, point, keys, xml) in faces {
        let source = geometry::locate_in(package, lot, kind, point, false, true)?;
        if matches!(kind, 4 | 5 | 6 | 9) && source.product != keys[0] {
            // The structure must already own the requested catalog model.
            return None;
        }
        let material = match materials.entry((kind, keys, xml)) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let material = paint_material(kind, keys, entry.key().2.clone())?;
                entry.insert(material)
            }
        };
        if kind == 2 {
            // The blueprint supplies each triangular sector explicitly.
            painted.insert(source.target, material.clone());
        } else {
            for target in source.targets {
                painted.insert(target, material.clone());
            }
        }
    }
    Some(Paint {
        lot,
        finishes: painted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_assets::compositor::Raster;

    fn finish(instance: u64) -> Finish {
        Finish {
            product: EMPTY,
            material: Some(material(instance, vec![instance as u16])),
        }
    }

    pub(super) fn material(instance: u64, xml: Vec<u16>) -> Arc<Material> {
        let key = Tgi {
            instance,
            type_id: oh_formats::types::IMAG_PNG,
            group: 0,
        };
        let texture = Arc::new(Texture {
            key,
            raster: Raster {
                size: [1, 1],
                data: vec![0; 4],
            },
        });
        let programs = crate::design::programs::Programs::default();
        let material = Material::new(
            xml,
            &programs,
            &BTreeMap::from([(crate::design::DIFFUSE, texture)]),
        )
        .unwrap();
        Arc::new(material)
    }

    #[test]
    fn a_drag_preserves_the_before_image_and_the_last_after_image() {
        let target = Target {
            lot: 14,
            kind: 3,
            piece: Piece::Edge { edge: 90, side: 1 },
        };
        let change = |a, b| FinishChange {
            lot: 14,
            kind: 3,
            edits: BTreeMap::from([(
                target,
                Edit {
                    before: Some(finish(a)),
                    after: finish(b),
                },
            )]),
        };
        let mut drag = change(1, 2);
        drag.extend(change(2, 3));
        let edit = &drag.edits[&target];
        assert_eq!(
            edit.before
                .as_ref()
                .unwrap()
                .material
                .as_ref()
                .unwrap()
                .diffuse
                .key
                .instance,
            1
        );
        assert_eq!(
            edit.after.material.as_ref().unwrap().diffuse.key.instance,
            3
        );
    }
}
