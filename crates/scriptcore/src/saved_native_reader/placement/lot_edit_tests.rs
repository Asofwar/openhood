//! What the placement test and the search answer on lots that were changed
//! with the build tools in play.
//!
//! Stairs are missing here: their tool creates an owner with a script, for
//! which these tests have no script host.

use super::*;
use crate::{
    catalog_products::lists,
    display_levels,
    route_search::world_lot::{LotPoint, LotView},
    saved_native_reader::{set_object_position, tool_edit},
    scene_pick::kind,
    user_tools,
};
use built_lots::Place;
use created_shapes::{scratch_slot, write_to};
use options::{installed, with_save};
use std::path::Path;
use tool_edit::{Gesture, Stroke};

#[path = "build_price_tests.rs"]
mod prices;

const NO_KEY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};
const CTRL: u32 = 1;
/// Stands for the hand, which moves the first loose object of the lot.
const HAND: u32 = 200;
/// Side of a place in tiles.
const SIDE: i32 = 7;
/// Kinds of the foundation products.
const DECK: u32 = 1;
const FOUNDATION: u32 = 2;
const POOL: u32 = 3;
const PLATFORM: u32 = 5;

fn installed_object(instance: u64) -> Tgi {
    Tgi {
        type_id: types::OBJD,
        group: 0,
        instance,
    }
}

/// The height of a point of the place on a level, as the lot is now.
fn stand_on(place: Place, at: [f32; 2], level: i32) -> Option<[f32; 3]> {
    let package = crate::save_resource_scope::active_package()
        .unwrap()
        .unwrap();
    let lot = LotView::read(&package, place.lot).unwrap();
    let (lowest, highest) = lot.level_range().into();
    if !(lowest..=highest).contains(&level) {
        return None;
    }
    let [x, z] = place.point(at);
    let y = lot.floor_at(LotPoint { x, y: 0., z }, level, false).ok()?;
    let [x, z] = lot.world_xz([x, z]);
    Some([x, y, z])
}

/// One use of a build tool from one point of the place to another.
#[derive(Clone, Copy)]
struct Use {
    tool: u32,
    key: Tgi,
    mode: u32,
    modifiers: u32,
    from: [f32; 2],
    to: [f32; 2],
    level: i32,
    target: u32,
}

impl Use {
    fn new(tool: u32, key: Tgi, from: [f32; 2], to: [f32; 2]) -> Self {
        Self {
            tool,
            key,
            mode: 0,
            modifiers: 0,
            from,
            to,
            level: 0,
            target: kind::FLOOR,
        }
    }

    fn on(self, level: i32) -> Self {
        Self { level, ..self }
    }

    fn mode(self, mode: u32) -> Self {
        Self { mode, ..self }
    }

    fn ctrl(self) -> Self {
        Self {
            modifiers: CTRL,
            ..self
        }
    }

    fn gesture(self, place: Place) -> Gesture {
        let [start, end] = [self.from, self.to].map(|at| stand_on(place, at, self.level).unwrap());
        Gesture {
            tool: self.tool,
            keys: [self.key, NO_KEY, NO_KEY],
            xml: None,
            mode: self.mode,
            modifiers: self.modifiers,
            start,
            end,
            from: kind::FLOOR,
            target: self.target,
            eye: [0.; 3],
            turn: 0,
            dimensions: None,
            stairs: (1, false),
            single_sector: false,
        }
    }

    fn run(self, place: Place) -> bool {
        let gesture = self.gesture(place);
        let Gesture { start, end, .. } = gesture;
        match self.tool {
            HAND => {
                let all = created_shapes::loose(false);
                let object = all.iter().find(|(_, lot)| *lot == place.lot).unwrap().0;
                tool_edit::move_by_hand(place.lot, object, end)
            }
            2 => tool_edit::finish_area(gesture).is_ok(),
            13 => {
                // Levels the ground to the height of the first point.
                let start = [start[0], start[1] + 0.5, start[2]];
                let stroke = Stroke {
                    tool: 13,
                    key: self.key,
                    mode: self.mode,
                    modifiers: self.modifiers,
                    start,
                    end,
                    trail: &[],
                    width: None,
                    softness: None,
                    elapsed_ms: 1.,
                };
                tool_edit::terrain(place.lot, stroke)
            }
            _ => tool_edit::build(gesture).is_ok(),
        }
    }
}

