use oh_dbpf::Tgi;
use oh_formats::{rcol, types};
use proptest::prelude::*;

fn push(bytes: &mut Vec<u8>, words: &[u32]) {
    for value in words {
        bytes.extend(value.to_le_bytes());
    }
}

fn tagged(tag: &[u8; 4], words: &[u32]) -> Vec<u8> {
    let mut bytes = tag.to_vec();
    push(&mut bytes, words);
    bytes
}

fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0x40,
        instance,
    }
}

fn triangle() -> Vec<u8> {
    let vrtf = tagged(
        b"VRTF",
        &[2, 24, 3, 0, 0x0002_0000, 0x0c05_0001, 0x1001_0002],
    );
    let mut vbuf = tagged(b"VBUF", &[0x101, 0, 0]);
    for (pos, uv) in [
        ([0.0f32, 0.0, 0.0], [0.0f32, 0.0]),
        ([1.0, 0.0, 0.0], [1.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, 1.0]),
    ] {
        vbuf.extend(pos.into_iter().flat_map(f32::to_le_bytes));
        vbuf.extend([255, 128, 128, 128]);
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
        1,
        &[
            (types::MLOD, mlod),
            (0x01d0_e723, vrtf),
            (0x01d0_e6fb, vbuf),
            (0x01d0_e70f, ibuf),
            (types::MATD, matd),
            (0xdead_beef, vec![3, 4]),
        ],
        &[key(types::DDS, 100)],
    )
}

