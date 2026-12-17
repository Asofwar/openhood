//! Private in-progress files and collision-safe publication in the recording folders.
use super::Frame;
use anyhow::{Context, Result};
use image::{codecs::jpeg::JpegEncoder, ExtendedColorType};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
#[cfg(native_stubs)]
use {super::profile, anyhow::ensure};

pub(super) fn name(input: &OsStr, fallback: &str) -> String {
    let text = input.to_string_lossy();
    let mut stem: String = text
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        .collect();
    let lower = stem.to_ascii_lowercase();
    if [".avi", ".flv", ".jpg", ".jpeg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        stem.truncate(stem.rfind('.').unwrap_or_default());
    }
    let stem = stem.trim_matches([' ', '.']);
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    if stem.is_empty()
        || matches!(base.as_str(), "con" | "prn" | "aux" | "nul" | "clock$")
        || matches!(
            base.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
    {
        return fallback.to_owned();
    }
    stem.to_owned()
}

#[cfg(native_stubs)]
pub(super) fn requested(snapshot: bool, base: &str, extension: &str) -> Result<PathBuf> {
    let user = std::env::var_os("OPENHOOD_USER_DIR")
        .filter(|v| !v.is_empty())
        .context("no user directory for recording")?;
    let folder = profile::directory(profile::installed()?, snapshot)?;
    let root = PathBuf::from(user)
        .canonicalize()
        .context("resolve the recording root")?;
    let mut dir = root.clone();
    for component in folder.components() {
        dir.push(component);
        match fs::create_dir(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        dir = dir.canonicalize()?;
        ensure!(
            dir.starts_with(&root) && dir.is_dir(),
            "invalid recording directory"
        );
    }
    unused(&dir.join(format!("{base}.{extension}")))
}

#[cfg(native_stubs)]
pub(super) fn automation(input: &OsStr) -> Result<PathBuf> {
    let path = Path::new(input);
    let stem = name(
        path.file_name().context("empty snapshot name")?,
        "Screenshot",
    );
    if !path.is_absolute() {
        return requested(true, &stem, "jpg");
    }
    let dir = path
        .parent()
        .context("missing snapshot folder")?
        .canonicalize()?;
    let allowed = ["OPENHOOD_USER_DIR", "OPENHOOD_BOOT_SCRATCH"]
        .into_iter()
        .filter_map(std::env::var_os)
        .filter(|v| !v.is_empty())
        .filter_map(|root| PathBuf::from(root).canonicalize().ok())
        .any(|root| dir.starts_with(root));
    ensure!(
        allowed,
        "automation snapshot outside configured session roots"
    );
    unused(&dir.join(format!("{stem}.jpg")))
}

fn unused(requested: &Path) -> Result<PathBuf> {
    if !requested.try_exists()? {
        return Ok(requested.to_owned());
    }
    let stem = requested
        .file_stem()
        .and_then(OsStr::to_str)
        .context("invalid output name")?;
    let extension = requested
        .extension()
        .and_then(OsStr::to_str)
        .context("missing output format")?;
    for suffix in 1..=u32::MAX {
        let next = requested.with_file_name(format!("{stem}-{suffix}.{extension}"));
        if !next.try_exists()? {
            return Ok(next);
        }
    }
    anyhow::bail!("recording name space exhausted")
}

pub(super) struct Output {
    pub(super) file: NamedTempFile,
    path: PathBuf,
}

impl Output {
    pub(super) fn new(path: PathBuf) -> Result<Self> {
        let file = NamedTempFile::new_in(path.parent().context("missing output folder")?)?;
        Ok(Self { file, path })
    }

    pub(super) fn publish(mut self) -> Result<PathBuf> {
        self.file.flush()?;
        loop {
            let target = unused(&self.path)?;
            match self.file.persist_noclobber(&target) {
                Ok(_) => return Ok(target),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    self.file = error.file
                }
                Err(error) => return Err(error.error.into()),
            }
        }
    }
}

pub(super) fn snapshot(image: &Frame, path: PathBuf) -> Result<PathBuf> {
    let mut output = Output::new(path)?;
    let rgb = image.rgb();
    let quality = super::SNAPSHOT_QUALITY.load(std::sync::atomic::Ordering::Relaxed);
    JpegEncoder::new_with_quality(&mut output.file, quality).encode(
        &rgb,
        image.width,
        image.height,
        ExtendedColorType::Rgb8,
    )?;
    output.publish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_publish_a_jpeg_without_replacing_a_previous_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.jpg");
        fs::write(&path, b"existing")?;
        let pixels = Frame {
            width: 3,
            height: 2,
            rgba: [198, 54, 7, 255].repeat(6),
        };
        let actual = snapshot(&pixels, path.clone())?;
        assert_eq!(fs::read(path)?, b"existing");
        assert_eq!(actual, dir.path().join("sample-1.jpg"));
        let decoded = image::open(actual)?.into_rgba8();
        assert_eq!(decoded.dimensions(), (3, 2));
        assert!(decoded.get_pixel(0, 0)[0] > 190);
        Ok(())
    }

    #[test]
    fn names_remove_reserved_characters_and_never_become_subdirectories() {
        assert_eq!(name(OsStr::new(" .Кадр *6.jpg"), "Shot"), "Кадр 6");
        assert_eq!(name(OsStr::new("COM3"), "Shot"), "Shot");
        assert_eq!(name(OsStr::new("../Study\\Desk.avi"), "Clip"), "StudyDesk");
    }
}
