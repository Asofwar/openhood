//! Pictures of catalog products and named models that no package supplies: a
//! plate of food, a door of a career building, a piece with a design of its own.
//! They are drawn from the model, as in the startup pass that prepares them.
use super::{lock, thumbnails, Arc, ImageObject, Mutex, OnceLock, PoisonError, Tgi, WINDOWS};
use crate::thumbnail_manager::pregeneration::{self, Target};
use oh_formats::{catalog_foundation, catalog_wall, objd, types};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Picture = Option<Arc<[u8]>>;
/// A picture that comes after the image that shows it. Null if it could not
/// be drawn.
pub(crate) type Late = Arc<OnceLock<Picture>>;

enum Show {
    Images(Vec<(u32, usize)>),
    /// An effect has no window and holds the picture itself.
    Effect(Late),
}

impl Show {
    fn finish(self, picture: Picture) {
        match self {
            Self::Images(images) => {
                let state = picture.map_or(thumbnails::State::Failed, thumbnails::State::Packed);
                thumbnails::finish(images, state);
            }
            Self::Effect(late) => drop(late.set(picture)),
        }
    }
}

struct Job {
    owner: u32,
    target: Target,
    show: Show,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// What this world has drawn, by the size as well: a foundation has one
    /// key for all of them. None of the pictures goes into the save.
    drawn: BTreeMap<(Tgi, [u32; 2]), Arc<[u8]>>,
    /// Products already named as impossible to draw. A new image asks again.
    failed: BTreeSet<(Tgi, [u32; 2])>,
    owner: u32,
}

static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);

fn with_queue<T>(work: impl FnOnce(&mut Queue) -> T) -> T {
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    work(queue.get_or_insert_with(Queue::default))
}

/// The picture to draw. Custom artwork is a file, and a posed sculpture and
/// everything that shows a Sim have producers of their own.
fn plan(request: &thumbnails::Request, key: Tgi, extent: [u32; 2]) -> Option<Target> {
    const ARTWORK: u32 = 0x2e75_c764;
    const SCULPTURE: u32 = 0x02c3_bdf7;
    let source = request.source;
    let product = match source.type_id {
        types::OBJD => key.type_id & !3 != ARTWORK,
        types::MODL => source.group != SCULPTURE,
        types::STAIR_STYLE
        | types::RAILING_STYLE
        | objd::build::FENCE
        | objd::build::FIREPLACE
        | objd::build::PAINT
        | catalog_wall::FINISH_TYPE
        | catalog_foundation::TYPE => true,
        _ => false,
    };
    (product && request.template == 0).then_some(Target {
        source,
        key,
        extent,
        age_gender: request.age_gender,
        preset: request.index,
        camera: request.camera,
        technique: request.technique,
        geometry: request.geometry,
        material: request.material,
    })
}

/// Queues the picture. The images keep their state until it is drawn. False if
/// none of them shows a product.
pub(in crate::windows) fn request_product(targets: &[(u32, usize)]) -> bool {
    let job = {
        let registry = lock(&WINDOWS);
        targets.iter().find_map(|&(handle, index)| {
            let ImageObject::Thumbnail(image) = &registry.images.get(&handle)?.source else {
                return None;
            };
            let item = image.variants.get(index)?;
            Some(Job {
                owner: image.owner,
                target: plan(&image.request, item.key, item.extent)?,
                show: Show::Images(targets.to_vec()),
            })
        })
    };
    let Some(job) = job else {
        return false;
    };
    with_queue(|queue| queue.jobs.push_back(job));
    true
}

/// The same for an effect, which shows nothing until the picture is there.
pub(in crate::windows) fn request_effect(
    owner: u32,
    request: &thumbnails::Request,
    (key, extent): (Tgi, [u32; 2]),
) -> Option<Late> {
    let target = plan(request, key, extent)?;
    let late = Late::default();
    let show = Show::Effect(Arc::clone(&late));
    with_queue(|queue| {
        queue.jobs.push_back(Job {
            owner,
            target,
            show,
        });
    });
    Some(late)
}

/// Draws at most one picture, so that a full inventory does not hold a pass.
/// Neither the queue nor the registry is locked while the renderer works.
pub(in crate::windows) fn draw_product() {
    let world = crate::saved_native_reader::component_queries::thumbnail_template(0);
    draw_next(world.map(|(owner, _)| owner), pregeneration::picture);
}

