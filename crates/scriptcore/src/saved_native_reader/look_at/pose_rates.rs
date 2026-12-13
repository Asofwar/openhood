//! Pose and eye coefficients read from the player's installed PE32 image.
//! References are matched as data. No image pointer is ever dereferenced.

use crate::installed_image::{installed_file, section, word, ImageSection, Section};
use anyhow::{ensure, Context, Result};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PoseRates {
    /// Native table order, before converting angles in the pose solver.
    pub words: [f32; 11],
    /// Eye angle limit and blend threshold in radians, large-angle scale,
    /// and the quadruped neck contribution.
    pub extra: [f32; 4],
    /// Height on the target when there is no target bone.
    pub target_height_fraction: f32,
}

impl PoseRates {
    pub(super) fn installed() -> Result<Self> {
        static RATES: OnceLock<PoseRates> = OnceLock::new();
        if let Some(rates) = RATES.get() {
            return Ok(*rates);
        }
        let mut file = installed_file()?;
        let data = section(&mut file, Section::Data)?;
        let constants = section(&mut file, Section::ReadOnly)?;
        let code = section(&mut file, Section::Text)?;
        let rates = read(&data, &constants, &code.bytes)?;
        Ok(*RATES.get_or_init(|| rates))
    }
}

/// Pairs of byte offsets in the instruction stream and aligned word indices
/// in the indicated section. Only complete file-backed words are eligible.
fn references<'a>(
    section: &ImageSection,
    code: &'a [u8],
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let base = section.address;
    let count = section.bytes.len() / 4;
    code.windows(4).enumerate().filter_map(move |(at, bytes)| {
        let offset = word(bytes, 0).checked_sub(base)? as usize;
        (offset % 4 == 0 && offset / 4 < count).then_some((at, offset / 4))
    })
}

fn unique<T>(mut items: impl Iterator<Item = T>, label: &'static str) -> Result<T> {
    let item = items.next().context(label)?;
    ensure!(items.next().is_none(), "ambiguous {label}");
    Ok(item)
}

