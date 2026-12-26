//! Resolve a floor sector's saved finish and the surface used for footsteps.

use std::{borrow::Cow, collections::BTreeMap};

use anyhow::{bail, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    catalog_wall::{self, Finish},
    lot, objd, types,
};
use quick_xml::{events::Event, Reader};

use super::{super::sound_objects::pattern as pattern_name, resource, Lot};

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};
const HOLE: Tgi = Tgi {
    type_id: 0xdead,
    group: 0,
    instance: 0xdead,
};

pub(super) fn catalog_resource(key: Tgi) -> Result<Option<Cow<'static, [u8]>>> {
    let vfs = crate::resources::player_vfs()?;
    vfs.find(&key).map(|entry| vfs.read(&entry)).transpose()
}

pub(super) fn catalog(lot: &Lot<'_>, product: Tgi) -> Result<Option<Finish>> {
    if product.type_id != catalog_wall::FINISH_TYPE {
        return Ok(None);
    }
    let bytes = match resource(lot.package, product)? {
        Some(data) => Some(data),
        None => catalog_resource(product)?,
    };
    Ok(bytes
        .as_deref()
        .map(catalog_wall::parse_finish)
        .transpose()?)
}

#[derive(Default)]
pub(super) struct Palette {
    finishes: BTreeMap<u16, lot::FinishPaletteEntry<4>>,
    keys: BTreeMap<u16, Tgi>,
    cache: BTreeMap<u16, Option<u32>>,
    /// Material names for steps; `None` for a finish without a product.
    names: BTreeMap<u16, Option<String>>,
}

