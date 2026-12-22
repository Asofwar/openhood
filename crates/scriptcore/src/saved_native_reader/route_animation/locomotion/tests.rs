use std::cell::Cell;

use super::{clip_speed::GaitClip, *};
use crate::{saved_native_reader::component_queries::playback::GaitEvents, saved_sacs::ClipAction};

fn fixture(xml: &str) -> Table {
    let source = format!("<LocomotionConfig>{xml}</LocomotionConfig>");
    Table::read(source.as_bytes(), u32::MAX, |_| true).unwrap()
}

fn speed_for(table: &Table, spec: [u32; 4], expected: &str, group: u32) {
    let selected = table.speed(spec, |key, mirror| {
        assert_eq!(key.type_id, types::CLIP);
        assert_eq!(key.group, group);
        assert_eq!(
            key.instance,
            clip_ids::clip_instance_from_name(expected).unwrap()
        );
        assert!(!mirror);
        Ok(Motion {
            distance: 2.,
            speed: 3.25,
            ..Motion::default()
        })
    });
    assert_eq!(selected, Ok(3.25));
}

#[test]
fn profiles_choose_a_cycle_by_species_age_gender_and_direction() {
    let xml = r#"
        <Defaults><Variant cycle="base_cycle"/></Defaults>
        <Style name="Preview">
            <Variant age="child" cycle="child_cycle"/>
            <Variant age="teen" gender="male" cycle="teen_cycle"/>
            <Variant age="adult" gender="female" cycle="female_cycle"/>
            <Variant age="adult" gender="male" cycle="adult_cycle"/>
            <Variant age="adult" gender="male" cycle="tie_cycle"/>
            <Variant age="adult" species="dog" cycle="dog_cycle"/>
            <Variant age="adult" species="cat" direction="up" cycle="stairs_cycle"/>
            <Variant age="teen" species="cat" cycle="cat_cycle"/>
        </Style>
        <Style name="Legacy"><Variant/></Style>"#;
    let style = name_hash("preview");
    for (spec, expected) in [
        ([0, 32, 4096, 256], "base_cycle"),
        ([name_hash("legacy"), 32, 0, 0], "base_cycle"),
        ([style, 32, 4096, 256], "adult_cycle"),
        ([style, 32, 8192, 256], "female_cycle"),
        ([style, 8, 4096, 256], "teen_cycle"),
        ([style, 16, 4096, 256], "adult_cycle"),
        ([style, 36, 4096, 256], "child_cycle"),
        ([style, 0, 0, 0], "child_cycle"),
        ([style, 32, 4096, 0x300], "cat_cycle"),
        ([style, 8, 8192, 0x400], "dog_cycle"),
    ] {
        speed_for(&fixture(xml), spec, expected, 0);
    }
}

#[test]
fn controller_rig_and_product_masks_choose_the_actual_clip_group() {
    let xml = br#"<LocomotionConfig>
        <MoveController name="pair" productflags="4" rig="unit" classifiers="d">
            <Clip name="x_straight" productflags="8"/>
        </MoveController>
        <Style name="absent" productflags="2"><Variant cycle="never"/></Style>
        <Style name="direct" productflags="4"><Variant productflags="16" cycle="x_single"/></Style>
        <Defaults><Variant cycle="PAIR"/></Defaults>
        </LocomotionConfig>"#;
    let saw_rig = Cell::new(false);
    let table = Table::read(xml, 5, |key| {
        if key.type_id == types::RIG {
            if key.group == 0 {
                return false;
            }
            assert_eq!(key.group, 2 << 27);
            saw_rig.set(true);
        }
        true
    })
    .unwrap();
    assert!(saw_rig.get());
    speed_for(
        &table,
        [name_hash("absent"), 0, 0, 0],
        "x_straight",
        3 << 27,
    );
    speed_for(&table, [name_hash("direct"), 0, 0, 0], "x_single", 4 << 27);
    let no_rig = Table::read(xml, 5, |key| key.type_id != types::RIG).unwrap();
    speed_for(&no_rig, [0; 4], "PAIR", 0);
    assert_eq!(group(3), 0);
    assert_eq!(group(1 << 21), 0);
}

