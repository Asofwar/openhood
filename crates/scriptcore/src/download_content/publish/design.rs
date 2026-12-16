//! A shared design is a small resource plus references to its product and
//! materials. A package ordinal is local to this manifest, never a TGI field.
use super::{key_string, launcher, output_archive, Entries, Meta};
use crate::{
    design,
    download_content::{
        packages::{Id, REGISTRY},
        sim_storage, source,
    },
    resources, windows,
};
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use std::{cell::Cell, collections::BTreeMap, fmt::Write};

pub(in crate::download_content) const PRESET: u32 = 0x044a_e110;

pub(in crate::download_content) fn section(key: Tgi) -> Option<u32> {
    if key.type_id == types::CASP {
        Some(3)
    } else {
        objd::build::preset_section(key.type_id)
    }
}

fn resource(mode: u16) -> Tgi {
    let group = match mode {
        1 => 2,
        2 => 1,
        _ => 0,
    };
    Tgi {
        type_id: PRESET,
        group: group << 24,
        instance: 0,
    }
}

pub(in crate::download_content) fn installed_owner(key: Tgi) -> Option<Id> {
    let vfs = resources::player_vfs().ok()?;
    // An overriding mod does not change the identity of a product from a pack.
    let owner = Cell::new(None);
    vfs.has_source(&key, |label| {
        owner.set(launcher::package_for(label));
        owner.get().is_some()
    })
    .ok()?;
    owner.get()
}

