//! Mutable profile contents are layered over read-only player data. A removal
//! hides both copies until the next explicit write to that profile filename.

use super::source::{directories, overlay};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

static WRITES: Mutex<()> = Mutex::new(());

pub(super) fn valid(name: &OsStr) -> bool {
    let path = Path::new(name);
    path.file_name() == Some(name)
        && !name.to_string_lossy().contains([':', '\0'])
        && !name.to_string_lossy().ends_with([' ', '.'])
}

fn local(folder: &str, name: &OsStr, deleted: bool) -> Option<PathBuf> {
    if !valid(name) {
        return None;
    }
    let mut base = overlay()?;
    if deleted {
        base.push("removed")
    }
    Some(base.join(folder).join(name))
}

pub(super) fn removed(folder: &str, name: &OsStr) -> bool {
    local(folder, name, true).is_some_and(|p| p.is_file())
}

pub(crate) fn file(folder: &str, name: &OsStr) -> Option<PathBuf> {
    if !valid(name) || removed(folder, name) {
        return None;
    }
    directories(folder)
        .map(|dir| dir.join(name))
        .find(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file()))
}

fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let base = overlay().ok_or(io::ErrorKind::NotFound)?;
    let parent = base.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let anchor = parent.canonicalize()?;
    let mut current = parent.to_owned();
    for component in dir
        .strip_prefix(parent)
        .map_err(|_| io::ErrorKind::PermissionDenied)?
        .components()
    {
        if !matches!(component, std::path::Component::Normal(_)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        current.push(component);
        if !current.exists() {
            fs::create_dir(&current)?
        }
        if !current.canonicalize()?.starts_with(&anchor) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temp = dir.join(format!(
        ".write-{}-{}.tmp",
        std::process::id(),
        SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut output = fs::File::create_new(&temp)?;
    let result = (|| {
        output.write_all(bytes)?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(crate) fn write(folder: &str, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
    let _guard = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let path = local(folder, name, false).ok_or(io::ErrorKind::InvalidInput)?;
    let marker = local(folder, name, true).ok_or(io::ErrorKind::InvalidInput)?;
    replace(&path, bytes)?;
    if marker.is_file() {
        let base = overlay().ok_or(io::ErrorKind::NotFound)?.canonicalize()?;
        if !marker.canonicalize()?.starts_with(base) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::remove_file(marker)?
    }
    Ok(())
}

pub(super) fn hide(folder: &str, name: &OsStr) -> io::Result<()> {
    let _guard = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    replace(
        &local(folder, name, true).ok_or(io::ErrorKind::InvalidInput)?,
        &[],
    )
}

pub(crate) fn remove(folder: &str, name: &OsStr) -> bool {
    let _guard = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(path) = file(folder, name) else {
        return false;
    };
    let Some(marker) = local(folder, name, true) else {
        return false;
    };
    if replace(&marker, &[]).is_err() {
        return false;
    }
    if local(folder, name, false).as_ref() == Some(&path)
        && path.canonicalize().is_ok_and(|p| {
            overlay()
                .and_then(|r| r.canonicalize().ok())
                .is_some_and(|root| p.starts_with(root))
        })
    {
        let _ = fs::remove_file(path);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_resolve_a_filename_outside_the_bin() {
        for n in [
            "",
            ".",
            "..",
            "C:lot.package",
            "dir/lot.package",
            r"..\lot.package",
            "lot.package:stream",
            "dir.",
        ] {
            assert!(!valid(OsStr::new(n)));
        }
        assert!(valid(OsStr::new("Lot 1.package")));
    }
}