fn container(public: u32, chunks: &[(u32, Vec<u8>)], external: &[Tgi]) -> Vec<u8> {
    let mut bytes = Vec::new();
    push(
        &mut bytes,
        &[3, public, 0, external.len() as u32, chunks.len() as u32],
    );
    for tgi in chunks
        .iter()
        .enumerate()
        .map(|(i, (kind, _))| key(*kind, i as u64 + 1))
        .chain(external.iter().copied())
    {
        bytes.extend(tgi.instance.to_le_bytes());
        push(&mut bytes, &[tgi.type_id, tgi.group]);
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

#[test]
fn decodes_triangle_with_private_chunks_and_delayed_texture() {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    assert_eq!(graph.chunks[5].tgi.type_id, 0xdead_beef);
    assert_eq!(graph.chunks[5].data, [3, 4]);
    let mesh = graph.decode_mesh().unwrap();
    assert_eq!(
        mesh.positions,
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
    );
    assert_eq!(mesh.normals, [[0.0, 0.0, 1.0]; 3]);
    assert_eq!(mesh.uvs, [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
    assert_eq!(mesh.indices, [0, 1, 2]);
    assert_eq!(mesh.material_refs, [key(types::MATD, 5)]);
    assert_eq!(mesh.texture_refs, [key(types::DDS, 100)]);
    assert_eq!(mesh.parts[0].indices, 0..3);
}

/// The skin of the triangle with two joints and these channels after the position.
fn skinned_triangle(elements: &[u32], channels: [Vec<u8>; 3]) -> rcol::MeshSkin {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    let mut chunks: Vec<_> = graph
        .chunks
        .iter()
        .map(|chunk| (chunk.tgi.type_id, chunk.data.to_vec()))
        .collect();
    let lod = &mut chunks[0].1;
    lod[12..16].copy_from_slice(&96u32.to_le_bytes());
    lod[88..92].copy_from_slice(&0x1000_0005u32.to_le_bytes());
    lod[92..96].copy_from_slice(&2u32.to_le_bytes());
    lod.splice(96..96, [20u32, 30].into_iter().flat_map(u32::to_le_bytes));
    let positions: Vec<_> = (0..3)
        .map(|vertex| chunks[2].1[16 + 24 * vertex..][..12].to_vec())
        .collect();
    let stride = 12 + channels[0].len() as u32;
    let count = 1 + elements.len() as u32;
    chunks[1].1 = tagged(b"VRTF", &[2, stride, count, 0, 0x0002_0000]);
    push(&mut chunks[1].1, elements);
    chunks[2].1.truncate(16);
    for (position, channel) in positions.iter().zip(&channels) {
        chunks[2].1.extend(position);
        chunks[2].1.extend(channel);
    }
    let mut skin = tagged(b"SKIN", &[1, 2, 20, 30]);
    push(&mut skin, &[0; 24]);
    chunks[5].1 = skin;
    let input = container(1, &chunks, &[key(types::DDS, 100)]);
    rcol::parse(&input).unwrap().decode_mesh_skin().unwrap()
}

#[test]
fn a_vertex_without_weights_follows_the_joint_of_its_first_index() {
    let channels = [0, 1, 0].map(|first| vec![first, 1, 1, 1]);
    let skin = skinned_triangle(&[0x0c04_0003], channels);
    let joints: Vec<_> = skin.palette.iter().map(|joint| joint.hash).collect();
    assert_eq!(joints, [20, 30]);
    let moved = |joint| ([joint, 0, 0, 0], [1., 0., 0., 0.]);
    assert_eq!(skin.influences, [moved(0), moved(1), moved(0)]);
    assert!(!skin.float_weights);
}

#[test]
fn float_weights_belong_to_the_indices_in_their_order() {
    let vertices = [
        ([1, 0, 0, 0], [1f32, 0., 0., 0.]),
        ([1, 0, 0, 0], [0.7, 0.3, 0., 0.]),
        ([0, 1, 1, 0], [0.5, 0.2, 0.2, 0.1]),
    ];
    let channels = vertices.map(|(joints, weights)| {
        let mut bytes = joints.to_vec();
        bytes.extend(weights.into_iter().flat_map(f32::to_le_bytes));
        bytes
    });
    let skin = skinned_triangle(&[0x0c04_0003, 0x1003_0004], channels);
    assert!(skin.float_weights);
    assert_eq!(
        skin.influences,
        vertices.map(|(joints, weights)| (joints.map(u32::from), weights))
    );
}

/// The triangle with a CASRoom material, a second UV set and three geometry
/// states: hidden, turned round, and one with an index outside the group.
fn lit_room() -> Vec<u8> {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    let mut chunks: Vec<_> = graph
        .chunks
        .iter()
        .map(|chunk| (chunk.tgi.type_id, chunk.data.to_vec()))
        .collect();
    let mut lod = chunks[0].1.clone();
    lod[12..16].copy_from_slice(&(88u32 + 3 * 20).to_le_bytes());
    let count = lod.len() - 4;
    lod[count..count + 4].copy_from_slice(&3u32.to_le_bytes());
    let states: Vec<u8> = [[7, 0, 0, 0, 0], [8, 3, 0, 3, 1], [9, 6, 0, 3, 1]]
        .iter()
        .flatten()
        .flat_map(|word: &u32| word.to_le_bytes())
        .collect();
    lod.splice(count + 4..count + 4, states);
    chunks[0].1 = lod;
    chunks[1].1 = tagged(
        b"VRTF",
        &[
            2,
            24,
            4,
            0,
            0x0002_0000,
            0x0c05_0001,
            0x1006_0002,
            0x1406_0102,
        ],
    );
    for (vertex, light) in [[0i16, 0], [8, 0], [0, 4]].iter().enumerate() {
        let at = 16 + 24 * vertex + 20;
        chunks[2].1[at..at + 4].copy_from_slice(&light.map(i16::to_le_bytes).concat());
    }
    let mut ibuf = tagged(b"IBUF", &[0x101, 0, 0]);
    ibuf.extend(
        [0u16, 1, 2, 2, 1, 0, 0, 1, 3]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    chunks[3].1 = ibuf;
    let float = f32::to_bits;
    let mut matd = tagged(b"MATD", &[0x103, 0, rcol::CAS_ROOM_SHADER, 0, 0, 0]);
    matd.extend(tagged(b"MTNF", &[0, 0, 4]));
    push(&mut matd, &[0x6cc0_fd85, 4, 4, 80, 0xe7ca_9166, 4, 4, 96]);
    push(&mut matd, &[0x4f7d_cb9b, 1, 3, 112, 0x4205_20e9, 1, 2, 124]);
    push(&mut matd, &[0x3000_0001, 0, 0, 0, 0x3000_0002, 0, 0, 0]);
    push(&mut matd, &[float(3.), float(2.), float(1.)]);
    push(&mut matd, &[float(1.), float(0.125)]);
    chunks[4].1 = matd;
    let textures = [key(types::DDS, 100), key(types::DDS, 101)];
    container(1, &chunks, &textures)
}

#[test]
fn a_part_keeps_the_triangles_of_each_readable_geometry_state() {
    let input = lit_room();
    let mesh = rcol::parse(&input).unwrap().decode_mesh().unwrap();
    assert_eq!(mesh.indices, [0, 1, 2]);
    let states: Vec<_> = mesh
        .geometry_states
        .iter()
        .map(|state| (state.name, state.part, state.indices.as_slice()))
        .collect();
    assert_eq!(states, [(7, 0, &[][..]), (8, 0, &[2, 1, 0])]);
}

#[test]
fn a_room_material_has_a_light_map_on_the_second_uv_set() {
    let input = lit_room();
    let mesh = rcol::parse(&input).unwrap().decode_mesh().unwrap();
    let room = mesh.lit_room.unwrap();
    assert_eq!(
        room.parts,
        [rcol::LitRoomPart {
            part: 0,
            map: key(types::DDS, 101),
            strength: [3., 2., 1.],
        }]
    );
    assert_eq!(room.uvs, [[0., 0.], [1., 0.], [0., 0.5]]);
    let plain = triangle();
    let plain = rcol::parse(&plain).unwrap().decode_mesh().unwrap();
    assert!(plain.lit_room.is_none() && plain.geometry_states.is_empty());
}

/// The triangle with an untextured material of one shader.
fn blended(shader: u32, diffuse: [f32; 4]) -> Vec<(usize, rcol::Blend)> {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    let mut chunks: Vec<_> = graph
        .chunks
        .iter()
        .map(|chunk| (chunk.tgi.type_id, chunk.data.to_vec()))
        .collect();
    let mut matd = tagged(b"MATD", &[0x103, 0, shader, 0, 0, 0]);
    matd.extend(tagged(b"MTNF", &[0, 0, 3, 0x637d_aa05, 1, 4, 64]));
    push(&mut matd, &[0x1e27_dccd, 1, 1, 80, 0x9572_10ea, 1, 1, 84]);
    push(&mut matd, &diffuse.map(f32::to_bits));
    push(&mut matd, &[2f32.to_bits(), 500f32.to_bits()]);
    chunks[4].1 = matd;
    let rebuilt = container(1, &chunks, &[key(types::DDS, 100)]);
    let mesh = rcol::parse(&rebuilt).unwrap().decode_mesh().unwrap();
    mesh.blends
}

/// Name of a material state.
const LIT: u32 = 0x5137_1ab8;

/// The triangle with the materials of its default, `LIT` and the state named 2.
fn states(materials: [Vec<u8>; 3]) -> rcol::Mesh {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    let mut chunks: Vec<_> = graph
        .chunks
        .iter()
        .map(|chunk| (chunk.tgi.type_id, chunk.data.to_vec()))
        .collect();
    let first = 0x1000_0000 + u32::try_from(chunks.len()).unwrap();
    let mut set = tagged(b"MTST", &[0x200, 0, first, 3]);
    push(&mut set, &[first, 1, first + 1, LIT, first + 2, 2]);
    chunks[4] = (u32::from_le_bytes(*b"MTST"), set);
    chunks.extend(materials.map(|matd| (types::MATD, matd)));
    let rebuilt = container(1, &chunks, &[key(types::DDS, 100)]);
    rcol::parse(&rebuilt).unwrap().decode_mesh().unwrap()
}

#[test]
fn a_material_state_can_change_the_shader_of_a_part() {
    use rcol::Blend;
    let matd = |shader, bloom: f32| {
        let mut matd = tagged(b"MATD", &[0x103, 0, shader, 0, 0, 0]);
        matd.extend(tagged(b"MTNF", &[0, 0, 1, 0x4168_508b, 1, 1, 32]));
        push(&mut matd, &[bloom.to_bits()]);
        matd
    };
    let phong = || matd(0xb910_5a6d, 0.);
    let bright = |bloom| matd(rcol::FULL_BRIGHT_SHADER, bloom);
    // The head lamps of a car: bright by default, lit when they are off.
    let car = states([bright(4.), phong(), bright(4.)]);
    assert!(car.part_full_bright[0].is_some());
    assert!(matches!(car.full_bright_states[..], [(LIT, 0, None)]));
    // A lamp that is lit by default and has two bright states.
    let lamp = states([phong(), bright(4.), bright(2.)]);
    assert!(lamp.part_full_bright.is_empty());
    let factors: Vec<_> = lamp
        .full_bright_states
        .iter()
        .map(|(name, part, state)| (*name, *part, state.as_ref().unwrap().bloom_factor))
        .collect();
    assert_eq!(factors, [(LIT, 0, Some(4.)), (2, 0, Some(2.))]);
    assert!(lamp.blend_states.is_empty());
    // A burnt screen is solid. A shader that is not known keeps the default.
    let glass = states([
        matd(rcol::PHONG_ALPHA_SHADER, 0.),
        phong(),
        matd(0x1234_5678, 0.),
    ]);
    assert_eq!(glass.blend_states, [(LIT, 0, None)]);
    let ghost = states([phong(), matd(rcol::PHONG_ALPHA_SHADER, 0.), phong()]);
    assert!(ghost.blends.is_empty());
    assert_eq!(ghost.blend_states, [(LIT, 0, Some(Blend::Alpha))]);
}

#[test]
fn a_material_state_can_change_the_factor_and_the_holes_of_a_part() {
    const PHONG: u32 = 0xb910_5a6d;
    const HIGH_DETAIL: u32 = 0x8d34_6bbc;
    const MEDIUM_DETAIL: u32 = 0xaede_7105;
    let matd = |shader, color: [f32; 4], threshold: f32| {
        let mut matd = tagged(b"MATD", &[0x103, 0, shader, 0, 0, 0]);
        matd.extend(tagged(b"MTNF", &[0, 0, 3, rcol::DIFFUSE_MAP, 4, 4, 64]));
        push(&mut matd, &[0x637d_aa05, 1, 4, 80, 0xe77a_2b60, 1, 1, 96]);
        push(&mut matd, &[0x3000_0001, 0, 0, 0]);
        push(&mut matd, &color.map(f32::to_bits));
        push(&mut matd, &[threshold.to_bits()]);
        matd
    };
    let uses = |color, cutoff| {
        Some(rcol::DiffuseUse {
            color,
            cutoff,
            shine: None,
        })
    };
    let (white, brown) = ([1.; 4], [0.5, 0.25, 0.125, 0.5]);
    // A plant without holes that wilts, and a state like the default.
    let plant = states([
        matd(PHONG, white, 0.),
        matd(PHONG, brown, 51.),
        matd(PHONG, white, 0.),
    ]);
    let plant = plant.diffuse_uses;
    assert_eq!(plant.part(0, None), uses([1.; 3], 0.));
    assert_eq!(plant.part(0, Some(LIT)), uses([0.5, 0.25, 0.125], 0.4));
    assert_eq!(plant.part(0, Some(2)), uses([1.; 3], 0.));
    assert_eq!(plant.states.len(), 1);
    // A building multiplies no alpha, and its medium detail has no holes.
    let house = states([
        matd(HIGH_DETAIL, brown, 51.),
        matd(MEDIUM_DETAIL, brown, 51.),
        matd(rcol::FULL_BRIGHT_SHADER, brown, 51.),
    ]);
    let house = house.diffuse_uses;
    assert_eq!(house.part(0, None), uses([0.5, 0.25, 0.125], 0.2));
    assert_eq!(house.part(0, Some(LIT)), uses([0.5, 0.25, 0.125], 0.));
    assert_eq!(house.part(0, Some(2)), None);
    // The test starts above 1/255. Nothing is left of a material without alpha.
    let faint = states([
        matd(PHONG, white, 1. / 255.),
        matd(PHONG, white, 1.),
        matd(PHONG, [1., 1., 1., 0.], 80.),
    ]);
    let cutoff = |state| faint.diffuse_uses.part(0, state).unwrap().cutoff;
    assert_eq!(cutoff(None), 0.);
    assert_eq!(cutoff(Some(LIT)), 1. / 255.);
    assert!(cutoff(Some(2)) > 1.);
}

#[test]
fn a_phong_material_names_what_it_reflects() {
    const PHONG: u32 = 0xb910_5a6d;
    let matd = |shader, specular: f32, power: f32, last: u32| {
        let mut matd = tagged(b"MATD", &[0x103, 0, shader, 0, 0, 0]);
        matd.extend(tagged(b"MTNF", &[0, 0, 6]));
        push(&mut matd, &[rcol::DIFFUSE_MAP, 4, 4, 112]);
        push(&mut matd, &[0xad52_8a60, 4, 4, 128]);
        push(&mut matd, &[0x2ce1_1842, 1, 3, 144, 0xf755_f7ff, 1, 1, 156]);
        push(&mut matd, &[0xfb66_a8cb, 1, 1, 160, last, 1, 1, 164]);
        push(&mut matd, &[0x3000_0001, 0, 0, 0, 0x3000_0001, 0, 0, 0]);
        push(
            &mut matd,
            &[specular, specular, specular, power, 0.1, 1.].map(f32::to_bits),
        );
        matd
    };
    const STYLE: u32 = 0x9554_d40f;
    let shine = |materials, state| {
        let uses = states(materials).diffuse_uses;
        uses.part(0, state).and_then(|diffuse| diffuse.shine)
    };
    // The body of a car, without a reflection in one state.
    let car = || {
        [
            matd(PHONG, 1., 200., STYLE),
            matd(PHONG, 0., 200., STYLE),
            matd(PHONG, 1., 20., STYLE),
        ]
    };
    let body = shine(car(), None).unwrap();
    assert_eq!(body.map, key(types::DDS, 100));
    assert_eq!((body.color, body.power), ([1.; 3], 200.));
    assert_eq!((body.offset, body.level), (0.1, 1.));
    assert_eq!(shine(car(), Some(LIT)), None);
    assert_eq!(shine(car(), Some(2)).unwrap().power, 20.);
    // A missing or broken number, and a shader with another rule.
    for other in [
        matd(PHONG, 1., 200., 0x1234_5678),
        matd(PHONG, 1., f32::NAN, STYLE),
        matd(0x8d34_6bbc, 1., 200., STYLE),
    ] {
        assert_eq!(shine([other.clone(), other.clone(), other], None), None);
    }
}

#[test]
fn the_windows_of_a_building_glow_in_one_material_state() {
    const HIGH_DETAIL: u32 = 0x8d34_6bbc;
    let matd = |shader, light: f32, selector: [f32; 3]| {
        let mut matd = tagged(b"MATD", &[0x103, 0, shader, 0, 0, 0]);
        matd.extend(tagged(b"MTNF", &[0, 0, 4, 0xf303_d152, 4, 4, 80]));
        push(&mut matd, &[0x8ef7_1c85, 1, 1, 96, 0x490e_6eb4, 1, 1, 100]);
        push(&mut matd, &[0xbc82_3ddc, 1, 3, 104, 0x3000_0001, 0, 0, 0]);
        push(&mut matd, &[light, 0.5].map(f32::to_bits));
        push(&mut matd, &selector.map(f32::to_bits));
        matd
    };
    let first = [1., 0., 0.];
    let second = [0., 1., 0.];
    let glow = |light| rcol::Emission {
        map: key(types::DDS, 100),
        light,
        bloom: 0.5,
    };
    // Dark by day. The third state is like the default.
    let house = states([
        matd(HIGH_DETAIL, 0., first),
        matd(HIGH_DETAIL, 2., first),
        matd(HIGH_DETAIL, 0., first),
    ]);
    let glows = house.glow.as_deref().unwrap();
    assert_eq!(glows.emission(0, None), Some(glow(0.)));
    assert_eq!(glows.emission(0, Some(LIT)), Some(glow(2.)));
    assert_eq!(glows.states.len(), 1);
    assert_eq!(glows.uvs, [[0., 0.], [1., 0.], [0., 1.]]);
    assert_eq!(*glows.uvs(Some(LIT)), glows.uvs);
    // Another shader of the state does not glow, and Phong ignores the map.
    let ruin = states([
        matd(HIGH_DETAIL, 1., first),
        matd(0xb910_5a6d, 1., first),
        matd(HIGH_DETAIL, 1., second),
    ]);
    let glows = ruin.glow.as_deref().unwrap();
    assert_eq!(glows.emission(0, Some(LIT)), None);
    // The mesh has no second set of coordinates.
    assert_eq!(*glows.uvs(Some(2)), [[0.; 2]; 3]);
    // The shader of shop windows has no factor for the bloom.
    let shop = states([0, 1, 2].map(|_| matd(0x7b03_6c01, 2., first)));
    let shop = shop.glow.as_deref().unwrap().emission(0, None).unwrap();
    assert_eq!((shop.light, shop.bloom), (2., 0.));
    let lamp = states([0, 1, 2].map(|_| matd(0xb910_5a6d, 1., first)));
    assert!(lamp.glow.is_none());
}

#[test]
fn a_lamp_glow_has_its_factors_in_each_material_state() {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    let mut chunks: Vec<_> = graph
        .chunks
        .iter()
        .map(|chunk| (chunk.tgi.type_id, chunk.data.to_vec()))
        .collect();
    let glow = |red: f32| {
        let mut matd = tagged(b"MATD", &[0x103, 0, rcol::ADDITIVE_SHADER, 0, 0, 0]);
        matd.extend(tagged(b"MTNF", &[0, 0, 1, 0x637d_aa05, 1, 4, 32]));
        push(&mut matd, &[red, 0., 0., 1.].map(f32::to_bits));
        matd
    };
    // Private chunk references count from one. The set takes the place of the
    // material that the mesh names, its materials follow at the end.
    let first = 0x1000_0000 + u32::try_from(chunks.len()).unwrap();
    let entries = [first, 1, first + 1, LIT, first, LIT, first, 2];
    let mut set = tagged(b"MTST", &[0x200, 0, first, 4]);
    push(&mut set, &entries);
    chunks[4] = (u32::from_le_bytes(*b"MTST"), set);
    chunks.push((types::MATD, glow(0.)));
    chunks.push((types::MATD, glow(0.5)));
    let rebuilt = container(1, &chunks, &[key(types::DDS, 100)]);
    let mesh = rcol::parse(&rebuilt).unwrap().decode_mesh().unwrap();
    assert!(matches!(mesh.blends[..], [(0, off)] if off.is_empty()));
    // The first entry of a name counts. A state like the default has no row.
    assert!(matches!(mesh.blend_states[..], [(LIT, 0, Some(on))] if !on.is_empty()));
}

#[test]
fn a_blended_part_keeps_the_factors_of_its_material() {
    use rcol::Blend;
    let diffuse = [0.5, 0.25, 0.125, 0.75];
    let glass = blended(rcol::GLASS_FOR_OBJECTS_SHADER, diffuse);
    assert_eq!(glass, [(0, Blend::Glass { diffuse })]);
    let glow = |diffuse| {
        let blends = blended(rcol::ADDITIVE_SHADER, diffuse);
        let (contour, fade) = (2., 500.);
        let expected = Blend::Glow {
            diffuse,
            contour,
            fade,
        };
        assert_eq!(blends, [(0, expected)]);
        blends[0].1
    };
    assert!(!glow(diffuse).is_empty());
    // A lamp that is off has a black glow with an alpha of one.
    assert!(glow([0., 0., 0., 1.]).is_empty());
    let alpha = blended(rcol::PHONG_ALPHA_SHADER, diffuse);
    assert_eq!(alpha, [(0, Blend::Alpha)]);
    // The panes of a building reflect, whatever Diffuse their material names.
    let pane = blended(rcol::GLASS_FOR_RABBIT_HOLES_SHADER, diffuse);
    assert_eq!(pane, [(0, Blend::Pane)]);
    assert!(!pane[0].1.is_empty());
    assert_eq!(blended(0xb910_5a6d, diffuse), []);
}

#[test]
fn a_skipped_empty_group_does_not_renumber_material_slots() {
    let input = triangle();
    let graph = rcol::parse(&input).unwrap();
    let mut chunks: Vec<_> = graph
        .chunks
        .iter()
        .map(|chunk| (chunk.tgi.type_id, chunk.data.to_vec()))
        .collect();
    let mut lod = tagged(b"MLOD", &[0x201, 2, 88]);
    push(&mut lod, &[0; 22]);
    lod.extend_from_slice(&chunks[0].1[12..]);
    chunks[0].1 = lod;
    let rebuilt = container(1, &chunks, &[key(types::DDS, 100)]);
    let mesh = rcol::parse(&rebuilt).unwrap().decode_mesh().unwrap();
    assert_eq!(mesh.parts.len(), 1);
    assert_eq!(mesh.part_groups, [1]);
}

#[test]
fn resolves_external_model_lods_without_loading_during_parse() {
    let mut modl = tagged(b"MODL", &[0x102, 1]);
    push(&mut modl, &[0; 9]);
    push(
        &mut modl,
        &[0x3000_0001, 0, 2, 150f32.to_bits(), f32::MAX.to_bits()],
    );
    let lod_key = key(types::MLOD, 8);
    let mut bytes = container(1, &[(types::MODL, modl)], &[lod_key]);
    bytes[..4].copy_from_slice(&1u32.to_le_bytes());
    let model = rcol::parse(&bytes).unwrap();
    let lods = model.lods().unwrap();
    assert_eq!(lods[0].target, lod_key);
    assert!(lods[0].is_external());
    assert_eq!(lods[0].distances, [150., f32::MAX]);
    let mesh = model
        .decode_lod(&lods[0], |tgi| (tgi == lod_key).then(triangle))
        .unwrap();
    assert_eq!(mesh.indices, [0, 1, 2]);
    assert_eq!(mesh.lods[0].id, 2);
}

#[test]
fn a_model_names_the_boxes_and_the_range_of_its_fading() {
    use oh_formats::rcol::modl::{camera_fade, CameraFade, FadeRange};
    let corners = |low: f32, high: f32| [low, low, low, high, high, high].map(f32::to_bits);
    let model = |version, boxes: &[[u32; 6]], kind, start: f32| {
        let mut modl = tagged(b"MODL", &[version, 0]);
        push(&mut modl, &corners(-4., 4.));
        push(&mut modl, &[boxes.len() as u32]);
        push(&mut modl, boxes.as_flattened());
        push(&mut modl, &[kind, start.to_bits()]);
        modl
    };
    let bounds = [[-4.; 3], [4.; 3]];
    assert_eq!(
        camera_fade(&model(0x102, &[corners(1., 2.)], 2, 0.)).unwrap(),
        CameraFade {
            range: FadeRange::RabbitHole,
            bounds,
            boxes: vec![[[1.; 3], [2.; 3]]],
        }
    );
    // Without boxes the bounds of the model count.
    for (version, kind, range) in [
        (0x102, 1, FadeRange::From(7.)),
        (0x102, 3, FadeRange::Object),
        (0x102, 0, FadeRange::Unset),
        (0x102, 4, FadeRange::Unset),
        (0x100, 2, FadeRange::Unset),
    ] {
        assert_eq!(
            camera_fade(&model(version, &[], kind, 7.)).unwrap(),
            CameraFade {
                range,
                bounds,
                boxes: vec![bounds],
            }
        );
    }
}

#[test]
fn resolves_geometry_and_material_variants_for_each_internal_model_lod() {
    let first_key = key(types::MLOD, 2);
    let second_key = key(types::MLOD, 3);
    let mut modl = tagged(b"MODL", &[0x101, 2]);
    push(&mut modl, &[0; 6]);
    push(&mut modl, &[0x1000_0001, 0, 0, 0, 0]);
    push(&mut modl, &[2, 0, 1, 0, 0]);
    let mlod = |name, material, index_buffer| {
        let mut bytes = tagged(b"MLOD", &[0x201, 1, 108]);
        push(
            &mut bytes,
            &[0, material, 0, 0, index_buffer, 3, 0, 0, 0, 0, 3, 1],
        );
        push(&mut bytes, &[0; 9]);
        push(&mut bytes, &[1, name, 0, 0, 3, 1]);
        bytes
    };
    let ibuf = |indices: [u16; 3]| {
        let mut bytes = tagged(b"IBUF", &[0x101, 0, 0]);
        bytes.extend(indices.into_iter().flat_map(u16::to_le_bytes));
        bytes
    };
    let mut material = tagged(b"MATD", &[0x102, 0, 0, 0]);
    material.extend(tagged(b"MTNF", &[0, 0, 0]));
    let bytes = container(
        2,
        &[
            (types::MODL, modl),
            (types::MLOD, mlod(11, 0x1000_0002, 0x1000_0004)),
            (types::MLOD, mlod(22, 0x1000_0003, 0x1000_0005)),
            (
                u32::from_le_bytes(*b"MTST"),
                tagged(b"MTST", &[0x200, 0, 0, 1, 0x1000_0006, 111]),
            ),
            (
                u32::from_le_bytes(*b"MTST"),
                tagged(b"MTST", &[0x200, 0, 0, 1, 0x1000_0006, 222]),
            ),
            (0x01d0_e70f, ibuf([0, 1, 2])),
            (0x01d0_e70f, ibuf([2, 1, 0])),
            (types::MATD, material),
        ],
        &[],
    );
    let graph = rcol::parse(&bytes).unwrap();
    let lods = graph.lods().unwrap();
    assert_eq!(
        lods.iter().map(|lod| lod.target).collect::<Vec<_>>(),
        [second_key, first_key]
    );
    assert!(lods.iter().all(|lod| !lod.is_external()));
    for (key, name, indices, material_name) in [
        (first_key, 11, [0, 1, 2], 111),
        (second_key, 22, [2, 1, 0], 222),
    ] {
        let geometry = graph.geometry_variants_for(key).unwrap();
        let materials = graph.material_variants_for(key).unwrap();
        assert_eq!(geometry.len(), 1);
        assert_eq!((geometry[0].lod, geometry[0].name), (key, name));
        assert_eq!(geometry[0].indices, indices);
        assert_eq!(materials.len(), 1);
        assert_eq!((materials[0].lod, materials[0].name), (key, material_name));
    }
    let other_group = Tgi {
        group: 0,
        ..second_key
    };
    assert!(graph.geometry_variants_for(other_group).is_err());
    assert!(graph.material_variants_for(other_group).is_err());
}

#[test]
fn a_declared_empty_mlod_has_no_geometry() {
    let input = container(1, &[(types::MLOD, tagged(b"MLOD", &[0x201, 0]))], &[]);
    let mesh = rcol::parse(&input).unwrap().decode_mesh().unwrap();
    assert!(mesh.indices.is_empty());
    assert!(mesh.positions.is_empty());
}

proptest! {
    #[test]
    fn malformed_rcol_never_panics(edits in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16)) {
        let mut data = triangle();
        for (index, mask) in edits {
            let offset = index % data.len();
            data[offset] ^= mask;
        }
        if let Ok(graph) = rcol::parse(&data) {
            let _ = graph.decode_mesh();
            let _ = graph.lods();
        }
    }
}
