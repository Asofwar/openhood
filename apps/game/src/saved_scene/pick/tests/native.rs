//! Exercise the real scene-window handle, UI hit test and managed output ABI.
use super::*;
use oh_scriptcore::ui_frame::{
    UiCursorV1, UiWindowV1, VisitUiPointerFrameV1, UI_POINTER_FRAME_SYMBOL_V1,
};
use std::{env, ffi::c_void, fs, process::Command};

#[test]
#[ignore = "requires OPENHOOD_NATIVE_LIBRARY pointing to the generated Windows DLL"]
fn a_completed_view_updates_the_managed_pick() -> Result<()> {
    // The hierarchy and last pointer are process-wide. Keep the real options,
    // installation and other tests isolated from this private display mode.
    if env::var_os("OPENHOOD_TEST_PICK_CHILD").is_none() {
        let user = tempfile::tempdir()?;
        fs::write(
            user.path().join("Options.ini"),
            "[options]\nresolution = 1024 768 60\n",
        )?;
        let status = Command::new(env::current_exe()?)
            .args([
                "--ignored",
                "--exact",
                "saved_scene::pick::tests::native::a_completed_view_updates_the_managed_pick",
                "--nocapture",
            ])
            .env("OPENHOOD_USER_DIR", user.path())
            .env("OPENHOOD_TEST_PICK_CHILD", "1")
            .env_remove("OPENHOOD_GAME_DIR")
            .env_remove("OPENHOOD_BOOT_SAVE")
            .env_remove("OPENHOOD_NATIVE_TRACE")
            .status()?;
        ensure!(status.success(), "scene pick bridge exited with {status}");
        return Ok(());
    }

    type Read = unsafe extern "system" fn(
        u32,
        *mut i32,
        *mut i32,
        *mut u64,
        *mut u32,
        *mut [f32; 3],
        *mut [f32; 3],
        *mut i32,
    );
    extern "system" fn ignore_window(_: *mut c_void, _: *const UiWindowV1) {}
    let path = env::var_os("OPENHOOD_NATIVE_LIBRARY").context("set OPENHOOD_NATIVE_LIBRARY")?;
    // SAFETY: the isolated test runs with the trusted generated bridge.
    let dll = unsafe { libloading::Library::new(path) }?;
    let source = Source::load(&dll)?;
    // SAFETY: these signatures match ScriptCore's UIManager and GameUtils exports.
    let (visit, read) = unsafe {
        dll.get::<extern "system" fn()>(b"UIManager_InitUIHierarchyImpl")?();
        dll.get::<extern "system" fn()>(b"GameUtils_InitSceneWindowImpl")?();
        (
            dll.get::<VisitUiPointerFrameV1>(UI_POINTER_FRAME_SYMBOL_V1)?,
            dll.get::<Read>(b"UIManager_GetPickInfoImpl")?,
        )
    };
    let move_pointer = |x, y| -> Result<()> {
        let mut cursor = UiCursorV1::default();
        // SAFETY: the callback ignores its context and the cursor is writable.
        let status = unsafe { visit(x, y, Some(ignore_window), std::ptr::null_mut(), &mut cursor) };
        ensure!(status >= 0, "visit live windows");
        Ok(())
    };
    assert!(source.request()?.is_none());
    move_pointer(0.75, 0.25)?;
    let request = source
        .request()?
        .context("the scene must own this pointer")?;
    let scene = request.pointer.handle;
    let readback = || {
        let (mut x, mut y, mut guid, mut kind, mut cas) = (0, 0, 0, 0, 0);
        let mut world = [1.; 3];
        let mut display = [2.; 3];
        // SAFETY: all seven distinct outputs are writable for the entire call.
        unsafe {
            read(
                scene,
                &mut x,
                &mut y,
                &mut guid,
                &mut kind,
                &mut world,
                &mut display,
                &mut cas,
            )
        };
        ([x, y], guid, kind, world, display, cas)
    };
    assert_eq!(readback(), ([-1; 2], 0, 0, [0.; 3], [2.; 3], -1));
    let world = [17., -2., 8.5];
    let guid = 0xfedc_ba98_7654_3210;
    request.publish(Some(SceneHit {
        world_pos: world,
        guid,
        kind: SceneHitKind::Sim,
        cas_id: 6,
        distance: 8.,
        level: None,
    }))?;
    let hit = ([768, 192], guid, 9, world, world, 6);
    assert_eq!(readback(), hit);
    let stale = source.request()?.unwrap();
    move_pointer(0.5, 0.5)?;
    stale.publish(None)?;
    assert_eq!(readback(), hit);
    source.request()?.unwrap().publish(None)?;
    assert_eq!(readback(), ([512, 384], 0, 0, [0.; 3], [2.; 3], -1));
    move_pointer(-1., -1.)?;
    assert!(source.request()?.is_none());
    Ok(())
}
