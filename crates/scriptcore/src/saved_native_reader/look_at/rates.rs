//! Recover the initial (pre-script) values from the installed reader's
//! read-only data. The gameplay manager normally supplies its own values.

use std::sync::OnceLock;

use crate::installed_image::{installed_file, section, word, ImageSection, Section};
use anyhow::{ensure, Context, Result};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rates {
    pub towards: f32,
    pub away: f32,
    pub threshold: f32,
    pub torso: f32,
    pub curve: f32,
}

impl Rates {
    pub(super) fn installed() -> Result<Self> {
        static RATES: OnceLock<Rates> = OnceLock::new();
        if let Some(rates) = RATES.get() {
            return Ok(*rates);
        }
        let mut file = installed_file()?;
        let data = section(&mut file, Section::ReadOnly)?;
        let text = section(&mut file, Section::Text)?;
        let rates = read(&data, &text.bytes)?;
        Ok(*RATES.get_or_init(|| rates))
    }
}

fn read(data: &ImageSection, code: &[u8]) -> Result<Rates> {
    let miss = "missing look-at target data";
    let marker = b"Animation/LookAtTarget\0";
    let mut labels = data
        .bytes
        .windows(marker.len())
        .enumerate()
        .filter_map(|(i, label)| (label == marker).then_some(i));
    let label = labels.next().context(miss)?;
    ensure!(
        labels.next().is_none() && label >= 48 && label % 4 == 0,
        "invalid look-at target data"
    );
    let anchor = data
        .address
        .checked_add(u32::try_from(label - 4)?)
        .context(miss)?;
    let mut rows = code
        .windows(4)
        .enumerate()
        .filter_map(|(i, value)| (value == anchor.to_le_bytes()).then_some(i));
    let start = rows.next().context(miss)?;
    ensure!(
        rows.next().is_none(),
        "ambiguous look-at parameter references"
    );
    // Gather just the aligned references into this data section. The target
    // refers to its interface table and a contiguous group of three angles
    // before the shared fractional and angular constants.
    let refs: Vec<_> = code[start..]
        .windows(4)
        .take(256)
        .filter_map(|w| word(w, 0).checked_sub(data.address).map(|v| v as usize))
        .filter(|&at| at % 4 == 0 && at + 4 <= data.bytes.len())
        .take(8)
        .collect();
    let [towards, table, radians, away, limit, torso, unit, curve] = refs[..] else {
        anyhow::bail!("{miss}");
    };
    ensure!(
        table + 32 == towards
            && radians + 12 == table
            && away == radians + 8
            && limit == radians + 4,
        "unexpected look-at parameter layout"
    );
    let value = |offset| f32::from_bits(word(&data.bytes, offset));
    let scale = value(radians);
    ensure!(
        scale == 1_f32.to_radians() && value(unit) == 1. && (0.0..=1.0).contains(&value(torso)),
        "invalid look-at units"
    );
    for angle in [towards, away, limit, curve] {
        ensure!(
            value(angle) > 0. && value(angle) < 360.,
            "invalid look-at angle"
        );
    }
    Ok(Rates {
        towards: value(towards) * scale,
        away: value(away) * scale,
        threshold: value(limit) * scale,
        torso: value(torso),
        curve: value(curve) * scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_target_constants_are_not_file_offsets_or_fixed_values() -> Result<()> {
        let address = 0x2600;
        let mut data = ImageSection {
            address,
            bytes: vec![0; 240],
        };
        let name = b"Animation/LookAtTarget\0";
        data.bytes[64..64 + name.len()].copy_from_slice(name);
        for (at, value) in [
            (60, 51.),
            (16, 1_f32.to_radians()),
            (24, 63.),
            (20, 19.),
            (152, 0.75),
            (136, 1.),
            (196, 18.),
        ] {
            data.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut code = Vec::new();
        for index in [60, 28, 16, 24, 20, 152, 136, 196] {
            code.push(0xff);
            code.extend_from_slice(&(address + index).to_le_bytes());
        }
        assert_eq!(
            read(&data, &code)?,
            Rates {
                towards: 51_f32.to_radians(),
                away: 63_f32.to_radians(),
                threshold: 19_f32.to_radians(),
                torso: 0.75,
                curve: 18_f32.to_radians()
            }
        );
        assert!(read(&data, &code[..code.len() - 1]).is_err());
        assert!(read(&data, &[code.as_slice(), code.as_slice()].concat()).is_err());
        code.swap(11, 16);
        assert!(read(&data, &code).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the player's installed PE32 image"]
    fn installed_look_at_defaults_resolve_without_running_the_player() -> Result<()> {
        let a = Rates::installed()?;
        assert_eq!(Rates::installed()?, a);
        assert!(a.towards > 0. && a.threshold < std::f32::consts::PI);
        Ok(())
    }
}
