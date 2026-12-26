//! A model with skin and hair must reach the renderer as two kinds of parts.
use std::ops::Range;

use oh_assets::{
    character::{CharacterSpec, PartSelection},
    game_character::GameCharacter,
};
use oh_formats::{
    character_materials::Complate,
    rcol::{Mesh, MeshPart},
    sim_presets, types,
};
use oh_render::preview::{
    prepare_mesh, CameraView, CascadeSettings, Influence, RenderTarget, SceneBatches, SceneLight,
    SceneRenderer, StaticBatch,
};

use super::{installed::lot_frame::read_rgb, *};
use crate::saved_scene::SavedSceneRenderer;

pub(super) fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance,
    }
}

const BODY: u64 = 1;
const HAIR: u64 = 2;
const PAINT: u64 = 3;

const FRONT: [u32; 6] = [0, 1, 2, 0, 2, 3];
const BACK: [u32; 6] = [0, 2, 1, 0, 3, 2];

/// Body, hair, body again and lashes. Every part shows the same paint.
pub(super) fn appearance() -> Result<materials::Appearance> {
    let look = sim_presets::Appearance {
        age: 0x20,
        gender: 0x1000,
        species: None,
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
    };
    let hair = Complate {
        name: "HairUniversal".into(),
        template: None,
        values: BTreeMap::new(),
        patterns: BTreeMap::new(),
    };
    let part = |instance, category| materials::Material {
        part: key(types::CASP, instance),
        category,
        diffuse: Some(key(types::DDS, PAINT)),
        overlay: None,
    };
    let worn = PartSelection {
        key: key(types::CASP, BODY),
        material_variant: None,
    };
    Ok(materials::Appearance {
        character: GameCharacter {
            outfit_key: key(types::SIMO, 1),
            outfit: sim_presets::Outfit {
                version: 0,
                uniform_components: 0,
                appearance: look,
                parts: Vec::new(),
                face_blends: Vec::new(),
                xml: Vec::new(),
                binary_presets: Vec::new(),
                preset_keys: Vec::new(),
                dependencies: Vec::new(),
            },
            spec: CharacterSpec::new(vec![worn], BTreeMap::new())?,
            geometry_aliases: BTreeMap::new(),
            materials: BTreeMap::from([(key(types::CASP, HAIR), vec![hair])]),
            material_issues: Vec::new(),
        },
        materials: vec![part(BODY, 5), part(HAIR, 1), part(BODY, 6), part(BODY, 3)],
        bytes: Vec::new().into(),
    })
}

#[test]
fn only_the_hair_of_a_model_has_soft_edges() -> Result<()> {
    assert_eq!(appearance()?.hair_parts(), [1]);
    Ok(())
}

/// One red texel with an alpha of 0.4: solid on the body, an edge on hair.
fn paint(folder: &std::path::Path) -> Result<Vfs> {
    let mut words = [0u32; 31];
    words[..5].copy_from_slice(&[124, 0x100f, 1, 1, 4]);
    let format = [32, 0x41, 0, 32, 0xff, 0xff00, 0x00ff_0000, 0xff00_0000];
    words[18..26].copy_from_slice(&format);
    words[26] = 0x1000;
    let mut dds = b"DDS ".to_vec();
    dds.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    dds.extend([255, 0, 0, 102]);
    let mut writer = oh_dbpf::PackageWriter::new();
    writer.add(key(types::DDS, PAINT), &dds, false)?;
    let package = folder.join("paint.package");
    std::fs::write(&package, writer.finish()?)?;
    let sources = vec![oh_vfs::Source::new(package, 0)];
    Vfs::with_cache(sources, &folder.join("index"))
}

/// Four squares along X. The last two show their backs.
fn squares() -> Result<oh_render::preview::PreparedMesh> {
    let mut mesh = Mesh::default();
    for (part, corners) in [FRONT, FRONT, BACK, BACK].into_iter().enumerate() {
        let first = u32::try_from(mesh.positions.len())?;
        let x = part as f32 * 2.;
        for (u, v) in [(-0.9, -0.9), (0.9, -0.9), (0.9, 0.9), (-0.9, 0.9)] {
            mesh.positions.push([x + u, v, 0.]);
        }
        let indices: Range<usize> = mesh.indices.len()..mesh.indices.len() + 6;
        mesh.indices.extend(corners.map(|corner| first + corner));
        mesh.parts.push(MeshPart {
            name: u32::try_from(part)?,
            indices,
            flags: 0,
            materials: Vec::new(),
            textures: Vec::new(),
        });
    }
    mesh.normals = vec![[0., 0., 1.]; mesh.positions.len()];
    mesh.uvs = vec![[0.5; 2]; mesh.positions.len()];
    prepare_mesh(&mesh)
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn an_uploaded_sim_hides_its_back_faces_and_mixes_the_edges_of_its_hair() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let vfs = paint(scratch.path())?;
    let renderer = SavedSceneRenderer::open()?;
    let gpu = (&renderer.device, &renderer.queue);
    let mesh = squares()?;
    let bone = Influence::new([0; 4], [1., 0., 0., 0.], 2)?;
    let model = model::Model {
        rig: pose::Rig {
            skeleton: oh_anim::Skeleton::from_json(
                br#"{"version":1,"joints":[{"id":23,"name":"root"}]}"#,
            )?,
            adjustments: Vec::new(),
        },
        shaders: vec![0, 0, 0, 0x9D9D_A161],
        influences: vec![bone; mesh.vertices.len()],
        mesh,
        appearance: appearance()?,
    };
    assert_eq!(model.two_sided_parts(), [3]);
    let mut slot = None;
    let pipelines = Pipelines::get(&mut slot, gpu.0)?;
    let (actor, mesh) = pipelines.upload(7, model, &vfs, gpu, &renderer.preview)?;
    let palette = [Mat4::IDENTITY; 2];
    pipelines
        .skinning
        .dispatch(gpu.0, gpu.1, &actor.skin, &palette)?;
    let scene = SceneRenderer::new(gpu.0, &renderer.preview, CascadeSettings::default())?;
    let target = RenderTarget::new(gpu.0, [64; 2]);
    let surfaces = [StaticBatch {
        mesh: &mesh,
        parts: None,
    }];
    let batches = SceneBatches {
        surfaces: &surfaces,
        objects: None,
    };
    let mut colors = Vec::new();
    for x in [0., 2., 4., 6., 20.] {
        let view = CameraView::look_at([x, 0., 1.], [x, 0., 0.], 1., [0.1, 20.])?;
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        scene.draw(gpu, &renderer.preview, &target, &view, &batches, light)?;
        colors.push(read_rgb(gpu, &target)?.get_pixel(32, 32).0.map(f32::from));
    }
    let [body, hair, back, lash, empty] = colors[..] else {
        unreachable!()
    };
    assert_ne!(body, empty);
    assert_eq!(back, empty, "the back of a part is hidden");
    assert_ne!(lash, empty, "the back of lashes is not");
    for channel in 0..3 {
        let mixed = empty[channel] * 0.6 + body[channel] * 0.4;
        assert!(
            (hair[channel] - mixed).abs() < 2.5,
            "{hair:?} between {empty:?} and {body:?}"
        );
    }
    Ok(())
}
