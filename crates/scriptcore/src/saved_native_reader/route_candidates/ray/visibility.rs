//! Single-hit world queries, independent of a route job and its target lot.

use super::{Point, Refusal, RouteScene, ENABLED, SIGHT};
use crate::saved_native_reader::{
    query_cache_mode, record_unimplemented_in, with_query_cache, QueryCache, QueryCacheMode,
    Reader, READERS,
};

pub(super) const POINT: u32 = ENABLED | 0x013c;

fn point_segment(eye: Point, goal: Point) -> Option<[Point; 2]> {
    let delta = [0, 1, 2].map(|i| goal[i] - eye[i]);
    if delta.iter().all(|d| d.abs() <= f32::EPSILON) {
        return None;
    }
    let [x, y, z] = delta.map(|d| d * 1.001);
    let length = (z * z + y * y + x * x).sqrt();
    if !length.is_finite() || length == 0. {
        return None;
    }
    let shift = [x, y, z].map(|d| d / length * 0.001);
    let start = [0, 1, 2].map(|i| eye[i] + shift[i]);
    Some([start, [start[0] + x, start[1] + y, start[2] + z]])
}

/// Keeps the scene built afresh when the refreshed one differs, and says so.
fn checked(scene: RouteScene, reader: &Reader) -> RouteScene {
    let fresh = reader.scene_for(scene.mask);
    let Some(difference) = scene.difference(&fresh, reader) else {
        return scene;
    };
    let mask = scene.mask;
    eprintln!("query cache mismatch in sight scene mask={mask:X}: {difference}");
    fresh.with_buildings(scene.into_buildings())
}

impl QueryCache {
    /// The scene for sight probes, or for point probes, which admit
    /// different bodies. Only the changed objects are built again. Lot
    /// buildings depend on the saved package alone and stay; display levels
    /// are read afresh.
    pub(in crate::saved_native_reader) fn sight_scene(
        &mut self,
        reader: &Reader,
        point: bool,
    ) -> &mut RouteScene {
        self.sight_scene_in(reader, point, query_cache_mode())
    }

    fn sight_scene_in(
        &mut self,
        reader: &Reader,
        point: bool,
        mode: QueryCacheMode,
    ) -> &mut RouteScene {
        let index = usize::from(point);
        let mask = if point { POINT } else { SIGHT };
        let kept = match self.sight[index].take() {
            Some(mut scene) => {
                let current = scene.key == reader.query_key();
                if current || (mode != QueryCacheMode::Off && scene.refresh(reader)) {
                    if current || mode != QueryCacheMode::Check {
                        scene
                    } else {
                        checked(scene, reader)
                    }
                } else {
                    let buildings = scene.into_buildings();
                    reader.scene_for(mask).with_buildings(buildings)
                }
            }
            None => reader.scene_for(mask),
        };
        let scene = self.sight[index].insert(kept);
        scene.begin_query();
        scene
    }
}

/// One `SIGHT_FAIL` line under `OPENHOOD_QUERY_TRACE` before a sight query
/// is recorded as unsupported.
pub(in crate::saved_native_reader) fn refused(
    entry: &str,
    refusal: Option<Refusal>,
    inputs: std::fmt::Arguments<'_>,
) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", refusal_line(entry, refusal, inputs));
    }
}

fn refusal_line(entry: &str, refusal: Option<Refusal>, inputs: impl std::fmt::Display) -> String {
    let (reason, about) = refusal.unwrap_or(("unknown", 0));
    format!("SIGHT_FAIL entry={entry} reason={reason} about={about:016X} {inputs}")
}