/// The edits of the test. The last use of each is the one that is undone.
fn edits() -> Vec<(&'static str, Vec<Use>)> {
    let key = |tool| lists::tool_default(tool).unwrap_or(NO_KEY);
    let deck = |kind| lists::foundation_product(kind).unwrap_or(NO_KEY);
    let wall = Use::new(0, key(0), [1., 3.], [6., 3.]);
    let room = Use::new(0, key(0), [1., 1.], [5., 5.]).mode(2);
    let fence = Use::new(8, key(8), [1., 3.], [6., 3.]);
    let upper = Use::new(2, key(2), [1.5, 1.5], [4.5, 4.5]).on(1);
    let base = Use::new(3, deck(FOUNDATION), [1.5, 1.5], [4.5, 4.5]);
    let platform = Use::new(3, deck(PLATFORM), [1.5, 1.5], [4.5, 4.5]);
    let ground = Use::new(13, NO_KEY, [2., 2.], [5., 5.]);
    let roof = Use::new(6, key(6), [1., 1.], [5., 5.]);
    let cellar = Use::new(26, NO_KEY, [1.5, 1.5], [4.5, 4.5]);
    let hand = Use::new(HAND, NO_KEY, [3.5, 3.5], [3.5, 3.5]);
    vec![
        ("moved object", vec![hand]),
        ("wall", vec![wall]),
        ("wall removed", vec![wall, wall.ctrl()]),
        ("room", vec![room]),
        (
            "room opened",
            vec![
                room,
                Use {
                    from: [2., 1.],
                    to: [3., 1.],
                    ..wall
                }
                .ctrl(),
            ],
        ),
        ("fence", vec![fence]),
        ("upper floor", vec![upper]),
        ("upper floor removed", vec![upper, upper.ctrl()]),
        (
            "deck",
            vec![Use {
                key: deck(DECK),
                ..base
            }],
        ),
        (
            "pool",
            vec![Use {
                key: deck(POOL),
                ..base
            }],
        ),
        ("foundation", vec![base]),
        ("foundation removed", vec![base, base.ctrl()]),
        ("platform", vec![platform]),
        ("platform removed", vec![platform, platform.ctrl()]),
        ("terrain", vec![ground]),
        ("roof", vec![roof]),
        (
            "roof removed",
            vec![
                roof,
                Use {
                    from: [3., 3.],
                    to: [3., 3.],
                    ..roof
                }
                .ctrl(),
            ],
        ),
        ("basement", vec![cellar]),
        ("basement removed", vec![cellar, cellar.ctrl()]),
    ]
}

/// A dynamic slot, a chair and a tall shelf.
fn subjects() -> Vec<u64> {
    let mut keys = vec![installed_object(0x37F)];
    keys.extend(furniture());
    keys.into_iter().map(installed).collect()
}

/// The first low and the first tall object of the saved lots that stands on
/// the floor.
fn furniture() -> Vec<Tgi> {
    let standing: Vec<(Tgi, u64)> = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let objects = reader.world.iter().filter(|object| {
            let loose = object.transform.is_some_and(|t| t.parent.is_none());
            loose && !object.spatial.sim && object.spatial.footprint
        });
        objects
            .filter_map(|object| Some((object.catalog?, object.guid)))
            .collect()
    };
    let mut found: [Option<Tgi>; 2] = [None; 2];
    for (key, object) in standing {
        let product = Some(key).filter(|key| key.type_id == types::OBJD);
        let Some(product) = product.and_then(crate::catalog_products::object_entry) else {
            continue;
        };
        if product.wall_placement != 0 || product.object_flags & 0x400 != 0 {
            continue;
        }
        // The box is measured under a lock of its own.
        let Some([low, high]) = crate::saved_native_reader::map_tag::measured_box(object) else {
            continue;
        };
        let size: [f32; 3] = std::array::from_fn(|i| high[i] - low[i]);
        if !(0.3..1.2).contains(&size[0]) || !(0.3..1.2).contains(&size[2]) {
            continue;
        }
        let slot = match size[1] {
            y if (0.4..1.2).contains(&y) => 0,
            y if (1.7..2.8).contains(&y) => 1,
            _ => continue,
        };
        let order = |key: Tgi| (key.group, key.instance);
        if found[slot].map_or(true, |old| order(key) < order(old)) {
            found[slot] = Some(key);
        }
    }
    found.into_iter().flatten().collect()
}

