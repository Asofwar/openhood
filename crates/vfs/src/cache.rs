use std::{
    fs,
    io::{self, BufWriter, Read, Write},
    path::Path,
    time::UNIX_EPOCH,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;

use crate::{File, ResourceRef};

const MAGIC: &[u8; 5] = b"OHVFS";
const VERSION: u8 = 2;
const ROW_BYTES: usize = 24;

pub(super) fn manifest(files: &[File]) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    bytes.extend_from_slice(&(files.len() as u64).to_le_bytes());
    for file in files {
        let path = file.path.as_os_str().as_encoded_bytes();
        bytes.extend_from_slice(&(path.len() as u64).to_le_bytes());
        bytes.extend_from_slice(path);
        bytes.extend_from_slice(&file.priority.to_le_bytes());
        bytes.extend_from_slice(&file.stamp.size.to_le_bytes());
        let nanos = match file.stamp.modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_nanos() as i128,
            Err(error) => -(error.duration().as_nanos() as i128),
        };
        bytes.extend_from_slice(&nanos.to_le_bytes());
    }
    bytes
}

pub(super) fn load(
    path: &Path,
    manifest: &[u8],
    packages: usize,
) -> Result<(Vec<ResourceRef>, usize)> {
    let bytes = fs::read(path)?;
    let tail = bytes
        .strip_prefix(manifest)
        .context("cache manifest changed")?;
    let (overrides, tail) = tail.split_first_chunk().context("truncated cache header")?;
    let overrides = usize::try_from(u64::from_le_bytes(*overrides))?;
    let (count, records) = tail
        .split_first_chunk()
        .context("missing index record count")?;
    let count = usize::try_from(u64::from_le_bytes(*count))?;
    ensure!(
        count.checked_mul(ROW_BYTES) == Some(records.len()),
        "index record count mismatch"
    );
    let mut rows = Vec::with_capacity(count);
    let mut last = None;
    for row in records.chunks_exact(ROW_BYTES) {
        let tgi = Tgi {
            type_id: u32::from_le_bytes(row[0..4].try_into()?),
            group: u32::from_le_bytes(row[4..8].try_into()?),
            instance: u64::from_le_bytes(row[8..16].try_into()?),
        };
        let package = u32::from_le_bytes(row[16..20].try_into()?);
        let entry = u32::from_le_bytes(row[20..24].try_into()?);
        ensure!(
            (package as usize) < packages && last.map_or(true, |prev| prev < tgi),
            "invalid index record"
        );
        last = Some(tgi);
        rows.push(ResourceRef {
            tgi,
            package,
            entry,
        });
    }
    Ok((rows, overrides))
}

pub(super) fn save(
    path: &Path,
    manifest: &[u8],
    rows: &[ResourceRef],
    overrides: usize,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut output = BufWriter::new(temp.as_file_mut());
    output.write_all(manifest)?;
    output.write_all(&(overrides as u64).to_le_bytes())?;
    output.write_all(&(rows.len() as u64).to_le_bytes())?;
    for row in rows {
        let mut record = [0; ROW_BYTES];
        record[0..4].copy_from_slice(&row.tgi.type_id.to_le_bytes());
        record[4..8].copy_from_slice(&row.tgi.group.to_le_bytes());
        record[8..16].copy_from_slice(&row.tgi.instance.to_le_bytes());
        record[16..20].copy_from_slice(&row.package.to_le_bytes());
        record[20..24].copy_from_slice(&row.entry.to_le_bytes());
        output.write_all(&record)?;
    }
    output.flush()?;
    drop(output);
    match temp.persist_noclobber(path) {
        Ok(_) => {}
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let mut magic = [0; MAGIC.len()];
            fs::File::open(path)?
                .read_exact(&mut magic)
                .context("existing file is not an OpenHood VFS cache")?;
            ensure!(
                magic == *MAGIC,
                "existing file is not an OpenHood VFS cache"
            );
            error.file.persist(path)?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
