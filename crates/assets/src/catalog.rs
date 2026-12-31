use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{DbpfError, Tgi};
use oh_formats::{
    objd,
    rcol::{self, modl::CameraFade},
    stbl, texture, types,
};
use oh_vfs::Vfs;

const SHADOW_LOD: u32 = 0x0001_0000;

/// One decoded mesh level with its resource key and model-level flags.
pub struct ModelLod {
    pub id: u32,
    pub key: Tgi,
    /// Camera distances at which a MODL draws this LOD; none for a bare MLOD.
    pub distances: Option<[f32; 2]>,
    pub mesh: rcol::Mesh,
}

impl ModelLod {
    /// Whether this LOD is used for projected shadows.
    pub fn is_shadow(&self) -> bool {
        self.id & SHADOW_LOD != 0
    }
}

/// Decodes each available LOD of a MODL or standalone MLOD.
///
/// An unavailable or malformed child LOD leaves other detail levels available.
/// Returns how the model fades in front of the camera, if it does.
pub fn visit_model_lods(
    vfs: &Vfs,
    key: Tgi,
    mut visit: impl FnMut(ModelLod),
) -> Result<Option<CameraFade>> {
    ensure!(
        matches!(key.type_id, types::MODL | types::MLOD),
        "expected MODL or MLOD"
    );
    let entry = vfs
        .find(&key)
        .with_context(|| format!("missing model {key}"))?;
    let bytes = vfs.read(&entry)?;
    let graph = rcol::parse(&bytes)?;
    if key.type_id == types::MLOD {
        visit(ModelLod {
            id: key.group & SHADOW_LOD,
            key,
            distances: None,
            mesh: graph.decode_mesh()?,
        });
    } else {
        for lod in graph.lods()? {
            if let Ok(mesh) = graph.decode_lod(&lod, |target| {
                vfs.find(&target).and_then(|entry| vfs.read(&entry).ok())
            }) {
                visit(ModelLod {
                    id: lod.id,
                    key: lod.target,
                    distances: Some(lod.distances),
                    mesh,
                });
            }
        }
    }
    Ok(graph.camera_fade().unwrap_or_default())
}

/// An object catalog entry and the resources available in this installation.
#[derive(Debug)]
pub struct ResolvedObject {
    pub name: String,
    pub properties: objd::Object,
    /// Primary model with at least one decodable mesh.
    pub mesh_tgi: Option<Tgi>,
    /// LOD keys from all resolved models.
    pub lods: BTreeSet<Tgi>,
    pub materials: BTreeSet<Tgi>,
    pub textures: BTreeSet<Tgi>,
    /// Diffuse maps or color inputs used to compose a diffuse map.
    pub diffuse: BTreeSet<Tgi>,
}

impl ResolvedObject {
    /// Whether the object belongs to the visible purchase catalog.
    pub fn in_buy_catalog(&self) -> bool {
        self.properties.in_buy_catalog()
    }
}

/// Resolves one object using English localization when available.
pub fn resolve_object(vfs: &Vfs, key: Tgi) -> Result<ResolvedObject> {
    Catalog::new(vfs, 0)?.resolve(key)
}

/// Catalog resolver that shares STBL lookups across objects.
pub struct Catalog<'a> {
    vfs: &'a Vfs,
    localization: Localization,
}

/// Shared strings for one locale in an installation.
#[derive(Clone, Default)]
pub struct Localization(Arc<HashMap<u64, String>>);

impl Localization {
    /// The string stored under a key, as loaded for the table's locale.
    pub fn text(&self, key: u64) -> Option<&str> {
        self.0.get(&key).map(String::as_str)
    }
}

impl<'a> Catalog<'a> {
    /// Loads the STBL for a locale, preferring tables in game order. Like in
    /// the game, a table that cannot be read costs only its own texts.
    pub fn new(vfs: &'a Vfs, locale: u8) -> Result<Self> {
        let mut tables: Vec<_> = vfs
            .iter_type(types::STBL)
            .filter(|entry| (entry.tgi().instance >> 56) as u8 == locale)
            .collect();
        tables.sort_unstable_by_key(|entry| (entry.tgi().instance as u32, entry.tgi()));
        let mut strings = HashMap::new();
        for table in tables {
            let parsed = vfs.read(&table).and_then(|data| Ok(stbl::parse(&data)?));
            let parsed = match parsed {
                Ok(parsed) => parsed,
                Err(error) => {
                    // The patches remove tables on purpose.
                    if !matches!(
                        error.downcast_ref::<DbpfError>(),
                        Some(DbpfError::NoResourceStream(_))
                    ) {
                        oh_vfs::log_once(format!(
                            "STRING_TABLE_UNREADABLE key={} error={error:#}",
                            table.tgi()
                        ));
                    }
                    continue;
                }
            };
            for (key, text) in parsed.iter() {
                strings.entry(key).or_insert_with(|| text.into());
            }
        }
        Ok(Self {
            vfs,
            localization: Localization(Arc::new(strings)),
        })
    }

    /// Retains the localization tables for reuse by background requests.
    pub fn localization(&self) -> Localization {
        self.localization.clone()
    }

