use super::*;
use proptest::prelude::*;

#[test]
fn reads_only_direct_motion_records_in_document_order() {
    let input = br#"
    <LocomotionConfig>
      <MoveController name="slide" rig="body" classifiers="td" productflags="8">
        <Clip name="x&amp;y" turn_side="left" mirror="false" is_pivot="yes"/>
        <Clip name="plain" productflags="2" allow_blend_up="false"></Clip>
      </MoveController>
      <Style name="preview" productflags="4">
        <Variant age="child" gender="female" species="cat" cycle="slide"/>
        <Variant direction="up" productflags="16"/>
      </Style>
      <Other><Progression><Style name="ignore"/></Progression></Other>
      <Defaults><Variant/></Defaults>
    </LocomotionConfig>"#;
    let sections = parse(input).unwrap();
    let [Section::Controller(controller), Section::Style(style), Section::Style(defaults)] =
        sections.as_slice()
    else {
        panic!("unexpected motion sections")
    };
    assert_eq!(controller.name, "slide");
    assert_eq!(controller.rig, "body");
    assert_eq!(controller.classifiers, "td");
    assert_eq!(controller.products, 8);
    let [first, last] = controller.clips.as_slice() else {
        panic!("expected two clips")
    };
    assert_eq!(first.name, "x&y");
    assert_eq!(first.products, 8);
    assert_eq!(first.turn_side, Some(Side::Left));
    assert!(first.mirror && first.pivot && first.allow_blend_up);
    assert_eq!(last.products, 2);
    assert!(!last.mirror && !last.pivot && !last.allow_blend_up);
    assert_eq!(style.name.as_deref(), Some("preview"));
    assert_eq!(style.variants.len(), 2);
    let row = &style.variants[0];
    assert_eq!(row.products, 4);
    assert_eq!(row.age.as_deref(), Some("child"));
    assert_eq!(row.gender.as_deref(), Some("female"));
    assert_eq!(row.species.as_deref(), Some("cat"));
    assert_eq!(row.cycle.as_deref(), Some("slide"));
    assert_eq!(style.variants[1].direction.as_deref(), Some("up"));
    assert_eq!(style.variants[1].products, 16);
    assert_eq!(defaults.name, None);
    assert_eq!(defaults.products, 1);
    assert_eq!(defaults.variants[0].cycle, None);
}

#[test]
fn stores_animation_phases_and_keeps_progression_references_separate() {
    let sections = parse(
        br#"<LocomotionConfig>
      <MoveController name="one" rig="body" classifiers="md">
        <Clip name="side" move_side="left" turn_side="right"/>
      </MoveController>
      <WalkstyleProgressions>
        <Progression productflags="8">
          <Style name="first" skipFor="cd, cc"/>
          <Style name="second"></Style>
        </Progression>
        <Other><Style name="hidden"/></Other>
        <Progression/>
      </WalkstyleProgressions>
      <Style name="first">
        <Variant start="begin" cycle="repeat" stop="end" emergency_stop="brake"
           speedinto="fast" slowoutof="slow" step="one" turn="pivot" disablePoseModification="false"/>
      </Style>
    </LocomotionConfig>"#,
    )
    .unwrap();
    let [Section::Controller(controller), Section::Progression(chain), Section::Progression(empty), Section::Style(style)] =
        sections.as_slice()
    else {
        panic!("unexpected sections")
    };
    assert_eq!(controller.clips[0].move_side, Some(Side::Left));
    assert_eq!(controller.clips[0].turn_side, Some(Side::Right));
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].name, "first");
    assert_eq!(chain[0].skip_for.as_deref(), Some("cd, cc"));
    assert_eq!(chain[1].name, "second");
    assert_eq!(chain[1].skip_for, None);
    assert!(empty.is_empty());
    let variant = &style.variants[0];
    assert_eq!(variant.start.as_deref(), Some("begin"));
    assert_eq!(variant.stop.as_deref(), Some("end"));
    assert_eq!(variant.emergency_stop.as_deref(), Some("brake"));
    assert_eq!(variant.speed_into.as_deref(), Some("fast"));
    assert_eq!(variant.slow_out_of.as_deref(), Some("slow"));
    assert_eq!(variant.step.as_deref(), Some("one"));
    assert_eq!(variant.turn.as_deref(), Some("pivot"));
    assert!(variant.disable_pose_modification);
}

#[test]
fn skips_unusable_rigs_and_overlong_clip_names() {
    let text = format!(
        r#"<LocomotionConfig><MoveController name="x"/>
        <MoveController name="y" rig="rig" classifiers="d">
        <Clip name="{}"/><Clip name="{}"/>
        </MoveController></LocomotionConfig>"#,
        "c".repeat(64),
        "c".repeat(63),
    );
    let rows = parse(text.as_bytes()).unwrap();
    let [Section::Controller(controller)] = rows.as_slice() else {
        panic!("missing controller")
    };
    assert_eq!(controller.clips.len(), 1);
    assert_eq!(controller.clips[0].name.len(), 63);
}

#[test]
fn rejects_malformed_or_ambiguous_documents() {
    for invalid in [
        "",
        "<LocomotionConfig>",
        "<Other/>",
        "<LocomotionConfig/><LocomotionConfig/>",
        "<!DOCTYPE LocomotionConfig><LocomotionConfig/>",
        "<LocomotionConfig><Style name='s' productflags='oops'/></LocomotionConfig>",
        "<LocomotionConfig><Style name='s' name='t'/></LocomotionConfig>",
        "<LocomotionConfig><Style name='s'><Variant/></Defaults></LocomotionConfig>",
    ] {
        assert!(parse(invalid.as_bytes()).is_err());
    }
    assert!(parse(b"\xef\xbb\xbf<LocomotionConfig/>")
        .unwrap()
        .is_empty());
}

proptest! {
    #[test]
    fn malformed_xml_never_panics(input in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = parse(&input);
        let _ = parse(&[b"<LocomotionConfig>".as_slice(), &input, b"</LocomotionConfig>"].concat());
    }
}
