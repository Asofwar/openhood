//! Subjects with own areas that steer, show an effect or are a Sim. The
//! original reads no more of them than of a plain object, a Tree apart.

use super::*;
use crate::{
    footprints::FootprintState,
    saved_native_reader::{
        add_object_to_managers,
        footprints::ObjectFootprint,
        lot_state::modes,
        placement::{areas::OwnArea, subject},
        publish_object, stage_catalog_object, CatalogModel, DETACHED_POSITION,
    },
    user_tools::PlayMode,
};
use oh_formats::{
    footprint::{Area, Footprint},
    objd,
};
use std::collections::BTreeMap;

/// The catalog words of the large bird of a park.
const BIRD_WORDS: [u32; 6] = [0x1_0000, 0x2000, 0, 0, 0, 0];
/// Its placement area: wider to the sides than along the body.
const BIRD_AREA: [[f32; 2]; 4] = [
    [-0.45957825, -0.31015962],
    [-0.45957825, 0.1391644],
    [0.45957825, 0.1391644],
    [0.45957825, -0.31015962],
];
const BIRD_BOX: [[f32; 3]; 2] = [[-0.46, 0., -0.31], [0.46, 0.5, 0.14]];
const PLAIN: NativeSpatialComponents = NativeSpatialComponents {
    physics_visible_for_los: None,
    sim: false,
    steering: false,
    steering_kind: 0,
    footprint: true,
    slots: true,
    model: true,
    effect: false,
    tree: false,
    query_visible: true,
};

/// The Steering component the catalog gives a bird, a boat or a Sim (1), a
/// car (2) or a bicycle (3).
fn steered(kind: u32) -> NativeSpatialComponents {
    NativeSpatialComponents {
        steering: true,
        steering_kind: kind,
        ..PLAIN
    }
}

fn areas(points: &[[f32; 2]]) -> FootprintState {
    let area = Area {
        name: 0xB448_E198,
        priority: 0,
        flags: 7,
        intersection: 8,
        surface_type: 3,
        extra_mask: None,
        surface_attributes: 3,
        level_offset: 0,
        height: None,
        bounds: [points[0][0], points[0][1], points[2][0], points[2][1]],
        points: points.to_vec(),
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area],
        slots: vec![],
    };
    FootprintState::created([None; 2], [Some(&resource), None]).unwrap()
}

/// An object as a script creates it, with the bird's area and box. It stands
/// outside every lot.
fn created(spatial: NativeSpatialComponents) -> u64 {
    use oh_world::native_objects::appearance::Appearance;
    let model = CatalogModel {
        visual: None,
        slots: Some(Some(SLOTS)),
        footprint: Some([None; 2]),
        has_transform: true,
        appearance: Appearance::from_catalog(spatial.model, true),
        steering: spatial.steering.then_some(spatial.steering_kind),
        lighting: None,
    };
    let staged = stage_catalog_object(JIG_MODEL, model, Default::default()).unwrap();
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let handle = world.handle_for_guid(staged.guid).unwrap();
        let (effect, tree) = (spatial.effect, spatial.tree);
        assert!(world.configure_dynamic_receivers(handle, false, effect, tree, false));
        if spatial.sim {
            assert!(world.configure_dynamic_sim(handle, spatial, false));
        }
    }
    assert!(publish_object(staged));
    let managed = add_object_to_managers(staged.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    if spatial.model {
        set_model_box(staged.guid, BIRD_BOX);
    }
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let state = ObjectFootprint::Loaded(areas(&BIRD_AREA));
    reader.footprints.insert(staged.guid, state);
    staged.guid
}

