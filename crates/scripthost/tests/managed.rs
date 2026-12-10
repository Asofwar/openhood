use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{bail, ensure, Context, Result};
use oh_scripthost::{ManagedValue, ScriptHost};

const SUPPORT_SOURCE: &str = r#"
namespace OpenHoodFixture {
    public static class Support {
        public static int Add(int left, int right) { return left + right; }
    }
}
"#;

const ENTRY_SOURCE: &str = r#"
namespace OpenHoodFixture {
    public class Entry {
        public static class Nested {
            public static int Status() { return 17; }
        }
        public static int Add(int left, int right) { return Support.Add(left, right); }
        public static long Widen(long input) { return input + 1L; }
        public static bool Negate(bool input) { return !input; }
        [System.Runtime.InteropServices.DllImport("OpenHoodFixtureNative", ExactSpelling = true)]
        private static extern int GetCurrentProcessId();
        public static int NativeProcessId() { return GetCurrentProcessId(); }
        public static byte[] Reverse(byte[] input) {
            var output = (byte[])input.Clone();
            System.Array.Reverse(output);
            return output;
        }
        public static void Noop() {}
        public static int Fail() { throw new System.InvalidOperationException("fixture"); }
        public int Instance() { return 0; }
    }
}
"#;

#[test]
fn compiles_loads_and_invokes_managed_assemblies_in_memory() -> Result<()> {
    let Some(root) = std::env::var_os("OPENHOOD_MONO_DIR").map(PathBuf::from) else {
        eprintln!("OPENHOOD_MONO_DIR is unset; skipping the Mono runtime fixture");
        return Ok(());
    };
    let Some(compile) = compiler(&root) else {
        eprintln!("No C# compiler found; set OPENHOOD_CSC to run the Mono runtime fixture");
        return Ok(());
    };

    let temp = tempfile::tempdir()?;
    let support = compile_library(
        &compile,
        temp.path(),
        "FixtureSupport",
        SUPPORT_SOURCE,
        None,
    )?;
    let entry = compile_library(
        &compile,
        temp.path(),
        "FixtureStartup",
        ENTRY_SOURCE,
        Some(&support),
    )?;
    let support_image = fs::read(&support)?;
    let mut entry_image = fs::read(&entry)?;
    // Distinct assembly identities may share a Module.Name. Keep the assembly
    // reference valid while creating that collision in the synthetic metadata.
    let original_module = b"FixtureStartup.dll\0";
    let module_offset = entry_image
        .windows(original_module.len())
        .position(|bytes| bytes == original_module)
        .context("fixture module name not found in CLI metadata")?;
    entry_image[module_offset..module_offset + original_module.len()]
        .copy_from_slice(b"FixtureSupport.dll\0");
    let manifest = oh_formats::clr::inventory(&entry_image)?;
    assert_eq!(manifest.name, "FixtureStartup");
    assert_eq!(manifest.module, "FixtureSupport.dll");
    // Opening either assembly from the compilation directory would mask a failure
    // to register the in-memory dependency with Mono.
    temp.close()?;

    let mut host = ScriptHost::new()?;
    let windows = std::env::var_os("WINDIR").context("locate the Windows system DLL")?;
    let kernel = PathBuf::from(windows).join("System32/kernel32.dll");
    host.map_native_library("OpenHoodFixtureNative", &kernel)?;
    assert!(host
        .map_native_library("OpenHoodFixtureNative", &kernel)
        .is_err());
    assert!(host
        .load_assembly_from_memory(b"not a managed image")
        .is_err());
    host.load_assembly_from_memory(&support_image)?;
    host.load_assembly_from_memory(&entry_image)?;
    let entry = "OpenHoodFixture.Entry";
    assert_eq!(
        host.invoke_static(entry, "NativeProcessId", &[])?,
        ManagedValue::I32(i32::try_from(std::process::id())?)
    );
    assert!(host.map_native_library("TooLate", &kernel).is_err());
    assert_eq!(
        host.invoke_static("OpenHoodFixture.Entry+Nested", "Status", &[])?,
        ManagedValue::I32(17)
    );
    assert!(matches!(
        host.invoke_static(
            entry,
            "Add",
            &[ManagedValue::I32(19), ManagedValue::I32(23)]
        )?,
        ManagedValue::I32(42)
    ));
    assert!(matches!(
        host.invoke_static(entry, "Widen", &[ManagedValue::I64(i64::from(i32::MAX))])?,
        ManagedValue::I64(2_147_483_648)
    ));
    assert!(matches!(
        host.invoke_static(entry, "Negate", &[ManagedValue::Bool(true)])?,
        ManagedValue::Bool(false)
    ));
    assert!(matches!(
        host.invoke_static(entry, "Reverse", &[ManagedValue::Bytes(vec![1, 23, 255])])?,
        ManagedValue::Bytes(value) if value == [255, 23, 1]
    ));
    assert!(matches!(
        host.invoke_static(entry, "Noop", &[])?,
        ManagedValue::Void
    ));
    assert!(host
        .invoke_static(entry, "Add", &[ManagedValue::I32(1)])
        .is_err());
    assert!(host
        .invoke_static(entry, "Negate", &[ManagedValue::I32(1)])
        .is_err());
    assert!(host.invoke_static(entry, "Instance", &[]).is_err());
    assert!(host.invoke_static(entry, "Missing", &[]).is_err());
    assert!(host.invoke_static(entry, "Fail", &[]).is_err());
    assert!(matches!(
        host.invoke_static(entry, "Noop", &[])?,
        ManagedValue::Void
    ));
    Ok(())
}

fn compiler(root: &Path) -> Option<(OsString, Option<PathBuf>)> {
    if let Some(path) = std::env::var_os("OPENHOOD_CSC") {
        return Some((path, None));
    }
    if cfg!(windows) {
        let mono = root.join("bin/mono.exe");
        let mcs = root.join("lib/mono/4.5/mcs.exe");
        if mono.is_file() && mcs.is_file() {
            return Some((mono.into_os_string(), Some(mcs)));
        }
        let csc = PathBuf::from(std::env::var_os("WINDIR")?)
            .join("Microsoft.NET/Framework64/v4.0.30319/csc.exe");
        csc.is_file().then(|| (csc.into_os_string(), None))
    } else {
        let mcs = root.join("bin/mcs");
        mcs.is_file().then(|| (mcs.into_os_string(), None))
    }
}

fn compile_library(
    compiler: &(OsString, Option<PathBuf>),
    directory: &Path,
    name: &str,
    source: &str,
    dependency: Option<&Path>,
) -> Result<PathBuf> {
    let file = format!("{name}.cs");
    let dll = format!("{name}.dll");
    fs::write(directory.join(&file), source)?;
    let mut command = Command::new(&compiler.0);
    if let Some(driver) = &compiler.1 {
        command.arg(driver);
    }
    if let Some(dependency) = dependency {
        let mut argument = OsString::from("-r:");
        argument.push(dependency);
        command.arg(argument);
    }
    let output = command
        .current_dir(directory)
        .args(["-target:library", &format!("-out:{dll}"), &file])
        .output()
        .with_context(|| format!("could not run compiler {:?}", compiler.0))?;
    if !output.status.success() {
        bail!(
            "C# fixture compilation failed with {}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let path = directory.join(dll);
    ensure!(path.is_file(), "compiler did not create {}", path.display());
    Ok(path)
}
