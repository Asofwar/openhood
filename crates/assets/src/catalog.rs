use std::collections::{BTreeSet, HashMap};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{objd, rcol, stbl, texture, types};
use oh_vfs::Vfs;

const DIFFUSE_MAP: u32 = 0x6CC0_FD85;
const SHADOW_LOD: u32 = 0x0001_0000;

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
    strings: HashMap<u64, String>,
}

impl<'a> Catalog<'a> {
    /// Loads the STBL for a locale, preferring tables in game order.
    pub fn new(vfs: &'a Vfs, locale: u8) -> Result<Self> {
        let mut tables: Vec<_> = vfs
            .iter_type(types::STBL)
            .filter(|entry| (entry.tgi().instance >> 56) as u8 == locale)
            .collect();
        tables.sort_unstable_by_key(|entry| (entry.tgi().instance as u32, entry.tgi()));
        let mut strings = HashMap::new();
        for table in tables {
            let data = vfs.read(&table)?;
            for (key, text) in stbl::parse(&data)
                .with_context(|| format!("cannot decode STBL {}", table.tgi()))?
                .iter()
            {
                strings.entry(key).or_insert_with(|| text.into());
            }
        }
        Ok(Self { vfs, strings })
    }

    /// Resolves a catalog entry. Missing textures or models leave partial results.
    pub fn resolve(&self, key: Tgi) -> Result<ResolvedObject> {
        ensure!(key.type_id == types::OBJD, "expected an OBJD resource key");
        let entry = self
            .vfs
            .get(&key)
            .with_context(|| format!("missing OBJD {key}"))?;
        let bytes = self.vfs.read(&entry)?;
        let properties =
            objd::parse(&bytes).with_context(|| format!("cannot decode OBJD {key}"))?;
        let name = self
            .strings
            .get(&properties.name_key)
            .filter(|text| !text.is_empty())
            .cloned()
            .unwrap_or_else(|| properties.internal_name.clone());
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
            for model in self.models(link) {
                self.collect_model(model, &mut object, &mut diffuse);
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
        object.textures.retain(|key| self.vfs.get(key).is_some());
        Ok(object)
    }

    fn models(&self, key: Tgi) -> Vec<Tgi> {
        let key = if key.type_id == types::OBJK {
            let Some(key) = self
                .vfs
                .get(&key)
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
            let Some(entry) = self.vfs.get(&key) else {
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

    fn collect_model(&self, model: Tgi, object: &mut ResolvedObject, diffuse: &mut BTreeSet<Tgi>) {
        if !matches!(model.type_id, types::MODL | types::MLOD) {
            return;
        }
        let Some(entry) = self.vfs.get(&model) else {
            return;
        };
        let Ok(bytes) = self.vfs.read(&entry) else {
            return;
        };
        let Ok(graph) = rcol::parse(&bytes) else {
            return;
        };
        if model.type_id == types::MLOD {
            if let Ok(mesh) = graph.decode_mesh() {
                collect_mesh(model, &mesh, model.group & SHADOW_LOD != 0, object, diffuse);
                object.lods.insert(model);
            }
        } else if let Ok(lods) = graph.lods() {
            for lod in lods {
                if let Ok(mesh) = graph.decode_lod(&lod, |key| {
                    self.vfs
                        .get(&key)
                        .and_then(|entry| self.vfs.read(&entry).ok())
                }) {
                    collect_mesh(model, &mesh, lod.id & SHADOW_LOD != 0, object, diffuse);
                    object.lods.insert(lod.target);
                }
            }
        }
    }

    fn has_image(&self, key: Tgi) -> bool {
        matches!(key.type_id, types::DDS | types::IMAG_PNG)
            && self
                .vfs
                .get(&key)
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
            .filter(|binding| binding.parameter == DIFFUSE_MAP)
            .map(|binding| binding.texture),
    );
}