/// The bird's catalog words, with bit 55 of the first subcategories, which
/// marks a stroller, when asked.
fn with_words(stroller: bool, run: impl FnOnce()) {
    let mut definition = catalog_definition(0x1a, &BIRD_WORDS);
    if stroller {
        let plain = definition.clone();
        definition = (0..plain.len())
            .map(|at| {
                let mut marked = plain.clone();
                marked[at] ^= 0x80;
                marked
            })
            .find(|marked| {
                objd::parse(marked).is_ok_and(|object| {
                    object.first_subcategories == 1 << 55 && object.object_flags == BIRD_WORDS[0]
                })
            })
            .unwrap();
    }
    let scene = Scene {
        replaced: vec![(JIG_MODEL, definition)],
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        block_first_tile();
        human_sims();
        run();
    });
}

/// The answers over the lot, a quarter of a tile apart. Past its edge the
/// slope check of the world exempts a Sim.
fn answers(object: u64, options: u32) -> Vec<(i8, Option<String>)> {
    (0..24)
        .flat_map(|x| (0..16).map(move |z| [x as f32 / 4., 5., z as f32 / 4.]))
        .map(|point| pose_answer(object, options, point))
        .collect()
}

/// The search of the spawners, without an option. Scripts leave the facing
/// and the direction of the spiral to chance, which are fixed here.
fn found(object: u64, start: [f32; 3], facing: u32) -> (i8, [f32; 3], f32) {
    use std::ptr::{addr_of_mut, null_mut};
    let (mut point, mut angle) = ([-1_f32; 3], -1_f32);
    let call = super::super::super::PlacementCall::Standard;
    let (out, turn) = (addr_of_mut!(point).cast(), addr_of_mut!(angle).cast());
    // SAFETY: both outputs outlive the call, and there is no exclusion list.
    #[allow(unsafe_code)]
    let found = unsafe {
        super::super::super::find_at_depth(
            object,
            start,
            0,
            0,
            1 << facing,
            0,
            -1,
            -1,
            null_mut(),
            null_mut(),
            call,
            out,
            turn,
            false,
            1,
            5.,
        )
    };
    (found, point, angle)
}

#[test]
fn a_steered_effect_or_sim_subject_is_answered_as_a_plain_object() {
    let effect = NativeSpatialComponents {
        effect: true,
        ..PLAIN
    };
    let sim = NativeSpatialComponents {
        sim: true,
        ..steered(1)
    };
    with_words(false, || {
        let plain = created(PLAIN);
        for options in [0, 0x10, 0x40, 0x4_0180] {
            let expected = answers(plain, options);
            // The product of the fixture's wall is unknown, which is refused.
            // AllowOffLot, the last word, leaves no known failure here.
            let plainly = |answer| {
                expected
                    .iter()
                    .filter(|got| **got == (answer, None))
                    .count()
            };
            assert!(plainly(1) > 50, "{options:#x}");
            assert_eq!(plainly(0) > 0, options != 0x4_0180, "{options:#x}");
            for spatial in [steered(1), steered(2), steered(3), effect, sim] {
                let object = created(spatial);
                let (sim, kind) = (spatial.sim, spatial.steering_kind);
                let got = answers(object, options);
                let differing = (0..got.len()).filter(|&at| got[at] != expected[at]);
                let differing = differing.map(|at| (at / 16, at % 16, &got[at]));
                assert_eq!(
                    differing.collect::<Vec<_>>(),
                    [],
                    "{options:#x} sim={sim} kind={kind}"
                );
            }
        }
    });
}

#[test]
fn the_search_for_a_large_bird_finds_the_place_of_a_plain_object() {
    with_words(false, || {
        let (plain, bird) = (created(PLAIN), created(steered(1)));
        // Both are away from the fixture's wall, whose product is unknown.
        for start in [[1.5, 5., 0.5], [0.37, 5., 2.61]] {
            for facing in 0..8 {
                let place = found(plain, start, facing);
                assert_eq!(place.0, 1, "{start:?} {facing}");
                assert_eq!(found(bird, start, facing), place, "{start:?} {facing}");
            }
        }
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().unimplemented.is_empty());
    });
}

