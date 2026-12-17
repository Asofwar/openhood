use super::*;
use crate::sim_builder::{create, free};

#[test]
fn lookups_preserve_slot_zero_and_do_not_allocate() {
    let mut state = State {
        mode: PATTERNS,
        ..State::default()
    };
    assert_eq!(state.resolve(0), Some((0, 4)));
    assert_eq!(state.resolve(256), None);
    assert_eq!(state.code(9, 0), 1);
    assert_eq!(state.bodies, [0; 51]);
    state.prepare([8, 9].into_iter(), true);
    assert_eq!(state.code(9, 2), 8);
    assert_eq!(state.resolve(0x108), Some((9, 2)));
    assert_eq!(state.resolve(1), Some((8, 0)));
    assert_eq!(state.code(0, 0), 0);
    assert_eq!(state.code(61, 4), 0);
    state.reserve(8);
    assert_eq!(state.code(8, 2), 13);
    assert_eq!(state.resolve(1), Some((8, 0)));
    assert_eq!(state.resolve(13), Some((8, 2)));
}

#[test]
fn atlas_transition_rules_are_asymmetric_and_indices_are_live() {
    let h = create();
    let set = |next| {
        mode(h, next);
        with(h, |b| {
            (
                std::mem::take(&mut b.dirty),
                std::mem::take(&mut b.dirty_atlases),
            )
        })
    };
    assert_eq!(set(2), (0x200, [0, 4]));
    assert_eq!(set(4), (0x200, [0, 0x1d]));
    assert_eq!(set(4), (0, [0; 2]));
    assert_eq!(set(0), (0x200, [0, 0x19]));
    assert_eq!(set(7), (0x200, [0, 0]));
    assert_eq!(set(1), (0x200, [0, 8]));
    let initial = with(h, |b| Some(b.picking.prepare(std::iter::empty(), true))).unwrap();
    index(h, false, 255);
    index(h, true, 510);
    let state = *initial.read().unwrap();
    assert_eq!([state.highlight, state.selection], [1., 2.]);
    assert!(!super::super::is_dirty(h));
    assert_eq!(encode(h, 2, 1), 0);
    free(h);
}
