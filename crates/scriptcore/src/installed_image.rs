//! Read bounded sections of the player's installed PE32 image as data.
//! The file is never loaded as a library and no image addresses are dereferenced.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

use anyhow::{ensure, Context, Result};

pub(crate) fn installed_file() -> Result<File> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .filter(|dir| !dir.is_empty())
        .context("missing game installation")?;
    Ok(File::open(PathBuf::from(root).join("Game/Bin/TS3W.exe"))?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    ReadOnly,
    Text,
    Data,
}

impl Section {
    fn identify(name: &[u8]) -> Option<(Self, u32)> {
        match name {
            b".rdata\0\0" => Some((Self::ReadOnly, 0x4000_0040)),
            b".text\0\0\0" => Some((Self::Text, 0x6000_0020)),
            b".data\0\0\0" => Some((Self::Data, 0xc000_0040)),
            _ => None,
        }
    }
}

/// Bytes present both in the file and within the section's declared extent.
/// Zero-filled memory at the end of a writable section is not file data.
pub(crate) struct ImageSection {
    pub(crate) address: u32,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) fn section(file: &mut (impl Read + Seek), source: Section) -> Result<ImageSection> {
    section_extent(file, source).map(|(section, _)| section)
}

/// Also return the declared virtual length, including zero-initialized
/// variables for which no bytes are present in the image file.
pub(crate) fn section_extent(
    file: &mut (impl Read + Seek),
    source: Section,
) -> Result<(ImageSection, u32)> {
    let len = file.seek(SeekFrom::End(0))?;
    let mut dos = [0; 64];
    file.rewind()?;
    file.read_exact(&mut dos)?;
    ensure!(dos.starts_with(b"MZ"), "missing DOS header");
    let pe = u64::from(word(&dos, 60));
    ensure!(pe >= 64, "invalid PE offset");
    file.seek(SeekFrom::Start(pe))?;
    let mut nt = [0; 24];
    file.read_exact(&mut nt)?;
    ensure!(nt.starts_with(b"PE\0\0\x4c\x01"), "expected i386 PE file");
    let count = u16::from_le_bytes([nt[6], nt[7]]);
    let optional = u64::from(u16::from_le_bytes([nt[20], nt[21]]));
    ensure!(
        (1..=96).contains(&count) && optional >= 64,
        "invalid PE table"
    );
    let mut header = [0; 64];
    file.read_exact(&mut header)?;
    let base = word(&header, 28);
    let headers_end = u64::from(word(&header, 60));
    let table = pe + 24 + optional;
    ensure!(
        header.starts_with(b"\x0b\x01")
            && table + u64::from(count) * 40 <= headers_end
            && headers_end <= len,
        "invalid PE32 header"
    );
    file.seek(SeekFrom::Start(table))?;
    let mut ranges = Vec::new();
    let mut section = None;
    for _ in 0..count {
        let mut entry = [0; 40];
        file.read_exact(&mut entry)?;
        let size = word(&entry, 16);
        let start = u64::from(word(&entry, 20));
        let end = start + u64::from(size);
        if size != 0 {
            ensure!(start >= headers_end && end <= len, "invalid section bounds");
            ensure!(
                ranges.iter().all(|&(a, b)| end <= a || start >= b),
                "overlapping sections"
            );
            ranges.push((start, end));
        }
        if let Some((_, flags)) = Section::identify(&entry[..8]).filter(|(kind, _)| *kind == source)
        {
            ensure!(
                section.is_none() && word(&entry, 36) == flags && size != 0,
                "ambiguous or invalid image section"
            );
            let address = base
                .checked_add(word(&entry, 12))
                .context("image address overflow")?;
            let extent = word(&entry, 8);
            section = Some((start, size.min(extent), address, extent));
        }
    }
    let (start, size, address, extent) = section.context("missing image section")?;
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.take(u64::from(size)).read_to_end(&mut data)?;
    ensure!(data.len() == size as usize, "truncated image section");
    let image = ImageSection {
        address,
        bytes: data,
    };
    ensure!(
        size > 0 && image.address.checked_add(extent - 1).is_some(),
        "invalid image section extent"
    );
    Ok((image, extent))
}

pub(crate) fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("word in fixed record"),
    )
}
