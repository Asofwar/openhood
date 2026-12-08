use std::{collections::BTreeMap, f32::consts::TAU, path::PathBuf};

use anyhow::{Context, Result};
use oh_anim::Skeleton;
use oh_assets::{
    character::{CharacterSpec, PartSelection},
    morphs::Binding,
};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{
    casp,
    rcol::{Mesh, MeshPart},
    types,
};
use oh_render::preview::{
    prepare_mesh, wgpu, GpuMesh, Influence, PixelLayout, PreparedTexture, PreviewRenderer,
    Skinning, SkinningPipeline,
};

const HEAD: Tgi = key(types::CASP, 1);
const HAIR: Tgi = key(types::CASP, 2);
const COVERALL: Tgi = key(types::CASP, 3);
const JACKET: Tgi = key(types::CASP, 4);
const TROUSERS: Tgi = key(types::CASP, 5);
const FACE: Tgi = key(types::BGEO, 1);
const HAIR_SHAPE: Tgi = key(types::BGEO, 2);
pub const PRESETS: [&str; 2] = ["Workshop", "Field kit"];
pub const OUTFITS: [&str; 2] = ["Coverall", "Jacket and trousers"];
pub const WEIGHTS: [&str; 2] = ["Body width", "Face width"];

#[derive(Clone, Copy, PartialEq)]
pub struct Controls {
    pub preset: usize,
    pub outfit: usize,
    pub weights: [f32; 2],
    pub makeup: bool,
}

impl Controls {
    pub fn preset(index: usize) -> Self {
        if index == 0 {
            Self {
                preset: 0,
                outfit: 0,
                weights: [0., 0.],
                makeup: true,
            }
        } else {
            Self {
                preset: 1,
                outfit: 1,
                weights: [0.4, -0.35],
                makeup: false,
            }
        }
    }

    pub fn spec(self) -> Result<CharacterSpec> {
        let mut parts = vec![HEAD, HAIR];
        if self.outfit == 0 {
            parts.push(COVERALL);
        } else {
            parts.extend([JACKET, TROUSERS]);
        }
        CharacterSpec::new(
            parts
                .into_iter()
                .map(|key| PartSelection {
                    key,
                    material_variant: None,
                })
                .collect(),
            WEIGHTS
                .into_iter()
                .map(str::to_owned)
                .zip(self.weights)
                .chain([("Hair width".to_owned(), self.weights[1])])
                .collect(),
        )
    }
}

pub fn bindings() -> BTreeMap<String, Binding> {
    BTreeMap::from([
        (WEIGHTS[0].to_owned(), Binding::PartRole(casp::Role::Fat)),
        (
            WEIGHTS[1].to_owned(),
            Binding::Resource {
                part: HEAD,
                source: FACE,
            },
        ),
        (
            "Hair width".to_owned(),
            Binding::Resource {
                part: HAIR,
                source: HAIR_SHAPE,
            },
        ),
    ])
}

pub fn label(part: Tgi) -> Option<&'static str> {
    match part {
        HEAD => Some("Head"),
        HAIR => Some("Hair"),
        COVERALL => Some("Coverall"),
        JACKET => Some("Jacket"),
        TROUSERS => Some("Trousers"),
        _ => None,
    }
}

pub fn package() -> Result<(tempfile::TempDir, PathBuf)> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("openhood-mannequin.package");
    let mut writer = PackageWriter::new();
    for (part, category, shape) in shapes() {
        let mesh = key(types::GEOM, part.instance);
        let body = matches!(part, COVERALL | JACKET | TROUSERS);
        let blend = body.then(|| key(types::BLEND_INFO, part.instance));
        writer.add(part, &part_bytes(category, mesh, blend), false)?;
        writer.add(mesh, &shape.geom(), true)?;
        if body || matches!(part, HEAD | HAIR) {
            let geometry = key(types::BGEO, part.instance);
            writer.add(geometry, &shape.morph(if body { 0.30 } else { 0.55 }), true)?;
            if let Some(blend) = blend {
                writer.add(blend, &blend_bytes(geometry), false)?;
            }
        }
    }
    std::fs::write(&path, writer.finish()?)?;
    Ok((directory, path))
}

