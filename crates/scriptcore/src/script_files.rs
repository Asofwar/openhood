//! Script-owned XML reports in the isolated boot profile.
use crate::host_handles::Table;
use std::{
    ffi::c_void,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::Mutex,
};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

static FILES: Mutex<Table<File>> = Mutex::new(Table::new());
const FAILURE: &str = "ERROR: unable to write to a file";

fn root() -> Option<PathBuf> {
    let path = std::env::var_os("OPENHOOD_BOOT_SCRATCH").filter(|s| !s.is_empty())?;
    let path = PathBuf::from(path).join("script-exports");
    fs::create_dir_all(&path).ok()?;
    let entry = fs::symlink_metadata(&path).ok()?;
    use std::os::windows::fs::MetadataExt;
    (entry.is_dir() && entry.file_attributes() & 0x400 == 0).then_some(path)
}

fn rotate(folder: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("scripterror_")
            && name.ends_with(".xml")
            && entry.file_type()?.is_file()
        {
            files.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    for (_, file) in files.into_iter().skip(10) {
        let _ = fs::remove_file(file);
    }
    Ok(())
}

fn stamp(host: &str, time: SYSTEMTIME, id: u32) -> String {
    format!(
        "ScriptError_{host}__{:02}-{:02}-{:04}__{:02}-{:02}-{:02}__{id:08X}.xml",
        time.wMonth, time.wDay, time.wYear, time.wHour, time.wMinute, time.wSecond
    )
}

fn open(folder: &Path, name: &str) -> io::Result<File> {
    if !crate::game_strings::valid(&name.encode_utf16().collect::<Vec<_>>()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    File::create_new(folder.join(name))
}

fn start(prefix: &str, error: bool) -> Option<(String, u32)> {
    let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let folder = root()?;
    if error {
        let _ = rotate(&folder);
    }
    let id = crate::sim_builder::next_random(&mut crate::random::clock_seed());
    let name = if error {
        let mut now = SYSTEMTIME::default();
        // SAFETY: GetLocalTime initializes the whole structure.
        unsafe { GetLocalTime(&mut now) };
        let host = std::env::var("COMPUTERNAME").unwrap_or_default();
        stamp(&host, now, id)
    } else {
        format!("{prefix}Export_{id:08X}.xml")
    };
    let file = open(&folder, &name).ok()?;
    let handle = files.insert_tagged(0x47, file);
    Some((name, handle))
}

/// The import owns a writable u32 and takes ownership of the returned LPWSTR.
pub(crate) unsafe fn create(
    out: *mut c_void,
    prefix: Option<Vec<u16>>,
    error: bool,
) -> *mut c_void {
    if out.is_null() {
        return null_mut();
    }
    // SAFETY: out is a managed ref uint.
    unsafe { out.cast::<u32>().write_unaligned(0) };
    let prefix = match prefix {
        Some(units) => String::from_utf16_lossy(&units),
        None if error => String::new(),
        None => return null_mut(),
    };
    let (name, id) = start(&prefix, error).unwrap_or_else(|| (FAILURE.to_owned(), 0));
    let text = name.encode_utf16().collect::<Vec<_>>();
    let Ok(ptr) = crate::resources::task_string(&text, 0u16) else {
        close(id);
        return null_mut();
    };
    unsafe { out.cast::<u32>().write_unaligned(id) };
    ptr.cast()
}

fn write_text(writer: &mut impl Write, text: &[u16]) -> io::Result<()> {
    let units = text.split(|&v| v == 0).next().unwrap_or_default();
    writer.write_all(String::from_utf16_lossy(units).as_bytes())
}

pub(crate) fn append(id: u32, text: &[u16]) -> i8 {
    let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
    i8::from(
        files
            .get_mut(&id)
            .is_some_and(|file| write_text(file, text).is_ok()),
    )
}
pub(crate) fn close(id: u32) -> i8 {
    let file = FILES.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    i8::from(file.is_some_and(|mut file| file.flush().is_ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_is_utf8_and_stops_at_the_first_terminator() {
        let mut out = Vec::new();
        write_text(&mut out, &"ёж\0x".encode_utf16().collect::<Vec<_>>()).unwrap();
        assert_eq!(out, "ёж".as_bytes());
    }
    #[test]
    fn rotation_is_before_creation_and_excludes_other_exports() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        for i in 0..12 {
            open(dir.path(), &format!("ScriptError_{i}.xml"))?;
        }
        open(dir.path(), "DnPExport_01.xml")?;
        assert!(open(dir.path(), "../escape.xml").is_err());
        rotate(dir.path())?;
        assert_eq!(fs::read_dir(dir.path())?.count(), 11);
        assert!(dir.path().join("DnPExport_01.xml").is_file());
        Ok(())
    }
}
