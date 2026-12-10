use std::{env, fs, path::PathBuf};

fn main() -> std::io::Result<()> {
    println!("cargo:rustc-check-cfg=cfg(native_stubs)");
    println!("cargo:rerun-if-env-changed=OPENHOOD_NATIVE_STUBS");
    let Some(source) = env::var_os("OPENHOOD_NATIVE_STUBS").map(PathBuf::from) else {
        return Ok(());
    };
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64")
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "generated stubs target the Windows x64 ABI",
        ));
    }
    println!("cargo:rerun-if-changed={}", source.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    fs::copy(source, out.join("native_stubs.rs"))?;
    println!("cargo:rustc-cfg=native_stubs");
    Ok(())
}