pub fn texture(part: Tgi) -> PreparedTexture {
    let (base, line) = match part {
        HEAD => ([180, 123, 93], [123, 80, 64]),
        HAIR => ([34, 38, 56], [48, 55, 78]),
        COVERALL => ([37, 108, 145], [29, 73, 103]),
        JACKET => ([171, 114, 52], [111, 70, 39]),
        _ => ([51, 79, 67], [37, 57, 50]),
    };
    texture_with_colors(part, base, line)
}

fn texture_with_colors(part: Tgi, base: [u8; 3], line: [u8; 3]) -> PreparedTexture {
    pixels(|x, y| {
        let stripe = match part {
            HEAD => {
                let eyes = [7i32, 57].into_iter().any(|cx| ellipse(x, y, cx, 29, 3, 4));
                if eyes {
                    return [39, 28, 32, 255];
                }
                x.min(64 - x) <= 2 && (45..48).contains(&y)
            }
            COVERALL => y == 21 || (x % 16 == 0 && y > 23),
            JACKET => y >= 59 || x <= 1 || x == 63,
            _ => x % 16 == 0,
        };
        let [r, g, b] = if stripe { line } else { base };
        [r, g, b, 255]
    })
}

pub fn makeup(part: Tgi) -> Option<PreparedTexture> {
    (part == HEAD).then(|| {
        pixels(|x, y| {
            let cheek = [9i32, 55].into_iter().any(|cx| ellipse(x, y, cx, 41, 7, 5));
            if cheek {
                [220, 77, 112, 165]
            } else {
                [0; 4]
            }
        })
    })
}

fn ellipse(x: i32, y: i32, cx: i32, cy: i32, rx: i32, ry: i32) -> bool {
    ((x - cx) * ry).pow(2) + ((y - cy) * rx).pow(2) <= (rx * ry).pow(2)
}

fn pixels(pixel: impl Fn(i32, i32) -> [u8; 4]) -> PreparedTexture {
    let mut data = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            data.extend(pixel(x, y));
        }
    }
    PreparedTexture {
        size: [64, 64],
        row_pitch: 256,
        layout: PixelLayout::Rgba8,
        data,
    }
}

#[derive(Default)]
struct Shape {
    vertices: Vec<([f32; 3], [f32; 3], [f32; 2])>,
    indices: Vec<u16>,
}

fn shapes() -> [(Tgi, u32, Shape); 5] {
    let mut head = Shape::default();
    head.rings(
        0.,
        0.,
        &[
            (1.62, 0., 0.),
            (1.66, 0.12, 0.12),
            (1.75, 0.205, 0.155),
            (1.94, 0.23, 0.17),
            (2.10, 0.185, 0.137),
            (2.16, 0., 0.),
        ],
    );
    let mut hair = Shape::default();
    hair.rings(
        0.,
        -0.02,
        &[
            (2.02, 0.218, 0.17),
            (2.12, 0.218, 0.16),
            (2.19, 0.174, 0.135),
            (2.22, 0.095, 0.095),
            (2.23, 0., 0.),
        ],
    );
    let mut coverall = Shape::default();
    coverall.rings(
        0.,
        0.,
        &[
            (0.83, 0.34, 0.19),
            (1.03, 0.36, 0.21),
            (1.35, 0.42, 0.23),
            (1.54, 0.36, 0.19),
            (1.62, 0.105, 0.10),
        ],
    );
    let mut jacket = Shape::default();
    jacket.rings(
        0.,
        0.,
        &[
            (0.92, 0.37, 0.205),
            (1.03, 0.39, 0.23),
            (1.35, 0.45, 0.25),
            (1.53, 0.38, 0.21),
            (1.62, 0.11, 0.105),
        ],
    );
    let mut trousers = Shape::default();
    trousers.rings(
        0.,
        0.,
        &[(0.73, 0.30, 0.18), (0.87, 0.35, 0.20), (0.96, 0.35, 0.19)],
    );
    for side in [-1., 1.] {
        coverall.rings(
            side * 0.18,
            0.,
            &[
                (0., 0.15, 0.205),
                (0.12, 0.16, 0.215),
                (0.18, 0.15, 0.16),
                (0.50, 0.155, 0.16),
                (0.92, 0.185, 0.19),
            ],
        );
        trousers.rings(
            side * 0.18,
            0.,
            &[
                (0., 0.13, 0.20),
                (0.12, 0.145, 0.21),
                (0.20, 0.135, 0.15),
                (0.50, 0.14, 0.145),
                (0.84, 0.178, 0.18),
            ],
        );
        coverall.rings(
            side * 0.39,
            0.,
            &[
                (0.77, 0.073, 0.073),
                (0.92, 0.095, 0.082),
                (1.20, 0.105, 0.098),
                (1.43, 0.14, 0.123),
                (1.51, 0.08, 0.08),
            ],
        );
        jacket.rings(
            side * 0.42,
            0.,
            &[
                (0.83, 0.076, 0.07),
                (1.01, 0.104, 0.099),
                (1.25, 0.123, 0.114),
                (1.44, 0.145, 0.126),
                (1.52, 0.075, 0.075),
            ],
        );
    }
    [
        (HEAD, 3, head),
        (HAIR, 1, hair),
        (COVERALL, 4, coverall),
        (JACKET, 5, jacket),
        (TROUSERS, 6, trousers),
    ]
}

