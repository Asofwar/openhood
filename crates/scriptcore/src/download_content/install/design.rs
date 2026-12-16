//! A design installer consumes the handler attached to this member, not the
//! highest priority copy of 0x044AE110 in the mounted package collection.
use super::{metadata, Id, Manifest, Package, Registry, Tgi, MANIFEST, REGISTRY};
use crate::{
    download_content::publish::design::{installed_owner, section, PRESET},
    resources::user_presets,
};
use oh_formats::{character_materials::parse_comp, objd};
use std::collections::BTreeMap;

struct Link {
    package: Id,
    key: Tgi,
}

impl Link {
    fn read(text: &str, dependencies: &[Id]) -> Option<Self> {
        let mut fields = text.trim().split(':');
        let ordinal = fields.next()?.parse::<usize>().ok()?;
        let package = *dependencies.get(ordinal)?;
        let key = Tgi {
            type_id: u32::from_str_radix(fields.next()?, 16).ok()?,
            group: u32::from_str_radix(fields.next()?, 16).ok()?,
            instance: u64::from_str_radix(fields.next()?, 16).ok()?,
        };
        fields.next().is_none().then_some(Self { package, key })
    }

    fn local(&self, registry: &Registry) -> Option<Tgi> {
        if let Some(package) = registry.active.get(&self.package) {
            if !package.enabled {
                return None;
            }
            let &(_, local) = package
                .keys
                .iter()
                .find(|(original, _)| *original == self.key)?;
            return Some(local);
        }
        (installed_owner(self.key)? == self.package).then_some(self.key)
    }
}

fn category(group: u32) -> u8 {
    match group >> 24 {
        1 => 2,
        2 => 3,
        _ => 1,
    }
}

fn decimal(text: &str) -> Option<u32> {
    text.parse()
        .ok()
        .or_else(|| text.parse::<i32>().ok().map(|v| v as u32))
}

pub(super) struct Pending {
    product: Link,
    materials: Vec<Link>,
    xml: Vec<u16>,
    group: u32,
    subsort: u32,
}

impl Pending {
    pub(super) fn read(pkg: &Package, meta: &Manifest) -> Result<Option<Self>, u32> {
        if meta.kind != PRESET {
            return Ok(None);
        }
        let data = |key| {
            let entry = pkg
                .entries()
                .iter()
                .find(|entry| entry.has_stream() && entry.tgi == key)?;
            pkg.read(entry).ok()
        };
        let bytes = data(MANIFEST).ok_or(8u32)?;
        let root = parse_comp(bytes.strip_suffix(&[0]).unwrap_or(&bytes)).map_err(|_| 8u32)?;
        let Some(handler) = root.named("handler").flat_map(|h| h.named("preset")).next() else {
            // A raw resource export without a product handler is only a DBPF.
            return Ok(None);
        };
        let link = |name| Link::read(handler.attr(name)?, &meta.dependencies);
        let preset = link("reskey").ok_or(8u32)?;
        let product = link("objkey").ok_or(8u32)?;
        let kind = handler.attr("type").and_then(decimal).ok_or(8u32)?;
        if preset.package != meta.id
            || preset.key.type_id != PRESET
            || product.package == meta.id
            || section(product.key) != Some(kind)
        {
            return Err(8);
        }
        let (xml, stored) =
            objd::design_resource(&data(preset.key).ok_or(8u32)?).map_err(|_| 8u32)?;
        if xml.is_empty() {
            return Err(8);
        }
        let subsort = match handler.attr("subsort") {
            Some(value) => decimal(value).ok_or(8u32)?,
            None => stored,
        };
        let mut materials = Vec::new();
        for entry in root.named("keylist").flat_map(|list| list.named("reskey")) {
            let link = Link::read(&entry.text, &meta.dependencies).ok_or(8u32)?;
            if link.package != meta.id && link.key != product.key {
                materials.push(link);
            }
        }
        Ok(Some(Self {
            product,
            materials,
            xml,
            group: preset.key.group,
            subsort,
        }))
    }

    fn resolve(self, registry: &Registry) -> Option<Row> {
        let key = self.product.local(registry)?;
        if key.type_id != self.product.key.type_id {
            return None;
        }
        let mut rewrite = BTreeMap::new();
        for link in self.materials {
            let local = link.local(registry)?;
            if local != link.key && rewrite.insert(link.key, local).is_some_and(|k| k != local) {
                return None;
            }
        }
        let xml = if rewrite.is_empty() {
            self.xml
        } else {
            objd::remap_design_keys(&self.xml, &rewrite)?
        };
        Some(Row {
            key,
            xml,
            category: category(self.group),
            subsort: self.subsort,
        })
    }
}

struct Row {
    key: Tgi,
    xml: Vec<u16>,
    category: u8,
    subsort: u32,
}

/// A later failure in another archive member must undo only these insertions.
#[derive(Default)]
pub(super) struct Insertions(Vec<(Tgi, u32)>);

impl Insertions {
    pub(super) fn apply(pending: Vec<Pending>) -> Result<Self, u32> {
        let mut added = Self::default();
        if pending.is_empty() {
            return Ok(added);
        }
        let rows = {
            let registry = REGISTRY.read().map_err(|_| 1u32)?;
            pending
                .into_iter()
                .map(|row| row.resolve(&registry))
                .collect::<Option<Vec<_>>>()
                .ok_or(12u32)?
        };
        for row in rows {
            let (id, _) =
                user_presets::append(row.key, row.xml, row.category, row.subsort).ok_or(8u32)?;
            added.0.push((row.key, id));
        }
        Ok(added)
    }

