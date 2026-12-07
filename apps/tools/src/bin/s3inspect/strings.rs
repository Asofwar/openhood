use std::{collections::HashSet, io::Write};

use anyhow::{Context, Result};
use oh_formats::{stbl, types};
use oh_vfs::Vfs;

pub(super) fn run(vfs: &Vfs, locale: u8, query: &str, output: &mut impl Write) -> Result<()> {
    let mut tables: Vec<_> = vfs
        .iter_type(types::STBL)
        .filter(|entry| (entry.tgi().instance >> 56) as u8 == locale)
        .collect();
    // Distinct tables are ordered by the low 32 bits of their instance ID.
    tables.sort_unstable_by_key(|entry| (entry.tgi().instance as u32, entry.tgi()));

    let query = query.to_lowercase();
    let mut seen = HashSet::new();
    for table in tables {
        let bytes = vfs.read(&table)?;
        let strings =
            stbl::parse(&bytes).with_context(|| format!("cannot decode STBL {}", table.tgi()))?;
        for (key, text) in strings.iter() {
            if seen.insert(key) && text.to_lowercase().contains(&query) {
                writeln!(output, "{key:016X}\t{text:?}")?;
            }
        }
    }
    Ok(())
}