pub fn skin(skeleton: &Skeleton) -> Result<BTreeMap<Tgi, Vec<Influence>>> {
    shapes()
        .into_iter()
        .map(|(part, _, shape)| {
            let mut influences = Vec::with_capacity(shape.vertices.len());
            for ring in shape.vertices.as_chunks::<RING_VERTICES>().0 {
                let [x, y, _] = ring[0].0;
                let (lower, upper, blend) = ring_joints(part, x, y);
                let slot = |joint| -> Result<u32> {
                    Ok(skeleton
                        .slot(joint)
                        .context("missing mannequin joint")?
                        .try_into()?)
                };
                let influence = Influence::new(
                    [slot(lower)?, slot(upper)?, 0, 0],
                    [1. - blend, blend, 0., 0.],
                    skeleton.joints().len(),
                )?;
                influences.extend(std::iter::repeat_n(influence, RING_VERTICES));
            }
            Ok((part, influences))
        })
        .collect()
}

pub fn for_lot(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    rig: &Skeleton,
) -> Result<(GpuMesh, SkinningPipeline, Skinning)> {
    for_lot_with_outfit(gpu, preview, rig, OutfitColor::Blue)
}

/// Authored outfit variants used to distinguish Courtyard family members.
#[derive(Clone, Copy)]
pub enum OutfitColor {
    Blue,
    Ochre,
}

/// Builds an authored actor mesh, its materials and the GPU skin dispatch.
pub fn for_lot_with_outfit(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    rig: &Skeleton,
    outfit: OutfitColor,
) -> Result<(GpuMesh, SkinningPipeline, Skinning)> {
    let mut mesh = Mesh::default();
    let mut images = Vec::new();
    let mut influences = Vec::new();
    let weights = skin(rig)?;
    for (part, _, shape) in shapes()
        .into_iter()
        .filter(|(part, _, _)| matches!(*part, HEAD | HAIR | COVERALL))
    {
        let base = u32::try_from(mesh.positions.len())?;
        for (position, normal, uv) in shape.vertices {
            mesh.positions.push(position);
            mesh.normals.push(normal);
            mesh.uvs.push(uv);
        }
        let start = mesh.indices.len();
        mesh.indices.extend(
            shape
                .indices
                .into_iter()
                .map(|index| base + u32::from(index)),
        );
        mesh.parts.push(MeshPart {
            name: 0,
            indices: start..mesh.indices.len(),
            flags: 0,
            materials: vec![],
            textures: vec![],
        });
        let image = match (part == COVERALL, outfit) {
            (true, OutfitColor::Ochre) => texture_with_colors(part, [178, 103, 55], [126, 64, 37]),
            _ => texture(part),
        };
        images.push(preview.upload_image(device, queue, &image));
        influences.extend_from_slice(&weights[&part]);
    }
    let pipeline = SkinningPipeline::new(device)?;
    let materials = preview.bind_images(&images);
    let draws: Vec<_> = (0..images.len()).map(Some).collect();
    let (mesh, skin) = pipeline.upload(
        device,
        preview,
        &prepare_mesh(&mesh)?,
        (&materials, &draws),
        &influences,
        rig.joints().len(),
    )?;
    Ok((mesh, pipeline, skin))
}