/// An effect without a model has no box, as any object without one, and the
/// stairs check fails without a box.
#[test]
fn an_effect_without_a_model_is_answered_as_an_object_without_one() {
    let bare = NativeSpatialComponents {
        model: false,
        ..PLAIN
    };
    with_words(false, || {
        let effect = created(NativeSpatialComponents {
            effect: true,
            ..bare
        });
        assert_eq!(pose_answer(effect, 0, FREE_SPOT), (0, None));
        assert_eq!(answers(effect, 0), answers(created(bare), 0));
    });
}

#[test]
fn a_tree_without_its_box_and_a_held_tree_stay_refused_by_name() {
    let refused = (0, Some("subject_area".to_owned()));
    let boxless = (0, Some("area_object".to_owned()));
    with_words(false, || {
        let tree = NativeSpatialComponents {
            tree: true,
            ..PLAIN
        };
        assert_eq!(pose_answer(created(tree), 0, FREE_SPOT), boxless);
        // The box of what is held belongs to the box of its holder. A plain
        // holder keeps the answer it had.
        let tree = NativeSpatialComponents {
            model: false,
            ..tree
        };
        for (holder, held, answer) in [
            (steered(1), PLAIN, (1, None)),
            (steered(1), tree, refused),
            (PLAIN, tree, (1, None)),
        ] {
            let (holder, held) = (created(holder), created(held));
            options::hold(held, holder, true, [0.; 3], None);
            assert_eq!(pose_answer(holder, 0, FREE_SPOT), answer);
        }
    });
}

/// The building restriction lets every steered object but a stroller and a
/// Sim into any zone of a lot.
#[test]
fn only_a_stroller_waits_for_the_zone_rule_of_a_restricted_editor() {
    let refused = |step: &str| (0, Some(step.to_owned()));
    for stroller in [false, true] {
        with_words(stroller, || {
            let ordinary = |kind| {
                let object = created(steered(kind));
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader.footprints.remove(&object);
                let empty = Footprint {
                    version: 6,
                    areas: vec![],
                    slots: vec![],
                };
                let state = FootprintState::created([None; 2], [Some(&empty), None]).unwrap();
                reader
                    .footprints
                    .insert(object, ObjectFootprint::Loaded(state));
                object
            };
            let (plain, bird, car) = (created(PLAIN), created(steered(1)), created(steered(2)));
            let (bare_bird, bare_car) = (ordinary(1), ordinary(2));
            let play = |mode| {
                let mut readers = READERS.lock().unwrap();
                readers.active.as_mut().unwrap().play_mode = mode;
            };
            let live = [bird, car, bare_bird, bare_car].map(|o| pose_answer(o, 0, FREE_SPOT));
            assert!(modes::is_restricted());
            play(PlayMode::Build);
            let answer = |object| pose_answer(object, 0, FREE_SPOT);
            let editor = [bird, car, bare_bird, bare_car].map(answer);
            let unanswered = answer(plain);
            play(PlayMode::Live);
            assert_eq!(live, [(); 4].map(|()| (1, None)));
            assert_eq!(unanswered.0, 0);
            assert!(unanswered.1.is_some());
            let mut expected = live;
            if stroller {
                expected[1] = unanswered;
                expected[3] = refused("subject_catalog");
            }
            assert_eq!(editor, expected, "stroller={stroller}");
        });
    }
}

