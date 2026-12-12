//! Builds the models of the saved Sims and reports which Sim scene nodes
//! are still building to the scene readiness wait.
//!
//! The rules are described in `docs/scriptcore/GameUtils.md`, section
//! "Сборка моделей Sim и готовность сцены".

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use oh_assets::{character_assembly, game_character, AssetServer};
use oh_dbpf::Tgi;
use oh_formats::{sim_presets, types};

/// Scene type of a Sim's model node (`SceneMaskFlags.Sim`), set by the Sim
/// component through the Model component's scene type (`0x9509D0`, `0x94A2B0`).
pub(crate) const SIM_SCENE_TYPE: u32 = 0x0020_0000;

/// Outcome of a node's model, as the model node's validation sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    /// No model assigned yet: the node keeps flag `2` (`0x6F7B40`).
    Building,
    Built,
    /// The model could not be assembled; like an unassigned one it never clears flag `2`.
    Failed,
}

struct Registry {
    owner: u32,
    nodes: HashMap<u64, State>,
}

static MODELS: Mutex<Option<Registry>> = Mutex::new(None);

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

/// Registers every saved Sim node of the reader `owner` as building.
pub(crate) fn begin(owner: u32, guids: impl IntoIterator<Item = u64>) {
    let nodes = guids
        .into_iter()
        .map(|guid| (guid, State::Building))
        .collect();
    *MODELS.lock().unwrap_or_else(PoisonError::into_inner) = Some(Registry { owner, nodes });
}

fn finish(owner: u32, guid: u64, built: bool) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(node) = models
        .as_mut()
        .filter(|registry| registry.owner == owner)
        .and_then(|registry| registry.nodes.get_mut(&guid))
    {
        *node = if built { State::Built } else { State::Failed };
    }
}

/// Drops the node of an object that left the world; its scene node goes with it.
pub(crate) fn forget(guid: u64) {
    if let Some(registry) = MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        registry.nodes.remove(&guid);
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

/// Scene nodes whose type intersects `mask` (−1 matches any type) and whose
/// model is still building, as the renderer counts them (`0x6F3DC0`).
/// OpenHood models only the Sim nodes.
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
                .filter(|state| **state != State::Built)
                .count() as u32
        })
}

/// An outfit whose parts are queued on the asset workers.
struct Pending {
    guid: u64,
    request: character_assembly::CharacterRequest,
    rig: bool,
}

