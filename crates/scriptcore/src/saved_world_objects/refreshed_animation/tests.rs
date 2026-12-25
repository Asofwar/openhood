use super::*;
use crate::{
    object_factory::tests::{objk, objk_naming},
    saved_native_reader::component_queries::SavedComponents,
    saved_world_objects::tests::recorded,
};

const OBJECT_KEY: Tgi = Tgi {
    type_id: types::OBJK,
    group: 0,
    instance: 3,
};
const ALTERNATE: Tgi = Tgi {
    instance: 4,
    ..OBJECT_KEY
};
const MODEL: Tgi = Tgi {
    type_id: types::VPXY,
    group: 0,
    instance: 5,
};
const RIG: Tgi = Tgi {
    type_id: types::RIG,
    group: 0,
    instance: 6,
};
/// The key ordinal of a null rig and no track table.
const NO_STATE: (u32, u16, &[u8]) = (ANIMATION_COMPONENT, 7, &[1, 0, 0]);

/// A VPXY that references one resource.
fn model(reference: Tgi) -> Vec<u8> {
    let mut data = b"VPXY".to_vec();
    for word in [4, 11, 20] {
        data.extend(u32::to_le_bytes(word));
    }
    data.extend([1, 1, 0, 0, 0, 0, 0]);
    data.extend(1_u32.to_le_bytes());
    data.extend(reference.type_id.to_le_bytes());
    data.extend(reference.group.to_le_bytes());
    data.extend(reference.instance.to_le_bytes());
    data
}

fn signatures(object: Option<u32>) -> InstalledSignatures {
    InstalledSignatures {
        object_keys: HashMap::from([(OBJECT_KEY.instance, object)]),
        visuals: HashMap::new(),
    }
}

/// The object as saved with the signature 8, which the installed 7 matches.
fn saved(components: &[(u32, u16, &[u8])]) -> SavedWorldObject {
    let mut object = recorded(components).unwrap();
    object.catalog = Some(OBJECT_KEY);
    object.preset = None;
    object.visual = None;
    object.signatures.object = Some(8);
    object
}

fn settle(
    object: SavedWorldObject,
    signatures: &InstalledSignatures,
    resources: &[(Tgi, Vec<u8>)],
) -> (SavedWorldObject, AnimationCensus) {
    let mut objects = [object];
    let census = resolve(&mut objects, signatures, |key| {
        let found = resources.iter().find(|(name, _)| *name == key);
        Ok(found.map(|(_, bytes)| Cow::Borrowed(bytes.as_slice())))
    });
    let [object] = objects;
    (object, census)
}

#[test]
fn a_listed_animation_without_a_rig_or_state_is_a_component() {
    let (object, census) = settle(saved(&[NO_STATE]), &signatures(Some(7)), &[]);
    assert_eq!(census.listed, 1);
    assert_eq!(object.animation_rig, None);
    let components = SavedComponents::from_saved(&object);
    assert!(components.has_animation_component());
    assert!(!components.has_pose());
    assert!(!components.lacks_animation());
}

#[test]
fn a_record_that_passes_its_check_lists_every_component() {
    // The catalog would add the component. It is not asked.
    let resources = [(OBJECT_KEY, objk(&[ANIMATION_COMPONENT], &[]))];
    let (object, census) = settle(saved(&[]), &signatures(Some(7)), &resources);
    assert_eq!(census.absent, 1);
    let components = SavedComponents::from_saved(&object);
    assert!(components.lacks_animation());
    assert_eq!(components.missing_animation(), "no_animation");
    assert!(components.copy_for_clone().lacks_animation());
}

#[test]
fn a_refreshed_object_also_takes_the_animation_of_its_catalog() {
    use AnimationComponent::{Absent, Present, Unknown};
    let naming = |key| objk_naming(&[], "modelKey", key);
    let lite = Tgi {
        type_id: 0x03b4_c61d,
        ..RIG
    };
    let cases = [
        (vec![(OBJECT_KEY, objk(&[], &[]))], Absent, None),
        (
            vec![(OBJECT_KEY, naming(MODEL)), (MODEL, model(lite))],
            Absent,
            None,
        ),
        (
            vec![(OBJECT_KEY, objk(&[ANIMATION_COMPONENT], &[]))],
            Present,
            None,
        ),
        (
            vec![(OBJECT_KEY, naming(MODEL)), (MODEL, model(RIG))],
            Present,
            Some(RIG),
        ),
        // The alternate entry only stands in for a primary one that is gone.
        (
            vec![(ALTERNATE, objk(&[ANIMATION_COMPONENT], &[]))],
            Present,
            None,
        ),
        (
            vec![
                (OBJECT_KEY, objk(&[], &[])),
                (ALTERNATE, objk(&[ANIMATION_COMPONENT], &[])),
            ],
            Absent,
            None,
        ),
        // Neither a missing nor an unreadable resource is an answer.
        (vec![], Unknown, None),
        (vec![(OBJECT_KEY, vec![1, 2, 3])], Unknown, None),
        (vec![(OBJECT_KEY, naming(MODEL))], Unknown, None),
    ];
    for (index, (resources, expected, rig)) in cases.into_iter().enumerate() {
        let mut object = saved(&[]);
        object.preset = Some(ALTERNATE);
        let (object, _) = settle(object, &signatures(Some(9)), &resources);
        assert_eq!(object.animation, expected, "case {index}");
        assert_eq!(object.animation_rig, rig, "case {index}");
        let components = SavedComponents::from_saved(&object);
        assert_eq!(components.has_animation_component(), expected == Present);
        assert_eq!(components.lacks_animation(), expected == Absent);
    }
}

#[test]
fn an_undecided_signature_check_leaves_the_component_unknown() {
    let resources = [(OBJECT_KEY, objk(&[], &[]))];
    let (object, census) = settle(saved(&[]), &signatures(None), &resources);
    assert_eq!(census.unknown, 1);
    let components = SavedComponents::from_saved(&object);
    assert!(!components.lacks_animation());
    assert_eq!(components.missing_animation(), "animation_unknown");
}