fn ring_joints(part: Tgi, x: f32, y: f32) -> (u32, u32, f32) {
    let blend = |start: f32, end: f32| ((y - start) / (end - start)).clamp(0., 1.);
    if matches!(part, HEAD | HAIR) {
        (21, 21, 0.)
    } else if x.abs() > 0.3 {
        let arm = if x > 0. { 50 } else { 60 };
        if y < 1.0 {
            (arm + 2, arm + 1, blend(0.77, 1.0))
        } else if y < 1.36 {
            (arm + 1, arm, blend(1.0, 1.36))
        } else {
            (arm, 20, blend(1.36, 1.52))
        }
    } else if x != 0. {
        let leg = if x > 0. { 30 } else { 40 };
        if y < 0.21 {
            (leg + 2, leg + 1, blend(0.10, 0.21))
        } else if y < 0.63 {
            (leg + 1, leg, blend(0.42, 0.63))
        } else {
            (leg, 10, blend(0.73, 0.92))
        }
    } else if y >= 1.54 {
        (20, 21, blend(1.54, 1.62))
    } else {
        (10, 20, blend(0.99, 1.35))
    }
}

const RING_VERTICES: usize = 17;

impl Shape {
    fn rings(&mut self, x: f32, z: f32, rings: &[(f32, f32, f32)]) {
        const STEPS: u16 = RING_VERTICES as u16 - 1;
        let begin = self.vertices.len() as u16;
        for (row, &(y, width, depth)) in rings.iter().enumerate() {
            let low = rings[row.saturating_sub(1)];
            let high = rings[(row + 1).min(rings.len() - 1)];
            let slope = (high.1 - low.1) / (high.0 - low.0);
            for column in 0..=STEPS {
                let u = f32::from(column) / f32::from(STEPS);
                let (sin, cos) = (u * TAU).sin_cos();
                let length = (1. + slope * slope).sqrt();
                self.vertices.push((
                    [x + width * sin, y, z + depth * cos],
                    [sin / length, -slope / length, cos / length],
                    [u, 1. - row as f32 / (rings.len() - 1) as f32],
                ));
                if row > 0 && column > 0 {
                    let upper = begin + row as u16 * (STEPS + 1) + column;
                    let lower = upper - (STEPS + 1);
                    self.indices
                        .extend([lower - 1, lower, upper - 1, lower, upper, upper - 1]);
                }
            }
        }
    }

    fn geom(&self) -> Vec<u8> {
        let mut body = Vec::new();
        words(&mut body, &[0, 0, 0, 0, self.vertices.len() as u32, 4]);
        for (attribute, encoding, width) in [(1, 1, 12), (2, 1, 12), (3, 1, 8), (10, 4, 4)] {
            words(&mut body, &[attribute, encoding]);
            body.push(width);
        }
        for (i, (position, normal, uv)) in self.vertices.iter().enumerate() {
            for value in position.iter().chain(normal).chain(uv) {
                body.extend(value.to_le_bytes());
            }
            words(&mut body, &[101 + i as u32]);
        }
        words(&mut body, &[1]);
        body.push(2);
        words(&mut body, &[self.indices.len() as u32]);
        body.extend(self.indices.iter().copied().flat_map(u16::to_le_bytes));
        words(&mut body, &[0, 0]);
        let mut bytes = b"GEOM".to_vec();
        words(&mut bytes, &[5, body.len() as u32]);
        bytes.extend(body);
        bytes
    }

