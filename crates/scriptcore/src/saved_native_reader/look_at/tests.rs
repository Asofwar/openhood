use super::*;

fn task(priority: i32, joints: u32) -> Task {
    Task::new(
        1,
        priority,
        joints,
        Rates {
            towards: 2.,
            away: 1.,
            threshold: 0.25,
            torso: 0.2,
            curve: 0.4,
        },
    )
}

#[test]
fn equal_priority_prefers_last_activated_and_selected_masks_do_not_split() {
    let mut queue = Queue::default();
    for (id, p, mask) in [(1, 4, 1), (2, 5, 1), (3, 5, 3), (4, 1, 7), (5, 7, 0)] {
        queue.insert(id, task(p, mask));
        assert!(queue.enable(id));
    }
    assert_eq!(queue.select(1), [3, 4]);
    assert!(queue.enable(2));
    assert_eq!(queue.select(1), [3, 4]);
    assert!(!queue.enable(999));
    queue.tasks.get_mut(&3).unwrap().phase = Phase::Returning {
        start: None,
        duration: 1.,
    };
    assert_eq!(queue.select(1), [3, 2, 4]);
}

#[test]
fn enabling_locks_the_target_but_leaves_the_live_shape_parameters_writable() {
    let mut queue = Queue::default();
    let id = 7;
    queue.insert(id, task(4, 4));
    queue.write(id, true, |t| t.target.slot = 11);
    assert!(queue.enable(id));
    queue.write(id, true, |t| t.target.slot = 22);
    queue.write(id, false, |t| t.rates.threshold = 4.);
    assert_eq!(queue.tasks[&id].target.slot, 11);
    assert_eq!(queue.tasks[&id].rates.threshold, 4.);
    queue.destroy(id);
    assert!(queue.public(id).is_none());
    assert!(queue.tasks.contains_key(&id));
    assert!(!queue.enable(id));
}

#[test]
fn time_enters_hold_strictly_after_the_arc_and_returns_over_two_frame_edges() {
    let mut t = task(5, 7);
    t.phase = Phase::Queued;
    assert_eq!(t.advance(1., Some(1.)), Some(Event::Towards));
    assert_eq!(t.advance(1.5, None), None);
    assert_eq!(t.progress, 1.);
    assert_eq!(t.advance(1.625, None), Some(Event::Hold));
    assert_eq!(t.progress, 0.125);
    assert_eq!(t.stop(false, Some(1.)), None);
    assert_eq!(t.advance(2., None), Some(Event::Away));
    assert_eq!(t.advance(3.25, None), None);
    assert_eq!(t.progress, 1.);
    assert_eq!(t.advance(3.5, None), Some(Event::Finished));
    assert_eq!(t.stop(true, None), None);
}

#[test]
fn flush_filters_by_priority_and_owner_and_removes_finished_entries_on_the_next_pass() {
    let mut q = Queue::default();
    for (id, p, owner) in [(5, 2, 1), (6, 2, 2), (7, 3, 1)] {
        let mut request = task(p, 1);
        request.owner = owner;
        q.insert(id, request);
        assert!(q.enable(id));
    }
    assert_eq!(q.flush(1, 2, |_| unreachable!()), 1);
    assert_eq!(q.flush(1, 2, |_| unreachable!()), 0);
    assert_eq!(q.flush(1, -1, |_| unreachable!()), 1);
    assert!(q.select(1).is_empty());
    assert_eq!(q.select(2), [6]);
    q.destroy(5);
    assert!(!q.tasks.contains_key(&5));
    assert!(q.public(7).is_some());
}

#[test]
fn the_first_ten_uncovered_filters_are_selected_and_an_inactive_owner_cannot_restart() {
    let mut q = Queue::default();
    for bit in 0..16 {
        q.insert(bit + 1, task(bit as i32, 1 << bit));
        assert!(q.enable(bit + 1));
    }
    assert_eq!(q.select(1), [16, 15, 14, 13, 12, 11, 10, 9, 8, 7]);
    q.forget(1);
    assert!(q.tasks.is_empty());
    assert!(!q.enable(16));
}

#[test]
fn an_uncovered_task_starts_and_preemption_does_not_reset_its_clock() {
    let mut q = Queue::default();
    for id in [1, 2] {
        let mut t = task(id as i32, 1);
        t.handler = true;
        q.insert(id, t);
        assert!(q.enable(id));
        q.tick(1, 0.25, |_| Some(1.));
    }
    assert_eq!(q.events, [(1, Event::Towards), (2, Event::Towards)]);
    assert_eq!(q.tasks[&1].progress, 0.5);
    q.tick(1, 0.5, |_| unreachable!());
    assert_eq!(q.events.last(), Some(&(1, Event::Hold)));
    assert_eq!(q.flush(1, -1, |_| Some(1.)), 2);
    assert_eq!(q.flush(1, 2, |_| unreachable!()), 1);
    assert!(q.destroy(2));
    q.tick(1, 0.25, |_| unreachable!());
    assert_eq!(q.events.last(), Some(&(1, Event::Away)));
    q.tick(1, 1., |_| unreachable!());
    q.tick(1, 0.25, |_| unreachable!());
    assert_eq!(q.events.last(), Some(&(1, Event::Finished)));
    q.tick(1, 0.25, |_| unreachable!());
    assert!(!q.tasks.contains_key(&2));
    assert!(q.owners().is_empty());
}

