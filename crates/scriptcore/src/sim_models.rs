//! Builds the models of saved and newly created Sims and reports which Sim scene nodes
//! are still building to the scene readiness wait.
//!
//! The rules are described in `docs/scriptcore/GameUtils.md`, section
//! "Сборка моделей Sim и готовность сцены".

use std::collections::BTreeMap;
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use oh_assets::{character_assembly, game_character, AssetServer};
use oh_dbpf::Tgi;
use oh_formats::sim_presets;
#[cfg(any(not(native_stubs), test))]
use oh_formats::types;

#[cfg(native_stubs)]
pub(crate) mod shape;
#[cfg(native_stubs)]
pub(crate) mod swap;

pub(crate) const SIM_SCENE_TYPE: u32 = oh_world::lot_detail::SIM;

/// The selected GEOM assets outlive the request and the worker pool.
#[derive(Clone)]
pub(crate) struct Model {
    /// Frame cache identity of this immutable geometry, including across outfit changes.
    #[cfg(native_stubs)]
    pub(crate) frame_handle: u32,
    pub(crate) outfit_bytes: Arc<[u8]>,
    pub(crate) character: Arc<game_character::GameCharacter>,
    pub(crate) scene: Arc<character_assembly::CharacterScene>,
    #[cfg(native_stubs)]
    pub(crate) pose: Option<Arc<crate::sim_builder::bones::Pose>>,
    #[cfg(native_stubs)]
    pub(crate) cas_material: Option<crate::sim_builder::picking::Material>,
}

impl Model {
    pub(crate) fn rig(&self, fallback: Option<Tgi>) -> Option<Tgi> {
        #[cfg(native_stubs)]
        if let Some(pose) = &self.pose {
            return Some(pose.rig);
        }
        fallback
    }

    pub(crate) fn adjustments(
        &self,
        vfs: &oh_vfs::Vfs,
    ) -> Vec<oh_assets::morphs::WeightedBoneDelta> {
        #[cfg(native_stubs)]
        if let Some(pose) = &self.pose {
            return pose.adjustments();
        }
        self.character.bone_morphs(vfs).adjustments
    }
}

/// Outcome of a node's model, as the model node's validation sees it.
#[derive(Clone)]
pub(crate) enum State {
    /// A model request is still in flight.
    Building,
    Built(Arc<Model>),
    /// Assembly ended without assigning a model. Keep the diagnostic for the renderer.
    Failed,
}

impl State {
    pub(crate) fn frame_status(&self) -> u32 {
        match self {
            Self::Building => crate::sim_frame::BUILDING,
            Self::Built(_) => crate::sim_frame::READY,
            Self::Failed => crate::sim_frame::FAILED,
        }
    }
}

struct Registry {
    owner: u32,
    nodes: BTreeMap<u64, State>,
    #[cfg(native_stubs)]
    pool_surfaces: BTreeMap<u64, f32>,
    /// Outstanding copies by destination. Only the initial worker result
    /// flows to a copy. Swaps and cancellation stay local to each node.
    #[cfg(native_stubs)]
    copies: BTreeMap<u64, u64>,
    #[cfg(native_stubs)]
    delayed: BTreeMap<u64, swap::Replacement>,
    #[cfg(native_stubs)]
    activating: BTreeMap<u64, swap::Replacement>,
    created: mpsc::Sender<Job>,
}

/// Each outfit change owns a distinct result slot, even when switching back
/// to the same resource key. The worker never keeps a cancelled slot alive.
pub(crate) struct Job {
    pub(crate) sim: SavedSim,
    #[cfg(native_stubs)]
    replacement: Option<std::sync::Weak<std::sync::OnceLock<State>>>,
}

static MODELS: Mutex<Option<Registry>> = Mutex::new(None);

#[cfg(test)]
pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

/// A saved Sim placement and its outfit as the Sim component stores it.
pub(crate) struct SavedSim {
    pub(crate) guid: u64,
    pub(crate) outfit: Option<Tgi>,
    pub(crate) bytes: Option<Vec<u8>>,
}

/// Pairs each Sim with its outfit bytes from the save's Sim service stream,
/// falling back to a SIMO resource in the world or the player's packages.
/// Needs no mounted world: staging runs before the mount.
pub(crate) fn saved_sims(
    world: &oh_dbpf::Package,
    sims: impl IntoIterator<Item = (u64, Option<Tgi>)>,
) -> Vec<SavedSim> {
    let outfits = crate::save_resource_scope::saved_outfits_or_none(world);
    sims.into_iter()
        .map(|(guid, outfit)| SavedSim {
            guid,
            outfit,
            bytes: outfit.and_then(|key| {
                outfits.get(&key).map(|bytes| bytes.to_vec()).or_else(|| {
                    let entry = world.entries().iter().find(|entry| entry.tgi == key)?;
                    world.read(entry).ok().map(std::borrow::Cow::into_owned)
                })
            }),
        })
        .collect()
}

/// Counts of a finished assembly pass, for the boot log.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Summary {
    pub(crate) built: usize,
    pub(crate) failed: usize,
    pub(crate) without_rig: usize,
}

impl SavedSim {
    /// The component only requests a model when it has an outfit key.
    fn initial_node(&self) -> (u64, State) {
        let state = if self.outfit.is_some() {
            State::Building
        } else {
            State::Failed
        };
        (self.guid, state)
    }
}

#[cfg(test)]
pub(crate) fn begin(owner: u32, guids: impl IntoIterator<Item = u64>) -> mpsc::Receiver<Job> {
    register(owner, guids.into_iter().map(|guid| (guid, State::Building)))
}

