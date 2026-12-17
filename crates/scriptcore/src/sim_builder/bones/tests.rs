use super::*;

#[test]
fn rig_flags_select_lowest_bit_and_default_species() {
    assert_eq!(identity(0x3030), 0x1110);
    assert_eq!(identity(0x2240), 0x2240);
    assert_eq!(identity(0), 0x101);
    assert_eq!(
        slot_weights([0.75, 0.25, 0.], 0.5),
        [-0.25, 0.75, 0.25, 0., 0.25]
    );
}

#[test]
fn strongest_part_wins_then_facial_offsets_sum_without_normalizing() {
    let mut bone = Bone {
        hash: 17,
        name: vec![65],
        rest: [0., 1., 0.],
        offset: Offset::default(),
    };
    bone.apply_slot([(0.5, [0., 3., 0.]), (0.5, [0., 1., 0.])].into_iter());
    bone.apply_slot([(1., [1., 1., 0.])].into_iter());
    assert_eq!(bone.offset.position, [0., 1., 0.]);
    bone.apply_slot([(1., [2., 1., 0.])].into_iter());
    let mut pose = Pose {
        rig: Tgi {
            type_id: types::RIG,
            group: 0,
            instance: 1,
        },
        bones: vec![bone],
    };
    let input = |hash, weight| WeightedBoneDelta {
        weight,
        delta: BoneDelta {
            hash,
            translation: [0., 2., 0.],
            rotation: [1., 0., 0., -1.],
            scale: [0., 0., -2.],
        },
    };
    pose.apply_face(vec![input(17, 0.5), input(345, -1.), input(17, -0.25)]);
    let items = pose.adjustments();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].delta.translation, [2., 0.5, 0.]);
    assert_eq!(items[0].delta.rotation, [0.25, 0., 0., -0.25]);
    assert_eq!(items[0].delta.scale, [0., 0., -0.5]);
    assert_eq!(count(0), 0);
}
