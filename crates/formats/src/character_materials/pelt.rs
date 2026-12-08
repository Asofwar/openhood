use oh_dbpf::Tgi;

use super::{complate::components, Complate};

/// Placement parameters for a movable marking on the coat atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkingPlacement {
    pub border: Tgi,
    pub center: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
}

/// Ordered RGBA mask channels used to tint one coat layer.
#[derive(Debug)]
pub struct PeltPaint {
    pub mask: Tgi,
    pub opacity: f32,
    pub colors: [Option<[f32; 3]>; 4],
    pub marking: Option<MarkingPlacement>,
}

impl Complate {
    /// Reads the RGB components of a normalized RGBA color property.
    pub fn color(&self, name: &str) -> Option<[f32; 3]> {
        let [r, g, b, _] = components(self.values.get(name)?)?;
        [r, g, b]
            .iter()
            .all(|v| (0. ..=1.).contains(v))
            .then_some([r, g, b])
    }

    /// Resolves inputs for the two coat color templates used by stock presets.
    pub fn pelt_paint(&self) -> Option<PeltPaint> {
        let value = |name: &str| self.values.get(name).map(String::as_str);
        let number = |name: &str| {
            let number = value(name)?.trim().parse::<f32>().ok()?;
            number.is_finite().then_some(number)
        };
        let marking = match self.name.as_str() {
            "PeltRegion" => None,
            "PeltMarking" if value("ThumbnailMode")?.eq_ignore_ascii_case("false") => {
                let scale = [number("ScaleX")?, number("ScaleY")?];
                if scale.iter().any(|value| *value <= 0.) {
                    return None;
                }
                Some(MarkingPlacement {
                    border: self.texture("BorderKiller")?,
                    center: components::<2>(value("Translation")?)?.map(|v| v + 0.5),
                    scale,
                    rotation: number("Rotation")?.to_radians(),
                })
            }
            _ => return None,
        };
        let opacity = number("Opacity")?;
        if !(0. ..=1.).contains(&opacity) {
            return None;
        }
        let mut colors = [None; 4];
        for (channel, color) in colors.iter_mut().enumerate() {
            let name = format!("Color{}", channel + 1);
            match value(&format!("{name} Enabled")) {
                Some(enabled) if enabled.eq_ignore_ascii_case("true") => {
                    *color = Some(self.color(&name)?);
                }
                Some(value) if value.eq_ignore_ascii_case("false") => {}
                _ => return None,
            }
        }
        Some(PeltPaint {
            mask: self.texture("Mask")?,
            opacity,
            colors,
            marking,
        })
    }
}
