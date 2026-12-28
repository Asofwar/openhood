//! Explicit household and lot snapshots. The source owns preparation, the
//! cache ID owns every destination, and a batch has one managed completion.
use super::{
    database, generation, group_portrait, lot_producer,
    preparation::{self, Request, Scene},
};
use crate::{
    household_thumbnails, lot_thumbnail_frame::LotThumbnailV1, save_resource_scope as scope,
    saved_native_reader, windows,
};
use oh_dbpf::{Package, Tgi};
use std::{
    collections::BTreeSet,
    ffi::c_void,
    io::Write,
    sync::{mpsc, Arc},
    time::Instant,
};

const HOUSEHOLD: u32 = 0x0b3a_415e;
const LOT: u32 = 0x436f_ee4c;
const FIRST_LOT: u32 = 0xd84e_7fc4;
const LARGE: u32 = 2;

struct Target {
    key: Tgi,
    extent: [u32; 2],
    revision: u64,
}

struct View {
    request: Request,
    group: u32,
    images: Vec<Target>,
}

fn description(source: Tgi, size: u32) -> Request {
    Request {
        template: source.instance,
        target: 0,
        index: 0,
        values: [source.group, 0, 0],
        size: size as i32,
        kind: if source.type_id == LOT { 4 } else { 2 },
    }
}