/// Every catalog object with own placement areas, as the game would create
/// it, with those areas.
fn installed_own_areas(mut visit: impl FnMut(&NativeObjectState, &[OwnArea])) {
    with_lot(|_| {
        let base = {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            let handle = world.handle_for_guid(7).unwrap();
            world.get(handle).unwrap().clone()
        };
        let vfs = crate::resources::player_vfs().unwrap();
        for entry in vfs.iter_type(types::OBJD) {
            // A deleted resource has no stream.
            let Ok(data) = vfs.read(&entry) else { continue };
            let Some(link) = objd::parse(&data).ok().and_then(|o| o.model_link) else {
                continue;
            };
            let Some(link) = vfs.find(&link) else {
                continue;
            };
            let Ok(link) = vfs.read(&link) else { continue };
            let parts = crate::object_factory::catalog_parts(&link, true, false, None);
            let (model, receivers, _) = parts.unwrap();
            let Some(keys) = model.footprint else {
                continue;
            };
            let footprint = crate::footprints::load_created(keys).unwrap();
            let areas = subject::own_areas(&footprint.unwrap());
            if areas.is_empty() {
                continue;
            }
            let object = NativeObjectState {
                guid: 40,
                catalog: Some(entry.tgi()),
                spatial: NativeSpatialComponents {
                    model: model.appearance.material.is_some(),
                    steering: model.steering.is_some(),
                    steering_kind: model.steering.unwrap_or(0),
                    effect: receivers.effect,
                    tree: receivers.tree,
                    ..PLAIN
                },
                ..base.clone()
            };
            visit(&object, &areas);
        }
    });
}

/// Steering, Effect or Sim must not decide whether the placement test of an
/// installed object is answered.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn no_installed_object_is_refused_for_its_steering() {
    let mut counts = BTreeMap::<String, [usize; 3]>::new();
    let mut bird = None;
    installed_own_areas(|object, areas| {
        let answered = |object| subject::own_area_subject(object, 0, areas).is_ok();
        let own = answered(object);
        let spatial = object.spatial;
        let steering = spatial.steering.then_some(spatial.steering_kind);
        let mut bare = object.clone();
        bare.spatial.steering = false;
        bare.spatial.steering_kind = 0;
        bare.spatial.effect = false;
        let key = object.catalog.unwrap();
        assert_eq!(own, answered(&bare), "{key}");
        let kind = format!(
            "steering={steering:?} effect={} tree={}",
            spatial.effect, spatial.tree
        );
        let count = counts.entry(kind).or_default();
        count[0] += 1;
        count[1 + usize::from(!own)] += 1;
        if key.instance == 10_004_928 {
            bird = Some((steering, own));
        }
    });
    eprintln!("own areas [all, answered, refused]: {counts:#?}");
    assert_eq!(bird, Some((Some(1), true)));
}

/// How many installed objects the area words alone still refuse, by those
/// words, and that the jigs of the events the game starts are none of them.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn the_jigs_of_installed_events_are_answered() {
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    // The installed names belong to the same resources.
    crate::resources::oh_xml_enable(Some(no_xml));
    let jigs: BTreeMap<u64, &str> = [
        "MeteorImpactJig",
        "MeteorImpactJigEp11",
        "poolLounger_jig",
        "skatingPondSpinSingle_jig",
        "skatingPondSpinCouple_jig",
        "UnderwaterSocial_Jig",
        "lifeguardRescueWater_jig",
        "playingInOcean_jig",
        "barBrawlJig",
        "jetpackFlyAround_jig",
        "BoatBackUpJigSmall",
        "BoatBackUpJigLarge",
    ]
    .map(|name| (crate::resources::guid_by_name(Some(name)), name))
    .into();
    let (mut catalog, mut answered) = (0, 0);
    let mut words = BTreeMap::<String, usize>::new();
    let mut found = BTreeMap::new();
    installed_own_areas(|object, areas| {
        let own = subject::own_area_subject(object, 0, areas).is_ok();
        let unknown = areas.iter().filter(|area| !area.known(false));
        let mut refused: Vec<String> = unknown
            .map(|area| format!("{:#x}/{:#x}", area.intersection, area.surface))
            .collect();
        refused.sort();
        refused.dedup();
        if own {
            answered += 1;
        } else if refused.is_empty() {
            catalog += 1;
        } else {
            *words.entry(refused.join(" ")).or_default() += 1;
        }
        let key = object.catalog.unwrap();
        if let Some(name) = jigs.get(&key.instance) {
            found.insert(*name, own);
        }
    });
    eprintln!("answered={answered} refused by catalog={catalog} by areas={words:#?}");
    let expected = jigs.values().map(|name| (*name, true)).collect();
    assert_eq!(found, expected);
}
