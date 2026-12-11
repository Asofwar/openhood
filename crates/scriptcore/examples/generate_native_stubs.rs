//! Writes native stubs for an import manifest without a game install.
//!
//! CI uses it with `tests/fixtures/ci_native_manifest.json` so the
//! `native_stubs` modules compile and test on Windows:
//!
//! ```text
//! cargo run -p oh-scriptcore --example generate_native_stubs -- <manifest.json> <native_stubs.rs>
//! ```

use std::{env, fs, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [manifest, output] = args.as_slice() else {
        eprintln!("usage: generate_native_stubs <manifest.json> <native_stubs.rs>");
        return ExitCode::from(2);
    };
    let result = fs::read_to_string(manifest)
        .map_err(|error| error.to_string())
        .and_then(|json| {
            oh_scriptcore::codegen::generate_stubs(&json).map_err(|error| error.to_string())
        })
        .and_then(|stubs| fs::write(output, stubs.rust_source).map_err(|error| error.to_string()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