    /// Binds previously loaded localization tables to the VFS.
    pub fn with_localization(vfs: &'a Vfs, localization: &Localization) -> Self {
        Self {
            vfs,
            localization: localization.clone(),
        }
    }

    /// Reads object metadata and localized name without opening geometry or textures.
    pub fn describe(&self, key: Tgi) -> Result<(String, objd::Object)> {
        ensure!(key.type_id == types::OBJD, "expected an OBJD resource key");
        let entry = self
            .vfs
            .find(&key)
            .with_context(|| format!("missing OBJD {key}"))?;
        let bytes = self.vfs.read(&entry)?;
        let properties =
            objd::parse(&bytes).with_context(|| format!("cannot decode OBJD {key}"))?;
        let name = self
            .localization
            .0
            .get(&properties.name_key)
            .filter(|text| !text.is_empty())
            .cloned()
            .unwrap_or_else(|| properties.internal_name.clone());
        Ok((name, properties))
    }

    /// Resolves a catalog entry. Missing textures or models leave partial results.
    pub fn resolve(&self, key: Tgi) -> Result<ResolvedObject> {
        let (name, properties) = self.describe(key)?;
        let mut object = ResolvedObject {
            name,
            properties,
            mesh_tgi: None,
            lods: BTreeSet::new(),
            materials: BTreeSet::new(),
            textures: BTreeSet::new(),
            diffuse: BTreeSet::new(),
        };
        let mut diffuse = BTreeSet::new();
        if let Some(link) = object.properties.model_link {
            for model in self.model_keys(link) {
                let _ = visit_model_lods(self.vfs, model, |lod| {
                    collect_mesh(model, &lod.mesh, lod.is_shadow(), &mut object, &mut diffuse);
                    object.lods.insert(lod.key);
                });
            }
        }
        for preset in &object.properties.materials {
            object.materials.extend(preset.templates.iter().copied());
            object.textures.extend(preset.textures.iter().copied());
            diffuse.extend(preset.diffuse.iter().copied());
        }
        object.diffuse = diffuse
            .into_iter()
            .filter(|texture| self.has_image(*texture))
            .collect();
        object.textures.retain(|key| self.vfs.find(key).is_some());
        Ok(object)
    }

    /// Follows an OBJK or VPXY to its candidate model keys.
    pub fn model_keys(&self, key: Tgi) -> Vec<Tgi> {
        let key = if key.type_id == types::OBJK {
            let Some(key) = self
                .vfs
                .find(&key)
                .and_then(|entry| self.vfs.read(&entry).ok())
                .and_then(|bytes| objd::parse_objk(&bytes).ok().flatten())
            else {
                return Vec::new();
            };
            key
        } else {
            key
        };
        if key.type_id == types::VPXY {
            let Some(entry) = self.vfs.find(&key) else {
                return Vec::new();
            };
            let mut models = self
                .vfs
                .read(&entry)
                .ok()
                .and_then(|bytes| objd::parse_vpxy(&bytes).ok())
                .unwrap_or_default();
            models.sort_by_key(|key| key.type_id != types::MODL);
            return models;
        }
        vec![key]
    }

    fn has_image(&self, key: Tgi) -> bool {
        matches!(key.type_id, types::DDS | types::IMAG_PNG)
            && self
                .vfs
                .find(&key)
                .and_then(|entry| self.vfs.read(&entry).ok())
                .is_some_and(|bytes| texture::parse(&bytes).is_ok())
    }
}

fn collect_mesh(
    model: Tgi,
    mesh: &rcol::Mesh,
    shadow: bool,
    object: &mut ResolvedObject,
    diffuse: &mut BTreeSet<Tgi>,
) {
    object.materials.extend(mesh.material_refs.iter().copied());
    object.textures.extend(mesh.texture_refs.iter().copied());
    if shadow || mesh.indices.is_empty() {
        return;
    }
    object.mesh_tgi.get_or_insert(model);
    diffuse.extend(
        mesh.parts
            .iter()
            .filter(|part| !part.indices.is_empty())
            .flat_map(|part| &part.textures)
            .filter(|binding| binding.parameter == rcol::DIFFUSE_MAP)
            .map(|binding| binding.texture),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_vfs::Source;

    #[test]
    fn a_damaged_string_table_costs_only_its_own_texts() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = |name: &str, instance, table: &[u8]| -> Result<_> {
            let key = Tgi {
                type_id: types::STBL,
                group: 0,
                instance,
            };
            let mut writer = PackageWriter::new();
            writer.add(key, table, false)?;
            let path = root.path().join(name);
            std::fs::write(&path, writer.finish()?)?;
            Ok(Source::new(path, 0))
        };
        let mut table = b"STBL\x02\0\0\x01\0\0\0\0\0\0\0\0\0".to_vec();
        table.extend(7u64.to_le_bytes());
        table.extend(2u32.to_le_bytes());
        table.extend("ok".encode_utf16().flat_map(u16::to_le_bytes));
        // The damaged table comes first in the order of the keys.
        let vfs = Vfs::new(vec![
            source("mod.package", 1, b"STBL\x02")?,
            source("game.package", 2, &table)?,
        ])?;
        let texts = Catalog::new(&vfs, 0)?.localization();
        assert_eq!(texts.text(7), Some("ok"));
        Ok(())
    }
}
