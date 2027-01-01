//! Global light tuning. Resolve the selected resource through the mounted
//! world and packs first, then the installation's loose INI directory.
use oh_world::lot_weather::Lighting;

/// The lamp may register its seed before setting a speed. Resolve the
/// installed lamp's tuning for the interval between those two calls.
pub(super) fn strobe_default() -> Option<f32> {
    use quick_xml::{events::Event, Reader};
    let name = "Sims3.Gameplay.Objects.Electronics.StrobeLight";
    let key = oh_dbpf::Tgi {
        type_id: oh_formats::types::XML,
        group: 0,
        instance: super::super::component_queries::localization_hash(
            &name.encode_utf16().collect::<Vec<_>>(),
        ),
    };
    let bytes = crate::resources::find_installed_resource(key).ok()??;
    let mut xml = Reader::from_reader(bytes.as_ref());
    loop {
        match xml.read_event().ok()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"kDefaultDelay" => {
                let attr = e.try_get_attribute("value").ok()??;
                let delay = std::str::from_utf8(&attr.value)
                    .ok()?
                    .trim()
                    .parse::<f32>()
                    .ok()?;
                return (delay.is_finite() && delay > 0.).then_some(delay);
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Transition {
    previous: Lighting,
    target: Lighting,
    saved: Lighting,
    progress: f32,
}

impl Transition {
    pub(super) fn set(&mut self, index: i32, profile: Option<Lighting>) {
        self.previous = self.current();
        match index {
            -2 => self.target = self.saved,
            -1 => {
                self.saved = self.previous;
                self.target = profile.unwrap_or(self.target);
            }
            _ => self.target = profile.unwrap_or(self.target),
        }
        self.progress = 0.;
    }

    pub(super) fn advance(&mut self, seconds: f32) {
        // A lighting change runs for five seconds of the scene clock.
        self.progress = (self.progress + seconds / 5.).clamp(0., 1.);
    }

    pub(super) fn current(&self) -> Lighting {
        let (a, b, t) = (self.previous, self.target, self.progress);
        if t == 0. {
            return a;
        }
        if t == 1. {
            return b;
        }
        let blend = |x: f32, y: f32| if x < 0. || y < 0. { y } else { x + (y - x) * t };
        Lighting {
            sunlight: blend(a.sunlight, b.sunlight),
            ambient: blend(a.ambient, b.ambient),
            gamma: std::array::from_fn(|i| {
                if a.gamma[i] == 0. || b.gamma[i] == 0. {
                    b.gamma[i]
                } else {
                    blend(a.gamma[i], b.gamma[i])
                }
            }),
            probe_saturation: blend(a.probe_saturation, b.probe_saturation),
            probe_intensity: blend(a.probe_intensity, b.probe_intensity),
            bloom_threshold: blend(a.bloom_threshold, b.bloom_threshold),
            bloom_intensity: blend(a.bloom_intensity, b.bloom_intensity),
        }
    }
}

#[derive(Default)]
pub(super) struct Profiles([Option<String>; 3]);

impl Profiles {
    pub(super) fn load(world: &oh_dbpf::Package, base: Option<&oh_dbpf::Package>) -> Self {
        Self(
            [
                "LightingCommon",
                "LightingCommon_Dumpster",
                "LightingCommon_Rainbow",
            ]
            .map(|name| read_ini(world, base, name)),
        )
    }

    pub(super) fn get(&self, mode: u32, index: i32) -> Option<Lighting> {
        let source = match mode {
            crate::weather::DYSTOPIA => 1,
            crate::weather::UTOPIA => 2,
            crate::weather::ORDINARY_WORLD => 0,
            _ => return None,
        };
        parse(self.0[source].as_deref()?, index)
    }
}

fn read_ini(
    world: &oh_dbpf::Package,
    base: Option<&oh_dbpf::Package>,
    name: &str,
) -> Option<String> {
    let instance = super::super::component_queries::localization_hash(
        &name.encode_utf16().collect::<Vec<_>>(),
    );
    let key = oh_dbpf::Tgi {
        type_id: 0x1f88_6ead,
        group: 0,
        instance,
    };
    let read = |package: &oh_dbpf::Package| {
        let entry = package.entries().iter().find(|e| e.tgi == key)?;
        Some(package.read(entry).ok()?.into_owned())
    };
    let bytes = read(world)
        .or_else(|| read(base?))
        .or_else(|| {
            crate::resources::find_installed_resource(key)
                .ok()
                .flatten()
                .map(|v| v.into_owned())
        })
        .or_else(|| {
            crate::resources::game_file(&format!("GameData/Shared/NonPackaged/Ini/{name}.ini"))
        })?;
    String::from_utf8(bytes).ok()
}

fn parse(text: &str, index: i32) -> Option<Lighting> {
    let section = if index > 0 {
        format!("Lighting{index}")
    } else {
        String::from("Lighting")
    };
    let mut result = Lighting::default();
    let mut selected = false;
    let mut found = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next()?.split("//").next()?.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            selected = name.trim().eq_ignore_ascii_case(&section);
            found |= selected;
        } else if selected {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Ok(value) = value.trim().parse::<f32>() else {
                continue;
            };
            if !value.is_finite() || value < 0. {
                continue;
            }
            match key.trim().to_ascii_lowercase().as_str() {
                "sunlightscale" => result.sunlight = value,
                "ambientprobescale" => result.ambient = value,
                "gammacurvered" => result.gamma[0] = value,
                "gammacurvegreen" => result.gamma[1] = value,
                "gammacurveblue" => result.gamma[2] = value,
                "lightprobesaturation" => result.probe_saturation = value,
                "grayscaleprobeintensity" => result.probe_intensity = value,
                "bloomrampthreshold" => result.bloom_threshold = value,
                "bloomrampintensity" => result.bloom_intensity = value,
                _ => (),
            }
        }
    }
    found.then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_mode_selects_its_own_mounted_profile() {
        let profiles =
            Profiles([1, 2, 3].map(|value| Some(format!("[Lighting]\nAmbientProbeScale={value}"))));
        assert!(profiles.get(0, 0).is_none());
        assert_eq!(profiles.get(1, 0).unwrap().ambient, 2.);
        assert_eq!(profiles.get(2, 0).unwrap().ambient, 3.);
        assert_eq!(profiles.get(4, 0).unwrap().ambient, 1.);
        assert!(profiles.get(4, 1).is_none());
    }

    #[test]
    fn an_ordinary_world_keeps_its_target_when_no_variant_was_selected() {
        let mut state = Transition::default();
        state.set(
            1,
            Some(Lighting {
                ambient: 3.,
                ..Lighting::default()
            }),
        );
        state.advance(2.5);
        state.set(0, None);
        state.advance(5.);
        assert_eq!(state.current().ambient, 3.);
    }

    #[test]
    fn lighting_sections_and_one_saved_interpolated_value() {
        let file = "[Lighting]\nSunlightScale=2 ; base\n[LIGHTING1]\nSunlightScale=3\nGammaCurveRed=0.8\nGammaCurveBlue=NaN";
        assert!(parse(file, 2).is_none());
        let mut state = Transition::default();
        state.set(1, parse(file, 1));
        state.advance(2.5);
        assert_eq!(state.current().sunlight, 2.);
        assert_eq!(state.current().gamma, [0.8, 0., 0.]);
        state.set(-1, parse(file, -1));
        state.advance(5.);
        assert_eq!(state.current().gamma, [0.; 3]);
        state.set(-2, None);
        state.advance(5.);
        assert_eq!(state.current().gamma, [0.8, 0., 0.]);
        assert_eq!(state.current().sunlight, 2.);
    }
}
