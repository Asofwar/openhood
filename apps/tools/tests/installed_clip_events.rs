use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Context, Result};
use oh_formats::{
    clip::{self, EventKind},
    types,
};
use oh_vfs::{GameInstall, Vfs};

fn count<K: Ord>(map: &mut BTreeMap<K, usize>, key: K) {
    *map.entry(key).or_default() += 1;
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_clip_event_tables_are_read_to_the_end() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut clips = BTreeMap::new();
    let mut versions = BTreeMap::new();
    let mut stopped = BTreeMap::new();
    // Events, clips, at zero, after the length, more than a second after it.
    let mut kinds: BTreeMap<EventKind, [usize; 5]> = BTreeMap::new();
    let mut flags = BTreeMap::new();
    let mut most = 0;
    let mut unordered = 0;
    let mut early = 0;
    for entry in vfs.iter_type(types::CLIP) {
        let Ok(bytes) = vfs.read(&entry) else {
            count(&mut clips, "unreadable resource".to_owned());
            continue;
        };
        let table = match clip::parse_events(&bytes) {
            Ok(table) => table,
            Err(error) => {
                count(&mut clips, format!("table refused: {error}"));
                continue;
            }
        };
        count(
            &mut clips,
            match (table.version, table.declared) {
                (0, _) => "no table",
                (_, 0) => "empty table",
                _ => "events",
            }
            .to_owned(),
        );
        if table.version != 0 {
            count(&mut versions, table.version);
        }
        if let Some(error) = &table.stopped {
            println!("{entry:?}: {error}");
            count(&mut stopped, error.to_string());
        }
        most = most.max(table.events.len());
        let length = clip::parse_root_motion(&bytes)
            .map(|clip| f32::from(clip.frame_count.saturating_sub(1)) * clip.seconds_per_frame)
            .unwrap_or(f32::INFINITY);
        let mut seen = BTreeMap::new();
        for event in &table.events {
            let row = kinds.entry(event.kind).or_default();
            row[0] += 1;
            row[1] += usize::from(seen.insert(event.kind, ()).is_none());
            row[2] += usize::from(event.time <= 0.);
            row[3] += usize::from(event.time > length);
            row[4] += usize::from(event.time > length + 1.);
            early += usize::from(event.time < 0.);
            count(&mut flags, (event.kind, event.flags));
        }
        // The parser sorts; compare with the identifiers' file order cheaply.
        unordered += usize::from(!table.events.windows(2).all(|pair| pair[0].id <= pair[1].id));
    }
    println!("clips: {clips:?}\nversions: {versions:x?}\nstopped: {stopped:?}\nmost events: {most}; before zero: {early}; ids out of order: {unordered}");
    println!("kind: [events, clips, at zero, after length, after length + 1 s]\n{kinds:#?}\nflags: {flags:x?}");
    assert!(kinds[&EventKind::Script][0] > 0);
    Ok(())
}