/// An answer to one placement: the subject, the level, the point, the
/// answer and what was refused.
type Answers = Vec<(usize, i32, [i32; 2], i8, Option<String>)>;

fn answers(place: Place, subjects: &[u64]) -> Answers {
    let mut found = Vec::new();
    for level in -1..=2 {
        for (x, z) in (0..SIDE).flat_map(|x| (0..SIDE).map(move |z| (x, z))) {
            let at = [x, z].map(|n| n as f32 + 0.5);
            let Some(point) = stand_on(place, at, level) else {
                continue;
            };
            for (i, &subject) in subjects.iter().enumerate() {
                // An answer that waits for a script names its stage too. Only
                // a refusal that is left at the end is recorded.
                let refused = unsupported_pqi();
                let (answer, stage) = pose_answer(subject, 0, point);
                let stage = stage.filter(|_| unsupported_pqi() != refused);
                found.push((i, level, [x, z], answer, stage));
            }
        }
    }
    found
}

/// The spots that a search from the middle of the place offers.
type Offers = (Vec<[i32; 3]>, String);

fn offers(place: Place, subject: u64, level: i32, flags: u32) -> Option<Offers> {
    let package = crate::save_resource_scope::active_package()
        .unwrap()
        .unwrap();
    let mut query = request();
    (query.object, query.flags) = (subject, flags);
    query.start = stand_on(place, [3.5, 3.5], level)?;
    (query.direction, query.initial) = (0, 0);
    (query.lot.facings, query.radius) = (1, 5.);
    let mut spots = Vec::new();
    let found = mounted::find(query, Some(&package), |spot, _| {
        spots.push(spot.map(|v| (v * 100.).round() as i32));
        Ok(false)
    });
    Some((spots, format!("{found:?}")))
}

/// Everything asked on one place.
#[derive(PartialEq)]
struct Seen {
    answers: Answers,
    offers: Vec<(String, Option<Offers>)>,
}

impl Seen {
    fn take(place: Place, subjects: &[u64]) -> Self {
        Self {
            answers: answers(place, subjects),
            offers: searches(place, subjects),
        }
    }

    /// The differences, for a person to read.
    fn against(&self, other: &Self) -> String {
        let changed: Vec<_> = self
            .answers
            .iter()
            .zip(&other.answers)
            .filter(|(a, b)| a != b)
            .collect();
        let free = |seen: &Self| {
            let count = |level| {
                let level = seen
                    .answers
                    .iter()
                    .filter(|row| row.1 == level && row.3 == 1);
                level.count()
            };
            [-1, 0, 1, 2].map(count)
        };
        let pairs = self.offers.iter().zip(&other.offers);
        let offers = pairs.filter(|(a, b)| a != b).map(|((name, a), (_, b))| {
            let count = |found: &Option<Offers>| found.as_ref().map(|found| found.0.len());
            format!("{name}: {:?} to {:?}", count(a), count(b))
        });
        format!(
            "{} of {} answers, free per level {:?} to {:?}, {:?}, first {:?}",
            changed.len(),
            self.answers.len(),
            free(self),
            free(other),
            offers.collect::<Vec<_>>(),
            &changed[..changed.len().min(2)]
        )
    }

    /// Everything that was refused, once per reason.
    fn refusals(&self) -> Vec<String> {
        let mut all: Vec<_> = self
            .answers
            .iter()
            .filter_map(|row| {
                Some(format!(
                    "subject {} level {}: {}",
                    row.0,
                    row.1,
                    row.4.as_ref()?
                ))
            })
            .collect();
        let failed = self.offers.iter().filter_map(|(name, found)| {
            let end = &found.as_ref()?.1;
            (end != "Ok(None)").then(|| format!("{name}: {end}"))
        });
        all.extend(failed);
        all.sort_unstable();
        all.dedup();
        all
    }
}