fn reference(key: Tgi, source: u32) -> Option<(Id, Tgi)> {
    match source {
        1 => Some((installed_owner(key)?, key)),
        2 => REGISTRY
            .read()
            .ok()?
            .active
            .iter()
            .find_map(|(&id, package)| {
                if !package.enabled {
                    return None;
                }
                let &(original, _) = package.keys.iter().find(|(_, local)| *local == key)?;
                Some((id, original))
            }),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Directory {
    pub(super) packages: Vec<Id>,
    pub(super) links: Vec<(usize, Tgi)>,
    pub(super) handler: String,
    pub(super) thumbnails: Vec<Tgi>,
    pub(super) age_gender: u32,
}

impl Directory {
    fn link(&mut self, owner: Id, key: Tgi) -> usize {
        // Ordinal zero always belongs to this design.
        let ordinal = self
            .packages
            .iter()
            .position(|id| *id == owner)
            .map(|i| i + 1)
            .unwrap_or_else(|| {
                self.packages.push(owner);
                self.packages.len()
            });
        if !self.links.contains(&(ordinal, key)) {
            self.links.push((ordinal, key));
        }
        ordinal
    }

    fn product(&mut self, preset: Tgi, owner: Id, original: Tgi, subsort: u32) -> Option<Meta> {
        let subtype = section(original)?;
        let ordinal = self.link(owner, original);
        self.handler = format!(
            r#"<handler><preset reskey="0:{}" type="{subtype}" objkey="{ordinal}:{}" subsort="{}"/></handler>"#,
            key_string(preset),
            key_string(original),
            subsort as i32
        );
        let [low, high] = owner;
        let tags = format!(
            "<presetSubsort>{}</presetSubsort><presetRefKey>{:08x}:{:08x}:{:016x}</presetRefKey><presetRefPkgId>0x{high:016x}{low:016x}</presetRefPkgId>",
            subsort as i32, original.type_id, original.group, original.instance
        );
        Some(Meta {
            subtype,
            tags,
            ..Meta::default()
        })
    }

    fn assets(&mut self, entries: &mut Entries, xml: Vec<u16>, subsort: u32) -> Option<Vec<u8>> {
        let data = objd::encode_design_resource(&xml, subsort).ok()?;
        let inputs = objd::design_inputs(&data).ok()?;
        let mut rewrite = BTreeMap::new();
        for key in inputs.templates.into_iter().chain(inputs.textures) {
            if key.instance == 0 {
                continue;
            }
            let kind = source::source(resources::managed_key_bytes(Some(key)));
            match kind {
                1 | 2 => {
                    let (owner, original) = reference(key, kind)?;
                    self.link(owner, original);
                    if original != key {
                        rewrite.insert(key, original);
                    }
                }
                3 => {
                    entries.insert(key, sim_storage::resource(&key)?.into());
                }
                // A material can have optional, unavailable map slots.
                _ => {}
            }
        }
        if rewrite.is_empty() {
            return Some(data);
        }
        let xml = objd::remap_design_keys(&xml, &rewrite)?;
        objd::encode_design_resource(&xml, subsort).ok()
    }

    fn images(&mut self, entries: &mut Entries, product: Tgi, preset_id: u32) {
        let (source, index) = if product.type_id == types::CASP {
            (product, preset_id as i32)
        } else {
            (
                Tgi {
                    group: product.group & 0xff00_0000 | preset_id & 0x00ff_ffff,
                    ..product
                },
                0,
            )
        };
        let images = design::export_images();
        for size in [3, 1] {
            let direct = windows::portrait_target(source, index, size, 0, 0, 0).map(|p| p.0);
            let database = || windows::database_key(source, index, size as i32, 0, 0);
            let Some(key) = direct.or_else(database) else {
                continue;
            };
            if self.thumbnails.contains(&key) {
                continue;
            }
            let image = images
                .iter()
                .find(|(kind, _)| *kind == key.type_id)
                .map(|(_, bytes)| bytes.clone())
                .or_else(|| windows::packed_image(database()?));
            if let Some(image) = image.filter(|v| v.starts_with(b"\x89PNG")) {
                self.thumbnails.push(key);
                entries.insert(key, image.into());
            }
        }
    }
}

fn export(
    product: Tgi,
    title: Vec<u16>,
    xml: Vec<u16>,
    description: Vec<u16>,
    subsort: u32,
    id: u32,
) -> Option<()> {
    let origin = source::source(resources::managed_key_bytes(Some(product)));
    let (owner, original) = reference(product, origin)?;
    let mut directory = Directory::default();
    let key = resource(launcher::export_mode());
    let mut meta = directory.product(key, owner, original, subsort)?;
    meta.title = String::from_utf16_lossy(&title);
    meta.description = String::from_utf16_lossy(&description);
    if product.type_id == types::CASP {
        let part = resources::cas_part(product);
        let flags = u32::from_le_bytes(part[16..20].try_into().ok()?);
        let clothing = u32::from_le_bytes(part[24..28].try_into().ok()?);
        directory.age_gender = flags;
        if flags != 0 {
            write!(meta.tags, "<agegenderflags>0x{flags:08x}</agegenderflags>").ok()?;
        }
        if product.group >> 27 == 20 && clothing & 0x8_0000 != 0 {
            meta.tags.push_str("<isServoBotPart/>");
        }
    }
    let mut entries = Entries::new();
    let data = directory.assets(&mut entries, xml, subsort)?;
    entries.insert(key, data.into());
    directory.images(&mut entries, product, id);
    output_archive("preset", entries, meta, "preset", Some(&directory))
}

/// The immediate result reports acceptance. Completion, including a local
/// write failure, is queued for the registered script command.
pub(crate) fn share(
    name: Option<Vec<u16>>,
    xml: Option<Vec<u16>>,
    description: Option<Vec<u16>>,
    subsort: u32,
    preset_id: u32,
) -> i8 {
    let (Some((product, _, _)), Some(xml)) = (design::preset_target(), xml) else {
        return 0;
    };
    if preset_id == u32::MAX || section(product).is_none() {
        return 0;
    }
    let success = export(
        product,
        name.unwrap_or_default(),
        xml,
        description.unwrap_or_default(),
        subsort,
        preset_id,
    )
    .is_some();
    crate::commands::execute(Some(
        format!("presetexportdone {success}")
            .encode_utf16()
            .collect(),
    ));
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinals_use_the_original_product_and_deduplicate_its_owner() {
        let mut directory = Directory::default();
        let key = Tgi {
            type_id: types::OBJD,
            group: 4,
            instance: 10,
        };
        let meta = directory
            .product(resource(1), [9, 4], key, u32::MAX)
            .unwrap();
        assert_eq!(directory.link([9, 4], key), 1);
        assert_eq!(directory.link([3, 5], key), 2);
        assert_eq!(directory.links.len(), 2);
        assert_eq!(meta.subtype, 1);
        assert!(directory
            .handler
            .contains(r#"reskey="0:044ae110:02000000:0""#));
        assert!(directory
            .handler
            .contains(r#"objkey="1:319e4f1d:00000004:a""#));
        assert!(directory.handler.contains(r#"subsort="-1""#));
        assert!(meta
            .tags
            .contains("<presetRefPkgId>0x00000000000000040000000000000009</presetRefPkgId>"));
    }

    #[test]
    fn local_keys_are_replaced_once_in_nested_patterns() {
        let a = Tgi {
            type_id: types::XML,
            group: 1,
            instance: 7,
        };
        let b = Tgi { group: 2, ..a };
        let xml = format!(
            r#"<preset><complate name="a" reskey="key:{a}"><pattern name="b" variable="x" reskey="key:{b}"/></complate></preset>"#
        );
        let units: Vec<_> = xml.encode_utf16().collect();
        let remapped = objd::remap_design_keys(&units, &BTreeMap::from([(a, b), (b, a)])).unwrap();
        let data = objd::encode_design_resource(&remapped, 2).unwrap();
        assert_eq!(objd::design_inputs(&data).unwrap().templates, vec![b, a]);
    }
}
