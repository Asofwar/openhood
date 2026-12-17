//! Resolve the installed CAS camera table and the settings of the selected lens.
use std::{collections::BTreeMap, sync::OnceLock};

use super::{defaults, Shot};
use glam::{Quat, Vec3};
use oh_dbpf::Tgi;
use oh_formats::audio_tuning::name_hash;

#[derive(Clone, Copy)]
pub(super) struct Tuning {
    pub fraction: f32,
    pub rate: f32,
    pub exponent: f32,
    pub ease: bool,
    pub low: f32,
    pub high: f32,
}

impl Tuning {
    pub(super) fn valid(self) -> Option<Self> {
        (self.low <= self.high && self.rate > 0. && self.exponent > 0.).then_some(self)
    }

    fn parse(values: &Fields<'_>, fallback: Option<Tuning>) -> Option<Self> {
        let get = |key: &str| values.get(key).and_then(|s| number(s));
        Self {
            fraction: get("zoommomentumfraction")
                .or_else(|| fallback.map(|settings| settings.fraction))?,
            rate: get("zoommomentumlerpmultiplier")
                .or_else(|| fallback.map(|settings| settings.rate))?,
            exponent: get("zoommomentumlerpeasingexp")
                .or_else(|| fallback.map(|settings| settings.exponent))?,
            ease: get("useeasetowardsend")
                .map(|v| v != 0.)
                .or_else(|| fallback.map(|settings| settings.ease))?,
            low: get("cameraminzoom").or_else(|| fallback.map(|settings| settings.low))?,
            high: get("cameramaxzoom").or_else(|| fallback.map(|settings| settings.high))?,
        }
        .valid()
    }
}

type Fields<'a> = BTreeMap<String, &'a str>;

pub(super) struct Profile {
    shots: BTreeMap<u32, Shot>,
    pub tuning: Tuning,
    pub fallback: Option<[Shot; 2]>,
    pub depths: Option<[f32; 2]>,
}

fn number(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|n| n.is_finite())
}

fn vector(value: &str) -> Option<Vec3> {
    // The reader counts numeric conversions. One shipped record has all
    // three coordinates and omits its final closing parenthesis.
    let mut fields = value.strip_prefix('(')?.split([',', ')']);
    Some(Vec3::new(
        number(fields.next()?)?,
        number(fields.next()?)?,
        number(fields.next()?)?,
    ))
}

impl Profile {
    pub(super) fn span(angle: f32) -> Option<f32> {
        (angle > 0. && angle < std::f32::consts::PI).then(|| 2. * (angle * 0.5).tan())
    }

    fn parse(bytes: &[u8], defaults: Option<&defaults::Defaults>) -> Option<Self> {
        let text = std::str::from_utf8(bytes)
            .ok()?
            .trim_start_matches('\u{feff}');
        let mut sections = BTreeMap::<String, Fields<'_>>::new();
        let mut current = None;
        for line in text.lines() {
            let line = line.split(';').next()?.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                current = Some(name.trim());
            } else if let Some((key, value)) = line.split_once('=') {
                if let Some(name) = current {
                    let fields = sections.entry(name.to_ascii_lowercase()).or_default();
                    fields.insert(key.trim().to_ascii_lowercase(), value.trim());
                }
            }
        }
        let general = sections.remove("general").unwrap_or_default();
        let tuning = Tuning::parse(&general, defaults.map(|d| d.tuning))?;
        let shots = sections
            .into_iter()
            .filter_map(|(name, fields)| {
                let eye = vector(fields.get("position")?)?;
                let rotation = fields
                    .get("lookat")
                    .and_then(|v| vector(v))
                    .and_then(|at| Shot::facing(eye, at))
                    .unwrap_or(Quat::IDENTITY);
                let span = fields
                    .get("fov")
                    .and_then(|s| number(s))
                    .and_then(|degrees| Self::span(degrees.to_radians()))
                    .or_else(|| defaults.map(|d| d.ends[0].span))?;
                Some((
                    name_hash(&name),
                    Shot {
                        eye,
                        rotation,
                        span,
                    },
                ))
            })
            .collect();
        Some(Self {
            shots,
            tuning,
            fallback: defaults.map(|d| d.ends),
            depths: defaults.map(|d| d.depths),
        })
    }

    pub(super) fn ends(&self, [base, close]: [u32; 2]) -> Option<[Shot; 2]> {
        let find = |hash, i: usize| {
            self.shots
                .get(&hash)
                .copied()
                .or_else(|| self.fallback.map(|views| views[i]))
        };
        Some([find(base, 0)?, find(close, 1)?])
    }
}

fn load(name: &[u8]) -> Option<Profile> {
    let vfs = crate::resources::player_vfs().ok()?;
    let key = Tgi {
        type_id: 0x1f88_6ead,
        group: 0,
        instance: crate::clip_ids::name_hash(name),
    };
    let entry = vfs.get(&key)?;
    Profile::parse(&vfs.read(&entry).ok()?, defaults::installed())
}

pub(super) fn wide() -> bool {
    static CONFIGURED: OnceLock<bool> = OnceLock::new();
    if let Some([width, height]) = crate::device_config::render_size() {
        return u64::from(width) * 2 > u64::from(height) * 3;
    }
    *CONFIGURED.get_or_init(|| {
        crate::device_config::read_profile()
            .as_deref()
            .and_then(crate::windows::display_size)
            .is_some_and(|(w, h)| i64::from(w) * 2 > i64::from(h) * 3)
    })
}

pub(super) fn installed(wide: bool) -> Option<&'static Profile> {
    static WIDE: OnceLock<Option<Profile>> = OnceLock::new();
    static STANDARD: OnceLock<Option<Profile>> = OnceLock::new();
    if wide {
        if let Some(table) = WIDE.get_or_init(|| load(b"CASCamerasWS")) {
            return Some(table);
        }
    }
    STANDARD.get_or_init(|| load(b"CASCameras")).as_ref()
}

#[cfg(test)]
pub(super) fn fixture() -> Profile {
    Profile::parse(
        b"[General]
        ZoomMomentumFraction=1.5
        ZoomMomentumLerpMultiplier=2
        ZoomMomentumLerpEasingExp=2
        UseEaseTowardsEnd=1
        CameraMinZoom=0.1
        CameraMaxZoom=0.8
        [Body]
        Position=(0,2,8)
        FOV=58
        [Face]
        Position=(1,3,4 ; accepted after third number
        LookAt = (0,2,0)
        FOV=22",
        None,
    )
    .unwrap()
}