fn read(data: &ImageSection, constants: &ImageSection, code: &[u8]) -> Result<PoseRates> {
    // Seven registered controls refer to one table. The remaining four
    // consecutive words are used only by the quadruped branch.
    const CONTROLS: [usize; 7] = [10, 0, 1, 9, 2, 3, 4];
    const QUADRUPED: [usize; 8] = [5, 6, 7, 8, 10, 1, 1, 1];
    const HUMAN: [usize; 11] = [0, 0, 2, 3, 10, 1, 1, 4, 2, 9, 1];
    // Keep even a corrupt stream of consecutive references bounded.
    const MAX_REFERENCES: usize = 1 << 20;
    let writable: Vec<_> = references(data, code).take(MAX_REFERENCES + 1).collect();
    ensure!(
        writable.len() <= MAX_REFERENCES,
        "too many writable references"
    );
    let table = unique(
        writable.windows(CONTROLS.len()).filter_map(|rows| {
            let base = rows[1].1;
            rows.iter()
                .zip(CONTROLS)
                .all(|(row, slot)| row.1 == base + slot)
                .then_some(base)
        }),
        "look-at pose controls",
    )?;
    let uses: Vec<_> = writable
        .iter()
        .filter(|(_, index)| (table..table + 11).contains(index))
        .take(QUADRUPED.len() + HUMAN.len() + CONTROLS.len() + 1)
        .collect();
    ensure!(
        uses.iter()
            .map(|row| row.1 - table)
            .eq(QUADRUPED.into_iter().chain(HUMAN).chain(CONTROLS)),
        "unexpected look-at pose table references"
    );
    let refs = |bytes: &[u8]| -> Result<Vec<_>> {
        let rows: Vec<_> = references(constants, bytes)
            .take(MAX_REFERENCES + 1)
            .map(|(_, i)| i)
            .collect();
        ensure!(rows.len() <= MAX_REFERENCES, "too many constant references");
        Ok(rows)
    };
    // The two eye limit helpers have matching groups of seven constants.
    // The following interpolation helper uses the same threshold as both poses.
    let start = uses[0].0;
    let helpers = refs(&code[start.saturating_sub(16 * 1024)..start])?;
    let eye = unique(
        helpers.windows(15).filter(|r| r[..7] == r[7..14]),
        "paired look-at eye parameters",
    )?;
    let limit = eye[0];
    let threshold = eye[14];
    let human_start = QUADRUPED.len();
    let animal = refs(
        code.get(uses[human_start - 1].0 + 4..uses[human_start].0)
            .context("overlapping look-at parameter references")?,
    )?;
    let last = uses[human_start + HUMAN.len() - 1].0 + 4;
    let human = refs(&code[last..code.len().min(last.saturating_add(2048))])?;
    // Both poses reference the large-angle scale between the same two
    // references to the constant two words beyond the eye limit.
    let scale = |refs: &[usize]| {
        unique(
            refs.windows(3)
                .filter_map(|r| (r[0] == limit + 2 && r[2] == r[0]).then_some(r[1])),
            "look-at angle scale",
        )
    };
    let multiplier = scale(&animal)?;
    ensure!(
        scale(&human)? == multiplier && human.contains(&threshold) && animal.contains(&threshold),
        "inconsistent look-at eye parameters"
    );
    // The target-height computation precedes the paired ramp references.
    // Its other two constants neighbor the neck and interpolation weights.
    let [.., neck_neighbor, blend_neighbor, height] = animal[..] else {
        anyhow::bail!("missing look-at height");
    };
    let neck = neck_neighbor
        .checked_sub(1)
        .context("missing look-at neck weight")?;
    ensure!(
        neck_neighbor == eye[3]
            && blend_neighbor == threshold + 1
            && animal.iter().filter(|&&index| index == neck).count() == 2,
        "inconsistent look-at target references"
    );
    let words: [f32; 11] =
        std::array::from_fn(|i| f32::from_bits(word(&data.bytes, 4 * (table + i))));
    let [limit, threshold, multiplier, neck, target_height_fraction] =
        [limit, threshold, multiplier, neck, height]
            .map(|i| f32::from_bits(word(&constants.bytes, 4 * i)));
    ensure!(
        words[..3].iter().all(|&v| v > 0. && v.is_finite())
            && words[3..10]
                .iter()
                .chain([&multiplier, &neck])
                .all(|&v| v >= 0. && v.is_finite())
            && (0.0..=std::f32::consts::PI).contains(&limit)
            && threshold > 0.
            && threshold <= std::f32::consts::FRAC_PI_2
            && (0.0..=1.).contains(&words[10])
            && (0.0..=1.).contains(&target_height_fraction),
        "invalid look-at pose parameters"
    );
    Ok(PoseRates {
        words,
        extra: [limit, threshold, multiplier, neck],
        target_height_fraction,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic sections have unrelated values and distinct nonzero padding.
    fn fixture(page: u32, prefix: u32) -> (ImageSection, ImageSection, Vec<u8>, PoseRates) {
        let mut data = ImageSection {
            address: page * 4096,
            bytes: vec![0xee; prefix as usize * 4],
        };
        let words = std::array::from_fn(|i| (i + 1) as f32 / 13.);
        data.bytes
            .extend(words.into_iter().flat_map(f32::to_le_bytes));
        let value = |i: u32| (i + 1) as f32 / 47.;
        let constants = ImageSection {
            address: data.address + 8192,
            bytes: (0..42).map(value).flat_map(f32::to_le_bytes).collect(),
        };
        let mut code = Vec::new();
        let mut emit = |base: u32, rows: &[u32]| {
            for &index in rows {
                code.extend([0xff; 4]);
                code.extend((base + 4 * index).to_le_bytes());
            }
        };
        let table = data.address + 4 * prefix;
        let eye = [3, 6, 7, 32, 9, 11, 12];
        emit(constants.address, &eye);
        emit(constants.address, &eye);
        emit(constants.address, &[19]);
        emit(table, &[5, 6, 7, 8, 10, 1, 1, 1]);
        emit(constants.address, &[31, 5, 26, 5, 31, 19, 32, 20, 37]);
        emit(table, &[0, 0, 2, 3, 10, 1, 1, 4, 2, 9, 1]);
        emit(constants.address, &[5, 26, 5, 19]);
        emit(table, &[10, 0, 1, 9, 2, 3, 4]);
        let expected = PoseRates {
            words,
            extra: [3, 19, 26, 31].map(value),
            target_height_fraction: value(37),
        };
        (data, constants, code, expected)
    }

    #[test]
    fn table_and_eye_words_follow_their_relocated_sections() -> Result<()> {
        for (page, prefix) in [(15, 3), (123, 29)] {
            let (data, constants, code, expected) = fixture(page, prefix);
            assert_eq!(read(&data, &constants, &code)?, expected);
        }
        Ok(())
    }

    #[test]
    fn incomplete_or_duplicate_references_cannot_select_a_pose() {
        let (data, mut constants, code, _) = fixture(15, 3);
        for end in 0..code.len() {
            assert!(read(&data, &constants, &code[..end]).is_err());
        }
        assert!(read(&data, &constants, &code.repeat(2)).is_err());
        // Corrupt only one of the two eye helpers, one branch's scale,
        // or one neighbor of the target height.
        for record in [7, 15 + 8 + 2, 15 + 8 + 7] {
            let mut wrong = code.clone();
            wrong[record * 8 + 4] ^= 4;
            assert!(read(&data, &constants, &wrong).is_err());
        }
        constants.bytes.truncate(38 * 4 - 1);
        assert!(read(&data, &constants, &code).is_err());
        let (mut data, constants, code, _) = fixture(15, 3);
        data.bytes.pop();
        assert!(read(&data, &constants, &code).is_err());
    }

    #[test]
    fn invalid_pose_words_and_constants_fail_closed() {
        for (index, invalid) in [(1, 0_f32), (2, f32::NAN), (5, -1.), (10, 1.2)] {
            let (mut data, constants, code, _) = fixture(15, 3);
            let start = (3 + index) * 4;
            data.bytes[start..start + 4].copy_from_slice(&invalid.to_le_bytes());
            assert!(read(&data, &constants, &code).is_err());
        }
        for (index, invalid) in [
            (3, f32::NAN),
            (19, 0.),
            (26, f32::INFINITY),
            (31, -1.),
            (37, 1.2),
        ] {
            let (data, mut constants, code, _) = fixture(15, 3);
            constants.bytes[index * 4..index * 4 + 4].copy_from_slice(&invalid.to_le_bytes());
            assert!(read(&data, &constants, &code).is_err());
        }
    }

    #[test]
    #[ignore = "requires the player's installed PE32 image"]
    fn installed_look_at_pose_rates_resolve_without_running_the_player() -> Result<()> {
        let first = PoseRates::installed()?;
        assert_eq!(first, PoseRates::installed()?);
        assert!(first
            .words
            .into_iter()
            .chain(first.extra)
            .all(f32::is_finite));
        assert!(first.target_height_fraction.is_finite());
        Ok(())
    }
}
