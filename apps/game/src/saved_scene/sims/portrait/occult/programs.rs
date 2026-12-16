//! Resolve named SPKG options through the installed mixed-radix selector
//! tables. Cache only the small set of validated pixel programs.
use super::*;
use std::{io::Read, path::PathBuf, sync::OnceLock};

type Programs = BTreeMap<(PortraitSurface, Change), PortraitProgram>;

pub(super) fn get(surface: PortraitSurface, change: Change) -> Result<PortraitProgram> {
    static TABLE: OnceLock<Programs> = OnceLock::new();
    if TABLE.get().is_none() {
        let root = std::env::var_os("OPENHOOD_GAME_DIR")
            .filter(|p| !p.is_empty())
            .context("missing game installation")?;
        let file = std::fs::File::open(PathBuf::from(root).join("Game/Bin/Shaders_Win32.precomp"))?;
        const LIMIT: u64 = 128 * 1024 * 1024;
        let mut data = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= LIMIT, "oversized shader database");
        let programs = parse(&data).context("invalid installed shader database")?;
        TABLE.get_or_init(|| programs);
    }
    TABLE
        .get()
        .and_then(|table| table.get(&(surface, change)))
        .copied()
        .with_context(|| format!("missing portrait shader {surface:?} {change:?}"))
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
        Change::Ghost => return Some(value),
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

fn parse(data: &[u8]) -> Option<Programs> {
    if data.get(..4)? != b"SPKG"
        || word(data, 4)? != 2
        || data.get(8..12)? != b"SHDB"
        || data.get(16..20)? != b"LINK"
    {
        return None;
    }
    let end = 16usize.checked_add(word(data, 12)? as usize)?;
    let db = data.get(end..)?.strip_prefix(b"SMDB")?;
    let mut links = data.get(24..end)?;
    let count = word(data, 20)? as usize;
    if count > links.len() / 15 {
        return None;
    }
    let mut shaders = Vec::with_capacity(count);
    for _ in 0..count {
        let length = word(links, 3)? as usize;
        shaders.push(links.get(7..)?.get(..length)?);
        links = links.get(7 + length..)?;
    }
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
            let Some(slot) = (word(block, tech + 28)? as usize).checked_sub(1) else {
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
    }
}
