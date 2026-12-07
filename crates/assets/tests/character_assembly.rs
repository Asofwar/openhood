use std::{
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

use oh_assets::{
    character::{CharacterSpec, PartSelection},
    character_assembly::{register, request, AssemblyIssue, CharacterRequest, CharacterScene},
    AssetServer, AssetState, LoadedAsset,
};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;
use oh_vfs::{Source, Vfs};

const HEAD: Tgi = key(types::CASP, 1);
const TOP: Tgi = key(types::CASP, 2);
const BOTTOM: Tgi = key(types::CASP, 3);
const BODY: Tgi = key(types::CASP, 4);
const HAIR: Tgi = key(types::CASP, 5);
const ACCESSORY: Tgi = key(types::CASP, 6);
const BROKEN_HEAD: Tgi = key(types::CASP, 7);

#[test]
fn concurrent_outfits_share_parts_and_preserve_seams_and_ranges() -> anyhow::Result<()> {
    let (_root, mut server) = fixture()?;
    let (started, worker_started) = mpsc::channel();
    let (release, worker_release) = mpsc::channel();
    let worker_release = Mutex::new(worker_release);
    server.register(move |_, _| {
        started.send(())?;
        worker_release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))?;
        Ok(LoadedAsset::new((), 0))
    })?;
    let gate = server.load::<()>(key(0, 1));
    worker_started.recv_timeout(Duration::from_secs(3))?;
    let separate = request(&server, &preset(&[HEAD, BOTTOM, TOP, ACCESSORY, HAIR]), 0)?;
    let whole = request(&server, &preset(&[HEAD, BOTTOM, TOP, ACCESSORY, BODY]), 0)?;
    assert!(matches!(gate.state(), AssetState::Loading));
    assert!(separate.scene().is_none() && whole.scene().is_none());
    assert_eq!(server.metrics().pending, 7);
    release.send(())?;
    let separate = finish(&separate);
    let whole = finish(&whole);
    assert!(
        separate.usable && whole.usable,
        "{:?} {:?}",
        separate.issues,
        whole.issues
    );
    assert_eq!(keys(&separate), [TOP, BOTTOM, HEAD, ACCESSORY]);
    assert_eq!(keys(&whole), [BODY, HEAD, ACCESSORY]);
    assert_eq!(separate.parts[0].lod, Some(1));
    assert!(separate.issues.iter().any(|issue| matches!(
        issue,
        AssemblyIssue::LodFallback {
            part: TOP,
            requested: 0,
            selected: Some(1)
        }
    )));
    assert!(separate
        .issues
        .iter()
        .any(|issue| matches!(issue, AssemblyIssue::PartUnavailable { part: HAIR, .. })));
    assert!(whole.issues.iter().any(|issue| matches!(
        issue,
        AssemblyIssue::Conflict {
            part: TOP,
            selected: BODY
        }
    )));
    let upper = separate.parts[0].meshes().next().unwrap();
    let lower = separate.parts[1].meshes().next().unwrap();
    assert_eq!(upper.positions[0], lower.positions[2]);
    assert_eq!(separate.parts[0].index_range, 0..3);
    assert_eq!(separate.parts[1].index_range, 3..6);
    assert_eq!(separate.parts[2].vertex_range, 6..9);
    assert_eq!(upper.vertex_ids.as_deref(), Some(&[101, 102, 103][..]));
    assert_eq!(separate.parts[0].material_variant, Some(0));
    assert_eq!(separate.bounds.unwrap().max, [1., 3., 0.]);
    assert!(std::ptr::eq(
        separate.parts[2].meshes().next().unwrap(),
        whole.parts[1].meshes().next().unwrap(),
    ));
    assert_eq!(server.metrics().loads, 7);
    let repeat = finish(&request(&server, &preset(&[HEAD, ACCESSORY, BODY]), 0)?);
    assert_eq!(keys(&repeat), keys(&whole));
    assert_eq!(
        repeat
            .parts
            .iter()
            .map(|p| p.index_range.clone())
            .collect::<Vec<_>>(),
        whole
            .parts
            .iter()
            .map(|p| p.index_range.clone())
            .collect::<Vec<_>>(),
    );
    assert_eq!(server.metrics().loads, 7);
    Ok(())
}

