use std::path::Path;

use anyhow::Context;
use oh_formats::motive_tuning::{parse_motives, KEY};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn reads_supported_motives_from_the_winning_resource() -> anyhow::Result<()> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let install = GameInstall::discover(Path::new(&path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let entry = vfs.get(&KEY).context("Motives resource is missing")?;
    let parsed = parse_motives(&vfs.read(&entry)?)?;
    let entries = [parsed.energy, parsed.engagement];
    let motives = entries.iter().flatten().count();
    let fields = entries
        .into_iter()
        .flatten()
        .flat_map(|entry| [entry.initial_min, entry.initial_max, entry.decay_value])
        .flatten()
        .count();
    println!("key={KEY} supported_motives={motives} numeric_fields={fields}");
    assert_eq!(motives, 2);
    assert!(fields >= 4);
    Ok(())
}
