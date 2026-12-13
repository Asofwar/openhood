use super::*;
use std::cell::Cell;

#[cfg(windows)]
mod native;

thread_local! {
    static POINTER: Cell<Option<LivePointerV1>> = const { Cell::new(None) };
    static PUBLISHED: Cell<Option<ScenePickV1>> = const { Cell::new(None) };
}

const POINTER_ON_SCENE: LivePointerV1 = LivePointerV1 {
    handle: 23,
    root_size: [1280., 720.],
    position: [1024., 90.],
    scene: 1,
};

unsafe extern "C" fn pointer(out: *mut LivePointerV1) -> i32 {
    let Some(value) = POINTER.get() else {
        return 0;
    };
    // SAFETY: request provides storage for one pointer.
    unsafe { out.write(value) };
    1
}

unsafe extern "C" fn record(sample: *const ScenePickV1) -> i32 {
    // SAFETY: publish supplies a valid sample until this callback returns.
    PUBLISHED.set(Some(unsafe { sample.read() }));
    1
}

#[test]
fn no_scene_ray_over_the_hud_or_outside_the_window() -> Result<()> {
    let source = Source {
        pointer,
        setter: record,
    };
    POINTER.set(None);
    assert!(source.request()?.is_none());
    POINTER.set(Some(LivePointerV1 {
        scene: 0,
        ..POINTER_ON_SCENE
    }));
    assert!(source.request()?.is_none());
    POINTER.set(Some(LivePointerV1 {
        root_size: [0., 480.],
        ..POINTER_ON_SCENE
    }));
    assert!(source.request().is_err());
    Ok(())
}

#[test]
fn each_surface_keeps_the_sampled_world_position_and_pointer() -> Result<()> {
    use SceneHitKind::*;
    let source = Source {
        pointer,
        setter: record,
    };
    POINTER.set(Some(POINTER_ON_SCENE));
    let id = 0x1fed_cba9_8765_4321;
    for (kind, value) in [
        (Terrain, 6),
        (Floor, 5),
        (Wall, 3),
        (Roof, 1),
        (Exterior, 1),
        (Object, 2),
        (Sim, 9),
        (Street, 7),
        (Sidewalk, 8),
        (Water, 11),
    ] {
        let request = source.request()?.unwrap();
        assert_eq!(request.uv, [0.8, 0.125]);
        let world = [5.25, 7.75, -95.];
        request.publish(Some(SceneHit {
            world_pos: world,
            guid: id,
            kind,
            cas_id: 6,
            distance: 8.,
            level: Some(-1),
        }))?;
        assert_eq!(
            PUBLISHED.take(),
            Some(ScenePickV1 {
                pointer: POINTER_ON_SCENE,
                object: if kind == Water { 2 } else { id },
                kind: value,
                world,
                cas_id: 6,
            })
        );
    }
    source.request()?.unwrap().publish(None)?;
    assert_eq!(PUBLISHED.take(), Some(ScenePickV1::miss(POINTER_ON_SCENE)));
    Ok(())
}

#[test]
fn a_closed_window_is_benign_but_publication_errors_propagate() -> Result<()> {
    unsafe extern "C" fn stale(_: *const ScenePickV1) -> i32 {
        0
    }
    unsafe extern "C" fn reject(_: *const ScenePickV1) -> i32 {
        -1
    }
    POINTER.set(Some(POINTER_ON_SCENE));
    Source {
        pointer,
        setter: stale,
    }
    .request()?
    .unwrap()
    .publish(None)?;
    assert!(Source {
        pointer,
        setter: reject
    }
    .request()?
    .unwrap()
    .publish(None)
    .is_err());
    Ok(())
}