fn register(owner: u32, nodes: impl IntoIterator<Item = (u64, State)>) -> mpsc::Receiver<Job> {
    let nodes = nodes.into_iter().collect();
    let (created, requests) = mpsc::channel();
    *MODELS.lock().unwrap_or_else(PoisonError::into_inner) = Some(Registry {
        #[cfg(native_stubs)]
        copies: BTreeMap::new(),
        owner,
        nodes,
        #[cfg(native_stubs)]
        pool_surfaces: BTreeMap::new(),
        #[cfg(native_stubs)]
        delayed: BTreeMap::new(),
        #[cfg(native_stubs)]
        activating: BTreeMap::new(),
        created,
    });
    requests
}

/// A created Sim joins the current world's model pool. The worker must take
/// this same lock to finish, so it cannot deliver before the node is recorded.
#[cfg(any(native_stubs, test))]
pub(crate) fn add(owner: u32, sim: SavedSim) -> Result<()> {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let registry = models
        .as_mut()
        .filter(|registry| registry.owner == owner)
        .context("the Sim model worker belongs to another world or has stopped")?;
    let (guid, state) = sim.initial_node();
    ensure!(
        !registry.nodes.contains_key(&guid),
        "duplicate Sim model {guid:016X}"
    );
    registry
        .created
        .send(Job {
            sim,
            #[cfg(native_stubs)]
            replacement: None,
        })
        .context("Sim model worker disconnected")?;
    registry.nodes.insert(guid, state);
    Ok(())
}

#[cfg(native_stubs)]
pub(crate) fn copy_node(owner: u32, source: u64, target: u64) -> Result<()> {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let registry = models
        .as_mut()
        .filter(|r| r.owner == owner)
        .context("model world changed")?;
    ensure!(
        !registry.nodes.contains_key(&target),
        "duplicate clone model"
    );
    let state = registry
        .nodes
        .get(&source)
        .context("missing Sim model")?
        .clone();
    if matches!(state, State::Building) {
        let worker = registry.copies.get(&source).copied().unwrap_or(source);
        registry.copies.insert(target, worker);
    }
    registry.nodes.insert(target, state);
    Ok(())
}

fn finish(owner: u32, guid: u64, state: State) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(registry) = models.as_mut().filter(|r| r.owner == owner) else {
        return;
    };
    let nodes = &mut registry.nodes;
    let mut assign = |id: u64| {
        if let Some(node) = nodes.get_mut(&id) {
            if matches!(node, State::Building) {
                *node = state.clone();
            }
        }
    };
    assign(guid);
    #[cfg(native_stubs)]
    registry.copies.retain(|&target, worker| {
        if *worker != guid {
            return true;
        }
        assign(target);
        false
    });
}

/// Captures only selected nodes, in full GUID order. The caller already owns
/// the reader lock and must release it before invoking any external visitor.
pub(crate) fn snapshot<T>(owner: u32, mut select: impl FnMut(u64, &State) -> Option<T>) -> Vec<T> {
    let models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(registry) = models.as_ref().filter(|registry| registry.owner == owner) else {
        return Vec::new();
    };
    registry
        .nodes
        .iter()
        .filter_map(|(&guid, state)| select(guid, state))
        .collect()
}

#[cfg(native_stubs)]
pub(crate) fn pending_any(ids: &[u64]) -> bool {
    let models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    models.as_ref().is_some_and(|registry| {
        ids.iter()
            .any(|id| matches!(registry.nodes.get(id), Some(State::Building)))
    })
}

/// Fetch uniforms per frame, including changes made after mesh upload.
///
/// # Safety
/// A non-null pointer must be writable for one CasMaterialV1.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_cas_material_v1(
    guid: u64,
    frame: u32,
    output: *mut crate::sim_frame::CasMaterialV1,
) -> i32 {
    if output.is_null() {
        return 0;
    }
    let models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(State::Built(model)) = models.as_ref().and_then(|r| r.nodes.get(&guid)) else {
        return 0;
    };
    let Some(parameters) = model
        .cas_material
        .as_ref()
        .filter(|_| model.frame_handle == frame)
    else {
        return 0;
    };
    let value = *parameters.read().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the caller supplied storage for this version of the record.
    unsafe {
        output.write_unaligned(value);
    }
    1
}

/// Borrow the outfit of a loaded Sim without keeping the registry locked
/// while evaluating the character's bone adjustments and animation.
#[cfg(native_stubs)]
pub(crate) fn built_model(owner: u32, guid: u64) -> Option<Arc<Model>> {
    let models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let registry = models.as_ref().filter(|r| r.owner == owner)?;
    match registry.nodes.get(&guid)? {
        State::Built(model) => Some(Arc::clone(model)),
        State::Building | State::Failed => None,
    }
}

/// Cancel only the queued replacement. A restored outfit key alone does not
/// create a second scene node or replace the active geometry.
#[cfg(native_stubs)]
pub(crate) fn abort_delayed(owner: u32, guid: u64) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(registry) = models.as_mut().filter(|registry| registry.owner == owner) {
        registry.delayed.remove(&guid);
    }
}

/// The pool notification is directed to a scene node, never a replacement
/// model or an object which has not joined the scene yet.
#[cfg(native_stubs)]
pub(crate) fn set_in_pool(guid: u64, enabled: bool, height: f32) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(scene) = models.as_mut().filter(|r| r.nodes.contains_key(&guid)) else {
        return;
    };
    if enabled && height.is_finite() {
        scene.pool_surfaces.insert(guid, height);
    } else {
        scene.pool_surfaces.remove(&guid);
    }
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_sim_pool_surface_v1(guid: u64) -> f32 {
    MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|r| r.pool_surfaces.get(&guid))
        .copied()
        .unwrap_or(f32::NAN)
}

