//! Opens the lots of an installed world and counts what is wrong with their
//! walls. The game waits for the walls of a lot before a household is played
//! there.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::types::LDES;
use oh_render::preview::{wgpu, PreviewRenderer};
use oh_ui::lot_data::viewer::{open_lot, LiveSurfaces, Rebuilt};
use oh_world::lot_detail::Status;

/// Set `OPENHOOD_TEST_WORLD` to another file name than Sunset Valley and
/// `OPENHOOD_TEST_LOT` to one lot in hexadecimal.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and a local wgpu adapter"]
fn no_lot_of_an_installed_world_waits_for_its_walls() -> Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let name = std::env::var("OPENHOOD_TEST_WORLD").unwrap_or_else(|_| "Sunset Valley".into());
    let only = std::env::var("OPENHOOD_TEST_LOT").unwrap_or_default();
    let world = std::path::PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds")
        .join(format!("{name}.world"));
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let (mut opened, mut waiting) = (0, 0);
    let is_wall = |issue: &&String| issue.contains(" wall") && !issue.contains("identified");
    let mut reasons = BTreeMap::<String, usize>::new();
    for entry in Package::open(&world)?.entries() {
        let key = entry.tgi;
        if key.type_id != LDES || !format!("{:016X}", key.instance).contains(only.as_str()) {
            continue;
        }
        let preset = format!("world:{}#{key}", world.display());
        let budget = 64 * 1024 * 1024;
        let mut lot = open_lot(&preset, &[], 0, budget, (&device, &queue), &preview)?;
        opened += 1;
        let walls = lot.wall_geometry_readiness();
        if walls != Status::Complete {
            waiting += 1;
            println!("{:016X} {walls:?}", key.instance);
        }
        let issues = lot.structure_issues().iter().filter(is_wall);
        let issues: Vec<_> = issues.cloned().collect();
        for issue in &issues {
            let reason = issue.rsplit_once(": ").map_or(issue.as_str(), |it| it.1);
            *reasons.entry(reason.to_owned()).or_default() += 1;
        }
        // An edit makes the building anew, with the same walls to leave out.
        let job = lot.rebuild().context("a lot without streams")?;
        let stop = AtomicBool::new(false);
        let live = LiveSurfaces::default();
        match job.run(Vec::new(), live, (&device, &queue), &preview, &stop)? {
            Rebuilt::Building(building) => lot.install(&device, *building)?,
            Rebuilt::Whole(reason) => bail!("{:016X} is not rebuilt: {reason}", key.instance),
        }
        let again = lot.structure_issues().iter().filter(is_wall);
        // It reads the openings twice, and names those that fail twice.
        let named: BTreeSet<_> = again.collect();
        ensure!(
            lot.wall_geometry_readiness() == walls && named == issues.iter().collect(),
            "{:016X} is {:?} after a rebuild: {named:?}, not {issues:?}",
            key.instance,
            lot.wall_geometry_readiness(),
        );
    }
    ensure!(opened > 0, "no lot in {}", world.display());
    println!("{opened} lots: {reasons:#?}");
    ensure!(
        waiting == 0,
        "{waiting} of {opened} lots wait for their walls"
    );
    Ok(())
}
