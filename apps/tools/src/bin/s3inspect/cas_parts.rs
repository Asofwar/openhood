use std::io::Write;

use anyhow::{ensure, Result};
use oh_assets::cas_catalog;
use oh_vfs::Vfs;

pub(super) fn run(vfs: &Vfs, output: &mut impl Write) -> Result<()> {
    let mut failures = 0;
    writeln!(
        output,
        "CASP\tCategory\tLODs\tLinks\tMissing\tUnknown\tGEOM\tMissing GEOM\tBad VPXY"
    )?;
    for entry in cas_catalog::parts(vfs) {
        let part = match entry.result {
            Ok(part) => part,
            Err(error) => {
                eprintln!("{}: {error:#}", entry.key);
                failures += 1;
                continue;
            }
        };
        let category = part
            .category
            .name()
            .map_or_else(|| format!("{:#010X}", part.category.0), str::to_owned);
        writeln!(
            output,
            "{}\t{category}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            entry.key,
            part.lod_count,
            part.links.referenced(),
            part.links.missing,
            part.links.unknown_type,
            part.geometry.len(),
            part.geometry.iter().filter(|link| !link.available).count(),
            part.visual_errors,
        )?;
    }
    ensure!(failures == 0, "cannot read {failures} CASP records");
    Ok(())
}
