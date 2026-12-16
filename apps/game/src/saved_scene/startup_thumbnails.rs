//! Portrait producers can be called at startup, before any lot has a
//! renderer. In that interval only the installation and user mounts are needed.
use std::{collections::BTreeMap, path::Path};

use anyhow::{ensure, Context, Result};
use oh_assets::{character_assembly, AssetServer};
use oh_scriptcore::thumbnail_frame::{
    SetGroupPortraitProducerV1, SetPortraitProducerV1, SET_GROUP_PORTRAIT_PRODUCER_V1,
    SET_PORTRAIT_PRODUCER_V1,
};
use oh_vfs::{GameInstall, Vfs};

use super::{export_portrait, sims, LotSpatialReadiness, SavedSceneWorker, ASSET_BUDGET, REQUESTS};

#[derive(Default)]
pub(super) struct Assets(Option<(AssetServer, sims::Scene)>);

impl Assets {
    pub(super) fn sources<'a>(
        &'a mut self,
        game: &Path,
        current: Option<(&'a AssetServer, &'a mut sims::Scene)>,
    ) -> Result<(&'a AssetServer, &'a mut sims::Scene)> {
        if let Some(live) = current {
            self.0.take();
            return Ok(live);
        }
        if self.0.is_none() {
            let install = GameInstall::discover_with_user_content(game, None)?;
            let scratch = std::env::var_os("OPENHOOD_BOOT_SCRATCH")
                .context("missing thumbnail scratch directory")?;
            let cache = Path::new(&scratch).join("thumbnail-index");
            let vfs = Vfs::with_cache(install.sources().to_vec(), &cache)?;
            let mut assets = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
            character_assembly::register(&mut assets)?;
            self.0 = Some((assets, sims::Scene::default()));
        }
        let (assets, sims) = self.0.as_mut().context("thumbnail assets unavailable")?;
        Ok((assets, sims))
    }
}

/// With a save, SavedSceneBinding already owns both callbacks. This shorter
/// registration is used only for an explicitly selected startup generation.
pub(crate) struct Registration {
    stop: extern "system" fn(),
    set_portrait: SetPortraitProducerV1,
    set_group: SetGroupPortraitProducerV1,
    _worker: SavedSceneWorker,
    _library: libloading::Library,
}

impl Registration {
    pub(crate) fn attach(path: &Path, game: &Path) -> Result<Self> {
        // SAFETY: The bridge is the one selected by the managed host. The
        // registration holds the module until both callbacks and the render
        // worker have finished. Symbols have the same ABI as SavedSceneBinding.
        let (library, set_portrait, set_group, readiness, stop) = unsafe {
            let library = libloading::Library::new(path)?;
            let single = *library.get::<SetPortraitProducerV1>(SET_PORTRAIT_PRODUCER_V1)?;
            let group =
                *library.get::<SetGroupPortraitProducerV1>(SET_GROUP_PORTRAIT_PRODUCER_V1)?;
            let readiness =
                *library.get::<LotSpatialReadiness>(b"oh_saved_lot_spatial_readiness")?;
            let stop = *library.get::<extern "system" fn()>(b"oh_save_stop_thumbnails")?;
            (library, single, group, readiness, stop)
        };
        let worker = SavedSceneWorker::start_with_lots(game, None, readiness, 0, BTreeMap::new())?;
        let mut active = REQUESTS
            .lock()
            .map_err(|_| anyhow::anyhow!("frame lock poisoned"))?;
        ensure!(active.is_none(), "a scene renderer is already attached");
        *active = worker.requests.clone();
        if set_portrait(Some(export_portrait::produce)) != 1 {
            active.take();
            anyhow::bail!("could not register startup portrait renderer");
        }
        if set_group(Some(sims::portrait::group::produce)) != 1 {
            active.take();
            drop(active);
            set_portrait(None);
            anyhow::bail!("could not register startup group renderer");
        }
        drop(active);
        Ok(Self {
            stop,
            set_portrait,
            set_group,
            _worker: worker,
            _library: library,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        (self.stop)();
        (self.set_group)(None);
        (self.set_portrait)(None);
        REQUESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }
}
