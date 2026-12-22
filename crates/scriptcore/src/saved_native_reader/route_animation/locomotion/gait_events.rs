//! What the clips of the installed gaits send. Prints counters only.

use super::*;
use anyhow::Context;
use oh_formats::clip::{parse_events, EventKind};
use std::collections::{BTreeMap, BTreeSet};

#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_gait_clips_carry_these_events() -> anyhow::Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let game = std::path::PathBuf::from(game);
    let products =
        crate::resources::product_flags(|name| game.join(name).join("GameData").is_dir());
    let install = oh_vfs::GameInstall::discover(&game)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let table = Table::load(&vfs, products).map_err(|_| anyhow::anyhow!("no table"))?;
    let mut keys = BTreeMap::<Tgi, BTreeSet<String>>::new();
    let rows = table
        .styles
        .values()
        .flatten()
        .chain(table.stairs.values().flatten().map(|s| &s.variant));
    for row in rows {
        for (phase, &index) in &row.phases {
            for key in table.cycles[index].keys() {
                keys.entry(key)
                    .or_default()
                    .insert(format!("{:X} {phase:?}", row.profile.species));
            }
        }
    }
    let mut kinds = BTreeMap::<String, [usize; 2]>::new();
    let mut sounds = BTreeMap::<String, usize>::new();
    let (mut missing, mut silent) = (0, 0);
    for (key, uses) in &keys {
        let Some(bytes) = vfs.get(key).and_then(|e| vfs.read(&e).ok()) else {
            missing += 1;
            continue;
        };
        let events = parse_events(&bytes)?.events;
        silent += usize::from(events.is_empty());
        let mut seen = BTreeSet::new();
        for event in &events {
            for u in uses {
                let k = format!("{:?} {u}", event.kind);
                kinds.entry(k.clone()).or_default()[0] += 1;
                if seen.insert(k.clone()) {
                    kinds.entry(k).or_default()[1] += 1;
                }
            }
            let k = format!("ALL {:?} flags {:x}", event.kind, event.flags);
            kinds.entry(k).or_default()[0] += 1;
            if event.kind == EventKind::Sound {
                *sounds
                    .entry(String::from_utf8_lossy(event.sound().unwrap()).into_owned())
                    .or_default() += 1;
            } else {
                eprintln!(
                    "ZZ {:?} {} id {} name {:?} payload {:x?} of {:?}",
                    event.kind,
                    event.time,
                    event.id,
                    String::from_utf8_lossy(event.name),
                    &event.payload[..event.payload.len().min(24)],
                    uses
                );
            }
        }
    }
    eprintln!(
        "R100 clips {} missing {missing} silent {silent} {kinds:#?}",
        keys.len()
    );
    eprintln!("R100 sounds {} {sounds:?}", sounds.len());
    Ok(())
}