/// Searches of each subject on the ground and on the floor above it.
fn searches(place: Place, subjects: &[u64]) -> Vec<(String, Option<Offers>)> {
    let mut found = Vec::new();
    for (i, &subject) in subjects.iter().enumerate() {
        for (level, flags) in [(0, 0x4), (0, 0x56), (1, 0x4), (-1, 0x4)] {
            let name = format!("search {i} level {level} flags {flags:#x}");
            found.push((name, offers(place, subject, level, flags)));
        }
    }
    found
}

fn editing(lot: u64, on: bool) {
    display_levels::set_active(lot);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.portal_edits.mode(on, lot);
}

/// A Sim that stands on the place, so that its body is asked for too.
fn visitor(place: Place, sim: Option<u64>) {
    let Some(sim) = sim else {
        return;
    };
    set_object_position(sim, stand_on(place, [5.5, 5.5], 0).unwrap());
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_place_answers_after_each_edit_as_the_saved_lot_does() {
    let slot = scratch_slot("edited-places");
    let source = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
    let mut problems = Vec::new();
    let mut saved = Vec::new();
    with_save(Path::new(&source), |_| {
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
        super::edited_lots::rebuild();
        user_tools::init_manager();
        let places = Place::find();
        let sims = created_shapes::loose(true)
            .into_iter()
            .map(|(sim, _)| sim)
            .collect::<Vec<_>>();
        let subjects = subjects();
        eprintln!(
            "PLACES {} SIMS {} SUBJECTS {}",
            places.len(),
            sims.len(),
            subjects.len()
        );
        let furnished = created_shapes::loose(false);
        let furnished = |place: &Place| furnished.iter().any(|(_, lot)| *lot == place.lot);
        let places = places.into_iter().filter(furnished);
        let mut places = places.collect::<Vec<_>>().into_iter();
        let mut sims = sims.into_iter();
        for (name, uses) in edits() {
            let (last, earlier) = uses.split_last().unwrap();
            // Not every lot takes every edit: a paved one keeps its ground.
            let mut tried = 0;
            let found = loop {
                let Some(place) = places.next() else {
                    break None;
                };
                tried += 1;
                if name.starts_with("basement") && stand_on(place, [3.5, 3.5], -1).is_none() {
                    continue;
                }
                editing(place.lot, true);
                if earlier.iter().all(|step| step.run(place)) {
                    visitor(place, sims.next());
                    let before = Seen::take(place, &subjects);
                    if last.run(place) {
                        break Some((place, before));
                    }
                }
                editing(place.lot, false);
            };
            let Some((place, before)) = found else {
                problems.push(format!("{name}: the tool did nothing on {tried} places"));
                continue;
            };
            let edited = Seen::take(place, &subjects);
            eprintln!(
                "EDIT {name} lot={:016X} at={:?}: {}",
                place.lot,
                place.at,
                before.against(&edited)
            );
            tool_edit::change_history(false);
            let undone = Seen::take(place, &subjects);
            if undone != before {
                problems.push(format!("{name}: undo leaves {}", before.against(&undone)));
            }
            tool_edit::change_history(true);
            let redone = Seen::take(place, &subjects);
            if redone != edited {
                problems.push(format!("{name}: redo leaves {}", edited.against(&redone)));
            }
            editing(place.lot, false);
            let closed = Seen::take(place, &subjects);
            if closed != edited {
                problems.push(format!(
                    "{name}: live mode differs, {}",
                    edited.against(&closed)
                ));
            }
            let known = before.refusals();
            for refusal in edited.refusals() {
                let old = if known.contains(&refusal) {
                    " (before too)"
                } else {
                    ""
                };
                problems.push(format!("{name}: refused {refusal}{old}"));
            }
            saved.push((name, place, edited));
        }
        for subject in subjects {
            crate::object_factory::destroy(subject);
        }
        user_tools::shutdown_manager();
        write_to(&slot);
    });
    with_save(&slot, |_| {
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
        let edited = super::edited_lots::rebuild();
        assert_eq!(edited.refused, [0; 0]);
        let subjects = subjects();
        for (name, place, edited) in &saved {
            let loaded = Seen::take(*place, &subjects);
            if loaded != *edited {
                problems.push(format!(
                    "{name}: a loaded lot differs, {}",
                    edited.against(&loaded)
                ));
            }
        }
    });
    std::fs::remove_dir_all(&slot).unwrap();
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