#[test]
fn missing_required_geometry_produces_a_partial_unusable_scene() -> anyhow::Result<()> {
    let (_root, server) = fixture()?;
    let scene = finish(&request(&server, &preset(&[TOP, BROKEN_HEAD]), 0)?);
    assert!(!scene.usable);
    assert_eq!(keys(&scene), [TOP]);
    assert!(scene
        .issues
        .iter()
        .any(|issue| matches!(issue, AssemblyIssue::MissingRequired { .. })));
    assert!(scene.issues.iter().any(|issue| matches!(
        issue,
        AssemblyIssue::ResourceUnavailable {
            part: BROKEN_HEAD,
            ..
        }
    )));
    Ok(())
}

fn keys(scene: &CharacterScene) -> Vec<Tgi> {
    scene.parts.iter().map(|part| part.key).collect()
}

fn finish(request: &CharacterRequest) -> CharacterScene {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(scene) = request.scene() {
            return scene;
        }
        assert!(Instant::now() < deadline, "character requests stalled");
        thread::sleep(Duration::from_millis(1));
    }
}

fn preset(parts: &[Tgi]) -> CharacterSpec {
    CharacterSpec::new(
        parts
            .iter()
            .map(|&key| PartSelection {
                key,
                material_variant: (key == TOP).then_some(0),
            })
            .collect(),
        Default::default(),
    )
    .unwrap()
}

fn fixture() -> anyhow::Result<(tempfile::TempDir, AssetServer)> {
    let root = tempfile::tempdir()?;
    let package = root.path().join("mannequin.package");
    let mut writer = PackageWriter::new();
    for (part, category, low, high) in [
        (HEAD, 3, 2., 3.),
        (TOP, 5, 1., 2.),
        (BOTTOM, 6, 0., 1.),
        (BODY, 4, 0., 2.),
        (HAIR, 1, 2., 3.),
        (ACCESSORY, 8, 1., 2.),
        (BROKEN_HEAD, 3, 2., 3.),
    ] {
        let mesh = key(types::GEOM, part.instance);
        let visual = if part == TOP {
            let proxy = key(types::VPXY, 2);
            let missing = key(types::GEOM, 99);
            writer.add(proxy, &proxy_bytes(missing, mesh), false)?;
            proxy
        } else {
            mesh
        };
        writer.add(part, &part_bytes(category, visual), false)?;
        if !matches!(part, HAIR | BROKEN_HEAD) {
            writer.add(mesh, &mesh_bytes(low, high), false)?;
        }
    }
    std::fs::write(&package, writer.finish()?)?;
    let vfs = Vfs::with_cache(
        vec![Source::new(package, 0)],
        &root.path().join("mannequin.idx"),
    )?;
    let mut server = AssetServer::new(vfs, 1, 64 * 1024)?;
    register(&mut server)?;
    Ok((root, server))
}

const fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        instance,
        group: 0,
    }
}

fn part_bytes(category: u32, visual: Tgi) -> Vec<u8> {
    let mut body = Vec::new();
    words(&mut body, &[1, 1]);
    body.extend([b'X', 0]);
    words(&mut body, &[0]);
    body.extend([0; 6]); // Empty name, priority and reserved.
    words(&mut body, &[category, 0, 0, 0]);
    body.extend([255; 6]); // Empty parent and morph slots.
    words(&mut body, &[0]); // Overlay priority.
    body.extend([1, 0]); // One visual reference.
    body.extend([0; 7]); // Empty lists and shoe material.
    let mut record = Vec::new();
    words(&mut record, &[18, body.len() as u32]);
    record.extend(body);
    record.push(1);
    record.extend(visual.instance.to_le_bytes());
    words(&mut record, &[visual.group, visual.type_id]);
    record
}

fn proxy_bytes(missing: Tgi, fallback: Tgi) -> Vec<u8> {
    let mut body = vec![2, 0, 0, 1];
    words(&mut body, &[0]);
    body.extend([0, 1, 1]);
    words(&mut body, &[1]);
    let mut record = b"VPXY".to_vec();
    words(&mut record, &[4, 4 + body.len() as u32, 36]);
    record.extend(body);
    words(&mut record, &[2]);
    for key in [missing, fallback] {
        words(&mut record, &[key.type_id, key.group]);
        record.extend(key.instance.to_le_bytes());
    }
    record
}

fn mesh_bytes(low: f32, high: f32) -> Vec<u8> {
    let mut body = Vec::new();
    words(&mut body, &[0, 0, 0, 0, 3, 2, 1, 1]);
    body.push(12);
    words(&mut body, &[10, 4]);
    body.push(4);
    for (id, point) in [[0., low, 0.], [1., low, 0.], [0., high, 0.]]
        .into_iter()
        .enumerate()
    {
        body.extend(point.into_iter().flat_map(f32::to_le_bytes));
        words(&mut body, &[101 + id as u32]);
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
