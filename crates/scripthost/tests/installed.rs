use std::{fs, path::PathBuf};

use anyhow::{Context, Result};
use oh_dbpf::Package;
use oh_formats::{s3sa, types};
use oh_scripthost::{ManagedValue, ScriptHost};

#[test]
#[ignore = "requires the installed game, Mono and the locally built oh-compat"]
fn opens_installed_application_assemblies_from_memory() -> Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let bin = PathBuf::from(root).join("Game/Bin");
    let cecil = std::env::var_os("OPENHOOD_MONO_CECIL").context("set OPENHOOD_MONO_CECIL")?;
    let compat = std::env::var_os("OPENHOOD_MONO_COMPAT").context("set OPENHOOD_MONO_COMPAT")?;
    let mut images = Vec::new();
    for file in ["gameplay.package", "scripts.package", "simcore.package"] {
        let package = Package::open(bin.join(file))?;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::S3SA)
        {
            let bytes = package.read(entry)?;
            images.push(s3sa::parse(&bytes).with_context(|| format!("{}", entry.tgi))?);
        }
    }

    let mut host = ScriptHost::new()?;
    let report = host.load_legacy_assemblies(images, &fs::read(cecil)?, &fs::read(compat)?)?;
    assert_eq!(report.source_images, 10);
    assert_eq!(report.framework_replacements, 3);
    assert_eq!(report.application_images, 7);
    assert_eq!(report.resolved_assembly_references, 35);
    assert_eq!(report.resolved_compatibility_references, 7);
    assert!(matches!(
        host.invoke_static("Sims3.Metadata.Complate", "get_IsRunningFromGame", &[])?,
        ManagedValue::Bool(_)
    ));
    println!("{report:?}");
    println!("Invoked one managed static status query.");
    Ok(())
}
