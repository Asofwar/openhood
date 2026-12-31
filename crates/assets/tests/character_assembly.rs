use std::{
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

use oh_assets::{
    character::{CharacterSpec, PartSelection},
    character_assembly::{register, request, AssemblyIssue, CharacterRequest, CharacterScene},
    morphs::{deform, Binding, MorphProblem},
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
const BODY_BLEND: Tgi = key(types::BLEND_INFO, 8);
const FACE_BLEND: Tgi = key(types::FACE, 9);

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

#[test]
fn independent_weights_rebuild_from_neutral_source_vertices() -> anyhow::Result<()> {
    let (_root, server, vfs) = fixture_with_vfs()?;
    let mut spec = preset(&[HEAD, BODY, ACCESSORY]);
    let scene = finish(&request(&server, &spec, 0)?);
    let bindings = [
        (
            "body".into(),
            Binding::PartRole(oh_formats::casp::Role::Fat),
        ),
        (
            "face".into(),
            Binding::Resource {
                part: HEAD,
                source: FACE_BLEND,
            },
        ),
        (
            "different_ids".into(),
            Binding::Resource {
                part: HEAD,
                source: key(types::BGEO, 12),
            },
        ),
        (
            "empty_level".into(),
            Binding::Resource {
                part: HEAD,
                source: key(types::BGEO, 13),
            },
        ),
        (
            "missing".into(),
            Binding::Resource {
                part: HEAD,
                source: key(types::BGEO, 99),
            },
        ),
        (
            "body_extra".into(),
            Binding::Resource {
                part: BODY,
                source: key(types::BGEO, 10),
            },
        ),
        (
            "unlinked".into(),
            Binding::PartRole(oh_formats::casp::Role::Thin),
        ),
    ]
    .into_iter()
    .collect();
    spec.morphs.extend([
        ("body".into(), 0.5),
        ("face".into(), 1.0),
        ("different_ids".into(), 1.0),
        ("empty_level".into(), 1.0),
        ("missing".into(), 1.0),
    ]);
    let output = deform(&vfs, &scene, &spec, &bindings)?;
    let find = |key| output.meshes.iter().find(|mesh| mesh.part == key).unwrap();
    assert_eq!(find(BODY).positions[0], [0.25, 0., 0.]);
    assert_eq!(find(BODY).positions[1], [1., 0., 0.]);
    assert_eq!(find(BODY).normals.as_ref().unwrap()[0], [0., 0.25, 1.]);
    assert_eq!(find(HEAD).positions[0], [0., 2.25, 0.]);
    assert_eq!(find(ACCESSORY).positions[0], [0., 1., 0.]);
    assert!(output
        .issues
        .iter()
        .any(|i| matches!(i.problem, MorphProblem::NoDelta { vertices: 2 })));
    assert!(output
        .issues
        .iter()
        .any(|i| matches!(i.problem, MorphProblem::IncompatibleMesh { .. })));
    assert!(output
        .issues
        .iter()
        .all(|issue| issue.control != "empty_level"));
    assert!(output
        .issues
        .iter()
        .any(|i| matches!(i.problem, MorphProblem::MissingResource { .. })));
    spec.morphs
        .extend([("body_extra".into(), 0.25), ("unlinked".into(), 1.)]);
    let combined = deform(&vfs, &scene, &spec, &bindings)?;
    assert_eq!(
        combined
            .meshes
            .iter()
            .find(|mesh| mesh.part == BODY)
            .unwrap()
            .positions[0],
        [0.375, 0., 0.],
    );
    assert!(combined
        .issues
        .iter()
        .any(|issue| matches!(issue.problem, MorphProblem::MissingLink)));
    spec.morphs.values_mut().for_each(|weight| *weight = 0.);
    let neutral = deform(&vfs, &scene, &spec, &bindings)?;
    assert_eq!(
        neutral
            .meshes
            .iter()
            .find(|mesh| mesh.part == HEAD)
            .unwrap()
            .positions[0],
        [0., 2., 0.]
    );
    assert!(neutral.issues.is_empty());
    // A weight beyond the end of the slider moves the vertices in proportion.
    spec.morphs.insert("face".into(), 1.05);
    let beyond = deform(&vfs, &scene, &spec, &bindings)?;
    let face = beyond.meshes.iter().find(|mesh| mesh.part == HEAD).unwrap();
    assert_eq!(face.positions[0], [0., 2.2625, 0.]);
    // A negative weight is no weight for the vertices.
    spec.morphs.insert("face".into(), -1.);
    let negative = deform(&vfs, &scene, &spec, &bindings)?;
    let face = negative
        .meshes
        .iter()
        .find(|mesh| mesh.part == HEAD)
        .unwrap();
    assert_eq!(face.positions[0], [0., 2., 0.]);
    for weight in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        spec.morphs.insert("face".into(), weight);
        assert!(deform(&vfs, &scene, &spec, &bindings).is_err());
    }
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
    let (root, server, _) = fixture_with_vfs()?;
    Ok((root, server))
}

fn fixture_with_vfs() -> anyhow::Result<(tempfile::TempDir, AssetServer, Vfs)> {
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
        writer.add(
            part,
            &part_bytes(category, visual, (part == BODY).then_some(BODY_BLEND)),
            false,
        )?;
        if !matches!(part, HAIR | BROKEN_HEAD) {
            writer.add(mesh, &mesh_bytes(low, high), false)?;
        }
    }
    writer.add(BODY_BLEND, &blend_bytes(key(types::BGEO, 10)), false)?;
    writer.add(FACE_BLEND, &blend_bytes(key(types::BGEO, 11)), false)?;
    writer.add(
        key(types::BGEO, 10),
        &morph_bytes(101, [1000, 0, 0], Some([0, 1000, 0])),
        false,
    )?;
    writer.add(
        key(types::BGEO, 11),
        &morph_bytes(101, [0, 500, 0], None),
        false,
    )?;
    writer.add(
        key(types::BGEO, 12),
        &morph_bytes(200, [0, 500, 0], None),
        false,
    )?;
    let mut empty = b"BGEO".to_vec();
    words(&mut empty, &[0x300, 1, 4, 0, 0, 8, 12, 44, 100, 100]);
    words(&mut empty, &[0; 14]);
    writer.add(key(types::BGEO, 13), &empty, false)?;
    std::fs::write(&package, writer.finish()?)?;
    let sources = vec![Source::new(package, 0)];
    let vfs = Vfs::with_cache(sources.clone(), &root.path().join("mannequin.idx"))?;
    let mut server = AssetServer::new(vfs, 1, 64 * 1024)?;
    register(&mut server)?;
    let vfs = Vfs::with_cache(sources, &root.path().join("mannequin.idx"))?;
    Ok((root, server, vfs))
}

const fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        instance,
        group: 0,
    }
}

fn part_bytes(category: u32, visual: Tgi, blend: Option<Tgi>) -> Vec<u8> {
    let mut body = Vec::new();
    words(&mut body, &[1, 1]);
    body.extend([b'X', 0]);
    words(&mut body, &[0]);
    body.extend([0; 6]); // Empty name, priority and reserved.
    words(&mut body, &[category, 0, 0, 0]);
    body.extend([
        255,
        255,
        if blend.is_some() { 1 } else { 255 },
        255,
        255,
        255,
    ]);
    words(&mut body, &[0]); // Overlay priority.
    body.extend([1, 0]); // One visual reference.
    body.extend([0; 7]); // Empty lists and shoe material.
    let mut record = Vec::new();
    words(&mut record, &[18, body.len() as u32]);
    record.extend(body);
    record.push(1 + u8::from(blend.is_some()));
    for key in [Some(visual), blend].into_iter().flatten() {
        record.extend(key.instance.to_le_bytes());
        words(&mut record, &[key.group, key.type_id]);
    }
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
    words(&mut body, &[0, 0, 0, 0, 3, 3, 1, 1]);
    body.push(12);
    words(&mut body, &[10, 4]);
    body.push(4);
    words(&mut body, &[2, 1]);
    body.push(12);
    for (id, point) in [[0., low, 0.], [1., low, 0.], [0., high, 0.]]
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

fn blend_bytes(geometry: Tgi) -> Vec<u8> {
    let mut body = vec![0];
    words(&mut body, &[2, geometry.type_id, geometry.group]);
    body.extend(geometry.instance.to_le_bytes());
    words(&mut body, &[0]);
    let mut bytes = Vec::new();
    words(&mut bytes, &[8, body.len() as u32 + 4, 12]);
    bytes.extend(body);
    words(&mut bytes, &[0]);
    bytes
}

fn morph_bytes(id: u32, position: [i16; 3], normal: Option<[i16; 3]>) -> Vec<u8> {
    let count = 1 + u32::from(normal.is_some());
    let mut bytes = b"BGEO".to_vec();
    words(&mut bytes, &[0x300, 1, 4, 3, count, 8, 12, 44, 100, 106]);
    words(&mut bytes, &[0, 0, id, 3, count, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend([count as u8 * 2 - 1, 0, 0, 0, 0, 0]);
    for vector in [Some(position), normal].into_iter().flatten() {
        bytes.extend(
            vector
                .map(|value| value as u16 ^ 0x8000)
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
    }
    bytes
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
}