#[cfg(all(test, native_stubs))]
#[test]
fn pool_surface_follows_scene_node_lifetime() {
    let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let _receiver = begin(721, [88]);
    set_in_pool(80, true, 13.);
    assert!(oh_sim_pool_surface_v1(80).is_nan());
    set_in_pool(88, true, 1.5);
    assert_eq!(oh_sim_pool_surface_v1(88), 1.5);
    set_in_pool(88, false, 1.5);
    assert!(oh_sim_pool_surface_v1(88).is_nan());
    set_in_pool(88, true, -1.5);
    forget(88);
    assert!(oh_sim_pool_surface_v1(88).is_nan());
    clear(721);
}

/// Drops the node of an object that left the world; its scene node goes with it.
pub(crate) fn forget(guid: u64) {
    if let Some(registry) = MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        registry.nodes.remove(&guid);
        #[cfg(native_stubs)]
        registry.copies.remove(&guid);
        #[cfg(native_stubs)]
        {
            registry.delayed.remove(&guid);
            registry.activating.remove(&guid);
            registry.pool_surfaces.remove(&guid);
        }
    }
}

/// Releases the nodes with the reader that registered them.
pub(crate) fn clear(owner: u32) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    if models
        .as_ref()
        .is_some_and(|registry| registry.owner == owner)
    {
        *models = None;
    }
}

/// Counts nodes still building whose scene type intersects `mask`.
/// A mask of −1 selects all types. OpenHood tracks only Sim nodes.
pub(crate) fn building(mask: u32) -> u32 {
    if mask != u32::MAX && mask & SIM_SCENE_TYPE == 0 {
        return 0;
    }
    MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |registry| {
            registry
                .nodes
                .values()
                .filter(|state| crate::sim_frame::model_node(state.frame_status()).blocks_scene())
                .count() as u32
        })
}

/// An outfit whose parts are queued on the asset workers.
struct Pending {
    guid: u64,
    outfit_bytes: Vec<u8>,
    request: character_assembly::CharacterRequest,
    character: game_character::GameCharacter,
    rig: bool,
    #[cfg(native_stubs)]
    pose: Option<Arc<crate::sim_builder::bones::Pose>>,
}

/// Opens an outfit, resolves its parts and queues their geometry.
fn request(server: &AssetServer, sim: &SavedSim) -> Result<Pending> {
    let key = sim
        .outfit
        .context("the Sim component holds a null outfit key")?;
    #[cfg(native_stubs)]
    let valid_type = crate::sim_builder::user_outfits::is_outfit(key.type_id);
    #[cfg(not(native_stubs))]
    let valid_type = key.type_id == types::SIMO;
    ensure!(valid_type, "invalid outfit key {key}");
    #[cfg(native_stubs)]
    let user = sim
        .bytes
        .is_none()
        .then(|| crate::sim_builder::user_outfits::data(key))
        .flatten();
    #[cfg(not(native_stubs))]
    let user: Option<Arc<[u8]>> = None;
    let installed;
    let bytes = if let Some(bytes) = sim.bytes.as_deref().or(user.as_deref()) {
        bytes
    } else {
        let vfs = server.vfs();
        let entry = vfs
            .get(&key)
            .with_context(|| format!("outfit {key} is absent"))?;
        installed = vfs
            .read(&entry)
            .with_context(|| format!("read outfit {key}"))?;
        installed.as_ref()
    };
    let outfit = sim_presets::parse_simo(bytes).with_context(|| format!("read outfit {key}"))?;
    queue(server, sim.guid, key, outfit, bytes.to_vec())
}

fn queue(
    server: &AssetServer,
    guid: u64,
    key: Tgi,
    outfit: sim_presets::Outfit,
    outfit_bytes: Vec<u8>,
) -> Result<Pending> {
    let character = game_character::from_outfit(server.vfs(), key, outfit)?;
    let rig = character
        .rig_key()
        .is_some_and(|rig| server.vfs().find(&rig).is_some());
    let request = character_assembly::request_installed(server, &character.spec)?;
    // The parts of an outfit also place the bones that things hang on.
    #[cfg(native_stubs)]
    let pose = crate::sim_builder::bones::build(server.vfs(), &character).map(Arc::new);
    Ok(Pending {
        guid,
        outfit_bytes,
        request,
        character,
        rig,
        #[cfg(native_stubs)]
        pose,
    })
}

/// Assembles every saved Sim and marks each node as it finishes.
pub(crate) fn assemble(server: &AssetServer, owner: u32, sims: &[SavedSim]) -> Summary {
    assemble_into(server, sims, |guid, state| finish(owner, guid, state))
}

fn assemble_into(
    server: &AssetServer,
    sims: &[SavedSim],
    mut deliver: impl FnMut(u64, State),
) -> Summary {
    let mut summary = Summary::default();
    let mut pending = Vec::with_capacity(sims.len());
    for sim in sims {
        match request(server, sim) {
            Ok(queued) => pending.push(queued),
            Err(error) => {
                report(sim.guid, &format!("{error:#}"));
                summary.failed += 1;
                deliver(sim.guid, State::Failed);
            }
        }
    }
    drain(pending, &mut summary, deliver);
    summary
}

