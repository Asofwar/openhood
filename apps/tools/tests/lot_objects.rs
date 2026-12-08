mod support;

use std::{
    sync::{mpsc, Mutex},
    time::{Duration, Instant},
};

use glam::{Mat4, Vec3};
use oh_assets::{AssetServer, LoadedAsset};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;
use oh_render::preview::{wgpu, CameraView, PreviewRenderer, RenderTarget};
use oh_tools::{
    lot_data::objects::{open_assets, LotObjectGpu, LotObjects, ObjectFrame, ObjectStatus},
    viewer_data::TextureOptions,
};
use oh_vfs::{Source, Vfs};
use oh_world::lot::{AssetKey, LevelSpec, LotSpec, MaterialSpec, ObjectSpec, TerrainSpec};

#[test]
fn shared_loads_keep_authored_placements_and_switch_lods() -> anyhow::Result<()> {
    let (_dir, vfs) = fixture(false)?;
    let server = open_assets(
        vfs,
        2,
        4096,
        0,
        TextureOptions {
            bc: false,
            max_dimension: 64,
        },
    )?;
    let mut objects = LotObjects::new(&lot(), 32.)?;
    let near = camera([6., 16., 24.])?;
    let frame = ready(&mut objects, &server, &near);
    assert_eq!(frame.groups.len(), 2);
    assert_eq!(
        frame
            .groups
            .iter()
            .map(|group| group.instances.len())
            .sum::<usize>(),
        37
    );
    assert!(frame.groups.iter().all(|group| group.lod == 0));
    assert!(matches!(frame.objects[&90], ObjectStatus::Missing(_)));
    assert_eq!(frame.objects[&91], ObjectStatus::Hidden);
    assert_eq!(server.metrics().loads, 4);
    assert!(server.metrics().resident_bytes <= 4096);
    let instance = frame
        .groups
        .iter()
        .flat_map(|group| &group.instances)
        .find(|object| object.id == 1)
        .unwrap();
    assert_eq!(instance.transform.transform_point([0.; 3]), [3., 0.25, 1.]);
    let [x, y, z] = instance.transform.transform_point([1., 0., 0.]);
    assert!((x - 3.).abs() < 1e-5 && y == 0.25 && (z - 0.).abs() < 1e-5);
    let far = camera([6., 34., 46.])?;
    let frame = ready(&mut objects, &server, &far);
    assert!(frame.groups.iter().all(|group| group.lod == 1));
    assert_eq!(
        frame
            .groups
            .iter()
            .map(|group| group.instances.len())
            .sum::<usize>(),
        37
    );
    assert_eq!(server.metrics().loads, 4);
    Ok(())
}

