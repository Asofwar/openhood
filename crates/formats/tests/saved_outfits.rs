use oh_dbpf::{Package, Tgi};
use oh_formats::{saved_outfits, sim_presets, types};

#[test]
#[ignore = "requires the P01 Aurora Skies .nhd in OPENHOOD_TEST_NHD"]
fn saved_sim_outfits_come_from_the_sim_service_stream() {
    let package = Package::open(std::env::var_os("OPENHOOD_TEST_NHD").unwrap()).unwrap();
    let read = |key: Tgi| {
        let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
        Some(package.read(entry).unwrap().into_owned())
    };
    assert!(package
        .entries()
        .iter()
        .all(|entry| entry.tgi.type_id != types::SIMO));
    let ids = saved_outfits::parse_key_ids(&read(saved_outfits::KEY_TABLE).unwrap()).unwrap();
    let mut outfits = Vec::new();
    for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
        let key = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance,
        };
        let Some(chunk) = read(key) else { break };
        outfits.extend(saved_outfits::parse_outfit_chunk(&chunk, &ids).unwrap());
    }
    assert_eq!(outfits.len(), 822);
    for (key, bytes) in &outfits {
        assert_eq!(key.type_id, types::SIMO);
        let outfit = sim_presets::parse_simo(bytes).unwrap();
        assert_eq!(outfit.version, 21);
        assert!(!outfit.parts.is_empty());
    }
    let sample = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: 0x579A_1760_AF38_8E0A,
    };
    let (_, bytes) = outfits.iter().find(|(key, _)| *key == sample).unwrap();
    let outfit = sim_presets::parse_simo(bytes).unwrap();
    assert!(outfit
        .parts
        .iter()
        .any(|part| part.key.is_some_and(|key| key.type_id == 0x034A_EECB)));
}