fn visible([start, end]: [Point; 2], target: Option<u64>) -> bool {
    if !start.into_iter().chain(end).all(f32::is_finite) {
        return false;
    }
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let entry = if target.is_some() {
        "World_CanSeePointImpl"
    } else {
        "World_CanSeeSkyFromPosImpl"
    };
    let result = with_query_cache(reader, |cache| {
        let scene = cache.sight_scene(reader, target.is_some());
        scene
            .first_hit(reader, start, end)
            .map_err(|_| scene.refusal())
    });
    match result {
        Ok(None) => true,
        Ok(Some((owner, _))) => target == Some(owner),
        Err(refusal) => {
            refused(
                entry,
                refusal,
                format_args!(
                    "start={start:?} end={end:?} owner={:016X}",
                    target.unwrap_or(0)
                ),
            );
            record_unimplemented_in(reader, entry);
            false
        }
    }
}

/// A point can lie inside its owning body. Only the first hit matters.
pub(crate) fn can_see_point(eye: Point, goal: Point, owner: u64) -> bool {
    point_segment(eye, goal).is_some_and(|segment| visible(segment, Some(owner)))
}

/// Vertical line of sight has no owner exemption.
pub(crate) fn can_see_sky(position: Point) -> bool {
    let [x, y, z] = position;
    visible([position, [x, y + 30., z]], None)
}

impl RouteScene {
    /// The first body or window candidate that differs from a scene built
    /// afresh.
    fn difference(&self, fresh: &Self, reader: &Reader) -> Option<String> {
        fn first<T>(
            list: &str,
            kept: &[T],
            fresh: &[T],
            owner: fn(&T) -> u64,
            same: impl Fn(&T, &T) -> bool,
        ) -> Option<String> {
            let length = kept.len().max(fresh.len());
            let at = (0..length).find(|&at| match (kept.get(at), fresh.get(at)) {
                (Some(kept), Some(fresh)) => !same(kept, fresh),
                _ => true,
            })?;
            let name = |entry: Option<&T>| {
                entry.map_or_else(
                    || "none".to_owned(),
                    |entry| format!("{:016X}", owner(entry)),
                )
            };
            let (cached, reference) = (name(kept.get(at)), name(fresh.get(at)));
            Some(format!(
                "first={list}[{at}] cached={cached} reference={reference}"
            ))
        }
        first(
            "bodies",
            &self.records,
            &fresh.records,
            |r| r.owner,
            |a, b| a == b,
        )
        // An unknown body can stand at a position that is no number.
        .or_else(|| {
            first(
                "unknown",
                &self.unknown,
                &fresh.unknown,
                |b| b.0,
                |a, b| format!("{a:?}") == format!("{b:?}"),
            )
        })
        .or_else(|| {
            let kept = self.catalogued.get()?;
            first(
                "windows",
                kept,
                fresh.catalogued(reader),
                |c| c.0,
                |a, b| format!("{a:?}") == format!("{b:?}"),
            )
        })
    }

    /// Compares a scene brought up to date in part with one built afresh.
    #[cfg(test)]
    pub(super) fn assert_rebuilt(&self, reader: &Reader) {
        if !crate::saved_native_reader::query_speed::timed() {
            let difference = self.difference(&reader.scene_for(self.mask), reader);
            assert_eq!(difference, None, "a sight record kept past a change");
        }
    }
}

/// Brings the sight scene up to date. `partly` tells whether only changed
/// objects may be built, `changed` which bodies come, go or differ, by GUID.
/// What it keeps must equal a scene built afresh, also when no change counted.
#[cfg(test)]
pub(in crate::saved_native_reader) fn assert_sight_follows(
    what: &str,
    partly: bool,
    changed: &[u64],
) {
    assert_scene_follows(false, what, partly, changed);
}

