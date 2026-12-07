use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
};

use anyhow::{Context, Result};
use oh_dbpf::{IndexEntry, Package, Tgi};
use oh_formats::{lot, types};
use oh_vfs::Source;

const INVENTORY: [u32; 11] = [
    types::LDES,
    types::WALL_FLOOR_COMPOSITOR,
    types::LOT_ROOF,
    types::LOT_WALL,
    types::LOT_LOCATION,
    types::LOT_TERRAIN_PAINT,
    types::WORLD_HEIGHTMAP,
    types::WORLD_TERRAIN_PAINT,
    types::DETL,
    types::OBJS,
    types::LOT_THUMBNAIL,
];

struct Record {
    header: Option<u32>,
    status: &'static str,
    reason: Option<String>,
}

struct LotReport {
    package: usize,
    key: Tgi,
    header: Option<u32>,
    status: &'static str,
    companions: [&'static str; lot::COMPANION_TYPES.len()],
}

pub(super) fn run(sources: &[Source], issues: bool, output: &mut impl Write) -> Result<()> {
    let paths = sources
        .iter()
        .map(|source| fs::canonicalize(source.path()))
        .collect::<Result<BTreeSet<_>, _>>()
        .context("cannot resolve installation packages")?;
    let mut descriptions = Vec::new();
    let mut counts = BTreeMap::new();
    let mut diagnostics = io::stderr().lock();
    for (number, path) in paths.iter().enumerate() {
        let package =
            Package::open(path).with_context(|| format!("cannot inspect package {number}"))?;
        let mut records = Vec::new();
        for entry in package
            .entries()
            .iter()
            .filter(|entry| INVENTORY.contains(&entry.tgi.type_id))
        {
            let record = read(&package, entry);
            if issues {
                if let Some(reason) = &record.reason {
                    writeln!(diagnostics, "{number}\t{}\t{reason}", entry.tgi)?;
                }
            }
            *counts
                .entry(entry.tgi.type_id)
                .or_insert_with(BTreeMap::new)
                .entry((record.header, record.status))
                .or_insert(0usize) += 1;
            records.push((entry.tgi, record));
        }
        let by_key = records
            .iter()
            .map(|(key, record)| (*key, record.status))
            .collect::<BTreeMap<_, _>>();
        for (key, record) in records.iter().filter(|(key, _)| key.type_id == types::LDES) {
            let companions = lot::COMPANION_TYPES.map(|kind| {
                let target = lot::companion_key(*key, kind);
                match by_key.get(&target).copied() {
                    Some("parsed" | "inventory") => "present",
                    Some(status) => status,
                    None => "missing",
                }
            });
            if issues {
                for (kind, status) in lot::COMPANION_TYPES.into_iter().zip(companions) {
                    if status == "missing" {
                        let target = lot::companion_key(*key, kind);
                        writeln!(
                            diagnostics,
                            "{number}\t{key}\t{target}\tmissing same-package companion"
                        )?;
                    }
                }
            }
            descriptions.push(LotReport {
                package: number,
                key: *key,
                header: record.header,
                status: record.status,
                companions,
            });
        }
    }

    writeln!(output, "Type\tLabel\tHeader field\tValue\tStatus\tCount")?;
    for kind in INVENTORY {
        let field = match kind {
            types::LDES | types::WALL_FLOOR_COMPOSITOR => "version",
            types::LOT_THUMBNAIL => "-",
            _ => "first u16",
        };
        let label = types::name(kind).unwrap_or("Unknown");
        if let Some(versions) = counts.get(&kind) {
            for (&(header, status), &count) in versions {
                writeln!(
                    output,
                    "{kind:08X}\t{label}\t{field}\t{}\t{status}\t{count}",
                    display(header)
                )?;
            }
        } else {
            writeln!(output, "{kind:08X}\t{label}\t{field}\t-\tabsent\t0")?;
        }
    }

    writeln!(
        output,
        "\nTGI\tVersion\tStatus\tCompositor\tRoof\tLocation\tThumbnail\tPackage"
    )?;
    let mut present = [0usize; lot::COMPANION_TYPES.len()];
    for lot in &descriptions {
        write!(
            output,
            "{}\t{}\t{}",
            lot.key,
            display(lot.header),
            lot.status
        )?;
        for (index, status) in lot.companions.into_iter().enumerate() {
            present[index] += usize::from(status != "missing");
            write!(output, "\t{status}")?;
        }
        writeln!(output, "\t{}", lot.package)?;
    }
    writeln!(output, "\nCompanion type\tPresent\tMissing")?;
    for (kind, present) in lot::COMPANION_TYPES.into_iter().zip(present) {
        writeln!(
            output,
            "{kind:08X}\t{present}\t{}",
            descriptions.len() - present
        )?;
    }
    Ok(())
}

fn display(header: Option<u32>) -> String {
    header.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

fn read(package: &Package, entry: &IndexEntry) -> Record {
    let Ok(bytes) = package.read(entry) else {
        return Record {
            header: None,
            status: "unreadable",
            reason: Some("package read failed".into()),
        };
    };
    let (header, result) = match entry.tgi.type_id {
        types::LDES => (
            first_u16(&bytes),
            Some(lot::parse_description(&bytes).map(|_| ())),
        ),
        types::WALL_FLOOR_COMPOSITOR => (
            bytes.first_chunk::<4>().copied().map(u32::from_le_bytes),
            Some(lot::parse_compositor(&bytes).map(|_| ())),
        ),
        types::LOT_THUMBNAIL => (None, None),
        _ => (first_u16(&bytes), None),
    };
    let (status, reason) = match result {
        None => ("inventory", None),
        Some(Ok(())) => ("parsed", None),
        Some(Err(error @ lot::Error::Version { .. })) => ("unsupported", Some(error.to_string())),
        Some(Err(error)) => ("malformed", Some(error.to_string())),
    };
    Record {
        header,
        status,
        reason,
    }
}

fn first_u16(bytes: &[u8]) -> Option<u32> {
    bytes
        .first_chunk::<2>()
        .copied()
        .map(u16::from_le_bytes)
        .map(u32::from)
}