impl View {
    fn new(
        owner: &Arc<Package>,
        source: Tgi,
        cache: u64,
        mask: u32,
        replace: bool,
    ) -> Option<Self> {
        let first = match source.type_id {
            LOT => FIRST_LOT,
            HOUSEHOLD => household_thumbnails::FIRST_IMAGE,
            _ => return None,
        };
        let keys = database::targets(first, cache, source.group, mask);
        let size = keys.first()?.type_id - first;
        let targets = keys
            .iter()
            .map(|key| {
                let (_, extent) =
                    windows::portrait_target(source, 0, key.type_id - first, 0, 0, 0)?;
                Some((*key, extent))
            })
            .collect::<Option<Vec<_>>>()?;
        if replace {
            scope::invalidate_images(owner, &keys, false);
        }
        let images = targets
            .into_iter()
            .map(|(key, extent)| {
                Some(Target {
                    key,
                    extent,
                    revision: scope::thumbnail_revision(owner, key)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            request: description(source, size),
            group: source.group,
            images,
        })
    }

    fn draw(self, owner: &Arc<Package>, scene: &Scene, first: bool, last: bool) -> bool {
        let mut ready = true;
        let count = self.images.len();
        for (index, image) in self.images.into_iter().enumerate() {
            let png = if self.request.kind == 2 {
                group_portrait::render(scene, image.extent, self.request.kind)
            } else {
                lot_producer::render(LotThumbnailV1 {
                    lot: self.request.template,
                    group: self.group,
                    extent: image.extent,
                    view: scene.lot_view.unwrap_or_default(),
                    first: u32::from(first && index == 0),
                    last: u32::from(last && index + 1 == count),
                })
            };
            if png.is_none() && self.request.kind != 2 {
                scope::thumbnail_failed(owner, image.key, image.revision);
            }
            // Attempt every destination even when an earlier image failed.
            ready &= png.is_some_and(|bytes| {
                scope::publish_thumbnail(owner, image.key, image.revision, bytes)
            });
        }
        ready
    }
}

fn queue(owner: Arc<Package>, views: Vec<View>, send: mpsc::Sender<bool>, wait: bool) {
    let requests: Vec<_> = views.iter().map(|v| v.request).collect();
    let finish = move |scenes: Vec<Scene>| {
        let start = Instant::now();
        let asked = views.len();
        let mut drawn = 0;
        let mut complete = views.len() == scenes.len();
        let mut previous = None;
        let mut iter = views.into_iter().peekable();
        for scene in scenes {
            let Some(view) = iter.next() else { break };
            let current = Some(view.request.template);
            let next = iter.peek().map(|v| v.request.template);
            let ready = view.draw(&owner, &scene, current != previous, current != next);
            drawn += usize::from(ready);
            complete &= ready;
            previous = current;
        }
        let _ = writeln!(
            std::io::stdout().lock(),
            "BOOT_STAGE\tDrew {drawn} of {asked} lot and household pictures in {} ms",
            start.elapsed().as_millis()
        );
        let _ = send.send(complete);
    };
    if wait {
        preparation::submit(requests, finish)
    } else {
        preparation::enqueue(requests, false, finish)
    }
}

pub(crate) fn household(id: u64, cache: u64, mask: u32, callback: *mut c_void) {
    generation::submit(
        "ThumbnailManager_GenerateHouseholdThumbnail",
        callback,
        |send| {
            let owner = scope::active_package().ok()??;
            windows::process_thumbnails();
            let source = Tgi {
                type_id: HOUSEHOLD,
                group: 0,
                instance: id,
            };
            let view = View::new(&owner, source, cache, mask, true)?;
            queue(owner, vec![view], send, !callback.is_null());
            Some(())
        },
    );
}

pub(crate) fn lots(id: u64, cache: u64, mask: u32, group: Option<u32>, callback: *mut c_void) {
    let entry = if group.is_some() {
        "ThumbnailManager_GenerateLotThumbnailsForGroup"
    } else {
        "ThumbnailManager_GenerateLotThumbnails"
    };
    generation::submit(entry, callback, |send| {
        let owner = scope::active_package().ok()??;
        let groups = match group {
            Some(g) => g..=g,
            None => database::lot_groups(id)?,
        };
        windows::process_thumbnails();
        let views = groups
            .map(|group| {
                let source = Tgi {
                    type_id: LOT,
                    group,
                    instance: id,
                };
                View::new(&owner, source, cache, mask, true)
            })
            .collect::<Option<Vec<_>>>()?;
        queue(owner, views, send, !callback.is_null());
        Some(())
    });
}

/// An edited lot keeps its old picture until the new one is drawn. One that
/// could not be drawn is left out until its next edit.
fn outdated(
    ids: Vec<u64>,
    edited: BTreeSet<u64>,
    undrawable: BTreeSet<u64>,
    present: impl Fn(Tgi) -> bool,
) -> impl Iterator<Item = Tgi> {
    ids.into_iter().filter_map(move |instance| {
        let key = Tgi {
            type_id: FIRST_LOT + LARGE,
            group: 0,
            instance,
        };
        let wanted = edited.contains(&instance) || !present(key);
        (wanted && !undrawable.contains(&instance)).then_some(Tgi {
            type_id: LOT,
            ..key
        })
    })
}

pub(crate) fn dirty(callback: *mut c_void) {
    generation::submit(
        "ThumbnailManager_UpdateDirtyLotThumbnails",
        callback,
        |send| {
            let owner = scope::active_package().ok()??;
            let ids = saved_native_reader::thumbnail_lots()?;
            windows::process_thumbnails();
            let (edited, undrawable) = (scope::lots_to_redraw(), scope::undrawable_lots());
            let views: Vec<_> = outdated(ids, edited, undrawable, windows::image_exists)
                .map(|source| View::new(&owner, source, source.instance, 1 << LARGE, false))
                .collect::<Option<_>>()?;
            if views.is_empty() {
                let _ = send.send(true);
            } else {
                queue(owner, views, send, !callback.is_null());
            }
            Some(())
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_lots_only_request_missing_or_edited_large_exteriors() {
        let undrawable = BTreeSet::from([22, 23]);
        let edited = BTreeSet::from([21, 22, 34]);
        let views: Vec<_> = outdated(vec![8, 13, 21, 22, 23], edited, undrawable, |k| {
            assert_eq!((k.type_id, k.group), (0xd84e_7fc6, 0));
            ![13, 23].contains(&k.instance)
        })
        .collect();
        assert_eq!(
            views,
            [13, 21].map(|instance| Tgi {
                type_id: LOT,
                group: 0,
                instance
            })
        );
        let request = description(views[0], LARGE);
        assert_eq!((request.template, request.kind, request.size), (13, 4, 2));
    }

    #[test]
    fn household_preparation_receives_the_full_household_id() {
        let id = 0xabcd_4321_1234_5678;
        let request = description(
            Tgi {
                type_id: HOUSEHOLD,
                group: 0,
                instance: id,
            },
            1,
        );
        assert_eq!((request.template, request.kind, request.size), (id, 2, 1));
    }
}