/// The same for the scene of sight probes or, with `point`, of point probes.
#[cfg(test)]
pub(in crate::saved_native_reader) fn assert_scene_follows(
    point: bool,
    what: &str,
    partly: bool,
    changed: &[u64],
) {
    use std::collections::{BTreeMap, BTreeSet};

    let index = usize::from(point);

    let bodies = |scene: &RouteScene| {
        let mut bodies = BTreeMap::<u64, String>::new();
        for record in &scene.records {
            *bodies.entry(record.owner).or_default() += &format!("{record:?}");
        }
        for body in &scene.unknown {
            *bodies.entry(body.0).or_default() += &format!("{body:?}");
        }
        bodies
    };
    // A failed comparison must not poison the lock for the other tests.
    let (refreshed, before, after, difference) = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        with_query_cache(reader, |cache| {
            let mut scene = cache.sight[index].take().expect("sight scene in use");
            let before = bodies(&scene);
            let refreshed = scene.refresh(reader);
            if !refreshed {
                scene = reader.scene_for(scene.mask);
            }
            // The next step then has a list of windows to keep.
            scene.catalogued(reader);
            let after = bodies(&scene);
            let difference = scene.difference(&reader.scene_for(scene.mask), reader);
            cache.sight[index] = Some(scene);
            (refreshed, before, after, difference)
        })
    };
    assert_eq!(refreshed, partly, "{what}");
    assert_eq!(difference, None, "{what}");
    let known: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let differ = known
        .into_iter()
        .filter(|&id| before.get(id) != after.get(id));
    assert_eq!(differ.copied().collect::<Vec<_>>(), changed, "{what}");
}

/// How many plant models of the sight scene have a collision shape, and how
/// many have none that can be read.
#[cfg(test)]
pub(in crate::saved_native_reader) fn plant_shapes(reader: &Reader) -> (usize, usize) {
    with_query_cache(reader, |cache| {
        let plants = &cache.sight_scene(reader, false).plants;
        let read = plants.values().flatten().count();
        (read, plants.len() - read)
    })
}

/// Makes the sight scene of the mounted world.
#[cfg(test)]
pub(in crate::saved_native_reader) fn open_sight() {
    open_scene(false);
}

#[cfg(test)]
pub(in crate::saved_native_reader) fn open_scene(point: bool) {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    with_query_cache(reader, |cache| {
        cache.sight_scene(reader, point).catalogued(reader);
    });
}

/// Where the kept sight scene has an object: as a body of unknown shape and in
/// its list of windows.
#[cfg(test)]
pub(in crate::saved_native_reader) fn kept_places(guid: u64) -> [Option<Point>; 2] {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let cache = reader.query_cache.borrow();
    let scene = cache.sight[0].as_ref().expect("sight scene in use");
    [scene.unknown_at(guid), scene.listed_at(guid)]
}

