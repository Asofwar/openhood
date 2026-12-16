//! Input contract shared by the Mono adapter, the scene dispatcher and encoders.
use anyhow::{ensure, Context, Result};
use std::path::{Component, Path};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Settings(pub [u32; 8]);

impl Settings {
    pub(super) const OFFLINE: Self = Self([0, 0, 0, 0, 60, 0, 0, 0]);

    pub(super) fn from_words(mut words: [u32; 8]) -> Self {
        for (value, limit) in words.iter_mut().zip([3, 2, 1, 1]) {
            if *value > limit {
                *value = 0;
            }
        }
        for word in &mut words[5..] {
            *word = u32::from(*word != 0);
        }
        Self(words)
    }

    #[cfg(native_stubs)]
    pub(super) fn current() -> Self {
        let get = |name: &str, fallback| {
            crate::device_config::get_property(Some(name.into()), fallback) as u32
        };
        let quality = get("VideoCaptureQuality", 2);
        Self::from_words([
            quality,
            get("VideoCaptureSize", 1),
            0,
            u32::from(get("VideoCaptureHideUI", 1) == 0),
            get("VideoCaptureTime", 60),
            get("VideoCaptureSound", 0),
            u32::from(quality == 3),
            0,
        ])
    }

    pub(super) fn with_ui(self) -> bool {
        self.0[3] != 0
    }
    pub(super) fn time_limit(self) -> u32 {
        self.0[4]
    }
    pub(super) fn virtual_timing(self) -> bool {
        self.0[6] != 0
    }
    pub(super) fn database(self) -> bool {
        self.0[7] != 0
    }
    pub(super) fn flv(self) -> bool {
        !self.database() && self.0[2] == 1
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Encoding {
    Mjpeg,
    Rgb24,
    Rgb32,
    ScreenVideo,
}

pub(super) struct Profile {
    pub(super) size: [u32; 2],
    pub(super) fps: f64,
    pub(super) encoding: Encoding,
    pub(super) audio: bool,
    pub(super) bitrate: u32,
}

pub(super) fn option<'a>(ini: &'a str, name: &str) -> Option<&'a str> {
    let mut in_section = false;
    for line in ini.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next()?.trim();
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_section = section.trim().eq_ignore_ascii_case("VideoRecording");
        } else if in_section {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case(name) {
                    return Some(value.trim());
                }
            }
        }
    }
    None
}

pub(super) fn directory(ini: &str, snapshot: bool) -> Result<&Path> {
    let key = if snapshot {
        "SnapshotsFolder"
    } else {
        "VideoFolder"
    };
    let dir = Path::new(option(ini, key).with_context(|| format!("missing {key}"))?);
    ensure!(
        !dir.as_os_str().is_empty() && dir.components().all(|c| matches!(c, Component::Normal(_))),
        "invalid recording directory"
    );
    Ok(dir)
}

#[cfg(native_stubs)]
pub(super) fn installed() -> Result<&'static str> {
    static INI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(text) = INI.get() {
        return Ok(text);
    }
    let raw = crate::resources::game_file("Game/Bin/Sims3.ini")
        .context("recording profile is missing")?;
    Ok(INI.get_or_init(|| String::from_utf8_lossy(&raw).into_owned()))
}

impl Profile {
    pub(super) fn parse(ini: &str, settings: Settings) -> Result<Self> {
        let quality =
            ["LowQuality", "MediumQuality", "HighQuality", "MaxQuality"][settings.0[0] as usize];
        let value = option(ini, quality).context("video quality profile is missing")?;
        let field = |key: &str| {
            value
                .split(',')
                .filter_map(|item| item.split_once(':'))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
                .map(|(_, v)| v.trim())
        };
        let fps: f64 = field("fps").context("missing video rate")?.parse()?;
        ensure!(
            fps.is_finite() && (1.0..=240.0).contains(&fps),
            "invalid video rate"
        );
        let bitrate = field("bitrate")
            .unwrap_or("0")
            .parse::<u32>()?
            .checked_mul(1000)
            .context("video bitrate overflow")?;
        let encoding = if settings.flv() {
            Encoding::ScreenVideo
        } else if settings.database() {
            Encoding::Mjpeg
        } else {
            match field("video")
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "rgb24" => Encoding::Rgb24,
                "rgb32" => Encoding::Rgb32,
                // The compatible AVI writer uses independent JPEG pictures
                // instead of requiring a proprietary system compressor.
                "vp6" => Encoding::Mjpeg,
                _ => anyhow::bail!("unknown video compression profile"),
            }
        };
        let audio =
            settings.0[5] != 0 && !field("audio").is_some_and(|s| s.eq_ignore_ascii_case("none"));
        let size = if settings.database() {
            [256, 256]
        } else {
            let name = ["Small", "Medium", "Large"][settings.0[1] as usize];
            let (x, y) = option(ini, name)
                .and_then(|s| s.split_once(','))
                .context("missing video dimensions")?;
            [x.trim().parse()?, y.trim().parse()?]
        };
        ensure!(
            size[0] > 0 && size.iter().all(|v| *v < 4096),
            "invalid video dimensions"
        );
        Ok(Self {
            size,
            fps,
            encoding,
            audio,
            bitrate,
        })
    }

    pub(super) fn dimensions(&self, [w, h]: [u32; 2]) -> Result<[u32; 2]> {
        ensure!(w > 0 && h > 0, "empty scene");
        let [width, mut height] = self.size;
        if height == 0 {
            height = ((f64::from(width) * f64::from(h) / f64::from(w)).round() as u32).max(1);
        }
        ensure!(height < 4096, "unsupported video aspect ratio");
        Ok([width, height])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const INI: &str = "[VideoRecording]\nLowQuality=video:rgb24, audio:none, fps:25, bitrate:0\nSmall=80,0\nSnapshotsFolder=photos\nVideoFolder=../outside";

    #[test]
    fn settings_preserve_limit_and_reduce_flags() {
        let s = Settings::from_words([20, 3, 3, u32::MAX, 120, 9, 5, 0]);
        assert_eq!(s.0, [0, 0, 0, 0, 120, 1, 1, 0]);
        let profile = Profile::parse(INI, s).unwrap();
        assert_eq!(profile.dimensions([160, 120]).unwrap(), [80, 60]);
        assert!(!profile.audio);
        assert_eq!(directory(INI, true).unwrap(), Path::new("photos"));
        assert!(directory(INI, false).is_err());
    }
}
