//! Pair clearances belong to the installed game. Resolve the group from the
//! pattern of references to six related data words, without executing the file.
use crate::installed_image::{installed_file, section, word, ImageSection, Section};
use anyhow::{ensure, Context, Result};
use std::sync::OnceLock;

pub(super) fn installed() -> Option<[f32; 7]> {
    static VALUES: OnceLock<Option<[f32; 7]>> = OnceLock::new();
    *VALUES.get_or_init(|| {
        let load = || -> Result<[f32; 7]> {
            let mut file = installed_file()?;
            let data = section(&mut file, Section::Data)?;
            let code = section(&mut file, Section::Text)?;
            read(&data, &code.bytes)
        };
        load()
            .map_err(|error| eprintln!("Cannot read steering clearances: {error:#}"))
            .ok()
    })
}

fn read(data: &ImageSection, code: &[u8]) -> Result<[f32; 7]> {
    // The two species overrides share a branch selected by the master's age.
    // Other cases use each distance twice, for body size and separation.
    let mut references = Vec::new();
    for (at, bytes) in code.windows(4).enumerate() {
        let Some(delta) = word(bytes, 0).checked_sub(data.address) else {
            continue;
        };
        if delta % 4 == 0 && (delta as usize) < data.bytes.len() {
            references.push((at, delta as usize / 4));
        }
    }
    let mut found = None;
    for (index, &(begin, second)) in references.iter().enumerate() {
        let Some(base) = second.checked_sub(1) else {
            continue;
        };
        if base + 7 > data.bytes.len() / 4 {
            continue;
        }
        let expected = [1, 1, 3, 2, 4, 4, 6, 6, 0, 0];
        let mut local = references[index..]
            .iter()
            .take_while(|&&(at, _)| at - begin < 1024)
            .filter_map(|&(_, i)| i.checked_sub(base).filter(|&pos| pos < 7));
        if !expected.into_iter().all(|v| local.next() == Some(v)) {
            continue;
        }
        let row = std::array::from_fn(|i| f32::from_bits(word(&data.bytes, (base + i) * 4)));
        ensure!(
            [0, 1, 2, 3, 4, 6].iter().all(|&i| row[i].is_finite()),
            "invalid pair clearances"
        );
        ensure!(found.replace(row).is_none(), "ambiguous pair clearances");
    }
    found.context("missing pair clearances")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocated_values_require_one_complete_group() {
        let values = [1.25f32, 2., 3., 4., 5., 0., 7.];
        let mut bytes = vec![0; 12];
        bytes.extend(values.into_iter().flat_map(f32::to_le_bytes));
        let data = ImageSection {
            address: 0x1200,
            bytes,
        };
        let mut code = vec![5];
        for i in [1, 1, 3, 2, 4, 4, 6, 6, 0, 0] {
            code.extend((data.address + 12 + i * 4).to_le_bytes());
            code.extend([0xff; 5]);
        }
        assert_eq!(read(&data, &code).unwrap(), values);
        assert!(read(&data, &code[..code.len() - 7]).is_err());
        code.extend_from_within(..);
        assert!(read(&data, &code).is_err());
    }
}
