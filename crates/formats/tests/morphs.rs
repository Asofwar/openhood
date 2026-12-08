use oh_dbpf::Tgi;
use oh_formats::{morphs, types};
use proptest::prelude::*;

#[test]
fn geometry_tracks_signed_offsets_against_each_level_base() {
    let bytes = geometry();
    let geometry = morphs::parse_geometry(&bytes).unwrap();
    let levels = &geometry.regions[0].levels;
    assert_eq!(levels[0].first_vertex, 101);
    assert_eq!(levels[0].vertex_count, 4);
    let delta = levels[0].delta(101).unwrap();
    assert_eq!(delta.position, Some([0.5, -0.5, 0.]));
    assert_eq!(delta.normal, Some([0., 0.25, 0.]));
    assert!(levels[0].delta(102).is_none());
    assert_eq!(levels[0].delta(103).unwrap().normal, Some([0., 0.25, 0.]));
    assert_eq!(
        levels[0].delta(104).unwrap().position,
        Some([0.5, -0.5, 0.])
    );
    assert_eq!(levels[1].delta(301).unwrap().position, Some([-1., 0., 0.]));

    let mut out_of_bounds = bytes.clone();
    out_of_bounds[100..102].copy_from_slice(&31u16.to_le_bytes());
    assert!(morphs::parse_geometry(&out_of_bounds).is_err());
    for end in 0..bytes.len() {
        assert!(morphs::parse_geometry(&bytes[..end]).is_err());
    }
}

#[test]
fn named_blends_resolve_the_inline_geometry_and_indexed_keys() {
    let geometry = key(types::BGEO);
    let proxy = key(types::VPXY);
    let mut body = vec![2, 0, b'X'];
    words(&mut body, &[2]);
    tgi(&mut body, geometry);
    words(&mut body, &[1, 4, 1, 0x1048, 0.5f32.to_bits(), 0, 0]);
    let blend = keyed(8, &body, &[proxy], 8);
    let parsed = morphs::parse_blend(&blend).unwrap();
    assert_eq!(parsed.geometry, Some(geometry));
    assert_eq!(parsed.regions[0].geometry[0].target, Some(proxy));
    assert_eq!(parsed.regions[0].geometry[0].amount, 0.5);
    assert_eq!(parsed.regions[0].region, 4);

    let mut invalid = body.clone();
    invalid[43..47].copy_from_slice(&1u32.to_le_bytes());
    assert!(morphs::parse_blend(&keyed(8, &invalid, &[proxy], 8)).is_err());
    let mut unit = vec![0; 8];
    words(&mut unit, &[1, 0]);
    unit.extend([0; 13]);
    assert_eq!(
        morphs::parse_unit(&keyed(3, &unit, &[key(types::FACE)], 0)).unwrap(),
        [Some(key(types::FACE))]
    );
}

#[test]
fn bone_deltas_read_untagged_version_one_chunk() {
    let mut bond = Vec::new();
    words(&mut bond, &[3, 1, 0, 0, 1]);
    bond.extend(10u64.to_le_bytes());
    words(&mut bond, &[types::BONE_DELTA, 7, 44, 52, 1, 1, 42]);
    bond.extend(
        [0.25f32, -0.5, 0., 0., 0.125, 0., 0., 0., 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    let deltas = morphs::parse_bone_deltas(&bond).unwrap();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].hash, 42);
    assert_eq!(deltas[0].translation, [0.25, -0.5, 0.]);
    assert_eq!(deltas[0].scale, [0., 0.125, 0.]);
    assert_eq!(deltas[0].rotation, [0.; 4]);
    for end in 0..bond.len() {
        assert!(morphs::parse_bone_deltas(&bond[..end]).is_err());
    }
    let mut invalid = bond;
    invalid[56..60].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(morphs::parse_bone_deltas(&invalid).is_err());
}

fn geometry() -> Vec<u8> {
    let mut bytes = b"BGEO".to_vec();
    words(&mut bytes, &[0x300, 1, 4, 5, 3, 8, 12, 44, 100, 110]);
    words(
        &mut bytes,
        &[0x1048, 4, 101, 4, 2, 301, 1, 1, 0, 0, 0, 0, 0, 0],
    );
    bytes.extend([3i16, 0, 6, -3, 1].into_iter().flat_map(i16::to_le_bytes));
    for vector in [[1000i16, -1000, 0], [0, 500, 0], [-2000, 0, 0]] {
        bytes.extend(
            vector
                .map(|value| (value as u16) ^ 0x8000)
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
    }
    bytes
}

fn keyed(version: u32, body: &[u8], keys: &[Tgi], extra: u32) -> Vec<u8> {
    let mut record = Vec::new();
    words(
        &mut record,
        &[
            version,
            4 + body.len() as u32,
            4 + 16 * keys.len() as u32 + extra,
        ],
    );
    record.extend(body);
    words(&mut record, &[keys.len() as u32]);
    for &key in keys {
        tgi(&mut record, key);
    }
    record
}

fn tgi(bytes: &mut Vec<u8>, key: Tgi) {
    words(bytes, &[key.type_id, key.group]);
    bytes.extend(key.instance.to_le_bytes());
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
}

fn key(type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 7,
        instance: 10,
    }
}

proptest! {
    #[test]
    fn malformed_morph_resources_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        let _ = morphs::parse_geometry(&bytes);
        let _ = morphs::parse_blend(&bytes);
        let _ = morphs::parse_unit(&bytes);
        let _ = morphs::parse_bone_deltas(&bytes);
    }
}
