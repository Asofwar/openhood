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

/// Prints one line per installed world: its outfits, by version.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn residents_of_installed_worlds_have_their_outfits() -> Result<(), Box<dyn std::error::Error>> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").ok_or("OPENHOOD_GAME_DIR")?;
    let (mut folders, mut worlds) = (vec![std::path::PathBuf::from(game)], 0);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if path.extension() != Some("world".as_ref()) {
                continue;
            }
            let package = Package::open(&path)?;
            let read = |instance, type_id, group| {
                let key = Tgi {
                    type_id,
                    group,
                    instance,
                };
                let entry = package.entries().iter().find(|entry| entry.tgi == key);
                entry.map(|entry| package.read(entry)).transpose()
            };
            let part = |instance| read(instance, saved_outfits::STREAM_TYPE, 0);
            let table = saved_outfits::KEY_TABLE;
            let Some(table) = read(table.instance, table.type_id, table.group)? else {
                continue;
            };
            let ids = saved_outfits::parse_key_ids(&table)?;
            let mut outfits = Vec::new();
            if part(saved_outfits::PRESET_CHUNK)?.is_some() {
                for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
                    let Some(chunk) = part(instance)? else { break };
                    outfits.extend(saved_outfits::parse_outfit_chunk(&chunk, &ids)?);
                }
            } else if let Some(stream) = part(saved_outfits::WHOLE_STREAM)? {
                outfits = saved_outfits::parse_whole_stream(&stream, &ids)?;
            }
            let mut versions = std::collections::BTreeMap::new();
            for (key, bytes) in &outfits {
                assert_eq!(key.type_id, types::SIMO);
                let outfit = match sim_presets::parse_simo(bytes) {
                    Ok(outfit) => outfit,
                    // Sunset Valley keeps one outfit whose third body weight is
                    // not a number.
                    Err(_) if key.instance == 0x9313_D5F2_0411_C0B5 => continue,
                    Err(error) => return Err(format!("{}, {key}: {error}", path.display()).into()),
                };
                assert!(!outfit.parts.is_empty());
                *versions.entry(outfit.version).or_insert(0) += 1;
            }
            println!("{:?} {versions:?}", path.file_name());
            assert!(!outfits.is_empty());
            worlds += 1;
        }
    }
    assert!(worlds > 0);
    Ok(())
}
