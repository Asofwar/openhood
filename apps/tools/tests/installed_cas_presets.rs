use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use oh_assets::preset_audit::{self, Issue};
use oh_formats::types;
use oh_vfs::{GameInstall, Vfs};

#[derive(Default, Debug)]
struct Totals {
    indexed: usize,
    read: usize,
    complete: usize,
    with_missing: usize,
    with_missing_direct: usize,
    with_unreadable: usize,
    with_unknown_structure: usize,
    versions: BTreeMap<Option<u32>, usize>,
    missing_types: BTreeMap<u32, usize>,
    structure_errors: BTreeMap<String, usize>,
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_presets_report_each_winning_key_once() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut all = BTreeMap::<u32, Totals>::new();
    let mut seen = BTreeSet::new();
    for report in preset_audit::presets(&vfs) {
        assert!(seen.insert(report.key), "duplicate report");
        let stats = all.entry(report.key.type_id).or_default();
        stats.indexed += 1;
        stats.read += usize::from(report.read);
        stats.complete += usize::from(report.is_complete());
        stats.with_missing_direct += usize::from(report.missing_direct > 0);
        *stats.versions.entry(report.version).or_default() += 1;
        let mut missing = false;
        let mut unreadable = false;
        let mut unknown = false;
        for issue in report.problems {
            match issue.issue {
                Issue::Missing => {
                    missing = true;
                    *stats.missing_types.entry(issue.key.type_id).or_default() += 1;
                }
                Issue::Unreadable => unreadable = true,
                Issue::Structure(reason) => {
                    unknown = true;
                    *stats.structure_errors.entry(reason).or_default() += 1;
                }
            }
        }
        stats.with_missing += usize::from(missing);
        stats.with_unreadable += usize::from(unreadable);
        stats.with_unknown_structure += usize::from(unknown);
    }
    for (kind, stats) in &all {
        println!("{kind:08X} {stats:?}");
        assert_eq!(stats.indexed, vfs.iter_type(*kind).count());
    }
    assert!(all.get(&types::SIME).is_some_and(|stats| stats.read > 0));
    assert!(all.get(&types::SIMO).is_some_and(|stats| stats.read > 0));
    Ok(())
}
