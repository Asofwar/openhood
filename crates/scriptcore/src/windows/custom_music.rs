//! Zero-based custom music enumeration for the options dialog.
use std::{
    ffi::c_void,
    fs,
    io::{Read, Seek, SeekFrom},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::null_mut,
    sync::OnceLock,
};

const TAIL: usize = 128;

// ID3v1 has two fixed 30-byte text fields. The UI uses the player's
// active Windows code page, not UTF-8, for narrow strings.
#[allow(unsafe_code)]
fn field(data: &[u8]) -> Vec<u16> {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};
    let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    if len == 0 {
        return Vec::new();
    }
    let mut result = [0u16; 30];
    // SAFETY: both buffers remain live for the call, the input is one
    // bounded ID3v1 field and the output length is in UTF-16 units.
    let n = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            0,
            data.as_ptr(),
            len as i32,
            result.as_mut_ptr(),
            result.len() as i32,
        )
    };
    let mut text = result[..n.max(0) as usize].to_vec();
    if len == 30 {
        text.extend("...".encode_utf16());
    }
    text
}

fn song(path: &Path) -> Option<Vec<u16>> {
    let mut file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() <= TAIL as u64 {
        return None;
    }
    let mut tail = [0u8; TAIL];
    file.seek(SeekFrom::End(-(TAIL as i64))).ok()?;
    file.read_exact(&mut tail).ok()?;
    let (title, artist) = if tail.starts_with(b"TAG") {
        (field(&tail[3..33]), field(&tail[33..63]))
    } else {
        (Vec::new(), Vec::new())
    };
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    value.push(u16::from(b'|'));
    if title.is_empty() {
        value.extend(path.file_stem()?.encode_wide());
    } else {
        value.extend(title);
    }
    value.push(u16::from(b'|'));
    value.extend(artist);
    Some(value)
}

fn scan(folder: &Path) -> Option<Vec<Vec<u16>>> {
    if !fs::symlink_metadata(folder).ok()?.is_dir() {
        return None;
    }
    let mut songs = Vec::new();
    // Directory order is also the song-number order. A damaged or
    // unreadable file cannot hide the following tracks.
    for entry in fs::read_dir(folder).ok()?.take(1 << 20).flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_file())
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mp3"))
        {
            if let Some(info) = song(&path) {
                songs.push(info);
            }
        }
    }
    (!songs.is_empty()).then_some(songs)
}

pub(crate) fn info(index: u32) -> *mut c_void {
    static LIST: OnceLock<Vec<Vec<u16>>> = OnceLock::new();
    let songs = if let Some(songs) = LIST.get() {
        songs
    } else {
        let Some(root) = std::env::var_os("OPENHOOD_USER_DIR").filter(|v| !v.is_empty()) else {
            return null_mut();
        };
        let Some(songs) = scan(&Path::new(&root).join("Custom Music")) else {
            return null_mut();
        };
        LIST.get_or_init(|| songs)
    };
    songs
        .get(index as usize)
        .and_then(|text| crate::resources::task_string(text, 0).ok())
        .map_or(null_mut(), |p| p.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_uses_the_path_and_two_fixed_width_fields() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Music.Mp3");
        let mut song_data = [0; TAIL + 1];
        song_data[1..4].copy_from_slice(b"TAG");
        song_data[34..64].fill(b'Z');
        fs::write(&file, song_data)?;
        fs::write(dir.path().join("tiny.mp3"), [0; TAIL])?;
        fs::write(dir.path().join("other.wav"), song_data)?;
        let list = scan(dir.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            String::from_utf16(&list[0])?,
            format!("{}|Music|{}...", file.display(), "Z".repeat(30))
        );
        Ok(())
    }
}
