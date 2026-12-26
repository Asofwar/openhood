//! A generated image must never collide with its encoded placeholder. Keep
//! the unmasked pixels once, then cache each active window's masked texture.
use super::super::sims::portrait::{subject, ModelId, Request};
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Cache {
    pub(super) models: Vec<ModelId>,
    /// Sims whose models this and the last painted frame need.
    wanted: BTreeSet<u64>,
    pub(super) subjects: BTreeSet<u64>,
    /// Frames in a row that an image had no model, by its handle.
    unresolved: HashMap<u32, (u32, bool)>,
    images: HashMap<Request, Picture>,
    /// What each image shows, with the time it was last painted.
    pub(super) shown: HashMap<u32, (Request, u64)>,
    frame: u64,
}

/// An image keeps its picture while it is out of sight, up to this many.
const KEPT: usize = 64;

struct Picture {
    pixels: Option<Bitmap>,
    masks: HashMap<Key, Texture>,
}

pub(super) enum State {
    Ready(TextureHandle),
    Unresolved,
    MissingMask,
    Failed,
}

impl Cache {
    pub(super) fn texture(
        &mut self,
        image: &UiImageV1,
        painter: &Painter,
        source: &Source,
        limit: u32,
        render: impl FnOnce(Request) -> Result<Vec<u8>>,
    ) -> Result<State> {
        self.wanted.extend(subject(image));
        // A picture is taken once. The Sim may have changed clothes since then,
        // and the scripts ask for the next picture in an image of its own.
        let kept = |&(request, _): &(Request, u64)| {
            (Request::new(image, &[request.model()]) == Some(request)).then_some(request)
        };
        let Some(request) = Request::new(image, &self.models)
            .or_else(|| self.shown.get(&image.image).and_then(kept))
        else {
            self.wait(image);
            return Ok(State::Unresolved);
        };
        ensure!(
            request.extent.iter().all(|&n| n <= limit),
            "portrait exceeds GPU limit"
        );
        let picture = self.images.entry(request).or_insert_with(|| {
            let pixels = match render(request).and_then(|p| Bitmap::rgba(request.extent, p)) {
                Ok(pixels) => Some(pixels),
                Err(error) => {
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "HUD portrait {request:?} failed: {error:#}"
                    );
                    None
                }
            };
            Picture {
                pixels,
                masks: HashMap::new(),
            }
        });
        if picture.pixels.is_some() {
            self.shown.insert(image.image, (request, self.frame));
        }
        let mask = image.mask;
        let entry = match picture.masks.entry(mask) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let handle = if let Some(bitmap) = &picture.pixels {
                    let color = if mask == Key::default() {
                        Some(bitmap.image())
                    } else if let Some(mask) = source.decode(mask, limit)? {
                        let mut copy = bitmap.clone();
                        copy.apply_mask(&mask)?;
                        Some(copy.image())
                    } else {
                        None
                    };
                    color.map(|color| {
                        painter
                            .ctx()
                            .load_texture("Sim portrait", color, TextureOptions::LINEAR)
                    })
                } else {
                    None
                };
                entry.insert(Texture { handle, used: true })
            }
        };
        entry.used = true;
        Ok(match &entry.handle {
            Some(texture) => State::Ready(texture.clone()),
            None if picture.pixels.is_some() => State::MissingMask,
            None => State::Failed,
        })
    }

    /// Names a portrait once when no model has come for it in a while.
    fn wait(&mut self, image: &UiImageV1) {
        const FRAMES: u32 = 120;
        let (frames, used) = self.unresolved.entry(image.image).or_default();
        *frames = frames.saturating_add(1);
        *used = true;
        if *frames == FRAMES {
            let models: Vec<_> = self
                .models
                .iter()
                .filter(|model| model.guid == image.template)
                .map(|model| model.outfit)
                .collect();
            let _ = writeln!(
                std::io::stdout().lock(),
                "BOOT_STAGE\tHUD portrait without a model: object {:016X}, outfit {:?}, pose {}, camera {}, geometry {:08X}, age {:08X}, its models {models:?}",
                image.template, image.source, image.pose, image.camera, image.geometry, image.age_gender,
            );
        }
    }

    pub(super) fn finish_frame(&mut self) {
        self.unresolved.retain(|_, (_, used)| std::mem::take(used));
        self.subjects = std::mem::take(&mut self.wanted);
        self.frame += 1;
        while self.shown.len() > KEPT {
            let oldest = self.shown.iter().min_by_key(|(_, (_, frame))| *frame);
            let Some((&image, _)) = oldest else { break };
            self.shown.remove(&image);
        }
        let shown = &self.shown;
        self.images.retain(|request, picture| {
            picture
                .masks
                .retain(|_, mask| std::mem::take(&mut mask.used));
            !picture.masks.is_empty() || shown.values().any(|(r, _)| r == request)
        });
    }
}
