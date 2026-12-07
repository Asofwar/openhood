use memmap2::{Mmap, MmapOptions};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

#[derive(Debug)]
pub(super) struct MappedFile {
    map: Mmap,
    _file: File,
}

impl MappedFile {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        const FILE_SHARE_READ: u32 = 1;
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)?;

        // SAFETY: Windows rejects existing writable handles and writable mappings
        // with this share mode. Keeping the handle alive prevents writes and
        // truncation through other handles until after the mapping is dropped.
        let map = unsafe { MmapOptions::new().map(&file)? };
        Ok(Self { map, _file: file })
    }

    pub(super) fn as_slice(&self) -> &[u8] {
        &self.map
    }
}
