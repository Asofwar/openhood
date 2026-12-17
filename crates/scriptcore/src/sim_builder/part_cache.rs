//! Per-builder leases on shared CAS assets. Never wait on another decoder
//! in an asset worker, including when a recipe refers back to its parent.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError, Weak},
};

use anyhow::{Context, Result};
use oh_assets::{
    character::{CharacterSpec, PartSelection},
    character_assembly::{self, CharacterRequest},
    AssetServer, AssetState, Handle, LoadedAsset,
};
use oh_dbpf::Tgi;
use oh_formats::{
    casp::{self, Role},
    character_materials::{self, Recipe},
    morphs, types,
};
use oh_vfs::Vfs;

use super::{with, Builder};
use crate::resources;

pub(super) struct Cache {
    server: Arc<AssetServer>,
    entries: BTreeMap<Tgi, Request>,
}

pub(super) struct Request {
    geometry: CharacterRequest,
    pending: BTreeSet<Tgi>,
    leases: BTreeMap<Tgi, Handle<Input>>,
}

struct Input {
    // Keep the contents of each dependency alive for the cache lifetime.
    _bytes: Box<[u8]>,
    children: BTreeSet<Tgi>,
}

fn recipe_inputs(recipe: &Recipe, output: &mut BTreeSet<Tgi>) {
    for step in &recipe.steps {
        output.extend(step.references.iter().filter_map(|property| property.key));
    }
    for embedded in &recipe.embedded {
        recipe_inputs(&embedded.recipe, output);
    }
}

fn decode(vfs: &Vfs, key: Tgi) -> Result<LoadedAsset<Input>> {
    let resource = vfs
        .get(&key)
        .with_context(|| format!("missing CAS dependency {key}"))?;
    let bytes = vfs.read(&resource)?;
    let mut children = BTreeSet::new();
    match key.type_id {
        types::CASP => {
            let part = casp::parse(&bytes)?;
            for link in part.links {
                if matches!(link.role, Role::Naked | Role::Parent | Role::Visual) {
                    continue;
                }
                children.extend(link.target);
            }
        }
        types::TXTC | types::TXTF => {
            recipe_inputs(&character_materials::parse_recipe(&bytes)?, &mut children);
        }
        types::BLEND_INFO | types::FACE | types::PET_BLEND => {
            let blend = morphs::parse_blend(&bytes)?;
            children.extend(blend.geometry);
            for region in blend.regions {
                children.extend(
                    region
                        .geometry
                        .into_iter()
                        .chain(region.bones)
                        .filter_map(|r| r.target),
                );
            }
        }
        types::BGEO => {
            morphs::parse_geometry(&bytes)?;
        }
        types::BONE_DELTA => {
            morphs::parse_bone_deltas(&bytes)?;
        }
        _ => {}
    }
    children.retain(|k| k.type_id != 0 && k.instance != 0);
    let size = bytes.len() + children.len() * std::mem::size_of::<Tgi>();
    Ok(LoadedAsset::new(
        Input {
            _bytes: bytes.into_owned().into_boxed_slice(),
            children,
        },
        size,
    ))
}

pub(super) fn mount(vfs: Vfs) -> Result<Arc<AssetServer>> {
    let mut server = AssetServer::new(vfs, 3, 256 * 1024 * 1024)?;
    character_assembly::register(&mut server)?;
    server.register(decode)?;
    Ok(Arc::new(server))
}

pub(super) fn shared_server() -> Result<Arc<AssetServer>> {
    static SERVER: Mutex<Weak<AssetServer>> = Mutex::new(Weak::new());
    let mut weak = SERVER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(server) = weak.upgrade() {
        return Ok(server);
    }
    let server = mount(resources::open_player_vfs()?)?;
    *weak = Arc::downgrade(&server);
    Ok(server)
}

impl Request {
    pub(super) fn start(server: &AssetServer, mut key: Tgi) -> Result<Self> {
        // The cache identity includes the design, the resource lookup does not.
        key.group &= 0xff00_0000;
        let spec = CharacterSpec::new(
            vec![PartSelection {
                key,
                material_variant: None,
            }],
            BTreeMap::new(),
        )?;
        let geometry = character_assembly::request_installed(server, &spec)?;
        Ok(Self {
            geometry,
            pending: BTreeSet::from([key]),
            leases: BTreeMap::from([(key, server.load(key))]),
        })
    }

    pub(super) fn textures_ready(&mut self, server: &AssetServer) -> bool {
        self.poll_inputs(server);
        self.pending.is_empty()
    }

    pub(super) fn complete(&mut self, server: &AssetServer) -> bool {
        self.textures_ready(server) && !self.geometry.is_pending()
    }

    fn poll_inputs(&mut self, server: &AssetServer) {
        // Poll one frontier. Never block the script task or resubmit a
        // missing resource indefinitely. The geometry has its own loader.
        for key in std::mem::take(&mut self.pending) {
            match self.leases[&key].state() {
                AssetState::Loading => {
                    self.pending.insert(key);
                }
                AssetState::Failed(_) => {}
                AssetState::Ready(input) => {
                    for &child in &input.children {
                        self.leases.entry(child).or_insert_with(|| {
                            self.pending.insert(child);
                            server.load(child)
                        });
                    }
                }
            }
        }
    }
}

impl Builder {
    pub(super) fn ensure_cache(&mut self, server: Arc<AssetServer>) -> &mut Cache {
        if self.part_cache.is_none() {
            // Creating the underlying model builder reapplies identity.
            self.set_age_gender_species(self.age_gender_species);
        }
        self.part_cache.get_or_insert_with(|| Cache {
            server,
            entries: BTreeMap::new(),
        })
    }
}

impl Cache {
    pub(super) fn server(&self) -> Arc<AssetServer> {
        self.server.clone()
    }

    pub(super) fn pending(&mut self, textures_only: bool) -> bool {
        let mut pending = false;
        for entry in self.entries.values_mut() {
            pending |= if textures_only {
                !entry.textures_ready(&self.server)
            } else {
                !entry.complete(&self.server)
            };
        }
        pending
    }

    fn poll(&mut self, key: Tgi) -> bool {
        use std::collections::btree_map::Entry;
        let request = match self.entries.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => match Request::start(&self.server, key) {
                Ok(request) => entry.insert(request),
                Err(_) => return true,
            },
        };
        request.complete(&self.server)
    }
}

pub(crate) fn cache(handle: u32, key: [u8; 16]) -> bool {
    let key = resources::managed_key(key);
    // First-time VFS setup must not run under the builder lock.
    if let Some(done) = with(handle, |b| b.part_cache.as_mut().map(|c| c.poll(key))) {
        return done;
    }
    if !super::is_live(handle) {
        return true;
    }
    let Ok(server) = shared_server() else {
        return true;
    };
    with(handle, |b| Some(b.ensure_cache(server).poll(key))).unwrap_or(true)
}

pub(crate) fn uncache(handle: u32, key: [u8; 16]) {
    let key = resources::managed_key(key);
    let released = with(handle, |b| b.part_cache.as_mut()?.entries.remove(&key));
    drop(released);
}

#[cfg(test)]
mod tests;
