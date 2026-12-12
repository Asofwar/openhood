//! PE32 resource directories and RIFF ACON mouse cursors.
//! Only the sequential, 32-bit alpha cursor format used by the game is supported.

/// Straight-alpha image with its pointer position in physical pixels.
#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub size: [usize; 2],
    pub hotspot: [i32; 2],
    pub rgba: Vec<u8>,
}

/// A complete animated pointer with a uniform delay in sixtieths of a second.
#[derive(Debug)]
pub struct Animation {
    pub delay: u32,
    pub frames: Vec<Frame>,
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..)?.first_chunk().copied()
}

fn short(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(field(bytes, at)?))
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(field(bytes, at)?))
}

fn span(bytes: &[u8], offset: u32, size: u32) -> Option<&[u8]> {
    bytes.get(offset as usize..)?.get(..size as usize)
}

/// Resolves a numeric resource entry in a directory relative to the resource base.
fn entry(directory: &[u8], id: Option<u16>) -> Option<u32> {
    let names = usize::from(short(directory, 12)?);
    let ids = usize::from(short(directory, 14)?);
    let list = directory.get(16 + names * 8..)?.get(..ids * 8)?;
    let entry = list
        .chunks_exact(8)
        .find(|item| id.map_or(true, |wanted| word(item, 0) == Some(u32::from(wanted))))?;
    word(entry, 4)
}

/// Looks up an RT_ANICURSOR payload by id. Nothing in the PE file is executed.
pub fn resource(file: &[u8], id: u16) -> Option<&[u8]> {
    if !file.starts_with(b"MZ") {
        return None;
    }
    let pe = file.get(word(file, 0x3c)? as usize..)?;
    if !pe.starts_with(b"PE\0\0") {
        return None;
    }
    let header_size = usize::from(short(pe, 20)?);
    let header = pe.get(24..)?.get(..header_size)?;
    if short(header, 0)? != 0x10b || word(header, 92)? < 3 {
        return None;
    }
    let sections = pe
        .get(24 + header_size..)?
        .get(..usize::from(short(pe, 6)?) * 40)?;
    let data = |rva: u32, size: u32| {
        sections.chunks_exact(40).find_map(|section| {
            let offset = rva.checked_sub(word(section, 12)?)?;
            let raw = span(file, word(section, 20)?, word(section, 16)?)?;
            span(raw, offset, size)
        })
    };
    let base = data(word(header, 112)?, word(header, 116)?)?;
    let mut directory = base;
    for key in [21, id] {
        let address = entry(directory, Some(key))?;
        directory = base.get(address.checked_sub(1 << 31)? as usize..)?;
    }
    let record = base.get(entry(directory, None)? as usize..)?;
    data(word(record, 0)?, word(record, 4)?)
}

fn chunk<'a>(remaining: &mut &'a [u8]) -> Option<([u8; 4], &'a [u8])> {
    let tag = field(remaining, 0)?;
    let len = word(remaining, 4)? as usize;
    let (body, rest) = remaining.get(8..)?.split_at_checked(len)?;
    *remaining = rest.get(len & 1..)?;
    Some((tag, body))
}

