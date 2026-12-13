//! A real registered layout and encoded image in a private synthetic installation.

use std::{env, fs, process::Command, sync::OnceLock};

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use oh_dbpf::{PackageWriter, Tgi};

use super::*;

const HOOK: &str = "test_action";
const LAYOUT: Tgi = Tgi {
    type_id: 0x025c_95b6,
    group: 0,
    instance: 789,
};
const PNG: Tgi = Tgi {
    type_id: 0x2f7d_0004,
    group: 2,
    instance: 0x1234_5678_9abc_def0,
};
const XML: &[u8] = br#"<graph class="Layout" type="Layout">
  <object cls="Window" clsid="0x4ec1b8d8" id="0x1">
    <prop name="WindowFlags" propid="0xeec1b000" type="uint32" value="0x13"/>
    <prop name="Area" propid="0xeec1b005" type="rectf" value="40,20,240,120"/>
    <prop name="FillDrawable" propid="0xeec1b007" type="object">
      <object cls="ImageDrawable" clsid="0xcf3c4eae">
        <prop name="Image" propid="0x4f3c4a26" type="image" key="2f7d0004:00000002:123456789abcdef0"/>
      </object>
    </prop>
  </object>
</graph>"#;

#[test]
#[ignore = "requires OPENHOOD_NATIVE_LIBRARY pointing to the generated Windows DLL"]
fn reads_a_live_layout_and_png_from_the_loaded_bridge() -> Result<()> {
    if env::var_os("OPENHOOD_TEST_UI_CHILD").is_some() {
        return exercise_native();
    }
    let scratch = tempfile::tempdir()?;
    let installation = scratch.path().join("installation");
    let data = installation.join("GameData");
    let user = scratch.path().join("user");
    fs::create_dir_all(&data)?;
    fs::create_dir(&user)?;
    fs::write(
        user.join("Options.ini"),
        "[options]\nresolution = 640 360 60\n",
    )?;
    let mut png = vec![];
    PngEncoder::new(&mut png).write_image(&[30, 70, 120, 200], 1, 1, ExtendedColorType::Rgba8)?;
    let mut package = PackageWriter::new();
    package.add(LAYOUT, XML, true)?;
    package.add(PNG, &png, false)?;
    let trigger = Tgi {
        type_id: 0xf0ff_5598,
        group: 0,
        instance: HOOK.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte)
        }),
    };
    package.add(trigger, b"<test/>", false)?;
    fs::write(data.join("fixture.package"), package.finish()?)?;

    // Both XML_RESOURCES and the UI registry live until process exit.
    let status = Command::new(env::current_exe()?)
        .args([
            "--ignored",
            "--exact",
            "saved_scene::hud::tests::native::reads_a_live_layout_and_png_from_the_loaded_bridge",
            "--nocapture",
        ])
        .env("OPENHOOD_TEST_UI_CHILD", "1")
        .env("OPENHOOD_BOOT_SCRATCH", scratch.path())
        .env("OPENHOOD_GAME_DIR", installation)
        .env("OPENHOOD_USER_DIR", user)
        .env_remove("OPENHOOD_BOOT_SAVE")
        .env_remove("OPENHOOD_NATIVE_TRACE")
        .status()?;
    ensure!(
        status.success(),
        "synthetic HUD bridge exited with {status}"
    );
    Ok(())
}