/// The answer of a sight scene built afresh. `kept` holds the lot buildings,
/// which only depend on the saved package.
#[cfg(test)]
pub(in crate::saved_native_reader) fn fresh_sight(
    reader: &Reader,
    eye: Point,
    target: u64,
    pass_through: bool,
    kept: &mut super::Buildings,
) -> Result<bool, Option<Refusal>> {
    let scene = reader.scene_for(SIGHT).with_buildings(std::mem::take(kept));
    let seen = scene.sees(reader, eye, target, pass_through);
    let seen = seen.map_err(|_| scene.refusal());
    *kept = scene.into_buildings();
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::sight::bridge_tests;

    #[test]
    fn a_scene_that_missed_a_change_gives_way_to_a_fresh_one() {
        let sim = |guid, x| bridge_tests::object(guid, [x, 1., 30.], true);
        let human = |guid| (guid, crate::saved_native_reader::SavedSpatialShape::Human);
        let objects = vec![sim(17, 30.), sim(18, 40.)];
        let (same, difference, owners) =
            bridge_tests::mounted(objects, &[human(17), human(18)], |_| {
                let readers = READERS.lock().unwrap();
                let reader = readers.active.as_ref().unwrap();
                let mut scene = reader.scene_for(SIGHT);
                let same = scene.difference(&reader.scene_for(SIGHT), reader);
                scene.records.retain(|record| record.owner != 17);
                let difference = scene.difference(&reader.scene_for(SIGHT), reader);
                let kept = checked(scene, reader);
                let mut owners: Vec<_> = kept.records.iter().map(|r| r.owner).collect();
                owners.sort_unstable();
                (same, difference, owners)
            });
        assert_eq!(same, None);
        let difference = difference.unwrap();
        assert!(difference.starts_with("first=bodies["), "{difference}");
        assert_eq!(owners, [17, 18]);
    }

    /// `OPENHOOD_QUERY_CACHE=off` trusts no scene past a change.
    #[test]
    fn a_scene_is_built_afresh_after_a_change_when_the_cache_is_off() {
        let sim = |guid, x| bridge_tests::object(guid, [x, 1., 30.], true);
        let human = |guid| (guid, crate::saved_native_reader::SavedSpatialShape::Human);
        let objects = vec![sim(17, 30.), sim(18, 40.)];
        let (same_revision, next_revision) =
            bridge_tests::mounted(objects, &[human(17), human(18)], |_| {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                let owners = |reader: &Reader| {
                    with_query_cache(reader, |cache| {
                        let scene = cache.sight_scene_in(reader, false, QueryCacheMode::Off);
                        let mut owners: Vec<_> = scene.records.iter().map(|r| r.owner).collect();
                        owners.sort_unstable();
                        // The next look shows whether this scene was kept.
                        scene.records.retain(|record| record.owner != 17);
                        owners
                    })
                };
                owners(reader);
                let same_revision = owners(reader);
                reader.touch(18);
                (same_revision, owners(reader))
            });
        assert_eq!(same_revision, [18]);
        assert_eq!(next_revision, [17, 18]);
    }

    #[test]
    fn an_unreadable_plant_stays_known_past_a_change() {
        let sim = bridge_tests::object(17, [30., 1., 30.], true);
        let shapes = [(17, crate::saved_native_reader::SavedSpatialShape::Human)];
        let key = oh_dbpf::Tgi {
            type_id: 0x021D_7E8C,
            group: 0,
            instance: 0x7117,
        };
        let kept = bridge_tests::mounted(vec![sim], &shapes, |_| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let mut scene = reader.scene_for(SIGHT);
            scene.plants.insert(key, None);
            reader.touch(17);
            scene
                .refresh(reader)
                .then(|| scene.plants.get(&key).copied())
        });
        assert_eq!(kept, Some(Some(None)));
    }

    #[test]
    fn a_refusal_line_names_the_entry_reason_and_inputs() {
        let line = refusal_line(
            "World_CanSeeObjectImpl",
            Some(("window in wall", 0x2A)),
            format_args!("eye=[1.0, 2.0, 3.0] target=0000000000000007 pass_through=true"),
        );
        assert_eq!(
            line,
            "SIGHT_FAIL entry=World_CanSeeObjectImpl reason=window in wall \
             about=000000000000002A eye=[1.0, 2.0, 3.0] target=0000000000000007 \
             pass_through=true"
        );
        assert!(refusal_line("World_CanSeeSkyFromPosImpl", None, "")
            .starts_with("SIGHT_FAIL entry=World_CanSeeSkyFromPosImpl reason=unknown"));
    }

    #[test]
    fn the_eye_offset_is_absolute_but_the_far_extension_is_relative() {
        let [a, b] = point_segment([0., 1., 2.], [10., 1., 2.]).unwrap();
        assert_eq!(a, [0.001, 1., 2.]);
        assert!((b[0] - 10.011).abs() < 2e-6);
        let [a, b] = point_segment([0.; 3], [0., 0., -1.]).unwrap();
        assert_eq!(a, [0., 0., -0.001]);
        assert!((b[2] + 1.002).abs() < 2e-6);
        assert!(point_segment([0.; 3], [f32::EPSILON; 3]).is_none());
        assert!(point_segment([0.; 3], [f32::NAN; 3]).is_none());
    }
}
