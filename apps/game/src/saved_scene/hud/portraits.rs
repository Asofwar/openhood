//! A generated image must never collide with its encoded placeholder. Keep
//! the unmasked pixels once, then cache each active window's masked texture.
use super::super::sims::portrait::{subject, ModelId, Request};
use super::*;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Cache {
    pub(super) models: Vec<ModelId>,
    /// Sims whose models this and the last painted frame need.
    wanted: BTreeSet<u64>,
    pub(super) subjects: BTreeSet<u64>,
    /// Images that have no picture yet, by their handles.
    unresolved: HashMap<u32, Missing>,
    images: HashMap<Request, Picture>,
    /// What each image shows, with the time it was last painted.
    pub(super) shown: HashMap<u32, (Request, u64)>,
    frame: u64,
}

struct Missing {
    since: Instant,
    named: bool,
    used: bool,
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
            self.wait(image, Instant::now());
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

    /// Names an image once when no picture has come for it in a while. The time
    /// counts, not the frames: a slow window may show an action for a few only.
    fn wait(&mut self, image: &UiImageV1, now: Instant) -> bool {
        const PATIENCE: Duration = Duration::from_secs(2);
        let missing = self.unresolved.entry(image.image).or_insert(Missing {
            since: now,
            named: false,
            used: true,
        });
        missing.used = true;
        let late = !missing.named && now.duration_since(missing.since) >= PATIENCE;
        if late {
            missing.named = true;
            let models: Vec<_> = self
                .models
                .iter()
                .filter(|model| model.guid == image.template)
                .map(|model| model.outfit)
                .collect();
            let _ = writeln!(
                std::io::stdout().lock(),
                "BOOT_STAGE\tHUD picture without a model: object {:016X}, source {:?}, pose {}, camera {}, geometry {:08X}, age {:08X}, its models {models:?}",
                image.template, image.source, image.pose, image.camera, image.geometry, image.age_gender,
            );
        }
        late
    }

    pub(super) fn finish_frame(&mut self) {
        self.unresolved
            .retain(|_, missing| std::mem::take(&mut missing.used));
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

#[test]
fn an_image_without_a_picture_is_named_once_by_time() {
    let mut cache = Cache::default();
    let image = UiImageV1 {
        image: 7,
        ..Default::default()
    };
    let start = Instant::now();
    let after = |cache: &mut Cache, seconds| {
        let late = cache.wait(&image, start + Duration::from_secs(seconds));
        cache.finish_frame();
        late
    };
    // Three frames are enough when they are slow.
    assert_eq!(
        [0, 1, 3, 4].map(|at| after(&mut cache, at)),
        [false, false, true, false]
    );
    cache.finish_frame();
    assert!(!after(&mut cache, 9), "it was out of sight");
}