fn exercise_native() -> Result<()> {
    type Parser = extern "system" fn(*const u8, usize) -> *mut c_void;
    extern "system" fn unused(_: *const u8, _: usize) -> *mut c_void {
        ptr::null_mut()
    }
    let path = env::var_os("OPENHOOD_NATIVE_LIBRARY").context("set OPENHOOD_NATIVE_LIBRARY")?;
    // VFS indexing starts the DLL's global Rayon workers. Like the Mono host,
    // the isolated test must keep the module mapped until process shutdown.
    static RUNTIME: OnceLock<Arc<libloading::Library>> = OnceLock::new();
    // SAFETY: these signatures match the trusted, generated ScriptCore DLL.
    let dll = Arc::new(unsafe { libloading::Library::new(path) }?);
    ensure!(
        RUNTIME.set(Arc::clone(&dll)).is_ok(),
        "duplicate test runtime"
    );
    let source = Source::load(Arc::clone(&dll))?;
    let (window, set) = unsafe {
        let enable = dll.get::<extern "system" fn(Option<Parser>) -> i32>(b"oh_xml_enable")?;
        let init = dll.get::<extern "system" fn()>(b"UIManager_InitUIHierarchyImpl")?;
        let root = dll.get::<extern "system" fn() -> u32>(b"UIManager_GetMainWindowImpl")?;
        let hook = dll.get::<unsafe extern "system" fn(u32, *const u16, i32, i32, i32) -> u32>(
            b"UIManager_AddTriggerHookImpl",
        )?;
        let load = dll.get::<extern "system" fn(u64, u32, u32, u32) -> u32>(
            b"UIManager_LoadLayoutAndAddToWindowImpl",
        )?;
        let get =
            dll.get::<extern "system" fn(u32, i32) -> u32>(b"UIManager_GetWindowByExportIDImpl")?;
        let set =
            dll.get::<extern "system" fn(u32, u32, u32)>(b"UIManager_SetUInt32PropertyImpl")?;
        ensure!(enable(Some(unused)) == 1, "cannot mount UI fixture");
        init();
        let name: Vec<_> = HOOK.encode_utf16().chain([0]).collect();
        ensure!(
            hook(root(), name.as_ptr(), 0, 0, 0) != 0,
            "cannot install the root hook"
        );
        let layout = load(LAYOUT.instance, LAYOUT.group, LAYOUT.type_id, root());
        ensure!(layout != 0, "cannot load the UI fixture");
        (get(layout, 1), set)
    };
    ensure!(window != 0, "the fixture did not export its window");
    set(window, 0xeec1_b004, 0x80ff_ffff);
    let ctx = egui::Context::default();
    let mut layer = Layer::new(source);
    let output = paint(&ctx, &mut layer)?;
    verify_client_geometry(&dll, window)?;
    assert_eq!(layer.last.unwrap().images, 1);
    let key = Key {
        type_id: PNG.type_id,
        group: PNG.group,
        instance: PNG.instance,
    };
    let texture = layer.textures[&(key, Key::default())]
        .handle
        .as_ref()
        .unwrap()
        .id();
    let mesh = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Mesh(mesh) if mesh.texture_id == texture => Some(mesh),
            _ => None,
        })
        .context("no PNG mesh was sent to epaint")?;
    assert_eq!(mesh.vertices.len(), 4);
    // The live client supersedes the profile's 640x360 initial area.
    // The unanchored 200x100 image retains its original pixel extent.
    assert_eq!(mesh.vertices[0].pos, egui::pos2(40., 20.));
    assert_eq!(mesh.vertices[2].pos, egui::pos2(240., 120.));
    assert_eq!(mesh.vertices[0].color.a(), 128);
    set(window, 0xeec1_b000, 0x12);
    let _ = paint(&ctx, &mut layer)?;
    assert_eq!(layer.last.unwrap().images, 0);
    assert!(layer.textures.is_empty());
    Ok(())
}

fn verify_client_geometry(dll: &libloading::Library, window: u32) -> Result<()> {
    // SAFETY: the signatures are those of the generated DLL. Each borrowed
    // rectangle and point is backed by the exact number of writable floats.
    unsafe {
        let root = dll.get::<extern "system" fn() -> u32>(b"UIManager_GetMainWindowImpl")?();
        let child =
            dll.get::<extern "system" fn(u32, u32, i8) -> u32>(b"UIManager_GetChildByIDImpl")?;
        let release = dll.get::<extern "system" fn(u32)>(b"UIManager_DestroyWindowImpl")?;
        let area = dll
            .get::<unsafe extern "system" fn(u32, *mut c_void)>(b"UIManager_GetPhysicalAreaImpl")?;
        let transform = dll.get::<unsafe extern "system" fn(u32, *mut c_void, *mut c_void, i32)>(
            b"UIManager_WindowScreenTransformImpl",
        )?;
        let top = child(root, 0x0372_d500, 0);
        ensure!(top != 0, "missing top UI layer");
        let mut rect = [-1.0_f32; 4];
        area(top, rect.as_mut_ptr().cast());
        assert_eq!(rect, [0., 0., 320., 180.]);
        release(top);
        area(window, rect.as_mut_ptr().cast());
        assert_eq!(rect, [40., 20., 240., 120.]);
        area(u32::MAX, rect.as_mut_ptr().cast());
        assert_eq!(rect, [40., 20., 240., 120.]);
        let mut point = [7.0_f32, 9.];
        let mut output = [0.0_f32; 2];
        for (handle, expected) in [(root, [7., 9.]), (window, [47., 29.])] {
            transform(
                handle,
                point.as_mut_ptr().cast(),
                output.as_mut_ptr().cast(),
                1,
            );
            assert_eq!(output, expected);
        }
    }
    Ok(())
}
