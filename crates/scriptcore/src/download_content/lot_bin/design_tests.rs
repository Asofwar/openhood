use super::*;
use crate::{
    design::{preset_picture, Drawn},
    download_content::{source::Reader, streams::Transfer},
};
use anyhow::{Context, Result};
use oh_dbpf::Package;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    time::{Duration, Instant},
};

/// Every design of the lots that the scripts place in a new town: the picture
/// drawn ahead for the whole lot is the one that the object gets for itself.
/// The printed sum compares the pictures of two builds.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn objects_of_a_library_lot_share_the_pictures_of_their_designs() -> Result<()> {
    crate::resources::configure_for_tests()?;
    let root = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game")?);
    let mut files = Vec::new();
    for pack in ["EP2", "EP3", "EP5", "EP6"] {
        let folder = root.join(pack).join("GameData/Shared/NonPackaged/Library");
        let mut lots = std::fs::read_dir(folder)?
            .map(|file| Ok(file?.path()))
            .collect::<Result<Vec<_>>>()?;
        lots.sort();
        // All lots take a quarter of an hour.
        lots.truncate(2);
        files.extend(lots);
    }
    let (mut designs, mut missing, mut sum) = (0, 0, DefaultHasher::new());
    let mut times = [Duration::ZERO; 2];
    for path in files {
        let Ok(library) = Package::open(&path) else {
            continue;
        };
        let Some(id) = library.entries().iter().find(|e| e.tgi.type_id == HEADER) else {
            continue;
        };
        let id = id.tgi.instance;
        let entry = |key| library.entries().iter().find(|e| e.tgi == key);
        let resource = |key| Some(library.read(entry(key)?).ok()?.into_owned());
        let block = resource(key(OBJECTS, id)).context("objects")?;
        let native = Block::read(&block, true).context("objects")?;
        let list = resource(key(store::IDS, id)).context("ids")?;
        let mut list = Reader(&list);
        let count = list.u32().context("count")? as usize;
        let transfer = Transfer {
            keys: native.global,
            ids: list.ids(count).context("ids")?,
            ..Default::default()
        };
        let mut own = [Duration::ZERO; 2];
        let mut presets = Vec::new();
        for state in objects::states(native.bytes, &transfer, &native.local) {
            let Some(design) = state.extra.design else {
                continue;
            };
            let inline = state.extra.inline.get(&design).cloned();
            let Some(data) = inline.or_else(|| resource(design)) else {
                missing += 1;
                continue;
            };
            let start = Instant::now();
            let alone = preset_picture(&data, &mut Drawn::default());
            own[0] += start.elapsed();
            missing += usize::from(alone.is_none());
            presets.push((data, alone.clone()));
            designs += 1;
            alone.hash(&mut sum);
        }
        let start = Instant::now();
        let mut ahead = Drawn::ahead(presets.iter().map(|(data, _)| data.clone()));
        own[1] = start.elapsed();
        for (data, alone) in presets {
            assert!(preset_picture(&data, &mut ahead) == alone);
        }
        println!("{own:?} {}", path.display());
        times = std::array::from_fn(|i| times[i] + own[i]);
    }
    println!(
        "{designs} designs, {missing} without a picture, {times:?}, sum {:016X}",
        sum.finish()
    );
    assert!(designs > missing && missing * 10 < designs);
    Ok(())
}