fn frame(bytes: &[u8]) -> Option<Frame> {
    if !bytes.starts_with(&[0, 0, 2, 0, 1, 0]) {
        return None;
    }
    let width = usize::from(*bytes.get(6)?);
    let height = usize::from(*bytes.get(7)?);
    let hotspot = [i32::from(short(bytes, 10)?), i32::from(short(bytes, 12)?)];
    let dib = span(bytes, word(bytes, 18)?, word(bytes, 14)?)?;
    if width == 0
        || height == 0
        || word(dib, 0)? != 40
        || word(dib, 4)? as usize != width
        || word(dib, 8)? as usize != height * 2
        || short(dib, 12)? != 1
        || short(dib, 14)? != 32
        || word(dib, 16)? != 0
    {
        return None;
    }
    let stride = width * 4;
    let pixels = dib.get(40..)?.get(..stride * height)?;
    // A 32-bit DIB with alpha supplies the colour and coverage. Its AND
    // plane is still part of the image, padded to whole words per row.
    if dib.len() < 40 + pixels.len() + width.div_ceil(32) * 4 * height
        || !pixels.chunks_exact(4).any(|p| p[3] != 0)
    {
        return None;
    }
    let mut rgba = Vec::with_capacity(pixels.len());
    for row in pixels.rchunks_exact(stride) {
        for p in row.chunks_exact(4) {
            rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    Some(Frame {
        size: [width, height],
        hotspot,
        rgba,
    })
}

/// Parses a single RIFF animation. Explicit sequence and rate tables require a
/// different timing model and are rejected instead of playing at a guessed speed.
pub fn parse(bytes: &[u8]) -> Option<Animation> {
    let mut input = bytes;
    let (tag, body) = chunk(&mut input)?;
    if &tag != b"RIFF" {
        return None;
    }
    let mut stream = body.strip_prefix(b"ACON")?;
    let mut header = None;
    let mut icons = None;
    while !stream.is_empty() {
        let (name, item) = chunk(&mut stream)?;
        match &name {
            b"anih" => header = Some(item),
            b"LIST" if item.starts_with(b"fram") => icons = item.get(4..),
            b"rate" | b"seq " => return None,
            _ => {}
        }
    }
    let header = header?;
    let count = word(header, 4)? as usize;
    let delay = word(header, 28)?;
    if word(header, 0)? != 36
        || word(header, 32)? != 1
        || count != word(header, 8)? as usize
        || delay == 0
        || !(1..=256).contains(&count)
    {
        return None;
    }
    let mut icons = icons?;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        let (kind, bytes) = chunk(&mut icons)?;
        if &kind != b"icon" {
            return None;
        }
        frames.push(frame(bytes)?);
    }
    icons.is_empty().then_some(Animation { delay, frames })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn block(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        if body.len() & 1 != 0 {
            out.push(0)
        }
        out
    }

    fn sample() -> Vec<u8> {
        let mut icon = vec![0, 0, 2, 0, 1, 0, 1, 2, 0, 0, 0, 0, 1, 0];
        icon.extend(56u32.to_le_bytes());
        icon.extend(22u32.to_le_bytes());
        icon.extend(
            [40u32, 1, 4, 0x0020_0001, 0, 0, 0, 0, 0, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        icon.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        icon.extend([0; 8]);
        let header: Vec<_> = [36u32, 1, 1, 0, 0, 0, 0, 3, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut frames = b"fram".to_vec();
        frames.extend(block(b"icon", &icon));
        let mut body = b"ACON".to_vec();
        body.extend(block(b"JUNK", &[0]));
        body.extend(block(b"anih", &header));
        body.extend(block(b"LIST", &frames));
        block(b"RIFF", &body)
    }

    #[test]
    fn numeric_resource_traverses_type_id_and_language_in_a_raw_section() {
        let mut file = [0_u8; 384];
        let pe = 64;
        let optional = pe + 24;
        let section = optional + 120;
        let base = 256;
        file[..2].copy_from_slice(b"MZ");
        file[0x3c] = pe as u8;
        file[pe..pe + 2].copy_from_slice(b"PE");
        file[pe + 6] = 1;
        file[pe + 20] = 120;
        file[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        file[optional + 92] = 3;
        for (offset, word) in [
            (optional + 112, 0x1000u32),
            (optional + 116, 128),
            (section + 12, 0x1000),
            (section + 16, 128),
            (section + 20, base as u32),
            (base + 72, 0x1000 + 88),
            (base + 76, 3),
        ] {
            file[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        for (offset, id, child) in [
            (0, 21u32, 1u32 << 31 | 24),
            (24, 103, 1 << 31 | 48),
            (48, 1033, 72),
        ] {
            let entry = base + offset + 16;
            file[entry - 2] = 1;
            file[entry..entry + 4].copy_from_slice(&id.to_le_bytes());
            file[entry + 4..entry + 8].copy_from_slice(&child.to_le_bytes());
        }
        file[base + 88..base + 91].copy_from_slice(b"ani");
        assert_eq!(resource(&file, 103), Some(&b"ani"[..]));
        assert_eq!(resource(&file, 105), None);
        for len in 0..file.len() {
            assert_eq!(resource(&file[..len], 103), None);
        }
        file[base + 23] = 0;
        assert_eq!(resource(&file, 103), None);
    }

    #[test]
    fn sequential_icons_use_dib_order_hotspot_and_jiffies() {
        let bytes = sample();
        let animation = parse(&bytes).unwrap();
        assert_eq!(animation.delay, 3);
        assert_eq!(animation.frames[0].hotspot, [0, 1]);
        assert_eq!(animation.frames[0].rgba, [7, 6, 5, 8, 3, 2, 1, 4]);
        for len in 0..bytes.len() {
            assert!(parse(&bytes[..len]).is_none());
        }
    }

    #[test]
    #[ignore = "requires the installed Windows cursor resources"]
    fn installed_animated_cursors_decode() {
        let path = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap())
            .join("Game/Bin/TS3W.exe");
        let bytes = std::fs::read(path).unwrap();
        for (id, n, delay) in [(103, 8, 5), (105, 7, 3)] {
            let animation = parse(resource(&bytes, id).unwrap()).unwrap();
            assert_eq!((animation.frames.len(), animation.delay), (n, delay));
            assert!(animation.frames.iter().all(|f| f.size == [32; 2]));
        }
    }

    proptest! {
        #[test]
        fn corrupt_containers_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..4096), id in any::<u16>(), change in any::<usize>()) {
            let _ = resource(&bytes,id);
            let _ = parse(&bytes);
            let mut case = sample();
            let at = change % case.len();
            case[at] ^= id as u8;
            let _ = parse(&case);
        }
    }
}
