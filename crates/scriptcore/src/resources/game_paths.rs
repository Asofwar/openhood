//! Windows paths and script package discovery for the GameUtils facade.
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

use oh_formats::{s3sa, types};
use oh_vfs::Vfs;

fn result(units: &[u16]) -> *mut c_void {
    super::task_string(units, 0).map_or(std::ptr::null_mut(), |p| p.cast())
}

/// The Windows host needs no platform path translation. Keep separators,
/// relative components, and unpaired UTF-16 units unchanged.
pub(crate) fn native_path(units: Option<Vec<u16>>) -> *mut c_void {
    units.as_deref().map_or(std::ptr::null_mut(), result)
}

fn discover(vfs: &Vfs, root: &Path) -> Vec<Vec<u16>> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for item in vfs.type_by_precedence(types::S3SA) {
        let Some((path, "Mods")) = vfs.source(&item) else {
            continue;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            continue;
        };
        let name = relative.as_os_str().encode_wide().collect::<Vec<_>>();
        if !files.contains(&name)
            && vfs
                .read(&item)
                .is_ok_and(|data| s3sa::has_mod_directory(&data))
        {
            files.push(name);
        }
    }
    files
}

fn mods() -> &'static [Vec<u16>] {
    static LIST: OnceLock<Vec<Vec<u16>>> = OnceLock::new();
    if let Some(files) = LIST.get() {
        return files;
    }
    let Ok(player) = super::configured_path("OPENHOOD_USER_DIR") else {
        return &[];
    };
    let Ok(vfs) = super::player_vfs() else {
        return &[];
    };
    LIST.get_or_init(|| discover(vfs, &player.join("Mods")))
}

pub(crate) fn mod_count() -> u32 {
    mods().len() as u32
}

pub(crate) fn mod_name(index: u32) -> *mut c_void {
    result(mods().get(index as usize).map_or(&[], Vec::as_slice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::{PackageWriter, Tgi};
    use std::fs;

    #[test]
    fn one_entry_per_script_package_excludes_content_and_truncated_directories(
    ) -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let player = temp.path().join("player");
        let mods = player.join("Mods");
        let packages = mods.join("Packages");
        fs::create_dir_all(&packages)?;
        fs::create_dir_all(game.join("GameData"))?;
        let mut block = vec![0u8; 79];
        block[0] = 1;
        block[69] = 1;
        for (name, kind, len) in [
            ("script", types::S3SA, 79),
            ("data", types::XML, 79),
            ("short", types::S3SA, 78),
        ] {
            let mut pkg = PackageWriter::new();
            for instance in 0..2 {
                pkg.add(
                    Tgi {
                        type_id: kind,
                        group: len as u32,
                        instance,
                    },
                    &block[..len],
                    false,
                )?;
            }
            fs::write(packages.join(format!("{name}.package")), pkg.finish()?)?;
        }
        let vfs = super::super::mount_player_vfs(&game, Some(&player), &temp.path().join("index"))?;
        let files = discover(&vfs, &mods);
        assert_eq!(files.len(), 1);
        assert_eq!(
            String::from_utf16_lossy(&files[0]),
            r"Packages\script.package"
        );
        Ok(())
    }
}
