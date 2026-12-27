//! A window for the game's own interface without a world: its main menu.

use std::{path::Path, sync::Arc};

use anyhow::{Context, Result};
use oh_scriptcore::{RequestedWorldV1, REQUESTED_WORLD_V1};

use super::{
    hud,
    window::{LiveWindow, NativeProfile, Surface},
    SavedSceneRenderer, SetDisplayModeV1, FRAME_SIZE, SET_DISPLAY_MODE_SYMBOL_V1,
};
use crate::session_chain::Next;

pub(crate) struct MenuScene {
    library: Arc<libloading::Library>,
    set_display: SetDisplayModeV1,
}

impl MenuScene {
    /// Gives the scripts a display mode. They lay out their interface in it
    /// before there is a window.
    pub(crate) fn attach(library: &Path) -> Result<Self> {
        // SAFETY: `library` is the trusted OpenHood DLL already selected for Mono.
        let library = unsafe { libloading::Library::new(library) }
            .context("open the interface library mapped into Mono")?;
        // SAFETY: the shared ABI takes four scalars. This binding owns the library.
        let set_display = *unsafe { library.get::<SetDisplayModeV1>(SET_DISPLAY_MODE_SYMBOL_V1) }
            .context("find the active display mode export")?;
        set_display(FRAME_SIZE[0], FRAME_SIZE[1], 0, 0);
        Ok(Self {
            library: Arc::new(library),
            set_display,
        })
    }

    pub(crate) fn live_window(&self) -> Result<LiveWindow> {
        let renderer = SavedSceneRenderer::open()?;
        let surface = Surface::new(0, self.set_display);
        let source = hud::Source::load(Arc::clone(&self.library))?;
        let mut window = LiveWindow::new(&renderer, &surface, source, None);
        window.native_profile = NativeProfile::load(&self.library);
        Ok(window)
    }

    /// The world or the save that the scripts asked for last.
    pub(crate) fn requested(&self) -> Result<Next> {
        const LONGEST: usize = 0x8000;
        // SAFETY: the shared versioned ABI; the library outlives the call.
        let read = unsafe { self.library.get::<RequestedWorldV1>(REQUESTED_WORLD_V1) }
            .context("find the export with the requested world")?;
        let part = |part| -> Result<String> {
            let mut text = vec![0; LONGEST];
            // SAFETY: the buffer lives through the call with the length given here.
            let length = unsafe { read(part, text.as_mut_ptr(), LONGEST as u32) };
            let text = text.get(..length as usize).unwrap_or_default();
            String::from_utf16(text).context("the requested world has no Unicode name")
        };
        let world = part(0)?;
        if !world.is_empty() {
            return Ok(Next::World(world));
        }
        let folder = part(1)?;
        anyhow::ensure!(!folder.is_empty(), "the requested world has no name");
        Ok(Next::Save(folder.into(), part(2)?))
    }
}
