use super::SavedSceneBinding;
use anyhow::{ensure, Context, Result};
use oh_scriptcore::SavedLotSelection;
use oh_scripthost::{read_legacy_install, ManagedValue, ScriptHost};
use std::{ffi::CString, fs, path::PathBuf, process::Command};

#[test]
#[ignore = "requires the installed game, P01 save, Mono SDK and the matching ScriptCore DLL"]
fn completed_gpu_frame_reaches_installed_scriptcore_callback() -> Result<()> {
    let _test = super::INSTALLED_SCENE_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .with_context(|| format!("set {key}"))
    };
    let mono = path("OPENHOOD_MONO_DIR")?;
    let game = path("OPENHOOD_GAME_DIR")?;
    let save = path("OPENHOOD_BOOT_SAVE")?;
    let dll = path("OPENHOOD_NATIVE_LIBRARY")?;
    let compat = path("OPENHOOD_MONO_COMPAT")?;
    let cecil = path("OPENHOOD_MONO_CECIL")?;
    let scratch = tempfile::tempdir()?;
    let fixture = scratch.path().join("FrameCallbackProbe.exe");
    let compiled = Command::new(mono.join("bin/mono.exe"))
        .arg(mono.join("lib/mono/4.5/mcs.exe"))
        .args(["-sdk:4.5", "-langversion:5", "-warnaserror", "-target:exe"])
        .arg(format!("-r:{}", compat.display()))
        .arg(format!("-out:{}", fixture.display()))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/SavedFrameCallback.cs"
        ))
        .status()?;
    ensure!(
        compiled.success(),
        "could not compile the managed callback fixture"
    );

    let lot = SavedLotSelection::open(&save)?.key.instance;
    let images = read_legacy_install(&game, Some(&scratch.path().join("scripts-index")))?;
    let interpreter =
        std::env::var_os("OPENHOOD_TEST_MONO_INTERP").as_deref() == Some("1".as_ref());
    if interpreter {
        // Use the Mono CLI's complete interpreter initialization in this process. The render
        // worker and the managed code must share the same mapped native bridge.
        let bridge = scratch.path().join("OpenHoodTaskBridge.dll");
        fs::copy(&dll, &bridge)?;
        fs::copy(&compat, scratch.path().join("oh-compat.dll"))?;
        fs::copy(&cecil, scratch.path().join("Mono.Cecil.dll"))?;
        let assemblies = scratch.path().join("installed");
        fs::create_dir(&assemblies)?;
        for (index, assembly) in images.into_iter().enumerate() {
            fs::write(assemblies.join(format!("{index}.dll")), assembly.image)?;
        }
        let binding = SavedSceneBinding::attach(&bridge, &game, SavedLotSelection::open(&save)?)?;
        let arguments = [
            mono.join("bin/mono.exe").display().to_string(),
            "--interp".to_owned(),
            fixture.display().to_string(),
            assemblies.display().to_string(),
            lot.to_string(),
        ];
        let mut strings = arguments
            .into_iter()
            .map(|arg| CString::new(arg).map(CString::into_bytes_with_nul))
            .collect::<Result<Vec<_>, _>>()?;
        let mut argv: Vec<_> = strings.iter_mut().map(|s| s.as_mut_ptr().cast()).collect();
        argv.push(std::ptr::null_mut());
        // SAFETY: Mono's public mono_main accepts argc/argv. Their storage survives the call.
        let runtime = unsafe { libloading::Library::new(mono.join("bin/mono-2.0-sgen.dll")) }?;
        let main = unsafe {
            runtime.get::<extern "C" fn(i32, *mut *mut std::ffi::c_char) -> i32>(b"mono_main")
        }?;
        ensure!(
            main(strings.len() as i32, argv.as_mut_ptr()) == 0,
            "Mono interpreter callback probe failed"
        );
        println!("Installed ScriptCore.CallbackObject received Boolean(true) for lot {lot:016X}, interp=true");
        drop(binding);
        scratch.close()?;
        return Ok(());
    }
    let _binding = SavedSceneBinding::attach(&dll, &game, SavedLotSelection::open(&save)?)?;
    let mut host = ScriptHost::new()?;
    for name in [
        "Sims3Common",
        "Sims3Common.dll",
        "UTFConnector",
        "UTFConnector.dll",
        "OpenHoodTaskBridge",
    ] {
        host.map_native_library(name, &dll)?;
    }
    host.load_legacy_assemblies_with_native_aliases(
        images,
        &fs::read(cecil)?,
        &fs::read(compat)?,
        fs::read(path("OPENHOOD_NATIVE_ALIASES")?)?,
    )?;
    host.load_assembly_from_memory(&fs::read(fixture)?)?;
    let answer = host.invoke_static(
        "FrameCallbackProbe",
        "Run",
        &[ManagedValue::I64(lot as i64)],
    )?;
    ensure!(
        answer == ManagedValue::Bool(true),
        "the original callback did not retain Boolean(true)"
    );
    println!("Installed ScriptCore.CallbackObject received Boolean(true) for lot {lot:016X}, interp={interpreter}");
    scratch.close()?;
    Ok(())
}