#[test]
fn clock_rebase_keeps_the_turn_and_coincident_points_end_silently() {
    let mut q = Queue::default();
    let mut t = task(4, 1);
    t.handler = true;
    q.insert(10, t);
    assert!(q.enable(10));
    q.tick(1, 3599.75, |_| Some(2.));
    q.tick(1, 0.5, |_| unreachable!());
    assert_eq!(q.tasks[&10].progress, 0.5);
    assert_eq!(arc([0.; 3], [0., 0., 1.], [0.; 3]), None);
    assert_eq!(
        arc([0.; 3], [0., 0., 1.], [5., 0., 0.]),
        Some(std::f32::consts::FRAC_PI_2)
    );
    // Without a finite distance the clamped cosine is -1: the longest arc.
    for point in [
        [f32::INFINITY, -100., f32::INFINITY],
        [1., f32::NEG_INFINITY, 1.],
        [f32::NAN; 3],
    ] {
        assert_eq!(
            arc([0.; 3], [0., 0., 1.], point),
            Some(std::f32::consts::PI)
        );
    }
    q.stop(10, false, |_| None);
    assert_eq!(q.tasks[&10].phase, Phase::Finished);
    assert_eq!(q.events, [(10, Event::Towards)]);
}

#[test]
fn mounted_task_releases_the_reader_before_delivering_an_event() -> anyhow::Result<()> {
    use super::super::{
        component_queries::SavedComponents, NativeObjects, SavedNativeReader, TEST_WORLD,
    };
    use oh_dbpf::Tgi;
    use oh_world::native_objects::{NativeGroupFrame, NativeObjectState, NativeTransform};
    use std::sync::atomic::{AtomicU32, Ordering};
    static SENT: AtomicU32 = AtomicU32::new(0);
    extern "system" fn bind(_: u32, _: *mut c_void) -> i32 {
        1
    }
    extern "system" fn notify(id: u32, kind: i32) -> i32 {
        if kind == 3 {
            destroy(id);
        }
        SENT.fetch_or(1 << kind, Ordering::SeqCst);
        1
    }
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    const OWNER: u64 = 0x1234_0000_0001;
    const OTHER: u64 = 0x1235_0000_0001;
    let world = NativeObjects::from_saved([OWNER, OTHER].map(|guid| NativeObjectState {
        guid,
        group: 1,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: Default::default(),
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: Some(NativeTransform {
            position: [if guid == OWNER { 1. } else { 8. }, 0., 1.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
    }))?;
    let _mount = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    assert_eq!(create(0, 1, 7), 0);
    assert_eq!(create(OWNER, 1, 7), 0);
    let id = 0x4600_0002;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let key = Tgi {
            type_id: 1,
            group: 2,
            instance: 3,
        };
        reader
            .components
            .insert(OWNER, SavedComponents::created_sim(key, true));
        reader
            .look_at
            .insert(id, Task::new(OWNER, 1, 7, task(1, 7).rates));
    }
    assert_eq!(create(OWNER, 1, 7), u32::MAX);
    assert_eq!(enable(id), 0);
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .animation_rigs
        .insert(
            OWNER,
            (
                Tgi {
                    type_id: 4,
                    group: 5,
                    instance: 6,
                },
                true,
            ),
        );
    assert_eq!(create(OWNER, -1, 7), u32::MAX);
    assert_eq!(oh_animation_enable_look_at(Some(bind), Some(notify)), 1);
    set_handler(id, std::ptr::NonNull::<u8>::dangling().as_ptr().cast());
    set_target(id, OTHER);
    set_target(id, 0xFFFF_0000_0001);
    assert_eq!(target(id), OTHER);
    assert_eq!(enable(id), 1);
    set_target(id, 0);
    assert_eq!(target(id), OTHER);
    assert!(advance(0., 0.5));
    assert_eq!(SENT.load(Ordering::SeqCst), 0);
    assert!(advance(0.25, 0.25));
    assert_eq!(SENT.load(Ordering::SeqCst), 1);
    stop(id, true);
    assert_eq!(SENT.load(Ordering::SeqCst), 9);
    assert_eq!(target(id), 0);
    assert_eq!(enable(id), 0);
    assert_eq!(flush(OWNER, -1), 0);
    Ok(())
}

#[test]
fn an_owner_below_a_joint_looks_from_its_static_pose() -> anyhow::Result<()> {
    use super::super::{NativeObjects, SavedNativeReader, TEST_WORLD};
    use oh_world::native_objects::{
        NativeObjectState, NativeParent, NativeTransform, SlotAttachment,
    };
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let object = |guid| NativeObjectState {
        guid,
        group: 1,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(Default::default()),
        spatial: Default::default(),
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: Some(NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
    };
    let mut holder = object(1);
    holder.spatial.slots = true;
    let mut world = NativeObjects::from_saved([holder, object(2)])?;
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: 1,
            slot_hash: 7,
            flags: [0, 0],
        }),
    };
    // The animation turns the joint away from the point ahead.
    let shown = [[-1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., -1., 0.]];
    let record = [[1., 0., 0., 3.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    assert_eq!(
        world.attach_with_record(2, local, shown, record, false, false),
        Some(SlotAttachment::Attached)
    );
    let _mount = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    let mut task = Task::new(2, 1, 7, task(1, 7).rates);
    task.target.offset = [3., 0., 9.];
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    assert_eq!(angle(reader, &task)?, Some(0.));
    Ok(())
}