#[test]
fn longest_distance_and_last_equal_sample_win_without_reloading_clips() {
    let data = fixture(
        r#"
        <MoveController name="blend" classifiers="d" rig="unit">
            <Clip name="x_short" is_pivot="true"/>
            <Clip name="x_long"/>
            <Clip name="x_second" mirror="true"/>
        </MoveController>
        <Defaults><Variant cycle="blend"/></Defaults>"#,
    );
    let count = Cell::new(0);
    let speed = data.speed([0; 4], |key, mirror| {
        count.set(count.get() + 1);
        let short = key.instance == clip_ids::clip_instance_from_name("x_short").unwrap();
        Ok(Motion {
            distance: if short { 1. } else { 4. },
            speed: if mirror { 3.25 } else { 4.75 },
            ..Motion::default()
        })
    });
    assert_eq!(speed, Ok(3.25));
    assert_eq!(count.get(), 3);
    assert_eq!(
        data.speed([0; 4], |_, _| panic!("already measured")),
        Ok(3.25)
    );
}

#[test]
fn neutral_turn_precedes_distance_and_direct_references_do_not_need_a_controller() {
    let data = fixture(
        r#"
        <MoveController name="turn" classifiers="td" rig="unit">
            <Clip name="x_left" turn_side="left"/>
            <Clip name="x_right" turn_side="right"/>
        </MoveController>
        <Defaults><Variant cycle="turn"/></Defaults>"#,
    );
    let speed = data.speed([0; 4], |key, _| {
        let left = key.instance == clip_ids::clip_instance_from_name("x_left").unwrap();
        Ok(Motion {
            distance: if left { 40. } else { 1. },
            speed: if left { 4. } else { 1. },
            ..Motion::default()
        })
    });
    assert_eq!(speed, Ok(1.));
}

#[test]
fn an_absent_controller_clip_does_not_hide_its_valid_siblings() {
    let xml = br#"<LocomotionConfig>
      <MoveController name="move" rig="unit" classifiers="d">
        <Clip name="x_lost"/><Clip name="x_present"/>
      </MoveController>
      <Defaults><Variant cycle="move"/></Defaults>
    </LocomotionConfig>"#;
    let unavailable = clip_key("x_lost", 1).unwrap();
    let table = Table::read(xml, 1, |key| key != unavailable).unwrap();
    speed_for(&table, [0; 4], "x_present", 0);
}

#[test]
fn blend_speed_requires_composed_root_motion() {
    let data = fixture(
        r#"
        <MoveController name="turn" classifiers="td" rig="unit">
            <Clip name="x_left" turn_side="left"/>
            <Clip name="x_right" turn_side="right"/>
        </MoveController>
        <Defaults><Variant cycle="turn"/></Defaults>"#,
    );
    assert_eq!(
        data.speed([0; 4], |_, _| Ok(Motion {
            distance: 2.,
            angle: 0.5,
            speed: 1.,
            ..Motion::default()
        })),
        Err(Unsupported)
    );
}

#[test]
fn nested_classifiers_interpolate_duration_and_displacement_on_each_axis() {
    use super::super::clip_speed::Delta;
    let data = fixture(
        r#"
        <MoveController name="motion" classifiers="td" rig="unit">
            <Clip name="x_short" turn_side="left"/>
            <Clip name="x_long" turn_side="left"/>
            <Clip name="x_middle" turn_side="right"/>
        </MoveController>
        <Defaults><Variant cycle="motion"/></Defaults>"#,
    );
    let measure = |key, _| {
        let (distance, seconds) = if key == clip_key("x_short", 1)? {
            (1., 0.5)
        } else if key == clip_key("x_long", 1)? {
            (3., 1.5)
        } else {
            (-2., 2.)
        };
        let mut motion = Delta {
            seconds,
            position: [distance, 0., 0.],
            rotation: [0., 0., 0., 1.],
        }
        .measure()?;
        motion.angle = 1.;
        Ok(motion)
    };
    let cycle = &data.cycles[0];
    let mixed = cycle.select(measure, 2., 0., 0.).unwrap().unwrap();
    assert_eq!(mixed.speed, 0.);
    assert_eq!(mixed.delta.unwrap().seconds, 1.5);
    // The neutral speed query requests the largest distance on each side.
    assert_eq!(data.speed([0; 4], measure), Ok(0.5 / 1.75));
}

