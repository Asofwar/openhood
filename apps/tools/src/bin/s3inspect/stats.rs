use std::{
    cmp::Reverse,
    collections::HashMap,
    fs,
    io::{self, Write},
    path::Path,
};

use anyhow::{bail, Context, Result};
use oh_dbpf::Package;
use rayon::prelude::*;
use walkdir::WalkDir;

#[derive(Default)]
struct Stats {
    entries: u64,
    stored_bytes: u64,
    memory_bytes: u64,
    types: HashMap<u32, u64>,
}

impl Stats {
    fn read(package: &Package) -> Self {
        let mut stats = Self::default();
        for entry in package.entries() {
            stats.entries += 1;
            stats.stored_bytes += u64::from(entry.file_size);
            stats.memory_bytes += u64::from(if entry.compressed {
                entry.mem_size
            } else {
                entry.file_size
            });
            *stats.types.entry(entry.tgi.type_id).or_default() += 1;
        }
        stats
    }

    fn merge(&mut self, other: Self) {
        self.entries += other.entries;
        self.stored_bytes += other.stored_bytes;
        self.memory_bytes += other.memory_bytes;
        for (type_id, count) in other.types {
            *self.types.entry(type_id).or_default() += count;
        }
    }
}

pub(super) fn run(path: &Path, output: &mut impl Write) -> Result<()> {
    let metadata =
        fs::metadata(path).with_context(|| format!("cannot inspect {}", path.display()))?;
    let mut errors = 0;
    let mut diagnostics = io::stderr().lock();
    let mut files = Vec::new();
    if metadata.is_dir() {
        for item in WalkDir::new(path) {
            match item {
                Ok(item)
                    if item.file_type().is_file()
                        && item
                            .path()
                            .extension()
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("package")) =>
                {
                    files.push(item.into_path())
                }
                Ok(_) => {}
                Err(error) => {
                    errors += 1;
                    writeln!(diagnostics, "{error}")?;
                }
            }
        }
    } else if metadata.is_file() {
        files.push(path.to_owned());
    } else {
        bail!("{} is not a package file or directory", path.display());
    }
    let results: Vec<_> = files
        .par_iter()
        .map(|path| super::open(path).map(|package| Stats::read(&package)))
        .collect();
    let mut totals = Stats::default();
    for result in results {
        match result {
            Ok(stats) => totals.merge(stats),
            Err(error) => {
                errors += 1;
                writeln!(diagnostics, "{error:#}")?;
            }
        }
    }
    writeln!(output, "Files: {}", files.len())?;
    writeln!(output, "Entries: {}", totals.entries)?;
    writeln!(output, "File bytes: {}", totals.stored_bytes)?;
    writeln!(output, "Memory bytes: {}", totals.memory_bytes)?;
    writeln!(output, "Errors: {errors}")?;
    let mut types: Vec<_> = totals.types.into_iter().collect();
    types.sort_unstable_by_key(|&(type_id, count)| (Reverse(count), type_id));
    writeln!(output, "Type        Entries")?;
    for (type_id, count) in types.into_iter().take(20) {
        writeln!(output, "{type_id:08X} {count:>10}")?;
    }
    if errors != 0 {
        bail!("stats completed with {errors} read error(s)");
    }
    Ok(())
}
