//! Resolve a floor sector's saved finish and the surface used for footsteps.

use std::{borrow::Cow, collections::BTreeMap};

use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    catalog_wall::{self, Finish},
    lot, objd, types,
};
use quick_xml::{events::Event, Reader};

use super::{resource, Lot};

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
    vfs.get(&key).map(|entry| vfs.read(&entry)).transpose()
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
    cache: BTreeMap<u16, Option<bool>>,
}

impl Palette {
    fn indices(&mut self, lot: &Lot<'_>, id: u16) -> Result<[u16; 4]> {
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
        Ok(self
            .finishes
            .get(&id)
            .context("unknown floor finish")?
            .key_ordinals)
    }

    /// The surface query only reads the first key. A hole is a nonzero
    /// product without a catalog entry, distinct from an unpainted tile.
    pub(super) fn floor_product(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<Tgi>> {
        if id == 0 {
            return Ok(None);
        }
        let index = self.indices(lot, id)?[0];
        let product = *self.keys.get(&index).context("unknown floor product")?;
        Ok((product != EMPTY).then_some(product))
    }

    /// Resolve a product, preset and preset ordinal without loading the catalog.
    pub(super) fn finish(&mut self, lot: &Lot<'_>, id: u16) -> Result<Option<(Tgi, Tgi, u16)>> {
        if id == 0 {
            return Ok(None);
        }
        let indices = self.indices(lot, id)?;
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
        if let Some(&value) = self.cache.get(&id) {
            return Ok(value);
        }
        let value = if let Some((product, preset, ordinal)) = self.finish(lot, id)? {
            let catalog = catalog(lot, product)?;
            let explicit = catalog.as_ref().and_then(product_carpet);
            let carpet = match explicit {
                Some(value) => value,
                None => {
                    let custom = if preset == EMPTY {
                        None
                    } else {
                        self.preset_carpet(lot, ordinal)?
                    };
                    custom.unwrap_or_else(|| catalog.is_some_and(|c| c.material == "cpet"))
                }
            };
            Some(carpet)
        } else {
            None
        };
        self.cache.insert(id, value);
        Ok(value)
    }

    fn preset_carpet(&self, lot: &Lot<'_>, id: u16) -> Result<Option<bool>> {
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
        let Some(&pattern) = material.templates.get(1) else {
            return Ok(None);
        };
        let Some(xml) = catalog_resource(pattern)? else {
            return Ok(None);
        };
        pattern_carpet(&xml)
    }
}

fn product_carpet(product: &Finish) -> Option<bool> {
    if product.kind != 1 {
        return None;
    }
    if product.surface != 0 {
        return Some(product.surface == 6);
    }
    let category = product.category;
    let highest = category.checked_ilog2()?;
    match highest {
        2 => Some(true),
        3..=9 => Some(false),
        _ => None,
    }
}

fn pattern_carpet(bytes: &[u8]) -> Result<Option<bool>> {
    let mut reader = Reader::from_reader(bytes);
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"complate" => {
                let attr = e.try_get_attribute("surfaceMaterial")?;
                return Ok(attr
                    .filter(|a| !a.value.is_empty())
                    .map(|a| a.value.as_ref() == b"cpet"));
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
    fn surface_precedes_the_highest_category_then_the_pattern() {
        let mut product = Finish {
            kind: 1,
            surface: 6,
            category: 12,
            material: String::new(),
        };
        assert_eq!(product_carpet(&product), Some(true));
        product.surface = 0;
        assert_eq!(product_carpet(&product), Some(false));
        product.category = 4;
        assert_eq!(product_carpet(&product), Some(true));
        product.category = 2;
        assert_eq!(product_carpet(&product), None);
        assert_eq!(
            pattern_carpet(br#"<complate surfaceMaterial="cpet"/>"#).unwrap(),
            Some(true)
        );
        assert_eq!(pattern_carpet(b"<complate/>").unwrap(), None);
    }
}