fn draw_next(world: Option<u32>, draw: impl FnOnce(Target) -> Option<Vec<u8>>) {
    let (job, drawn) = loop {
        let next = with_queue(|queue| {
            let job = queue.jobs.pop_front()?;
            if queue.owner != job.owner {
                queue.owner = job.owner;
                queue.drawn.clear();
                queue.failed.clear();
            }
            let drawn = queue.drawn.get(&job.target.picture()).cloned();
            Some((job, drawn))
        });
        let Some((job, drawn)) = next else {
            return;
        };
        if world != Some(job.owner) {
            job.show.finish(None);
        } else {
            break (job, drawn);
        }
    };
    let picture = drawn.or_else(|| {
        let picture: Picture = draw(job.target).map(Into::into);
        let Target {
            source,
            geometry,
            material,
            ..
        } = job.target;
        let subject = format!("{source}, geometry {geometry:08X}, material {material:08X}");
        let name = job.target.picture();
        if let Some(picture) = &picture {
            println!("BOOT_STAGE\tDrew the picture of {subject}");
            with_queue(|queue| queue.drawn.insert(name, Arc::clone(picture)));
        } else if with_queue(|queue| queue.failed.insert(name)) {
            eprintln!("Cannot draw the picture of {subject}");
        }
        picture
    });
    job.show.finish(picture);
}

impl Target {
    fn picture(&self) -> (Tgi, [u32; 2]) {
        (self.key, self.extent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(type_id: u32, group: u32) -> Tgi {
        Tgi {
            type_id,
            group,
            instance: 0xF5364,
        }
    }

    fn request(source: Tgi) -> thumbnails::Request {
        thumbnails::Request::outfit(source, 0)
    }

    #[test]
    fn a_product_and_a_named_model_are_drawn_and_a_sim_and_artwork_are_not() {
        let picture = key(0x0580_a2b6, 0);
        let plan = |source, key| plan(&request(source), key, [128; 2]);
        let target = plan(key(types::OBJD, 0), picture).expect("an object without a picture");
        assert_eq!((target.key, target.extent), (picture, [128; 2]));
        assert_eq!(target.geometry, request(key(types::OBJD, 0)).geometry);
        assert!(plan(key(types::MODL, 1), key(0xad36_6f96, 1)).is_some());
        assert!(plan(key(objd::build::FENCE, 0), key(0x2653_e3ca, 0)).is_some());
        assert!(plan(key(types::OBJD, 0), key(0x2e75_c766, 0)).is_none());
        assert!(plan(key(types::MODL, 0x02c3_bdf7), key(0x7aed_2fc0, 0x02c3_bdf7)).is_none());
        assert!(plan(key(types::SIMO, 0), key(0x0580_a2ce, 0)).is_none());
        assert!(plan(key(types::CASP, 0), key(0x626f_60ce, 0)).is_none());
    }

    #[test]
    fn a_picture_is_drawn_once_for_a_world_and_one_in_a_pass() {
        let source = key(types::MODL, 1);
        let push = |owner, type_id, side| {
            let picture = (key(type_id, 1), [side; 2]);
            request_effect(owner, &request(source), picture).expect("a model has a picture")
        };
        let drawn = std::cell::RefCell::new(Vec::new());
        let step = |world| {
            draw_next(Some(world), |target| {
                drawn.borrow_mut().push(target.key.type_id);
                (target.key.type_id != 2).then(|| vec![target.extent[0] as u8])
            });
        };
        let shown = |late: &Late| late.get().cloned();
        let whole = |side: u8| Some(Some(Arc::from([side])));
        let late = [(7, 1), (7, 1), (7, 2), (7, 2), (8, 1)]
            .map(|(owner, type_id)| push(owner, type_id, 64));
        step(7);
        assert_eq!(*drawn.borrow(), [1]);
        assert_eq!([shown(&late[0]), shown(&late[1])], [whole(64), None]);
        step(7);
        assert_eq!((drawn.borrow().len(), shown(&late[1])), (1, whole(64)));
        step(7);
        step(7);
        assert_eq!(*drawn.borrow(), [1, 2, 2], "what failed is tried again");
        assert_eq!(shown(&late[3]), Some(None));
        step(8);
        assert_eq!(*drawn.borrow(), [1, 2, 2, 1], "another world has its own");
        let small = push(8, 1, 32);
        step(8);
        assert_eq!(shown(&small), whole(32), "a size has a picture of its own");
        let gone = push(7, 1, 64);
        step(8);
        assert_eq!(drawn.borrow().len(), 5, "a world that is gone");
        assert_eq!(shown(&gone), Some(None));
    }
}
