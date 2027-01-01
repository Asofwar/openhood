//! Resolve named SPKG options through the installed mixed-radix selector
//! tables. Cache only the small set of validated pixel programs.
use super::*;
use std::{io::Read, path::PathBuf, sync::OnceLock};

type Programs = BTreeMap<(PortraitSurface, Change), PortraitProgram>;

pub(super) fn get(surface: PortraitSurface, change: Change) -> Result<PortraitProgram> {
    static TABLE: OnceLock<Option<Programs>> = OnceLock::new();
    let table = table(&TABLE, || {
        let root = std::env::var_os("OPENHOOD_GAME_DIR")
            .filter(|p| !p.is_empty())
            .context("missing game installation")?;
        let file = std::fs::File::open(PathBuf::from(root).join("Game/Bin/Shaders_Win32.precomp"))?;
        const LIMIT: u64 = 128 * 1024 * 1024;
        let mut data = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= LIMIT, "oversized shader database");
        Ok(data)
    })?;
    table
        .get(&(surface, change))
        .copied()
        .with_context(|| format!("missing portrait shader {surface:?} {change:?}"))
}

/// Keeps the answer for a database that cannot be understood too, because every
/// portrait asks and the file is large. A file that cannot be read is tried again.
fn table(
    known: &OnceLock<Option<Programs>>,
    read: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<&Programs> {
    if known.get().is_none() {
        let programs = parse(&read()?);
        known.get_or_init(|| programs);
    }
    known
        .get()
        .and_then(Option::as_ref)
        .context("invalid installed shader database")
}

fn word(src: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*src.get(offset..)?.first_chunk()?))
}

fn marker<'a>(src: &'a [u8], tag: &'static [u8; 4]) -> impl Iterator<Item = usize> + 'a {
    src.iter()
        .enumerate()
        .filter_map(move |(i, b)| (*b == tag[0] && src[i..].starts_with(tag)).then_some(i))
}

fn weight(options: &[u8], name: &str) -> Option<u32> {
    let id = name_hash(name).to_le_bytes();
    options.windows(4).enumerate().find_map(|(i, bytes)| {
        if bytes != id
            || word(options, i + 4)? as usize != name.len()
            || !options.get(i + 8..)?.starts_with(name.as_bytes())
        {
            return None;
        }
        word(options, i + 8 + name.len())
    })
}

fn selector(options: &[u8], change: Change) -> Option<u32> {
    let mut value = weight(options, "OPT_THUMBNAIL")
        .unwrap_or_default()
        .checked_add(weight(options, "OPT_INTERIOR").unwrap_or_default())?;
    let option = match change {
        Change::Vampire => "OPT_VAMPIRE",
        Change::Genie => "OPT_GENIE",
        Change::Werewolf => "OPT_WEREWOLF",
        Change::Alien => "OPT_ALIEN",
        Change::Ghost | Change::Living => return Some(value),
    };
    value = value.checked_add(weight(options, option)?)?;
    Some(value)
}

fn surface(hash: u32) -> Option<PortraitSurface> {
    use PortraitSurface::*;
    [
        ("SimSkinThumbnail", Skin),
        ("SimEyes", Eyes),
        ("Ghost", Ghost),
        ("GhostHair", GhostHair),
        ("GhostEyes", GhostEyes),
        ("GhostHorse", GhostHorse),
        ("GhostFur", GhostFur),
    ]
    .into_iter()
    .find_map(|(name, kind)| (name_hash(name) == hash).then_some(kind))
}

/// The pixel program of the pass that follows a technique, zero for none. The
/// coat of a pet is drawn in layers. Its passes carry the settings of the layer
/// before the programs, and the other techniques of a coat only prepare masks.
fn pixel_slot(block: &[u8], tech: usize, kind: PortraitSurface) -> Option<usize> {
    const LAYER: u32 = 16;
    const LAYER_SETTINGS: usize = 20;
    let slot = match (kind, word(block, tech + 20)?) {
        (PortraitSurface::GhostFur, LAYER) => word(block, tech + 28 + LAYER_SETTINGS)?,
        (PortraitSurface::GhostFur, _) => 0,
        _ => word(block, tech + 28)?,
    };
    Some(slot as usize)
}

