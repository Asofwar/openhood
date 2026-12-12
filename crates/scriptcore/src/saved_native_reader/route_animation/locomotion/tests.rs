use std::cell::Cell;

use super::*;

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
            angle: 0.,
            speed: 3.25,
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
            angle: 0.,
            speed: if mirror { 3.25 } else { 4.75 },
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
            angle: 0.,
            speed: if left { 4. } else { 1. },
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
            speed: 1.
        })),
        Err(Unsupported)
    );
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
    for section in &sections {
        if let Section::Style(style) = section {
            if style.products & products != 0 {
                for row in &style.variants {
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
    assert!(clips >= controllers && controllers > 0);
    println!("checked {clips} clip keys and {controllers} cycle controllers");
    Ok(())
}