#[test]
fn keeps_the_current_lod_until_the_next_texture_is_ready() -> anyhow::Result<()> {
    let (_dir, vfs) = fixture(true)?;
    let mut server = open_assets(
        vfs,
        1,
        4096,
        0,
        TextureOptions {
            bc: false,
            max_dimension: 64,
        },
    )?;
    let (began, started) = mpsc::channel::<()>();
    let (resume, release) = mpsc::channel::<()>();
    let release = Mutex::new(release);
    server.register(move |_, _| {
        began.send(())?;
        release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))?;
        Ok(LoadedAsset::new(0u8, 0))
    })?;
    let mut lot = lot();
    lot.objects.retain(|object| object.id == 89);
    let mut objects = LotObjects::new(&lot, 32.)?;
    let near = camera([6., 16., 24.])?;
    let buffer_zone = camera([6., 24., 29.])?;
    let far = camera([6., 34., 46.])?;
    assert_eq!(ready(&mut objects, &server, &near).groups[0].lod, 0);
    assert_eq!(ready(&mut objects, &server, &buffer_zone).groups[0].lod, 0);
    let _gate = server.load::<u8>(key(1, 1));
    started.recv_timeout(Duration::from_secs(3))?;
    let pending = objects.update(&server, &far);
    assert_eq!(pending.groups[0].lod, 0);
    assert_eq!(pending.objects[&89], ObjectStatus::Ready);
    assert!(server.metrics().pending >= 2);
    resume.send(())?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while objects.update(&server, &far).groups[0].lod != 1 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(ready(&mut objects, &server, &buffer_zone).groups[0].lod, 1);
    assert_eq!(ready(&mut objects, &server, &near).groups[0].lod, 0);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn gpu_draws_repeated_objects_in_two_batches_under_budget() -> anyhow::Result<()> {
    let (_dir, vfs) = fixture(false)?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let bc = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: bc,
        ..Default::default()
    }))?;
    println!("Adapter: {}", adapter.get_info().name);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let server = open_assets(
        vfs,
        2,
        4096,
        0,
        TextureOptions {
            bc: !bc.is_empty(),
            max_dimension: 64,
        },
    )?;
    let mut objects = LotObjects::new(&lot(), 32.)?;
    let renderer = PreviewRenderer::new(&device, &queue);
    let target = RenderTarget::new(&device, [256, 256]);
    let mut cache = LotObjectGpu::new(&device, 40, 2048)?;
    let near = camera([6., 16., 24.])?;
    let far = camera([6., 34., 46.])?;
    for (view, mesh_uploads, texture_uploads) in [(&near, 2, 1), (&far, 2, 0), (&near, 0, 0)] {
        let frame = ready(&mut objects, &server, view);
        let stats = cache.draw((&device, &queue), &renderer, &target, view, &frame)?;
        assert_eq!(
            (stats.instances, stats.batches, stats.draw_calls),
            (37, 2, 2)
        );
        assert_eq!(
            (stats.mesh_uploads, stats.texture_uploads),
            (mesh_uploads, texture_uploads)
        );
        assert_eq!(stats.omitted_by_budget, 0);
        assert!(stats.resident_bytes <= 2048);
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        let red = |p: [u8; 4]| p[0] > 120 && p[1] < 20 && p[2] < 20;
        assert!(pixels.iter().filter(|&&p| red(p)).count() > 200);
        let matrix = Mat4::perspective_rh(45f32.to_radians(), 1., 0.25, 150.)
            * Mat4::look_at_rh(Vec3::from_array(view.eye()), Vec3::new(6., 0., 6.), Vec3::Y);
        for object in frame.groups.iter().flat_map(|group| &group.instances) {
            let point = matrix.project_point3(Vec3::from_array(
                object.transform.transform_point([0.24, 0., 0.2]),
            ));
            let x = ((point.x + 1.) * 128.) as usize;
            let y = ((1. - point.y) * 128.) as usize;
            assert!(
                x < 256 && y < 256 && red(pixels[y * 256 + x]),
                "instance {} at {x},{y}",
                object.id
            );
        }
    }
    let frame = ready(&mut objects, &server, &near);
    let mut capped = LotObjectGpu::new(&device, 40, 1100)?;
    let partial = capped.draw((&device, &queue), &renderer, &target, &near, &frame)?;
    assert_eq!(partial.draw_calls, 1);
    assert!(partial.omitted_by_budget > 0);
    assert!(partial.resident_bytes <= 1100);
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

fn camera(eye: [f32; 3]) -> anyhow::Result<CameraView> {
    CameraView::look_at(eye, [6., 0., 6.], 1., [0.25, 150.])
}

fn ready(objects: &mut LotObjects, server: &AssetServer, view: &CameraView) -> ObjectFrame {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = objects.update(server, view);
        if !frame
            .objects
            .values()
            .any(|status| *status == ObjectStatus::Loading)
        {
            return frame;
        }
        assert!(Instant::now() < deadline, "lot assets did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0x40,
        instance,
    }
}

fn lot() -> LotSpec {
    let mut objects: Vec<_> = (0..36)
        .map(|id| ObjectSpec {
            id,
            level: 1,
            room: None,
            model: AssetKey(key(types::MODL, 1)),
            position: [1. + 2. * (id % 6) as f32, 0., 1. + 2. * (id / 6) as f32],
            yaw: (id % 4) as f32 * std::f32::consts::FRAC_PI_2,
            scale: 1.,
        })
        .collect();
    for (id, model, position) in [
        (89, 2, [6., 0., 6.]),
        (90, 3, [5., 0., 6.]),
        (91, 1, [63., 0., 63.]),
    ] {
        objects.push(ObjectSpec {
            id,
            level: 1,
            room: None,
            model: AssetKey(key(types::MODL, model)),
            position,
            yaw: 0.,
            scale: 1.,
        });
    }
    LotSpec {
        version: 1,
        size: [64, 64],
        cell_size: 1.,
        terrain: TerrainSpec {
            heights: vec![0.; 65 * 65],
            material: 1,
            layers: Vec::new(),
        },
        materials: vec![MaterialSpec {
            id: 1,
            color: [18, 135, 58, 255],
            texture: None,
        }],
        levels: vec![LevelSpec {
            id: 1,
            elevation: 0.25,
        }],
        rooms: Vec::new(),
        walls: Vec::new(),
        floors: Vec::new(),
        roofs: Vec::new(),
        objects,
    }
}

