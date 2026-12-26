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
    images: HashMap<Request, Picture>,
}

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
        // After a change of clothes no model wears what the picture shows, and
        // the game keeps the picture until the mood of the Sim changes.
        let drawn = || {
            let same = |old: &&Request| Request::new(image, &[old.model()]) == Some(**old);
            self.images.keys().find(same).copied()
        };
        let Some(request) = Request::new(image, &self.models).or_else(drawn) else {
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

    pub(super) fn finish_frame(&mut self) {
        self.subjects = std::mem::take(&mut self.wanted);
        self.images.retain(|_, picture| {
            picture
                .masks
                .retain(|_, mask| std::mem::take(&mut mask.used));
            !picture.masks.is_empty()
        });
    }
}
