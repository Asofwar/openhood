//! Read the lamp response and emission from the installed full-detail
//! floor technique. The minimum profile uses ordinary room lighting.
use anyhow::{Context, Result};
use oh_formats::shader_constants::Library;
use std::{fs::File, io::BufReader, path::Path};

pub(super) fn load() -> Result<[[f32; 4]; 2]> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing installation path")?;
    let path = Path::new(&root).join("Game/Bin/Shaders_Win32.precomp");
    let file = BufReader::with_capacity(64 * 1024, File::open(&path)?);
    let mut library =
        Library::open(file).with_context(|| format!("open shader library {}", path.display()))?;
    let pass = library
        .named("Floors", 0x701, "FloorWithBlacklight")
        .context("missing floor technique")?;
    let values = library
        .pixel(pass)
        .context("missing floor light definitions")?;
    coefficients(&values).context("missing black light coefficients")
}

fn coefficients(values: &[(u32, [f32; 4])]) -> Option<[[f32; 4]; 2]> {
    values.windows(2).find_map(|pair| {
        let [(a, response), (b, emission)] = pair else {
            return None;
        };
        (a.checked_add(1) == Some(*b)
            && response.iter().all(|v| v.is_finite())
            && response[0] > 0.
            && response[1] < 0.
            && response[2] > 0.
            && response[3] >= 0.
            && emission.iter().all(|v| v.is_finite() && *v >= 0.))
        .then_some([*response, *emission])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_parameters_require_both_complete_registers() {
        let expected = [[3., -1., 4., 0.1], [0.1, 0.6, 4., 1.]];
        let mut params = [(0, [1.; 4]), (1, expected[0]), (2, expected[1])];
        assert_eq!(coefficients(&params), Some(expected));
        assert_eq!(coefficients(&params[..2]), None);
        params[2].0 = 4;
        assert_eq!(coefficients(&params), None);
        params[2] = (2, [f32::NAN; 4]);
        assert_eq!(coefficients(&params), None);
    }
}