/// Waits for the queued parts. A model is built when its parts are resolved
/// and at least one mesh is drawable.
fn drain(mut pending: Vec<Pending>, summary: &mut Summary, mut deliver: impl FnMut(u64, State)) {
    while !pending.is_empty() {
        for index in (0..pending.len()).rev() {
            let Some(scene) = pending[index].request.scene() else {
                continue;
            };
            let queued = pending.swap_remove(index);
            let state = if scene.bounds.is_some() {
                summary.built += 1;
                summary.without_rig += usize::from(!queued.rig);
                State::Built(Arc::new(Model {
                    #[cfg(native_stubs)]
                    frame_handle: swap::next_frame_handle(),
                    outfit_bytes: queued.outfit_bytes.into(),
                    character: Arc::new(queued.character),
                    scene: Arc::new(scene),
                    #[cfg(native_stubs)]
                    pose: queued.pose,
                    #[cfg(native_stubs)]
                    cas_material: None,
                }))
            } else {
                report(queued.guid, "no part has a drawable mesh");
                summary.failed += 1;
                State::Failed
            };
            deliver(queued.guid, state);
        }
        if !pending.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn report(guid: u64, reason: &str) {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr().lock(),
        "Sim model {guid:016X} assembly failed: {reason}"
    );
}

/// Starts assembling the saved Sims on their own worker pool.
#[cfg(native_stubs)]
pub(crate) fn start(owner: u32, sims: Vec<SavedSim>) {
    use std::io::Write;
    let guids: Vec<u64> = sims.iter().map(|sim| sim.guid).collect();
    let requests = register(owner, sims.iter().map(SavedSim::initial_node));
    let spawned = std::thread::Builder::new()
        .name("sim-models".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            let server = crate::resources::open_player_vfs().and_then(|vfs| {
                let mut server = AssetServer::new(vfs, WORKERS, BUDGET_BYTES)?;
                character_assembly::register(&mut server)?;
                Ok(server)
            });
            let summary = match &server {
                Ok(server) => assemble(server, owner, &sims),
                Err(error) => {
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "Cannot open the Sim model workers: {error:#}"
                    );
                    for sim in &sims {
                        finish(owner, sim.guid, State::Failed);
                    }
                    Summary {
                        failed: sims.len(),
                        ..Summary::default()
                    }
                }
            };
            let _ = writeln!(
                std::io::stdout().lock(),
                "BOOT_STAGE\tAssembled saved Sim models ({} built, {} failed, {} without rig) in {} ms",
                summary.built,
                summary.failed,
                summary.without_rig,
                started.elapsed().as_millis()
            );
            drop(sims);
            // Clearing the reader drops its only Sender. A late completion
            // can never recreate a node removed by rollback or destruction.
            for job in requests {
                if job.replacement.is_some() {
                    swap::build(job, server.as_ref().ok());
                    continue;
                }
                let sim = job.sim;
                let active = MODELS.lock().unwrap_or_else(PoisonError::into_inner)
                    .as_ref().is_some_and(|r| r.owner == owner && r.nodes.contains_key(&sim.guid));
                if active {
                    if let Ok(server) = &server {
                        assemble(server, owner, &[sim]);
                    } else {
                        finish(owner, sim.guid, State::Failed);
                    }
                }
            }
        });
    if spawned.is_err() {
        for guid in guids {
            finish(owner, guid, State::Failed);
        }
    }
}

