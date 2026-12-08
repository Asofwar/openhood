use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{s3sa, types};

pub(super) fn run(
    game_dir: &Path,
    output_dir: Option<&Path>,
    output: &mut impl Write,
) -> Result<()> {
    writeln!(output, "TGI\tPackage\tModule\tMetadata version\tBytes")?;
    visit(game_dir, |key, label, assembly| {
        if let Some(dir) = output_dir {
            extract(dir, key, &assembly.image)?;
        }
        writeln!(
            output,
            "{}\t{}\t{}\t{}\t{}",
            key,
            label.escape_debug(),
            assembly.metadata.module_name.escape_debug(),
            assembly.metadata.version.escape_debug(),
            assembly.image.len(),
        )?;
        Ok(())
    })
}

pub(super) fn visit(
    game_dir: &Path,
    mut visitor: impl FnMut(Tgi, &str, s3sa::ScriptAssembly) -> Result<()>,
) -> Result<()> {
    let bin = game_dir.join("Game/Bin");
    let mut packages = Vec::new();
    for entry in fs::read_dir(&bin).with_context(|| format!("cannot read {}", bin.display()))? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("package"))
        {
            packages.push(path);
        }
    }
    packages.sort_unstable();

    for path in packages {
        let package =
            Package::open(&path).with_context(|| format!("cannot open {}", path.display()))?;
        let label = path.file_name().unwrap_or_default().to_string_lossy();
        for entry in package
            .entries()
            .iter()
            .filter(|row| row.tgi.type_id == types::S3SA)
        {
            let assembly = package
                .read(entry)
                .with_context(|| format!("cannot read {} from {}", entry.tgi, path.display()))?;
            let assembly = s3sa::parse(&assembly)
                .with_context(|| format!("cannot decode {} from {}", entry.tgi, path.display()))?;
            visitor(entry.tgi, &label, assembly)?;
        }
    }
    Ok(())
}

fn extract(directory: &Path, key: Tgi, image: &[u8]) -> Result<()> {
    fs::create_dir_all(directory)
        .with_context(|| format!("cannot create {}", directory.display()))?;
    let path = directory.join(format!(
        "{:08X}_{:08X}_{:016X}.dll",
        key.type_id, key.group, key.instance
    ));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(image))
        .with_context(|| format!("cannot write {}", path.display()))
}
