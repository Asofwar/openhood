use crate::route_search::{
    geometry::tests::Fixture, world::SavedSearchWorld, world_lot::tests::lot_package,
};
use oh_world::native_objects::NativeObjects;

const SQUARE: [[f32; 2]; 4] = [[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]];
const HERE: [f32; 3] = [0.5, 5., 0.5];

fn check(lot: Fixture, test: impl FnOnce(&mut SavedSearchWorld<'_>)) {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.portals = vec![(0x77, lot.lot())].into();
    test(&mut world);
}

#[test]
fn sim_occupation_checks_contours_on_the_supporting_floor() {
    let mut lot = Fixture::on_floor(0);
    let sim = lot.outlined_shape(20, &SQUARE);
    lot.leaf(0, &[(sim, u64::MAX)]);
    check(lot, |world| {
        assert_eq!(world.sim_obstruction(HERE, 0, 0), Ok(101));
        assert_eq!(world.sim_obstruction([1., 5., 0.5], 0, 0), Ok(101));
        assert_eq!(world.sim_obstruction([1.001, 5., 0.5], 0, 0), Ok(0));
        assert_eq!(world.sim_obstruction([0.5, 7., 0.5], 0, 0), Ok(101));
        assert_eq!(world.sim_obstruction([0.5, 8., 0.5], 0, 0), Ok(0));
        assert_eq!(world.sim_obstruction([20., 5., 0.5], 0, 0), Ok(0));
    });
}

#[test]
fn the_first_matching_non_ignored_sim_wins_in_register_order() {
    let mut lot = Fixture::on_floor(0);
    let object = lot.outlined_shape(9, &SQUARE);
    let self_shape = lot.outlined_shape(20, &SQUARE);
    let ignored = lot.outlined_shape(20, &SQUARE);
    let next = lot.outlined_shape(20, &SQUARE);
    let last = lot.outlined_shape(20, &SQUARE);
    lot.leaf(
        0,
        &[last, next, ignored, self_shape, object].map(|id| (id, u64::MAX)),
    );
    check(lot, |world| {
        world.filter.ignored = vec![103];
        world.filter.end_turn_ignored = vec![104];
        assert_eq!(world.sim_obstruction(HERE, 102, 0), Ok(104));
        assert_eq!(world.sim_obstruction(HERE, 0, 0), Ok(102));
    });
}

#[test]
fn an_overlapping_proxy_alone_is_not_a_sim_contour() {
    let mut lot = Fixture::on_floor(0);
    lot.outlined_shape(20, &SQUARE);
    let link = lot.proxy(1, u64::MAX, true);
    lot.leaf(0, &[(link, u64::MAX)]);
    check(lot, |world| {
        assert_eq!(world.sim_obstruction(HERE, 0, 0), Ok(0))
    });
}

#[test]
fn a_destination_checks_the_point_and_all_its_exclusions_in_register_order() {
    let mut lot = Fixture::on_floor(0);
    let sim = lot.outlined_shape(20, &SQUARE);
    let first = lot.outlined_shape(9, &SQUARE);
    let second = lot.outlined_shape(9, &SQUARE);
    let ignored = lot.outlined_shape(9, &SQUARE);
    let turn = lot.outlined_shape(9, &SQUARE);
    let next = lot.outlined_shape(9, &SQUARE);
    lot.leaf(
        0,
        &[next, turn, ignored, second, first, sim].map(|id| (id, u64::MAX)),
    );
    check(lot, |world| {
        assert_eq!(world.destination_object(HERE, &[], 0x100), Ok(102));
        assert_eq!(world.destination_object(HERE, &[102, 103], 0x100), Ok(104));
        world.filter.ignored = vec![104];
        world.filter.end_turn_ignored = vec![105];
        let query = |at| world.destination_object(at, &[102, 103], 0x100);
        assert_eq!(query(HERE), Ok(106));
        assert_eq!(query([0.8, 5., 0.5]), Ok(0));
        assert_eq!(query([0.5, 7., 0.5]), Ok(0));
        assert_eq!(query([20., 5., 0.5]), Ok(0));
    });
}

#[cfg(native_stubs)]
#[test]
fn idle_agents_use_reverse_registration_order_and_only_the_main_ignore_list() {
    use crate::route_search::world::tests::object;
    let objects = [(9, 4), (7, 1), (3, 1), (5, 3)].map(|(guid, kind)| {
        let mut obj = object(guid, HERE, Some(0));
        obj.spatial.steering = true;
        obj.spatial.steering_kind = kind;
        obj
    });
    let objects = NativeObjects::from_saved(objects).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.filter.end_turn_ignored = vec![3];
    assert_eq!(world.idle_agent(HERE, &[], None, |_| false), Ok(3));
    assert_eq!(world.idle_agent(HERE, &[3], None, |_| false), Ok(7));
    world.filter.ignored = vec![7];
    assert_eq!(world.idle_agent(HERE, &[], None, |guid| guid == 3), Ok(9));
    assert_eq!(
        world.idle_agent(HERE, &[], Some((8, HERE)), |_| false),
        Ok(0)
    );
}

#[cfg(native_stubs)]
#[test]
fn the_idle_agent_boundary_uses_the_scaled_quaternion_products() {
    use crate::route_search::world::tests::object;
    let mut agent = object(3, [0.; 3], Some(0));
    agent.spatial.steering = true;
    agent.spatial.steering_kind = 1;
    agent.transform.as_mut().unwrap().rotation = [0., 1., 0., 0.];
    let objects = NativeObjects::from_saved([agent]).unwrap();
    let package = lot_package(0., [0, 0]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    let hit = |z| world.idle_agent([0., 0., z], &[], None, |_| false);
    assert_eq!(hit(0.299_999_98), Ok(3));
    assert_eq!(hit(0.3), Ok(0));
}

#[cfg(native_stubs)]
#[test]
fn only_a_moving_source_checks_the_parent_of_an_idle_agent() {
    use crate::route_search::world::tests::object;
    use oh_world::native_objects::NativeParent;
    let holder = object(1, HERE, Some(0));
    let mut child = object(2, [0.; 3], None);
    child.spatial.steering = true;
    child.spatial.steering_kind = 1;
    child.transform.as_mut().unwrap().parent = Some(NativeParent {
        guid: 1,
        slot_hash: 5,
        flags: [1, 0],
    });
    let identity = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    let objects =
        NativeObjects::from_saved_with_slots([holder, child], [((1, 5), identity)]).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    let source = |id| Some((id, [2., 5., 2.]));
    assert_eq!(world.idle_agent(HERE, &[], source(1), |_| false), Ok(0));
    assert_eq!(world.idle_agent(HERE, &[], source(3), |_| false), Ok(2));
    world.filter.end_turn_ignored = vec![1];
    assert_eq!(world.idle_agent(HERE, &[], source(3), |_| false), Ok(0));
    assert_eq!(world.idle_agent(HERE, &[], None, |_| false), Ok(2));
}