/// Opens an outfit, resolves its parts and queues their geometry.
fn request(server: &AssetServer, sim: &SavedSim) -> Result<Pending> {
    let key = sim
        .outfit
        .context("the Sim component holds a null outfit key")?;
    ensure!(key.type_id == types::SIMO, "outfit key {key} is not a SIMO");
    let installed;
    let bytes = if let Some(bytes) = sim.bytes.as_deref() {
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
    queue(server, sim.guid, key, outfit)
}

fn queue(
    server: &AssetServer,
    guid: u64,
    key: Tgi,
    outfit: sim_presets::Outfit,
) -> Result<Pending> {
    let character = game_character::from_outfit(server.vfs(), key, outfit)?;
    let rig = character
        .rig_key()
        .is_some_and(|rig| server.vfs().get(&rig).is_some());
    let request = character_assembly::request_installed(server, &character.spec)?;
    Ok(Pending { guid, request, rig })
}

/// Assembles every saved Sim and marks each node as it finishes.
pub(crate) fn assemble(server: &AssetServer, owner: u32, sims: &[SavedSim]) -> Summary {
    let mut summary = Summary::default();
    let mut pending = Vec::with_capacity(sims.len());
    for sim in sims {
        match request(server, sim) {
            Ok(queued) => pending.push(queued),
            Err(error) => {
                report(sim.guid, &format!("{error:#}"));
                summary.failed += 1;
                finish(owner, sim.guid, false);
            }
        }
    }
    drain(owner, pending, &mut summary);
    summary
}

/// Waits for the queued parts. A model is built when its parts are resolved
/// and at least one mesh is drawable.
fn drain(owner: u32, mut pending: Vec<Pending>, summary: &mut Summary) {
    while !pending.is_empty() {
        pending.retain(|queued| {
            let Some(scene) = queued.request.scene() else {
                return true;
            };
            let built = scene.bounds.is_some();
            if built {
                summary.built += 1;
                summary.without_rig += usize::from(!queued.rig);
            } else {
                report(queued.guid, "no part has a drawable mesh");
                summary.failed += 1;
            }
            finish(owner, queued.guid, built);
            false
        });
        if !pending.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn report(guid: u64, reason: &str) {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr().lock(),
        "Sim model {guid:016X} stays building: {reason}"
    );
}

/// Starts assembling the saved Sims on their own worker pool.
#[cfg(native_stubs)]
pub(crate) fn start(owner: u32, sims: Vec<SavedSim>) {
    use std::io::Write;
    let guids: Vec<u64> = sims.iter().map(|sim| sim.guid).collect();
    begin(owner, guids.iter().copied());
    let spawned = std::thread::Builder::new()
        .name("sim-models".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            let server = crate::resources::open_player_vfs().and_then(|vfs| {
                let mut server = AssetServer::new(vfs, WORKERS, BUDGET_BYTES)?;
                character_assembly::register(&mut server)?;
                Ok(server)
            });
            let summary = match server {
                Ok(server) => assemble(&server, owner, &sims),
                Err(error) => {
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "Cannot open the Sim model workers: {error:#}"
                    );
                    for sim in &sims {
                        finish(owner, sim.guid, false);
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
        });
    if spawned.is_err() {
        for guid in guids {
            finish(owner, guid, false);
        }
    }
}

#[cfg(native_stubs)]
const WORKERS: usize = 3;
#[cfg(native_stubs)]
const BUDGET_BYTES: usize = 256 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::sim_presets::{Appearance, Outfit, OutfitPart};
    use oh_vfs::{Source, Vfs};

    // The registry is global; tests that touch it run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    const fn key(type_id: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            group: 0,
            instance,
        }
    }

    #[test]
    fn only_built_sim_nodes_leave_the_building_count() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        begin(7, [1, 2, 3]);
        assert_eq!(building(SIM_SCENE_TYPE), 3);
        assert_eq!(building(u32::MAX), 3);
        assert_eq!(building(0x0100_0000), 0, "object nodes are not modelled");
        finish(7, 1, true);
        finish(7, 2, false);
        assert_eq!(building(SIM_SCENE_TYPE), 2, "a failed model never clears");
        finish(8, 3, true);
        assert_eq!(building(SIM_SCENE_TYPE), 2, "another reader cannot finish");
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
        assert_eq!(building(SIM_SCENE_TYPE), 5);

        let queued = [(4, vec![face, missing]), (5, vec![missing])]
            .into_iter()
            .map(|(guid, parts)| queue(&server, guid, simo, outfit(parts)))
            .collect::<Result<Vec<_>>>()?;
        let mut summary = Summary::default();
        drain(11, queued, &mut summary);
        assert_eq!(
            summary,
            Summary {
                built: 1,
                failed: 1,
                without_rig: 1,
            },
            "a face mesh builds the first Sim; the second has no drawable part"
        );
        assert_eq!(building(SIM_SCENE_TYPE), 4);
        clear(11);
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
            appearance: Appearance {
                age: 0x20,
                gender: 1,
                species: Some(0x100),
                body_weights: None,
                skin_tone: None,
                skin_tone_position: None,
                hair_tone: None,
                hair_colors: None,
                muscle: None,
                breast: None,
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

    #[test]
    fn missing_saved_outfit_uses_the_exact_installed_simo() -> Result<()> {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let root = tempfile::tempdir()?;
        let package = root.path().join("outfit.package");
        let simo = key(types::SIMO, 4);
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
        words(&mut bytes, &[3]);
        bytes.extend(0u16.to_le_bytes());
        let mut writer = PackageWriter::new();
        writer.add(simo, &bytes, true)?;
        writer.add(face, &part_bytes(3, mesh), false)?;
        writer.add(mesh, &mesh_bytes(), false)?;
        std::fs::write(&package, writer.finish()?)?;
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
        assert_eq!(building(SIM_SCENE_TYPE), 2);
        clear(12);
        Ok(())
    }
}
