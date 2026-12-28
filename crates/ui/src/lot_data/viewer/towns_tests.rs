//! Opens lots of the installed towns. Pictures go to
//! `OPENHOOD_TEST_FRAME_OUTPUT` when it is set, never to the repository.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, types};
use oh_vfs::GameInstall;

use super::{
    precipitation::tests::{save, Stage},
    wgpu, BuildingView, LotFrameStatus,
};

/// France paints with an image that no installed package holds. Its lots keep
/// the baked ground and say so.
const ABSENT_IMAGE: &str = "00B2D882:08000000:EA629B2614D3E631";

/// Draws until every model is there, for five minutes at most.
fn settle(stage: &mut Stage, pose: [[f32; 3]; 2]) -> Result<LotFrameStatus> {
    let begin = Instant::now();
    loop {
        let (status, _) = stage.render(pose, BuildingView::Exterior, false)?;
        stage.device.poll(wgpu::PollType::wait_indefinitely())?;
        let ready = status.pending_resources == 0 && status.loading == 0;
        if ready && begin.elapsed().as_secs() >= 2 {
            return Ok(status);
        }
        ensure!(
            begin.elapsed().as_secs() <= 300,
            "{} resources and {} models never came",
            status.pending_resources,
            status.loading
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A house of the middle of the list, on land.
fn a_lot(world: &Path) -> Result<Option<u64>> {
    let package = Package::open(world)?;
    let mut lots = Vec::new();
    for entry in package.entries() {
        if entry.tgi.type_id == types::LDES {
            let bytes = package.read(entry)?;
            let lot = lot::parse_description(&bytes)?;
            if !lot.houseboat && lot.dimensions.iter().all(|&side| side <= 40) {
                lots.push(entry.tgi.instance);
            }
        }
    }
    lots.sort_unstable();
    Ok(lots.get(lots.len() / 2).copied())
}

/// The worlds differ in the size of their land, in the count of paint layers,
/// in the sizes of the paint images and in the sets of road textures.
/// `OPENHOOD_TEST_LOTS`, as `world path#lot;...`, chooses other lots.
#[test]
#[ignore = "requires the worlds of OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR and a wgpu adapter"]
fn every_town_has_its_land_its_streets_and_sharp_ground() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let user = std::env::var_os("OPENHOOD_USER_DIR").map(PathBuf::from);
    let lots = match std::env::var("OPENHOOD_TEST_LOTS").unwrap_or_default() {
        lots if !lots.is_empty() => lots
            .split(';')
            .map(|lot| {
                let (world, lot) = lot.rsplit_once('#').context("expected world#lot")?;
                Ok((PathBuf::from(world), u64::from_str_radix(lot, 16)?))
            })
            .collect::<Result<Vec<_>>>()?,
        _ => {
            let install = GameInstall::discover_with_user_content(game.as_ref(), user.as_deref())?;
            let mut lots = Vec::new();
            for source in install.sources() {
                let world = source.path();
                if (world.extension()).is_some_and(|kind| kind.eq_ignore_ascii_case("world")) {
                    lots.extend(a_lot(world)?.map(|lot| (world.to_path_buf(), lot)));
                }
            }
            lots
        }
    };
    assert!(!lots.is_empty());
    let mut wrong = Vec::new();
    for (world, lot) in lots {
        let name = world
            .file_stem()
            .context("no world name")?
            .to_string_lossy();
        let path = world.to_str().context("the path is not Unicode")?;
        let mut stage = Stage::open_lot(path, &format!("{lot:016X}"), 256 << 20)?;
        let [width, depth] = stage.lot.lot_extent;
        let middle = [width / 2., 0., depth / 2.];
        for (view, pose) in [
            ("start", [stage.lot.start.eye.to_array(), middle]),
            (
                "near",
                [[middle[0], 9., depth + 4.], [middle[0], 0., depth - 4.]],
            ),
        ] {
            let status =
                settle(&mut stage, pose).with_context(|| format!("{name} {lot:016X} {view}"))?;
            eprintln!(
                "{name} {lot:016X} {view}: {} drawn, {} failed, {} left out, {} tiles of land, streets {}",
                status.drawn,
                status.detail_load_failures,
                status.over_budget,
                status.world_terrain_mesh_draws,
                status.streets_drawn
            );
            if status.world_terrain_mesh_draws == 0 {
                wrong.push(format!("{name} {lot:016X} {view}: no land"));
            }
            save(
                &format!("{name}-{lot:016X}-{view}").replace(' ', "-"),
                &stage.picture()?,
            )?;
        }
        if !stage.lot.has_streets() {
            wrong.push(format!("{name} {lot:016X}: no streets"));
        }
        for issue in stage.lot.structure_issues() {
            let kind = issue.split(':').next().unwrap_or_default();
            if ["world", "World", "Local paint"]
                .iter()
                .any(|word| kind.contains(word))
                && !issue.ends_with(ABSENT_IMAGE)
            {
                wrong.push(format!("{name} {lot:016X}: {issue}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
