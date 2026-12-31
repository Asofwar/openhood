//! Lets the sharp land follow the camera of the window. A thread prepares one
//! tile after another, and the frames show the distant land until it is ready.

use super::{lot_loader, SavedSceneRenderer};
use anyhow::{Context, Result};
use oh_render::preview::wgpu;
use oh_ui::lot_data::viewer::LandPiece;
use std::sync::Arc;
use std::time::Instant;

/// Loads one tile of the shown lot's surroundings at a time.
pub(super) type Land = lot_loader::Loader<[u32; 2], LandPiece>;

impl SavedSceneRenderer {
    /// Shows a finished tile and starts the next one that the last frame of the
    /// window lacked. Lots that the window left give their tiles back.
    pub(super) fn follow_land(&mut self) {
        let Some(shown) = self.window.as_ref().map(|window| window.lot) else {
            return;
        };
        for (&id, (_, lot, _)) in &mut self.lots {
            if id != shown {
                let left = lot.release_land();
                if !left.is_empty() {
                    lot_loader::discard(left);
                }
            }
        }
        let mut land = std::mem::take(&mut self.land);
        self.advance_land(&mut land, shown);
        self.land = land;
    }

    fn advance_land(&mut self, land: &mut Land, shown: u64) {
        // A tile that has begun is finished: the camera may come back to it.
        if !land.busy() && !self.loss.is_lost() {
            let wanted = self
                .lots
                .get(&shown)
                .and_then(|(_, lot, _)| lot.wanted_land());
            if let Some(tile) = wanted {
                if let Err(error) = land.want(shown, tile) {
                    eprintln!("Land {tile:?} around lot {shown:016X} stays distant: {error:#}");
                    if let Some((_, lot, _)) = self.lots.get_mut(&shown) {
                        lot.give_up_land(tile);
                    }
                    return;
                }
            }
        }
        let prepared = land.advance(|id, tile| {
            let (_, lot, _) = self.lots.get(&id).context("the lot is closed")?;
            let job = lot.prepare_land(tile).context("the lot has no land")?;
            let (device, queue) = (self.device.clone(), self.queue.clone());
            let preview = Arc::clone(&self.preview);
            Ok(Box::new(move |stop| -> Result<LandPiece> {
                let started = Instant::now();
                let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let piece = job.run((&device, &queue), &preview, stop);
                if let Some(error) = pollster::block_on(validation.pop()) {
                    return Err(error).context("validate the GPU work of the land");
                }
                let piece = piece?;
                eprintln!(
                    "LAND_READY tile={tile:?} ms={} bytes={}",
                    started.elapsed().as_millis(),
                    piece.bytes()
                );
                Ok(piece)
            }))
        });
        if let Some((id, tile, piece)) = prepared {
            let left = match self.lots.get_mut(&id).filter(|_| id == shown) {
                Some((_, lot, _)) => lot.show_land(tile, piece),
                None => Some(piece),
            };
            if let Some(left) = left {
                lot_loader::discard(left);
            }
        }
    }
}