#[test]
fn weighted_track_uses_the_same_normalized_time_for_both_clips() {
    use super::super::clip_speed::{interval, Delta};
    use oh_formats::clip::{Channel, Clip, Key, Values};
    let data = fixture(
        r#"
        <MoveController name="stride" classifiers="d" rig="unit">
            <Clip name="x_short"/>
            <Clip name="x_long"/>
        </MoveController>
        <Defaults><Variant cycle="stride"/></Defaults>"#,
    );
    let resource = |key| {
        let scale = if key == clip_key("x_short", 1)? {
            1.
        } else {
            3.
        };
        Ok(Clip {
            name: "",
            seconds_per_frame: if scale == 1. { 0.25 } else { 0.5 },
            frame_count: 3,
            channels: vec![Channel {
                joint: 0x2af0_a8ae,
                values: Values::Translation(vec![
                    Key {
                        frame: 0,
                        flags: 0,
                        value: [0.; 3],
                    },
                    Key {
                        frame: 1,
                        flags: 0,
                        value: [0., 0., scale * 0.25],
                    },
                    Key {
                        frame: 2,
                        flags: 0,
                        value: [0., 0., scale],
                    },
                ]),
            }],
        })
    };
    let measure = |key, mirror| {
        let clip = resource(key)?;
        let span = clip.seconds_per_frame * 2.;
        interval(&clip, mirror, 0., span)?.measure()
    };
    let track = data.cycles[0]
        .track(
            measure,
            |key, _| {
                let long = key == clip_key("x_long", 1)?;
                Ok(GaitClip {
                    clip: resource(key)?,
                    events: GaitEvents::scripts(if long {
                        &[(1, 0.), (2, 0.5), (3, 1.5)]
                    } else {
                        &[(9, 0.), (9, 0.25)]
                    }),
                })
            },
            [2., 0., 0.],
        )
        .unwrap()
        .unwrap();
    assert_eq!(track.duration(), 0.75);
    // Only the clip from above sends events, at its own share of the length.
    let mut count = 0;
    let mut sent = |clock| {
        let ids = track.events(&mut count, clock).map(|action| match action {
            ClipAction::Script { id, .. } => id,
            other => panic!("{other:?}"),
        });
        ids.collect::<Vec<_>>()
    };
    assert_eq!(sent(0.25), [1]);
    assert_eq!(sent(0.375), [2]);
    assert_eq!(sent(0.625), [0; 0]);
    assert_eq!(sent(0.75), [3]);
    let mut samples = vec![];
    let Delta { position, .. } = track.frame(0., 0.375, &mut samples).unwrap();
    assert!((position[2] - 0.5).abs() < 1e-6);
    assert_eq!(samples.len(), 2);
    assert_eq!((samples[0].seconds, samples[1].seconds), (0.25, 0.5));
    assert!(samples
        .iter()
        .all(|s| s.priority == 10000 && s.weight == 0.5));
    assert_eq!(
        samples[0].clip_instance,
        clip_key("x_short", 1).unwrap().instance
    );
    assert_eq!(
        samples[1].clip_instance,
        clip_key("x_long", 1).unwrap().instance
    );
    let second = data.cycles[0]
        .track(measure, |_, _| panic!("cached"), [2., 0., 0.])
        .unwrap()
        .unwrap();
    assert!(second.frame(0.5, 1.5, &mut vec![]).is_err());
}