fn fixture(split_colors: bool) -> anyhow::Result<(tempfile::TempDir, Vfs)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("yard.package");
    let mut writer = PackageWriter::new();
    for object in 1..=2 {
        let lods = [
            key(types::MLOD, object * 10),
            key(types::MLOD, object * 10 + 1),
        ];
        let mut modl = tagged(b"MODL", &[0x102, 2]);
        push(&mut modl, &[0; 9]);
        push(
            &mut modl,
            &[0x3000_0001, 0, 0, 0, 0, 0x3000_0002, 0, 1, 0, 0],
        );
        writer.add(
            key(types::MODL, object),
            &container(1, &[(types::MODL, modl)], &lods),
            false,
        )?;
        writer.add(lods[0], &triangle(1.15, 100), false)?;
        writer.add(
            lods[1],
            &triangle(1.0, 100 + u64::from(split_colors)),
            false,
        )?;
    }
    let mut dds = vec![0; 128];
    dds[..4].copy_from_slice(b"DDS ");
    for (offset, value) in [
        (4, 124u32),
        (8, 0x1007),
        (12, 4),
        (16, 4),
        (76, 32),
        (80, 4),
    ] {
        dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend([0, 0xf8, 0xe0, 7, 0, 0, 0, 0]);
    writer.add(key(types::DDS, 100), &dds, false)?;
    if split_colors {
        writer.add(key(types::DDS, 101), &dds, false)?;
    }
    std::fs::write(&path, writer.finish()?)?;
    let vfs = Vfs::with_cache(vec![Source::new(path, 0)], &dir.path().join("yard.idx"))?;
    Ok((dir, vfs))
}

fn triangle(width: f32, texture: u64) -> Vec<u8> {
    let vrtf = tagged(
        b"VRTF",
        &[2, 24, 3, 0, 0x0002_0000, 0x0c05_0001, 0x1001_0002],
    );
    let mut vbuf = tagged(b"VBUF", &[0x101, 0, 0]);
    for (pos, uv) in [
        ([0., 0., 0.], [0f32, 0.]),
        ([0., 0., 0.75], [0., 1.]),
        ([width, 0., 0.], [1., 0.]),
    ] {
        vbuf.extend(pos.into_iter().flat_map(f32::to_le_bytes));
        vbuf.extend([128, 255, 128, 128]);
        vbuf.extend(uv.into_iter().flat_map(f32::to_le_bytes));
    }
    let mut ibuf = tagged(b"IBUF", &[0x101, 1, 0]);
    ibuf.extend([0i16, 1, 1].into_iter().flat_map(i16::to_le_bytes));
    let mut mlod = tagged(b"MLOD", &[0x201, 1, 88]);
    push(
        &mut mlod,
        &[
            3,
            0x1000_0004,
            0x1000_0001,
            0x1000_0002,
            0x1000_0003,
            3,
            0,
            0,
            0,
            0,
            3,
            1,
        ],
    );
    push(&mut mlod, &[0; 10]);
    let matd = tagged(
        b"MATD",
        &[
            0x103,
            0,
            1,
            48,
            0,
            0,
            u32::from_le_bytes(*b"MTNF"),
            0,
            16,
            1,
            0x6cc0_fd85,
            4,
            4,
            32,
            0x3000_0001,
            0,
            0,
            0,
        ],
    );
    container(
        3,
        &[
            (types::MLOD, mlod),
            (0x01d0_e723, vrtf),
            (0x01d0_e6fb, vbuf),
            (0x01d0_e70f, ibuf),
            (types::MATD, matd),
        ],
        &[key(types::DDS, texture)],
    )
}

fn tagged(tag: &[u8; 4], words: &[u32]) -> Vec<u8> {
    let mut bytes = tag.to_vec();
    push(&mut bytes, words);
    bytes
}

fn push(bytes: &mut Vec<u8>, words: &[u32]) {
    bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn container(version: u32, chunks: &[(u32, Vec<u8>)], external: &[Tgi]) -> Vec<u8> {
    let mut bytes = Vec::new();
    push(
        &mut bytes,
        &[version, 1, 0, external.len() as u32, chunks.len() as u32],
    );
    for resource in chunks
        .iter()
        .enumerate()
        .map(|(i, (kind, _))| key(*kind, i as u64 + 1))
        .chain(external.iter().copied())
    {
        bytes.extend(resource.instance.to_le_bytes());
        push(&mut bytes, &[resource.type_id, resource.group]);
    }
    let mut offset = bytes.len() + chunks.len() * 8;
    for (_, data) in chunks {
        push(&mut bytes, &[offset as u32, data.len() as u32]);
        offset += data.len();
    }
    for (_, data) in chunks {
        bytes.extend(data);
    }
    bytes
}