    pub(super) fn commit(mut self) {
        if !self.0.is_empty() {
            self.0.clear();
            crate::design_presets::reset_thumbnails();
        }
    }
}

impl Drop for Insertions {
    fn drop(&mut self) {
        for &(key, id) in self.0.iter().rev() {
            user_presets::remove(key, id);
        }
    }
}

/// Do not remove an independently created preset with the same XML.
pub(super) struct Removal {
    key: Tgi,
    id: u32,
    pub(super) archive: Vec<u8>,
}

impl Removal {
    pub(super) fn prepare(registry: &Registry, id: Id) -> Result<Option<Self>, ()> {
        let Some((path, _)) = registry.paths.get(&id) else {
            return Ok(None);
        };
        let archive = std::fs::read(path).map_err(|_| ())?;
        let package = Package::from_slice(&archive).map_err(|_| ())?;
        let meta = metadata(&package).ok_or(())?;
        if meta.id != id || meta.paid {
            return Err(());
        }
        let Some(pending) = Pending::read(&package, &meta).map_err(|_| ())? else {
            return Ok(None);
        };
        let row = pending.resolve(registry).ok_or(())?;
        let rows = user_presets::for_product(row.key);
        let found = rows.iter().find(|p| {
            p.content_type == u32::from(row.category)
                && (row.key.type_id != oh_formats::catalog_wall::FINISH_TYPE
                    || row.subsort == p.subsort)
                && p.xml == row.xml
        });
        Ok(found.map(|p| Self {
            key: row.key,
            id: p.id,
            archive,
        }))
    }

    pub(super) fn apply(&self) -> bool {
        user_presets::remove(self.key, self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_ordinals_and_hex_keys_are_independent() {
        let owners = [[51, 7], [42, 5]];
        let link = Link::read("1:319e4f1d:00000010:a", &owners).unwrap();
        assert_eq!(link.package, [42, 5]);
        assert_eq!(link.key.group, 16);
        assert_eq!(link.key.instance, 10);
        for text in ["2:1:0:0", "1:1:0", "0:1:2:3:4", "0:1:no:3", "1:1:0:-1"] {
            assert!(Link::read(text, &owners).is_none());
        }
        assert_eq!(decimal("-1"), Some(u32::MAX));
        assert_eq!(decimal("4294967295"), Some(u32::MAX));
        assert_eq!(decimal("4294967296"), None);
    }

    #[test]
    fn a_packaged_design_uses_its_own_record_and_the_owners_mounted_keys() {
        use crate::download_content::{lot_bin, packages::Cached};
        use oh_formats::types;

        let product = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 23,
        };
        let template = Tgi {
            type_id: types::XML,
            group: 0,
            instance: 8,
        };
        let preset = Tgi {
            type_id: PRESET,
            group: 0x0200_0000,
            instance: 0,
        };
        let original = format!(r#"<preset><complate name="a" reskey="key:{template}"/></preset>"#);
        let data =
            objd::encode_design_resource(&original.encode_utf16().collect::<Vec<_>>(), 12).unwrap();
        let manifest = format!(
            r#"<manifest packagetype="preset" paidcontent="false">
            <packageid>0x11</packageid>
            <handler><preset type="1" reskey="0:{preset}" objkey="1:{product}" subsort="-1"/></handler>
            <dependencylist><packageid>0x11</packageid><packageid>0x22</packageid></dependencylist>
            <keylist><reskey>0:{preset}</reskey><reskey>1:{template}</reskey></keylist></manifest>"#
        );
        let bytes = lot_bin::package(BTreeMap::from([
            (MANIFEST, manifest.into_bytes().into()),
            (preset, data.into()),
        ]))
        .unwrap();
        let package = Package::from_slice(&bytes).unwrap();
        let m = metadata(&package).unwrap();
        let pending = || Pending::read(&package, &m).unwrap().unwrap();
        let mut registry = Registry::default();
        let local_product = Tgi {
            group: 8,
            ..product
        };
        let local_template = Tgi {
            group: 7,
            ..template
        };
        registry.active.insert(
            [0x22, 0],
            Cached {
                name: Vec::new(),
                enabled: true,
                kind: types::OBJD,
                dependencies: Vec::new(),
                keys: vec![(product, local_product), (template, local_template)],
            },
        );
        let row = pending().resolve(&registry).unwrap();
        assert_eq!(row.key, local_product);
        assert_eq!(row.category, 3);
        assert_eq!(row.subsort, u32::MAX);
        assert!(String::from_utf16(&row.xml)
            .unwrap()
            .contains(&local_template.to_string()));
        registry.active.get_mut(&[0x22, 0]).unwrap().enabled = false;
        assert!(pending().resolve(&registry).is_none());
    }

    #[test]
    fn only_the_top_byte_selects_the_content_category() {
        assert_eq!(category(0x01ff_ffff), 2);
        assert_eq!(category(0x0200_1010), 3);
        assert_eq!(category(0x8000_0000), 1);
    }
}