#[test]
fn trial_cycle_count_reserves_both_transition_lengths_and_rounds_ties_down() {
    use super::fit::{fit, Fit};
    let limits = [0.5, 1.];
    assert_eq!(
        fit(6., 2., 2., limits, false),
        Ok(Fit {
            cycles: 2,
            scale: 1.
        })
    );
    assert_eq!(
        fit(7., 2., 2., limits, false),
        Ok(Fit {
            cycles: 3,
            scale: 0.875
        })
    );
    assert_eq!(
        fit(0.25, 1., 2., limits, false),
        Ok(Fit {
            cycles: 0,
            scale: 0.5
        })
    );
    assert_eq!(
        fit(7., 2., 2., limits, true),
        Ok(Fit {
            cycles: 0,
            scale: 1.
        })
    );
    // 1.5 / 1 and 1.5 / 3 are equally far from unit scale.
    assert_eq!(
        fit(1.5, 1., 2., [0.001, 2.], false),
        Ok(Fit {
            cycles: 0,
            scale: 1.5
        })
    );
    assert_eq!(fit(f32::NAN, 1., 2., limits, false), Err(Unsupported));
}

#[test]
fn no_cycle_has_a_default_but_invalid_resources_do_not() {
    let empty = fixture("<Defaults><Variant/></Defaults>");
    assert_eq!(empty.speed([0; 4], |_, _| panic!()), Ok(5.));
    let missing = fixture(r#"<Defaults><Variant cycle="x_clip"/></Defaults>"#);
    assert_eq!(
        missing.speed([0; 4], |_, _| Err(Unsupported)),
        Err(Unsupported)
    );
    assert!(Table::read(b"<broken>", 1, |_| true).is_err());
}

fn sample(key: Tgi, mirror: bool) -> Result<Motion, Unsupported> {
    let (n, angle) = [
        ("x_idle", 0., 0.),
        ("x_start", 1.125, 0.),
        ("x_stop", 2.125, 0.),
        ("x_cycle", 5.125, 0.),
        ("x_step", 0.25, 0.),
        ("x_side", 1.5, 1.),
        ("x_fast", 7.875, 0.),
        ("x_transition", 0.75, 0.),
    ]
    .into_iter()
    .find_map(|(name, length, angle)| (clip_key(name, 1).ok()? == key).then_some((length, angle)))
    .ok_or(Unsupported)?;
    Ok(Motion {
        speed: n * 2.,
        length: n,
        distance: (n * 100.).round() / 100.,
        angle: if mirror { -angle } else { angle },
        heading: angle,
        ..Motion::default()
    })
}

#[test]
fn minimum_locomotion_distance_excludes_cycles_and_uses_the_unscaled_step() {
    let table = fixture(
        r#"
        <Defaults><Variant start="x_start" stop="x_stop" step="NULL" cycle="x_unknown"/></Defaults>
        <Style name="small"><Variant step="x_step" disablePoseModification="1"/></Style>
        <Style name="tiny"><Variant disablePoseModification="1"/></Style>
        "#,
    );
    assert_eq!(table.minimum_distance([0; 4], sample), Ok(1.625));
    let spec = |style| [name_hash(style), 32, 4096, HUMAN];
    assert_eq!(table.minimum_distance(spec("small"), sample), Ok(0.25));
    assert_eq!(
        table.minimum_distance(spec("tiny"), sample),
        Ok(3.25 * 0.001)
    );
    assert_eq!(table.minimum_distance(spec("other"), sample), Ok(1.625));
    assert_eq!(Table::default().minimum_distance([0; 4], sample), Ok(0.));
    assert_eq!(table.minimum_distance([0; 4], |_, _| panic!()), Ok(1.625));
    assert_eq!(
        super::super::minimum_locomotion_distance(u64::MAX, [0; 16]),
        0.
    );
}

#[test]
fn minimum_locomotion_distance_measures_only_the_requested_progression_prefix() {
    let table = fixture(
        r#"
        <WalkstyleProgressions>
          <Progression><Style name="walk"/><Style name="run" skipFor="cd"/>
            <Style name="sprint"/><Style name="faster"/></Progression>
        </WalkstyleProgressions>
        <Defaults><Variant step="NULL"/></Defaults>
        <Style name="walk"><Variant start="x_start" stop="x_stop" slowoutof="x_unknown"/></Style>
        <Style name="run"><Variant speedinto="x_step" slowoutof="x_transition"/></Style>
        <Style name="sprint"><Variant start="x_fast" speedinto="x_side" slowoutof="x_start"/></Style>
        <Style name="faster"><Variant speedinto="x_unknown"/></Style>
        "#,
    );
    let spec = [name_hash("sprint"), 32, 4096, HUMAN];
    assert_eq!(
        table.minimum_distance(spec, sample),
        Ok((3.25 + 1. + 2.625) * 0.5)
    );
    let dog = [name_hash("sprint"), 4, 4096, 0x400];
    assert_eq!(
        table.minimum_distance(dog, sample),
        Ok((3.25 + 2.625) * 0.5)
    );
    let next = [name_hash("faster"), 32, 4096, HUMAN];
    assert_eq!(table.minimum_distance(next, sample), Err(Unsupported));
}

#[test]
fn animated_body_measures_full_clips_and_uses_the_last_designated_distance_pivot() {
    let table = fixture(
        r#"
      <MoveController name="loop" rig="body" classifiers="d">
        <Clip name="x_fast"/>
        <Clip name="x_idle" is_pivot="1"/>
        <Clip name="x_cycle" is_pivot="false"/>
      </MoveController>
      <MoveController name="begin" rig="body" classifiers="dt">
        <Clip name="x_start"/><Clip name="x_side"/>
      </MoveController>
      <MoveController name="small" rig="body" classifiers="md">
        <Clip name="x_side"/><Clip name="x_step"/>
      </MoveController>
      <Defaults><Variant start="begin" cycle="loop" stop="x_stop" step="small"/></Defaults>
      <Style name="pause"><Variant disablePoseModification="1" emergency_stop="x_start"/></Style>
    "#,
    );
    let spec = [name_hash("pause"), 32, 4096, HUMAN];
    assert_eq!(table.speed(spec, sample), Ok(15.75));
    let body = table.animated(spec, 5, 1., None, sample).unwrap();
    assert_eq!(body.start_length, 1.13);
    assert_eq!(body.cycle_length, 5.13);
    assert_eq!(body.stop_length, 2.125);
    assert_eq!(body.step_length, 0.25);
    assert_eq!(body.stop_threshold, 1.125 * 1.5 + 1. + 0.5);
    assert_eq!(body.max_scale, 2.);
    assert_eq!(body.min_scale, 0.001);
    assert!(body.start && !body.stop && body.backwards);
    assert!(body.progression.is_empty());
    let next = table
        .animated([0, 32, 4096, HUMAN], 2, 0., Some(&body), sample)
        .unwrap();
    assert_eq!(next.stop_threshold, 1.125 * 1.5 + 0.5);
    assert_eq!(next.max_scale, 1.);
    assert_eq!(next.min_scale, 0.5);
    assert!(!next.start && next.stop && !next.backwards);
}

#[test]
fn transitions_check_both_ordered_progressions_and_filter_the_target() {
    let table = fixture(
        r#"
        <WalkstyleProgressions>
          <Progression><Style name="a"/><Style name="b" skipFor="cd"/></Progression>
          <Progression><Style name="b"/><Style name="c"/></Progression>
        </WalkstyleProgressions>
    "#,
    );
    let [a, b, c, other] = ["a", "b", "c", "other"].map(name_hash);
    assert!(table.connects(b, c, HUMAN | 32));
    assert!(table.connects(c, b, HUMAN | 32));
    assert!(!table.connects(a, c, HUMAN | 32));
    assert!(table.connects(a, b, 0x404));
    assert!(!table.connects(b, b, 0x404));
    assert!(table.connects(b, b, HUMAN | 32));
    assert!(!table.connects(other, other, HUMAN | 32));
}

#[test]
fn animated_progression_uses_the_first_start_and_stop_then_adds_only_descending_steps() {
    let table = fixture(
        r#"
      <WalkstyleProgressions>
        <Progression productflags="0">
            <Style name="slow"/><Style name="middle" skipFor="CD, cc"/><Style name="quick"/>
        </Progression>
        <Progression><Style name="quick"/></Progression>
      </WalkstyleProgressions>
      <Defaults><Variant cycle="x_cycle" step="NULL"/></Defaults>
      <Style name="slow"><Variant start="x_start" stop="x_stop" slowoutof="x_start"/></Style>
      <Style name="middle"><Variant slowoutof="x_transition"/></Style>
      <Style name="quick"><Variant cycle="x_fast" stop="x_idle" slowoutof="x_step"/></Style>
    "#,
    );
    let body = table
        .animated([name_hash("quick"), 32, 4096, HUMAN], 0, 0., None, sample)
        .unwrap();
    assert_eq!(body.target, 2);
    assert_eq!(body.progression.len(), 3);
    assert_eq!(body.start_length, 1.125);
    assert_eq!(body.cycle_length, 7.875);
    assert_eq!(body.stop_length, 2.125);
    assert_eq!(body.step_length, 0.);
    assert_eq!(body.stop_threshold, (2.125 + 0.25 + 0.75) * 1.5 + 0.5);
    assert_eq!(body.progression[0].speed_into, -1.);
    for species in [0x300, 0x400] {
        let child = table
            .animated([name_hash("quick"), 4, 4096, species], 0, 0., None, sample)
            .unwrap();
        assert_eq!(child.progression.len(), 2);
        assert_eq!(child.target, 1);
        assert_eq!(child.stop_threshold, (2.125 + 0.25) * 1.5 + 0.5);
    }
    let reused = table
        .animated(
            [name_hash("slow"), 4, 4096, 0x400],
            0,
            0.,
            Some(&body),
            sample,
        )
        .unwrap();
    assert_eq!(reused.progression.len(), 3);
    assert_eq!(reused.target, 0);
    assert_eq!(reused.stop_threshold, 2.125 * 1.5 + 0.5);
}

#[test]
fn optional_emergency_stop_resource_preserves_the_default_when_missing() {
    let xml = br#"<LocomotionConfig>
      <Defaults><Variant cycle="x_cycle" stop="x_stop" emergency_stop="x_step"/></Defaults>
      <Style name="s"><Variant emergency_stop="unknown"/></Style>
    </LocomotionConfig>"#;
    let absent = clip_key("unknown", 1).unwrap();
    let table = Table::read(xml, 1, |key| key != absent).unwrap();
    let body = table
        .animated([name_hash("s"), 0, 0, 0], 0, 0., None, sample)
        .unwrap();
    assert_eq!(body.stop_threshold, 0.25 * 1.5 + 0.5);
}

#[test]
fn a_missing_explicit_cycle_cannot_fall_back_to_the_default_or_report_a_speed() {
    let xml = br#"<LocomotionConfig>
      <Defaults><Variant cycle="x_cycle" stop="x_stop"/></Defaults>
      <Style name="s"><Variant cycle="missing"/></Style>
    </LocomotionConfig>"#;
    let absent = clip_key("missing", 1).unwrap();
    let table = Table::read(xml, 1, |key| key != absent).unwrap();
    let spec = [name_hash("s"), 0, 0, 0];
    assert_eq!(table.speed(spec, sample), Err(Unsupported));
    let body = table.animated(spec, 0, 0., None, sample).unwrap();
    assert_eq!(body.cycle_length, f32::MAX);
    assert_eq!(body.stop_threshold, 2.125 * 1.5 + 0.5);
}

#[test]
fn movement_side_precedes_the_heading_and_explicit_direction_precedes_the_name() {
    let table = fixture(
        r#"
      <MoveController name="step" classifiers="md" rig="body">
        <Clip name="first_R_x"/>
        <Clip name="secondL"/>
        <Clip name="last_r_x" move_side="left"/>
      </MoveController>
      <Defaults><Variant cycle="x_cycle" step="step"/></Defaults>
    "#,
    );
    let measure = |key, _| {
        let right = key == clip_key("first_R_x", 1)?;
        Ok(Motion {
            length: if right { 1. } else { 7. },
            ..Motion::default()
        })
    };
    let body = table.animated([0; 4], 0, 0., None, measure).unwrap();
    assert_eq!(body.step_length, 1.);
}

#[test]
#[ignore = "requires local Steam game content"]
fn installed_cycle_keys_and_root_motion() -> anyhow::Result<()> {
    use anyhow::Context;
    use oh_vfs::GameInstall;
    use std::{collections::BTreeSet, path::PathBuf};

    let game =
        PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let products =
        crate::resources::product_flags(|name| game.join(name).join("GameData").is_dir());
    let install = GameInstall::discover(&game)?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let entry = vfs
        .get(&locomotion::KEY)
        .context("movement configuration")?;
    let xml = vfs.read(&entry)?;
    let sections = locomotion::parse(&xml)?;
    let mut cycles = BTreeSet::new();
    let mut requests = BTreeSet::new();
    for section in &sections {
        if let Section::Style(style) = section {
            if style.products & products != 0 {
                for row in &style.variants {
                    if row.direction.is_none() {
                        let profile = Profile::row(row);
                        requests.insert([
                            style.name.as_deref().map_or(0, name_hash),
                            1 << profile.age,
                            1 << profile.gender,
                            profile.species,
                        ]);
                    }
                    if let Some(name) = &row.cycle {
                        cycles.insert(name_hash(name));
                    }
                }
            }
        }
    }
    let measure = |key, mirror| {
        let resource = vfs.get(&key).ok_or(Unsupported)?;
        let bytes = vfs.read(&resource).map_err(|_| Unsupported)?;
        clip_speed::motion_from_bytes(&bytes, mirror)
    };
    let mut clips = 0;
    let mut controllers = 0;
    for section in sections {
        let Section::Controller(controller) = section else {
            continue;
        };
        if controller.products & products == 0 {
            continue;
        }
        for clip in &controller.clips {
            let key = clip_key(&clip.name, clip.products).unwrap();
            assert!(vfs.get(&key).is_some(), "missing clip {key}");
            clips += 1;
        }
        if cycles.contains(&name_hash(&controller.name)) {
            let key = name_hash(&controller.name);
            let speed = Cycle::controller(controller)
                .speed(measure)
                .unwrap_or_else(|_| panic!("unresolved controller {key:08X}"));
            assert!(speed.is_finite() && speed >= 0.);
            controllers += 1;
        }
    }
    let table = Table::load(&vfs, products).unwrap();
    for spec in [[0, 32, 4096, HUMAN], [0, 4, 4096, HUMAN], [0; 4]] {
        let speed = table.speed(spec, measure).unwrap();
        assert!(speed.is_finite() && speed > 0.);
    }
    let mut with_progression = 0;
    let mut unresolved = 0;
    for &spec in &requests {
        let minimum = table
            .minimum_distance(spec, measure)
            .unwrap_or_else(|_| panic!("unresolved minimum for profile {spec:X?}"));
        assert!(minimum >= 0., "invalid minimum for profile {spec:X?}");
        let body = table
            .animated(spec, 3, 0., None, measure)
            .unwrap_or_else(|_| panic!("unresolved animated profile {spec:X?}"));
        assert!(body.start_length.is_finite());
        assert!(body.stop_length.is_finite());
        assert!(body.cycle_length.is_finite());
        assert!(body.step_length.is_finite());
        assert!(body.stop_threshold.is_finite(), "profile {spec:X?}");
        if body.cycle_length == f32::MAX {
            assert_eq!(table.speed(spec, measure), Err(Unsupported));
            unresolved += 1;
        } else {
            let speed = table
                .speed(spec, measure)
                .unwrap_or_else(|_| panic!("missing speed for profile {spec:X?}"));
            assert!(speed.is_finite() && speed >= 0.);
        }
        with_progression += usize::from(!body.progression.is_empty());
    }
    assert!(!requests.is_empty());
    assert!(clips >= controllers && controllers > 0);
    println!("checked {clips} clip keys and {controllers} cycle controllers");
    println!(
        "checked {} phase profiles, {with_progression} with progressions, {unresolved} unresolved cycles",
        requests.len()
    );
    Ok(())
}