fn parse(data: &[u8]) -> Option<Programs> {
    let (shaders, db) = oh_formats::shader_constants::links(data)?;
    let db = db.strip_prefix(b"SMDB")?;
    let start = marker(db, b"SBLK").next()?;
    let settings = &db[..start];
    let mut wanted = BTreeMap::new();
    let mut sets = marker(settings, b"SSET").peekable();
    while let Some(offset) = sets.next() {
        let section = settings.get(offset..sets.peek().copied().unwrap_or(start))?;
        let name = section.get(8..)?.get(..word(section, 4)? as usize)?;
        let Some(kind) = surface(name_hash(std::str::from_utf8(name).ok()?)) else {
            continue;
        };
        for change in [
            Change::Ghost,
            Change::Vampire,
            Change::Genie,
            Change::Werewolf,
            Change::Alien,
            Change::Living,
        ] {
            let ghost = !matches!(kind, PortraitSurface::Skin | PortraitSurface::Eyes);
            if ghost != (change == Change::Ghost) {
                continue;
            }
            if let Some(key) = selector(section, change) {
                wanted.insert((kind, key), change);
            }
        }
    }
    let mut table = BTreeMap::new();
    let mut profiles = BTreeMap::new();
    let mut remaining = &db[start..];
    while let Some(i) = marker(remaining, b"SBLK").next() {
        let record = &remaining[i..];
        let length = 16usize.checked_add(word(record, 12)? as usize)?;
        let block = record.get(..length)?;
        remaining = record.get(length..)?;
        let Some(kind) = surface(word(block, 4)?) else {
            continue;
        };
        let profile = word(block, 8)?;
        let first = marker(block, b"TECH").next()?;
        let prefix = first.checked_sub(20)?;
        if !matches!(prefix, 12 | 16) {
            continue;
        }
        let primary = word(block, first + 4)?;
        let mut selected = None;
        for tech in marker(block, b"TECH") {
            if word(block, tech + 4)? == primary {
                let key = word(block, tech.checked_sub(prefix)?)?;
                selected = wanted.get(&(kind, key)).copied();
            }
            let Some(change) = selected else { continue };
            if profiles.get(&(kind, change)).is_some_and(|&p| p >= profile) {
                continue;
            }
            if block.get(tech + 12..tech + 16)? != b"PASS" {
                continue;
            }
            let Some(slot) = pixel_slot(block, tech, kind)?.checked_sub(1) else {
                continue;
            };
            let Some(program) = shaders
                .get(slot)
                .and_then(|row| PortraitProgram::parse(row, kind))
            else {
                continue;
            };
            profiles.insert((kind, change), profile);
            table.insert((kind, change), program);
            selected = None;
        }
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_database_is_read_once_and_a_missing_one_again() {
        let known = OnceLock::new();
        assert!(table(&known, || anyhow::bail!("missing")).is_err());
        let mut reads = 0;
        for _ in 0..2 {
            let broken = table(&known, || {
                reads += 1;
                Ok(vec![0; 64])
            });
            assert!(broken.is_err());
        }
        assert_eq!(reads, 1);
    }

    #[test]
    fn a_coat_takes_the_program_of_its_layers_and_no_mask() {
        let pass = |kind: u32, words: &[u32]| {
            let mut bytes = b"TECH".to_vec();
            bytes.extend([7u32, 1].into_iter().flat_map(u32::to_le_bytes));
            bytes.extend(b"PASS");
            bytes.extend([0, kind].into_iter().flat_map(u32::to_le_bytes));
            bytes.extend(words.iter().copied().flat_map(u32::to_le_bytes));
            bytes
        };
        let mask = pass(0, &[11, 12]);
        let layer = pass(16, &[0, 0, 0, 0, 0, 21, 22]);
        let main = pass(24, &[1, 0, 0, 0, 2, 31, 32]);
        let coat = PortraitSurface::GhostFur;
        assert_eq!(pixel_slot(&mask, 0, coat), Some(0));
        assert_eq!(pixel_slot(&main, 0, coat), Some(0));
        assert_eq!(pixel_slot(&layer, 0, coat), Some(22));
        assert_eq!(pixel_slot(&layer[..50], 0, coat), None);
        assert_eq!(pixel_slot(&mask, 0, PortraitSurface::Skin), Some(12));
    }

    #[test]
    fn named_mixed_radix_options_do_not_depend_on_position_or_alignment() {
        let mut bytes = vec![0];
        for (name, value) in [
            ("OPT_INTERIOR", 7u32),
            ("OPT_VAMPIRE", 35),
            ("OPT_THUMBNAIL", 70),
        ] {
            bytes.extend(name_hash(name).to_le_bytes());
            bytes.extend((name.len() as u32).to_le_bytes());
            bytes.extend(name.as_bytes());
            bytes.extend(value.to_le_bytes());
        }
        assert_eq!(selector(&bytes, Change::Vampire), Some(112));
        assert_eq!(selector(&bytes, Change::Alien), None);
        assert_eq!(selector(&bytes, Change::Ghost), Some(77));
        assert_eq!(selector(&bytes, Change::Living), Some(77));
    }
}
