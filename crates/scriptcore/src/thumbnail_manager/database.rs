//! A request identifies its source. Explicit invalidations and travel copies
//! use the destination instance, which need not be the source instance.
use crate::{resources, save_resource_scope, windows};
use oh_dbpf::Tgi;

pub(crate) struct Query {
    pub source: [u8; 16],
    pub template: u64,
    pub index: i32,
    pub size: i32,
    pub camera: i32,
    pub technique: i32,
}

impl Query {
    fn key(&self, resolve: bool) -> Option<Tgi> {
        use crate::saved_native_reader::component_queries::{
            thumbnail_template, ThumbnailTemplate,
        };
        if !super::is_active() {
            return None;
        }
        let mut source = resources::managed_key(self.source);
        if resolve && self.template != 0 {
            source = match thumbnail_template(self.template)?.1 {
                ThumbnailTemplate::Missing => return None,
                ThumbnailTemplate::Object(key) | ThumbnailTemplate::Sim(key) => key?,
                ThumbnailTemplate::Direct => source,
            }
        }
        // The database operation derives the image from the description
        // after template resolution. It has no live template of its own.
        windows::database_key(source, self.index, self.size, self.camera, self.technique)
    }
    pub(crate) fn exists(self) -> i8 {
        i8::from(self.key(false).is_some_and(windows::image_exists))
    }
    pub(crate) fn invalidate(self, expire: bool) {
        if let Some(key) = self.key(true).filter(|&k| windows::image_exists(k)) {
            windows::invalidate_images(vec![key], expire);
        }
    }
}

pub(crate) fn targets(base: u32, cache: u64, group: u32, mask: u32) -> Vec<Tgi> {
    (0..4)
        .filter(|n| mask & (1 << n) != 0)
        .map(|n| Tgi {
            type_id: base + n,
            group,
            instance: cache,
        })
        .collect()
}

pub(crate) fn sim(cache: u64, group: u32, mask: u32) {
    if super::is_active() {
        windows::invalidate_images(targets(0x0580_a2cc, cache, group, mask), false);
    }
}

pub(crate) fn lot_groups(lot: u64) -> Option<std::ops::RangeInclusive<u32>> {
    let db = save_resource_scope::active_package().ok()??;
    let levels = crate::saved_native_reader::display_level::load(&db, lot)?;
    Some(0..=u32::try_from(levels.max).unwrap_or(0).checked_mul(2)?)
}

pub(crate) fn lot(lot: u64, cache: u64, mask: u32, group: Option<u32>) {
    if !super::is_active() || mask & 15 == 0 {
        return;
    }
    let groups = match group {
        Some(n) => n..=n,
        None => match lot_groups(lot) {
            Some(groups) => groups,
            None => return,
        },
    };
    let keys = groups
        .flat_map(|g| targets(0xd84e_7fc4, cache, g, mask))
        .collect();
    windows::invalidate_images(keys, false);
}

pub(crate) fn travel(raw: [u8; 16], cache: u64, mask: u32, technique: u8) -> i8 {
    if !super::is_active() {
        return 0;
    }
    let source = resources::managed_key(raw);
    let images = (0..4)
        .filter(|n| mask & (1 << n) != 0)
        .filter_map(|size| {
            let key = windows::database_key(source, 0, size, 0, i32::from(technique))?;
            let bytes = windows::packed_image(key)?;
            Some((
                Tgi {
                    type_id: 0x5437_2470 + size as u32,
                    group: 0,
                    instance: cache,
                },
                bytes,
            ))
        })
        .collect();
    crate::download_content::travel::copy_portraits(cache, images);
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_cache_groups_are_independent_from_outfit_and_lot_keys() {
        let id = 0xf000_0000_aaaa_ffff;
        let keys = targets(0xd84e_7fc4, id, 7, 0x82);
        assert_eq!(
            keys,
            [Tgi {
                type_id: 0xd84e_7fc5,
                instance: id,
                group: 7
            }]
        );
        assert!(targets(0x0580_a2cc, id, 4, 16).is_empty());
    }
}