impl Palette {
    /// The keys of a finish, or `None` for a tile without a floor.
    fn indices(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<[u16; 4]>> {
        if id == 0 {
            return Ok(None);
        }
        if self.finishes.is_empty() {
            let palette = resource(
                lot.package,
                Tgi {
                    type_id: 0x0553_ead4,
                    group: 0x0093_d9d1,
                    instance: lot.id,
                },
            )?
            .context("missing floor palette")?;
            self.finishes = lot::parse_floor_finish_palette(&palette)?;
            let bytes = resource(
                lot.package,
                Tgi {
                    type_id: types::LOT_KEYS,
                    group: 0,
                    instance: lot.id,
                },
            )?
            .context("missing construction keys")?;
            self.keys = lot::parse_key_table(&bytes)?.keys;
        }
        match self.finishes.get(&id) {
            Some(finish) => Ok(Some(finish.key_ordinals)),
            // An earlier OpenHood left this number beside the building of a
            // library lot, where the lot has no floor.
            None if id == u16::MAX => Ok(None),
            None => bail!("unknown floor finish"),
        }
    }

    /// The surface query only reads the first key. A hole is a nonzero
    /// product without a catalog entry, distinct from an unpainted tile.
    pub(super) fn floor_product(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<Tgi>> {
        let Some([index, ..]) = self.indices(lot, id)? else {
            return Ok(None);
        };
        let product = *self.keys.get(&index).context("unknown floor product")?;
        Ok((product != EMPTY).then_some(product))
    }

    /// Resolve a product, preset and preset ordinal without loading the catalog.
    pub(super) fn finish(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<(Tgi, Tgi, u16)>> {
        let Some(indices) = self.indices(lot, id)? else {
            return Ok(None);
        };
        let [product, a, b, preset] =
            indices.map(|n| self.keys.get(&n).copied().context("unknown finish key"));
        let (product, a, b, preset) = (product?, a?, b?, preset?);
        Ok(
            (!matches!(product, EMPTY | HOLE) || [a, b, preset] != [EMPTY; 3])
                .then_some((product, preset, indices[3])),
        )
    }

    /// None means the sector is unfinished. Resolve only referenced products.
    pub(super) fn carpet(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<bool>> {
        Ok(self.surface(lot, id)?.map(|material| material == 6))
    }

    /// Cache the finish, not the tile. A live puddle can cover it at any time.
    pub(super) fn mounted_surface(
        &mut self,
        package: &oh_dbpf::Package,
        lot: u64,
        id: u16,
    ) -> Result<u32> {
        if let Some(&value) = self.cache.get(&id) {
            return Ok(value.unwrap_or(0));
        }
        Ok(self.surface(&Lot::read(package, lot)?, id)?.unwrap_or(0))
    }

    /// The pattern of the preset names the material before its product does.
    pub(super) fn step_material(
        &mut self,
        package: &oh_dbpf::Package,
        lot: u64,
        id: u16,
    ) -> Result<Option<String>> {
        if let Some(name) = self.names.get(&id) {
            return Ok(name.clone());
        }
        let lot = Lot::read(package, lot)?;
        let Some(product) = self.floor_product(&lot, id)? else {
            self.names.insert(id, None);
            return Ok(None);
        };
        let pattern = match self.finish(&lot, id)? {
            Some((_, preset, ordinal)) if preset != EMPTY => self.preset_pattern(&lot, ordinal)?,
            _ => None,
        };
        let name = Some(match pattern.and_then(pattern_name) {
            Some(name) => name,
            None => catalog(&lot, product)?
                .map(|p| p.material)
                .unwrap_or_default(),
        });
        self.names.insert(id, name.clone());
        Ok(name)
    }

    fn surface(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<u32>> {
        if let Some(&value) = self.cache.get(&id) {
            return Ok(value);
        }
        let value = if let Some((product, preset, ordinal)) = self.finish(lot, id)? {
            let catalog = catalog(lot, product)?;
            let explicit = catalog.as_ref().and_then(product_surface);
            let material = match explicit {
                Some(value) => value,
                None => {
                    let custom = if preset == EMPTY {
                        None
                    } else {
                        self.preset_surface(lot, ordinal)?
                    };
                    custom.unwrap_or_else(|| catalog.map_or(0, |c| named_surface(&c.material)))
                }
            };
            Some(material)
        } else {
            None
        };
        self.cache.insert(id, value);
        Ok(value)
    }

    fn preset_surface(&self, lot: &Lot<'_>, id: u16) -> Result<Option<u32>> {
        let Some(pattern) = self.preset_pattern(lot, id)? else {
            return Ok(None);
        };
        let Some(xml) = catalog_resource(pattern)? else {
            return Ok(None);
        };
        pattern_surface(&xml)
    }

    fn preset_pattern(&self, lot: &Lot<'_>, id: u16) -> Result<Option<Tgi>> {
        let Some(bytes) = resource(
            lot.package,
            Tgi {
                type_id: types::WALL_FLOOR_COMPOSITOR,
                group: 0,
                instance: lot.id,
            },
        )?
        else {
            return Ok(None);
        };
        let Some(preset) = lot::parse_compositor_presets(&bytes)?
            .into_iter()
            .find(|entry| entry.external_ordinal == id)
        else {
            return Ok(None);
        };
        if preset.material.is_empty() {
            return Ok(None);
        }
        let keys = preset
            .references
            .iter()
            .map(|i| self.keys.get(i).copied().context("missing preset key"))
            .collect::<Result<Vec<_>>>()?;
        let material = objd::parse_inline_material(preset.material, &keys)?;
        // Template zero is the material, followed by its pattern channels.
        Ok(material.templates.get(1).copied())
    }
}

fn product_surface(product: &Finish) -> Option<u32> {
    if product.kind != 1 {
        return None;
    }
    if product.surface != 0 {
        return Some(product.surface);
    }
    let category = product.category;
    let highest = category.checked_ilog2()?;
    match highest {
        2 => Some(6),
        3 => Some(17),
        4 => Some(28),
        5 => Some(29),
        6 => Some(20),
        7 | 9 => Some(34),
        8 => Some(24),
        _ => None,
    }
}

// These identifiers are a subset of the terrain names. A nonempty but
// unrecognised pattern falls through to paint, not to the product name.
fn named_surface(name: &str) -> u32 {
    match name.to_ascii_lowercase().as_str() {
        "cment" => 2,
        "concrete" => 4,
        "livconcrete" => 5,
        "cpet" => 6,
        "dirt" => 7,
        "glass" => 11,
        "grass" => 12,
        "gravel" => 14,
        "lino" => 17,
        "sand" => 22,
        "wood" => 24,
        "livwood" => 25,
        "wdeck" => 26,
        "marble" => 27,
        "metal" => 29,
        "plas" => 30,
        _ => 0,
    }
}

fn pattern_surface(bytes: &[u8]) -> Result<Option<u32>> {
    let mut reader = Reader::from_reader(bytes);
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"complate" => {
                let attr = e.try_get_attribute("surfaceMaterial")?;
                let Some(attr) = attr.filter(|a| !a.value.is_empty()) else {
                    return Ok(None);
                };
                let name = attr.decoded_and_normalized_value(
                    quick_xml::XmlVersion::Implicit1_0,
                    reader.decoder(),
                )?;
                return Ok(Some(named_surface(&name)));
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filler_of_a_placed_lot_is_no_floor() {
        let package = crate::route_search::world_lot::tests::lot_package(0., [0, 0]);
        let entry = lot::FinishPaletteEntry {
            key_ordinals: [1; 4],
            use_count: 1,
        };
        let mut palette = Palette {
            finishes: BTreeMap::from([(3, entry)]),
            keys: BTreeMap::from([(1, HOLE)]),
            ..Default::default()
        };
        let lot = Lot::read(&package, 0x77).unwrap();
        assert_eq!(palette.floor_product(&lot, 3).unwrap(), Some(HOLE));
        for bare in [0, u16::MAX] {
            assert_eq!(palette.floor_product(&lot, bare).unwrap(), None);
            assert_eq!(palette.mounted_surface(&package, 0x77, bare).unwrap(), 0);
        }
        assert!(palette.floor_product(&lot, 4).is_err());
    }

    #[test]
    fn surface_precedes_the_highest_category_then_the_pattern() {
        let mut product = Finish {
            kind: 1,
            surface: 6,
            category: 12,
            material: String::new(),
        };
        assert_eq!(product_surface(&product), Some(6));
        product.surface = 0;
        assert_eq!(product_surface(&product), Some(17));
        product.category = 4;
        assert_eq!(product_surface(&product), Some(6));
        product.category = 2;
        assert_eq!(product_surface(&product), None);
        assert_eq!(
            pattern_surface(br#"<complate surfaceMaterial="cpet"/>"#).unwrap(),
            Some(6)
        );
        assert_eq!(pattern_surface(b"<complate/>").unwrap(), None);
        assert_eq!(named_surface("LivWOOD"), 25);
        assert_eq!(named_surface("unknown"), 0);
    }
}