    fn morph(&self, scale: f32) -> Vec<u8> {
        let count = self.vertices.len() as u32;
        let mut bytes = b"BGEO".to_vec();
        words(
            &mut bytes,
            &[0x300, 1, 4, count, count, 8, 12, 44, 100, 100 + 2 * count],
        );
        words(
            &mut bytes,
            &[0, 0, 101, count, count, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        bytes.extend(1u16.to_le_bytes());
        for _ in 1..count {
            bytes.extend(5u16.to_le_bytes());
        }
        for (position, _, _) in &self.vertices {
            let x = (position[0] * scale * 2000.).round() as i16;
            bytes.extend(((x as u16) ^ 0x8000).to_le_bytes());
            bytes.extend([0, 128, 0, 128]);
        }
        bytes
    }
}

fn part_bytes(category: u32, mesh: Tgi, blend: Option<Tgi>) -> Vec<u8> {
    let mut body = vec![0; 10];
    words(&mut body, &[category, 0, 0, 0]);
    body.extend([
        255,
        255,
        if blend.is_some() { 1 } else { 255 },
        255,
        255,
        255,
    ]);
    words(&mut body, &[0]);
    body.extend([1, 0]);
    body.extend([0; 7]);
    let mut bytes = Vec::new();
    words(&mut bytes, &[18, body.len() as u32]);
    bytes.extend(body);
    bytes.push(1 + u8::from(blend.is_some()));
    for key in [Some(mesh), blend].into_iter().flatten() {
        bytes.extend(key.instance.to_le_bytes());
        words(&mut bytes, &[key.group, key.type_id]);
    }
    bytes
}

fn blend_bytes(geometry: Tgi) -> Vec<u8> {
    let mut bytes = Vec::new();
    words(&mut bytes, &[8, 29, 12]);
    bytes.push(0);
    words(&mut bytes, &[2, geometry.type_id, geometry.group]);
    bytes.extend(geometry.instance.to_le_bytes());
    words(&mut bytes, &[0, 0]);
    bytes
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
}

const fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0x4f484f44,
        instance,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    use oh_assets::{character_assembly as assembly, morphs, AssetServer};
    use oh_vfs::{Source, Vfs};

    use super::*;

    #[test]
    fn presets_share_geometry_and_restore_neutral_positions() -> Result<()> {
        let (_dir, path) = package()?;
        let mut assets = AssetServer::new(Vfs::new(vec![Source::new(path, 0)])?, 1, 1 << 20)?;
        assembly::register(&mut assets)?;
        let bindings = bindings();
        let render = |controls: Controls| -> Result<_> {
            let spec = controls.spec()?;
            let request = assembly::request(&assets, &spec, 0)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            let scene = loop {
                if let Some(scene) = request.scene() {
                    break scene;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            };
            assert!(scene.usable, "{:?}", scene.issues);
            let deformed = morphs::deform(assets.vfs(), &scene, &spec, &bindings)?;
            assert!(deformed.issues.is_empty(), "{:?}", deformed.issues);
            Ok(deformed
                .meshes
                .into_iter()
                .map(|mesh| (mesh.part, mesh.positions.into_owned()))
                .collect::<BTreeMap<_, _>>())
        };
        let workshop = render(Controls::preset(0))?;
        let field = render(Controls::preset(1))?;
        assert!(workshop.contains_key(&COVERALL));
        assert!(field.contains_key(&JACKET) && field.contains_key(&TROUSERS));
        assert_ne!(workshop[&HEAD], field[&HEAD]);
        assert_ne!(workshop[&HAIR], field[&HAIR]);
        let wider = render(Controls {
            weights: [0.8, 0.],
            ..Controls::preset(0)
        })?;
        assert_ne!(wider[&COVERALL], workshop[&COVERALL]);
        assert_eq!(wider[&HEAD], workshop[&HEAD]);
        assert_eq!(render(Controls::preset(0))?, workshop);
        let rig = oh_anim::demo::skeleton()?;
        let skin = skin(&rig)?;
        for (part, vertices) in workshop.iter().chain(&field) {
            assert_eq!(skin[part].len(), vertices.len());
        }
        assert_eq!(assets.metrics().loads, 5);
        Ok(())
    }
}