#[cfg(native_stubs)]
const WORKERS: usize = 3;
#[cfg(native_stubs)]
const BUDGET_BYTES: usize = 256 * 1024 * 1024;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::sim_presets::{Appearance, Outfit, OutfitPart};
    use oh_vfs::{Source, Vfs};

    const fn key(type_id: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            group: 0,
            instance,
        }
    }

    #[cfg(native_stubs)]
    #[test]
    fn pending_copies_share_an_initial_result_after_the_original_is_released() -> Result<()> {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let _requests = begin(58, [1]);
        copy_node(58, 1, 2)?;
        copy_node(58, 2, 3)?;
        assert!(copy_node(59, 1, 4).is_err());
        forget(1);
        forget(2);
        finish(58, 1, State::Failed);
        assert_eq!(
            snapshot(58, |id, s| Some((id, s.frame_status()))),
            [(3, crate::sim_frame::FAILED)]
        );
        clear(58);
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn abort_releases_only_the_staged_model_in_the_owning_world() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        begin(55, [1, 2]);
        finish(55, 1, State::Failed);
        let delayed = || {
            MODELS
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .delayed
                .keys()
                .copied()
                .collect::<Vec<_>>()
        };
        MODELS.lock().unwrap().as_mut().unwrap().delayed.extend([
            (1, swap::Replacement::default()),
            (2, swap::Replacement::default()),
        ]);
        abort_delayed(54, 1);
        assert_eq!(delayed(), [1, 2]);
        abort_delayed(55, 1);
        abort_delayed(55, 1);
        assert_eq!(delayed(), [2]);
        assert_eq!(
            snapshot(55, |id, s| Some((id, s.frame_status()))),
            [
                (1, crate::sim_frame::FAILED),
                (2, crate::sim_frame::BUILDING)
            ]
        );
        forget(2);
        assert!(delayed().is_empty());
        clear(55);
    }

    #[test]
    fn creating_a_sim_keeps_the_world_and_cancelled_work_cannot_reappear() -> Result<()> {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let requests = begin(25, [1]);
        let sim = || SavedSim {
            guid: 2,
            outfit: Some(key(types::SIMO, 3)),
            bytes: None,
        };
        assert!(add(24, sim()).is_err());
        add(25, sim())?;
        assert!(add(25, sim()).is_err());
        assert_eq!(snapshot(25, |guid, _| Some(guid)), [1, 2]);
        let request = requests.try_recv()?.sim;
        assert_eq!(request.guid, 2);
        assert!(requests.try_recv().is_err());
        forget(request.guid);
        finish(25, request.guid, State::Failed);
        assert_eq!(snapshot(25, |guid, _| Some(guid)), [1]);
        drop(requests);
        assert!(add(25, sim()).is_err());
        assert_eq!(building(SIM_SCENE_TYPE), 1);
        clear(25);
        Ok(())
    }

    #[test]
    fn a_null_outfit_has_no_active_request_before_the_worker_runs() -> Result<()> {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let unassigned = |guid| SavedSim {
            guid,
            outfit: None,
            bytes: None,
        };
        let sims = [unassigned(1)];
        let requests = register(26, sims.iter().map(SavedSim::initial_node));
        add(26, unassigned(2))?;
        assert_eq!(building(SIM_SCENE_TYPE), 0);
        assert_eq!(
            snapshot(26, |_, state| Some(state.frame_status())),
            [crate::sim_frame::FAILED; 2]
        );
        drop(requests);
        clear(26);
        Ok(())
    }

    #[test]
    fn finished_and_failed_nodes_release_the_scene_wait_without_losing_the_failure() {
        use crate::sim_frame::{model_node, BUILDING, FAILED};
        use oh_world::lot_detail::PrimaryModel;

        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        begin(7, [1, 2, 3]);
        assert_eq!(building(SIM_SCENE_TYPE), 3);
        assert_eq!(building(u32::MAX), 3);
        assert_eq!(building(0x0100_0000), 0, "object nodes are not modelled");
        forget(1);
        finish(7, 2, State::Failed);
        assert_eq!(
            building(SIM_SCENE_TYPE),
            1,
            "only the active request blocks"
        );
        assert_eq!(building(u32::MAX), 1);
        assert_eq!(
            snapshot(7, |guid, state| {
                let status = state.frame_status();
                Some((guid, status, model_node(status).primary))
            }),
            [
                (2, FAILED, None),
                (3, BUILDING, Some(PrimaryModel::Loading)),
            ],
            "a failed assembly is reported without assigning a primary resource"
        );
        finish(8, 3, State::Failed);
        assert_eq!(
            snapshot(7, |guid, state| matches!(state, State::Building)
                .then_some(guid)),
            [3],
            "another reader cannot finish"
        );
        forget(2);
        forget(3);
        assert_eq!(building(SIM_SCENE_TYPE), 0);
        clear(8);
        begin(9, [4]);
        clear(7);
        assert_eq!(
            building(SIM_SCENE_TYPE),
            1,
            "an old reader keeps the new nodes"
        );
        clear(9);
        assert_eq!(building(SIM_SCENE_TYPE), 0);
    }

    #[test]
    fn saved_outfit_builds_from_installed_geometry() -> Result<()> {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let root = tempfile::tempdir()?;
        let package = root.path().join("parts.package");
        let face = key(types::CASP, 1);
        let missing = key(types::CASP, 2);
        let mut writer = PackageWriter::new();
        writer.add(face, &part_bytes(3, key(types::GEOM, 1)), false)?;
        writer.add(missing, &part_bytes(5, key(types::GEOM, 2)), false)?;
        writer.add(key(types::GEOM, 1), &mesh_bytes(), false)?;
        std::fs::write(&package, writer.finish()?)?;
        let vfs = Vfs::with_cache(vec![Source::new(package, 0)], &root.path().join("idx"))?;
        let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
        character_assembly::register(&mut server)?;

        let simo = key(types::SIMO, 10);
        let sims = [
            SavedSim {
                guid: 1,
                outfit: Some(simo),
                bytes: None,
            },
            SavedSim {
                guid: 2,
                outfit: None,
                bytes: None,
            },
            SavedSim {
                guid: 3,
                outfit: Some(key(types::GEOM, 1)),
                bytes: Some(Vec::new()),
            },
        ];
        begin(11, [1, 2, 3, 4, 5]);
        let summary = assemble(&server, 11, &sims);
        assert_eq!(summary.failed, 3, "absent, null and mistyped outfits fail");
        assert_eq!(
            building(SIM_SCENE_TYPE),
            2,
            "the other two requests are active"
        );

        let queued = [(4, vec![face, missing]), (5, vec![missing])]
            .into_iter()
            .map(|(guid, parts)| {
                queue(
                    &server,
                    guid,
                    simo,
                    outfit(parts),
                    21u32.to_le_bytes().to_vec(),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let mut summary = Summary::default();
        drain(queued, &mut summary, |guid, state| finish(11, guid, state));
        assert_eq!(
            summary,
            Summary {
                built: 1,
                failed: 1,
                without_rig: 1,
            },
            "a face mesh builds the first Sim; the second has no drawable part"
        );
        assert_eq!(building(SIM_SCENE_TYPE), 0, "all five requests have ended");
        drop(server);
        assert!(snapshot(12, |guid, _| Some(guid)).is_empty());
        let mut available = snapshot(11, |guid, state| match state {
            State::Built(model) => Some((guid, Arc::clone(model))),
            _ => None,
        });
        assert_eq!(available.len(), 1);
        let (guid, model) = available.pop().unwrap();
        assert_eq!(guid, 4);
        forget(guid);
        assert!(!snapshot(11, |guid, _| Some(guid)).contains(&guid));
        clear(11);
        assert_eq!(model.character.outfit_key, simo);
        let mesh = model.scene.parts[0]
            .meshes()
            .next()
            .context("retained mesh")?;
        assert_eq!(mesh.positions[1], [1., 0., 0.]);
        assert_eq!(mesh.indices, [0, 1, 2]);
        let vfs = Vfs::with_cache(
            vec![Source::new(root.path().join("parts.package"), 0)],
            &root.path().join("idx"),
        )?;
        visit_retained_model(model, &vfs)?;
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn the_parts_of_a_saved_outfit_place_the_bones_things_hang_on() -> Result<()> {
        let root = tempfile::tempdir()?;
        let package = root.path().join("parts.package");
        let (body, bond) = (key(types::CASP, 1), key(types::BONE_DELTA, 1));
        let rig = key(types::RIG, 15_012_745_806_786_706_619);
        let mut writer = PackageWriter::new();
        // The part has a mesh, and its last links name the bone table.
        let mut part = part_bytes(5, key(types::GEOM, 1));
        let bones = part.len() - 17 - 2;
        part.splice(bones..=bones, [1, 1]);
        part[4] += 1;
        part[bones + 3] = 2;
        part.extend(bond.instance.to_le_bytes());
        words(&mut part, &[bond.group, bond.type_id]);
        writer.add(body, &part, false)?;
        writer.add(key(types::GEOM, 1), &mesh_bytes(), false)?;
        // Bone 3 rests at (1, 0.5, 0).
        writer.add(rig, &crate::saved_native_reader::look_target_rig(), false)?;
        let mut table = Vec::new();
        words(
            &mut table,
            &[3, 1, 0, 0, 1, 1, 0, types::BONE_DELTA, 0, 44, 52],
        );
        words(&mut table, &[1, 1, 3]);
        let moved = [1f32, 0.25, 0.5];
        table.extend(moved.into_iter().chain([0.; 7]).flat_map(f32::to_le_bytes));
        writer.add(bond, &table, false)?;
        std::fs::write(&package, writer.finish()?)?;
        let vfs = Vfs::with_cache(vec![Source::new(package, 0)], &root.path().join("idx"))?;
        let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
        character_assembly::register(&mut server)?;

        let queued = queue(
            &server,
            1,
            key(types::SIMO, 2),
            outfit(vec![body]),
            Vec::new(),
        )?;
        let mut built = None;
        drain(vec![queued], &mut Summary::default(), |_, state| {
            built = Some(state)
        });
        let Some(State::Built(model)) = built else {
            anyhow::bail!("the model is not built");
        };
        assert_eq!(model.rig(None), Some(rig));
        let offsets: Vec<_> = model
            .adjustments(server.vfs())
            .into_iter()
            .map(|item| (item.delta.hash, item.weight, item.delta.translation))
            .collect();
        assert_eq!(offsets, [(3, 1., [0., -0.25, 0.5])]);
        Ok(())
    }

    #[allow(unsafe_code)]
    fn visit_retained_model(model: Arc<Model>, vfs: &Vfs) -> Result<()> {
        use crate::sim_frame::{
            publish::{visit_nodes, Node, Sink},
            JointRotationV1, JointTranslationV1, SimActorV2, SimActorV3, SimActorV4, SimActorV5,
            SimActorV6, SimActorV7, SimIkTargetV1, SimSampleV1, READY,
        };
        use std::ffi::c_void;
        #[derive(Default)]
        struct Visits {
            seen: Vec<(u64, u32, u32, u64)>,
            uploads: Vec<(u32, usize, usize)>,
            outfit: Vec<u8>,
            rotations: Vec<JointRotationV1>,
            translations: Vec<JointTranslationV1>,
            opacities: Vec<f32>,
            ghosts: Vec<([u32; 2], f32)>,
            ik_targets: Vec<SimIkTargetV1>,
            occults: Vec<u32>,
        }
        extern "system" fn cached(_: *mut c_void, _: u64, _: u32) -> i32 {
            0
        }
        extern "system" fn sink(ctx: *mut c_void, actor: *const SimActorV2) {
            // SAFETY: visit_nodes calls synchronously with this test's private context,
            // a single sample and the retained one-mesh model whenever requested.
            unsafe {
                let state = &mut *ctx.cast::<Visits>();
                let actor = &*actor;
                let sample = &*actor.samples.data;
                state
                    .seen
                    .push((actor.guid, actor.handle, actor.status, sample.clip_instance));
                if let Some(model) = actor.model.as_ref() {
                    let mesh = &*model.meshes.data;
                    let bytes = &model.outfit_bytes;
                    state
                        .outfit
                        .extend_from_slice(std::slice::from_raw_parts(bytes.data, bytes.len));
                    state
                        .uploads
                        .push((mesh.category, mesh.positions.len, mesh.indices.len));
                }
            }
        }
        extern "system" fn live(ctx: *mut c_void, frame: *const SimActorV3) {
            // SAFETY: visit_nodes lends the frame and its rotation slice for this call.
            unsafe {
                let frame = &*frame;
                sink(ctx, &frame.base);
                let changes = &frame.rotations;
                (*ctx.cast::<Visits>())
                    .rotations
                    .extend_from_slice(std::slice::from_raw_parts(changes.data, changes.len));
            }
        }
        extern "system" fn complete(ctx: *mut c_void, frame: *const SimActorV4) {
            // SAFETY: visit_nodes borrows all three records and slices for this call.
            unsafe {
                let frame = &*frame;
                live(ctx, &frame.base);
                let changes = &frame.translations;
                (*ctx.cast::<Visits>())
                    .translations
                    .extend_from_slice(std::slice::from_raw_parts(changes.data, changes.len));
            }
        }
        extern "system" fn faded(ctx: *mut c_void, frame: *const SimActorV5) {
            // SAFETY: visit_nodes borrows the record and its prefix for this call.
            unsafe {
                complete(ctx, &(*frame).base);
                (*ctx.cast::<Visits>()).opacities.push((*frame).opacity);
            }
        }
        extern "system" fn ghostly(ctx: *mut c_void, frame: *const SimActorV6) {
            // SAFETY: visit_nodes borrows the record and its prefix for this call.
            unsafe {
                let frame = &*frame;
                faded(ctx, &frame.base);
                (*ctx.cast::<Visits>())
                    .ghosts
                    .push((frame.ghost, frame.shader_seconds));
            }
        }
        extern "system" fn occult(ctx: *mut c_void, frame: *const SimActorV7) {
            // SAFETY: visit_nodes borrows the record and its prefix for this call.
            unsafe {
                let frame = &*frame;
                ghostly(ctx, &frame.base);
                let targets = &frame.ik_targets;
                let state = &mut *ctx.cast::<Visits>();
                state
                    .ik_targets
                    .extend_from_slice(std::slice::from_raw_parts(targets.data, targets.len));
                state.occults.push(frame.occult);
            }
        }
        let first = JointRotationV1 {
            index: 0,
            rotation: [0., 1., 0., 0.],
        };
        let second = JointRotationV1 {
            index: 0,
            rotation: [0., 0., 1., 0.],
        };
        let start = JointTranslationV1 {
            index: 0,
            translation: [1., 2., 3.],
        };
        let end = JointTranslationV1 {
            index: 0,
            translation: [2., 1., 3.],
        };
        let mut nodes = [Node {
            guid: 0x1_0000_0004,
            handle: 7,
            level: -1,
            world: Some([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [3., 4., 5.]]),
            state: State::Built(model),
            samples: Arc::from([SimSampleV1 {
                clip_instance: 23,
                weight: 1.,
                ..Default::default()
            }]),
            rotations: Arc::from([first]),
            translations: Arc::from([start]),
            rig: Some(key(types::RIG, 23)),
            opacity: 0.5,
            ghost: [5, 0x2010],
            ik_targets: Arc::default(),
            occult: 0,
        }];
        let mut visits = Visits::default();
        let context = std::ptr::from_mut(&mut visits).cast();
        assert_eq!(
            visit_nodes(&nodes, || Ok(vfs), None, Sink::V2(sink), context)?,
            1
        );
        assert_eq!(
            visit_nodes(
                &nodes,
                || unreachable!(),
                Some(cached),
                Sink::V2(sink),
                context
            )?,
            1
        );
        assert_eq!(visits.seen, [(0x1_0000_0004, 7, READY, 23); 2]);
        assert_eq!(visits.uploads, [(3, 3, 3)]);
        assert_eq!(visits.outfit, 21u32.to_le_bytes());
        assert!(visits.rotations.is_empty());
        let mut visits = Visits::default();
        let context = std::ptr::from_mut(&mut visits).cast();
        assert_eq!(
            visit_nodes(&nodes, || Ok(vfs), None, Sink::V3(live), context)?,
            1
        );
        nodes[0].rotations = Arc::from([second]);
        assert_eq!(
            visit_nodes(
                &nodes,
                || unreachable!(),
                Some(cached),
                Sink::V3(live),
                context
            )?,
            1
        );
        assert_eq!(visits.seen, [(0x1_0000_0004, 7, READY, 23); 2]);
        assert_eq!(visits.uploads, [(3, 3, 3)]);
        assert_eq!(visits.rotations, [first, second]);
        assert!(visits.translations.is_empty());
        let mut visits = Visits::default();
        let context = std::ptr::from_mut(&mut visits).cast();
        assert_eq!(
            visit_nodes(&nodes, || Ok(vfs), None, Sink::V4(complete), context)?,
            1
        );
        nodes[0].translations = Arc::from([end]);
        assert_eq!(
            visit_nodes(
                &nodes,
                || unreachable!(),
                Some(cached),
                Sink::V4(complete),
                context
            )?,
            1
        );
        assert_eq!(visits.seen, [(0x1_0000_0004, 7, READY, 23); 2]);
        assert_eq!(visits.uploads, [(3, 3, 3)]);
        assert_eq!(visits.rotations, [second; 2]);
        assert_eq!(visits.translations, [start, end]);
        let mut visits = Visits::default();
        let context = std::ptr::from_mut(&mut visits).cast();
        let target = SimIkTargetV1 {
            chain: 5,
            ..Default::default()
        };
        nodes[0].ik_targets = Arc::from([target]);
        nodes[0].occult = 9;
        let mut visit = |opacity, sink| {
            nodes[0].opacity = opacity;
            visit_nodes(&nodes, || Ok(vfs), None, sink, context)
        };
        assert_eq!(visit(0.5, Sink::V5(faded))?, 1);
        assert_eq!(visit(0., Sink::V5(faded))?, 1);
        // Earlier records cannot say that a Sim is transparent.
        assert_eq!(visit(0., Sink::V4(complete))?, 0);
        assert_eq!(visit(0.5, Sink::V6(ghostly, 7.5))?, 1);
        assert_eq!(visit(0., Sink::V6(ghostly, 8.))?, 1);
        assert_eq!(visit(0., Sink::V7(occult, 9.))?, 1);
        assert_eq!(visits.opacities, [0.5, 0., 0.5, 0., 0.]);
        let look = [5, 0x2010];
        assert_eq!(visits.ghosts, [(look, 7.5), (look, 8.), (look, 9.)]);
        assert_eq!(visits.ik_targets, [target]);
        assert_eq!(visits.occults, [9]);
        assert_eq!(visits.translations, [end; 5]);
        // A model that cannot be sent leaves its Sim and the others in the frame.
        let State::Built(good) = &nodes[0].state else {
            unreachable!()
        };
        let mut broken = Model::clone(good);
        broken.scene = Arc::new(character_assembly::CharacterScene {
            parts: Vec::new(),
            bounds: None,
            issues: Vec::new(),
            usable: true,
        });
        let good = std::mem::replace(&mut nodes[0].state, State::Built(Arc::new(broken)));
        let [bad] = nodes;
        let whole = Node {
            guid: 5,
            handle: 8,
            level: bad.level,
            world: bad.world,
            state: good,
            samples: bad.samples.clone(),
            rotations: bad.rotations.clone(),
            translations: bad.translations.clone(),
            rig: bad.rig,
            opacity: 1.,
            ghost: [0; 2],
            ik_targets: Arc::default(),
            occult: 0,
        };
        let mut visits = Visits::default();
        let context = std::ptr::from_mut(&mut visits).cast();
        let nodes = [bad, whole];
        assert_eq!(
            visit_nodes(&nodes, || Ok(vfs), None, Sink::V2(sink), context)?,
            1
        );
        assert_eq!(visits.seen, [(5, 8, READY, 23)]);
        let mut visits = Visits::default();
        let context = std::ptr::from_mut(&mut visits).cast();
        assert_eq!(
            visit_nodes(&nodes, || Ok(vfs), None, Sink::V5(faded), context)?,
            2
        );
        let both = [(0x1_0000_0004, 7, READY, 23), (5, 8, READY, 23)];
        assert_eq!(visits.seen, both);
        assert_eq!(visits.uploads, [(3, 3, 3)]);
        Ok(())
    }

    #[test]
    fn staging_reads_outfits_without_a_mounted_world() -> Result<()> {
        let world = crate::save_resource_scope::tests::sim_service_world()?;
        let outfit = key(types::SIMO, 0x579A_1760_AF38_8E0A);
        let sims = saved_sims(
            &world,
            [(1, Some(outfit)), (2, Some(key(types::SIMO, 9))), (3, None)],
        );
        assert_eq!(sims.len(), 3);
        let bytes = sims[0].bytes.as_deref().context("outfit bytes")?;
        assert_eq!(&bytes[..4], &21u32.to_le_bytes());
        assert!(sims[1].bytes.is_none());
        assert!(sims[2].bytes.is_none());
        Ok(())
    }

    fn outfit(parts: Vec<Tgi>) -> Outfit {
        Outfit {
            version: 21,
            uniform_components: u64::MAX,
            appearance: Appearance {
                age: 0x20,
                gender: 1,
                species: Some(0x100),
                body_weights: None,
                morph_d: None,
                skin_tone: None,
                skin_tone_position: None,
                hair_tone: None,
                hair_colors: None,
                muscle: None,
                breast: None,
                num_curls: None,
                curl_pixel_radius: None,
                fur_map: None,
            },
            parts: parts
                .into_iter()
                .map(|key| OutfitPart {
                    key: Some(key),
                    category: None,
                    material_pairs: Vec::new(),
                })
                .collect(),
            face_blends: Vec::new(),
            xml: Vec::new(),
            binary_presets: Vec::new(),
            preset_keys: Vec::new(),
            dependencies: Vec::new(),
        }
    }

    fn part_bytes(category: u32, visual: Tgi) -> Vec<u8> {
        let mut body = Vec::new();
        words(&mut body, &[1, 1]);
        body.extend([b'X', 0]);
        words(&mut body, &[0]);
        body.extend([0; 6]);
        words(&mut body, &[category, 0, 0, 0]);
        body.extend([255; 6]);
        words(&mut body, &[0]);
        body.extend([1, 0]);
        body.extend([0; 7]);
        let mut record = Vec::new();
        words(&mut record, &[18, body.len() as u32]);
        record.extend(body);
        record.push(1);
        record.extend(visual.instance.to_le_bytes());
        words(&mut record, &[visual.group, visual.type_id]);
        record
    }

    fn mesh_bytes() -> Vec<u8> {
        let mut body = Vec::new();
        words(&mut body, &[0, 0, 0, 0, 3, 3, 1, 1]);
        body.push(12);
        words(&mut body, &[10, 4]);
        body.push(4);
        words(&mut body, &[2, 1]);
        body.push(12);
        for (id, point) in [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
            .into_iter()
            .enumerate()
        {
            body.extend(point.into_iter().flat_map(f32::to_le_bytes));
            words(&mut body, &[101 + id as u32]);
            body.extend([0f32, 0., 1.].into_iter().flat_map(f32::to_le_bytes));
        }
        words(&mut body, &[1]);
        body.push(2);
        words(&mut body, &[3]);
        body.extend([0u16, 1, 2].into_iter().flat_map(u16::to_le_bytes));
        words(&mut body, &[0, 0]);
        let mut record = b"GEOM".to_vec();
        words(&mut record, &[5, body.len() as u32]);
        record.extend(body);
        record
    }

    fn words(bytes: &mut Vec<u8>, values: &[u32]) {
        bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
    }

    pub(crate) fn outfit_package(simo: Tgi) -> Result<Vec<u8>> {
        let face = key(types::CASP, 5);
        let mesh = key(types::GEOM, 6);
        // Version 7 holds a part's full TGI inline.
        let mut bytes = Vec::new();
        words(&mut bytes, &[7, 0, 0, 0, 0x20, 1, 0]);
        bytes.extend([0; 40]);
        bytes.push(1);
        words(&mut bytes, &[face.type_id, face.group]);
        bytes.extend(face.instance.to_le_bytes());
        bytes.push(0);
        words(&mut bytes, &[0]); // Empty inline preset.
        bytes.extend(0u16.to_le_bytes());
        let mut writer = PackageWriter::new();
        writer.add(simo, &bytes, true)?;
        writer.add(face, &part_bytes(3, mesh), false)?;
        writer.add(mesh, &mesh_bytes(), false)?;
        Ok(writer.finish()?)
    }

    #[test]
    fn missing_saved_outfit_uses_the_exact_installed_simo() -> Result<()> {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let root = tempfile::tempdir()?;
        let package = root.path().join("outfit.package");
        let simo = key(types::SIMO, 4);
        std::fs::write(&package, outfit_package(simo)?)?;
        let vfs = Vfs::with_cache(vec![Source::new(package, 0)], &root.path().join("idx"))?;
        let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
        character_assembly::register(&mut server)?;

        let sim = |guid, outfit, bytes| SavedSim {
            guid,
            outfit: Some(outfit),
            bytes,
        };
        let sims = [
            sim(1, simo, None),
            sim(2, Tgi { group: 1, ..simo }, None),
            sim(3, simo, Some(vec![0])),
        ];
        begin(12, [1, 2, 3]);
        let summary = assemble(&server, 12, &sims);
        assert_eq!(summary.built, 1);
        assert_eq!(summary.failed, 2, "wrong group and corrupt saved outfit");
        assert_eq!(building(SIM_SCENE_TYPE), 0);
        clear(12);
        Ok(())
    }
}
