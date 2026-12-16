//! Flash Video with VP6 or ScreenVideo keyframes.
use super::{Format, Frame};
use anyhow::{ensure, Result};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use std::io::{Read, Write};

const TILE: usize = 64;

fn tag(out: &mut impl Write, kind: u8, ms: u32, data: &[u8]) -> Result<()> {
    ensure!(data.len() < (1 << 24), "FLV packet exceeds 24-bit size");
    let length = data.len() as u32;
    out.write_all(&[kind])?;
    out.write_all(&length.to_be_bytes()[1..])?;
    out.write_all(&ms.to_be_bytes()[1..])?;
    out.write_all(&[(ms >> 24) as u8, 0, 0, 0])?;
    out.write_all(data)?;
    out.write_all(&(length + 11).to_be_bytes())?;
    Ok(())
}

pub(super) fn header(out: &mut impl Write, format: &Format, frames: u32) -> Result<()> {
    let sound = format.sample_rate != 0;
    out.write_all(b"FLV\x01")?;
    out.write_all(&[if sound { 5 } else { 1 }])?;
    out.write_all(&9u32.to_be_bytes())?;
    out.write_all(&0u32.to_be_bytes())?;
    let mut script = b"\x02\x00\x0aonMetaData\x08".to_vec();
    script.extend((if sound { 6u32 } else { 5 }).to_be_bytes());
    let mut field = |name: &str, value: f64| {
        script.extend((name.len() as u16).to_be_bytes());
        script.extend(name.as_bytes());
        script.push(0);
        script.extend(value.to_be_bytes());
    };
    field("duration", f64::from(frames) / format.fps);
    field("width", f64::from(format.size[0]));
    field("height", f64::from(format.size[1]));
    field("framerate", format.fps);
    field("videocodecid", if format.encoding.vp6() { 4. } else { 3. });
    if sound {
        field("audiocodecid", if format.adpcm { 1. } else { 3. });
    }
    script.extend([0, 0, 9]);
    tag(out, 18, 0, &script)
}

pub(super) fn picture(size: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>> {
    let [width, height] = size.map(|n| n as usize);
    // Keyframe, ScreenVideo. Each dimension has four high tile-size bits.
    let mut data = vec![0x13];
    for n in [width, height] {
        data.extend((((TILE / 16 - 1) << 12 | n) as u16).to_be_bytes());
    }
    let mut raw = Vec::with_capacity(TILE * TILE * 3);
    for bottom in (0..height).step_by(TILE) {
        for x in (0..width).step_by(TILE) {
            raw.clear();
            let count = TILE.min(width - x);
            for y in bottom..(bottom + TILE).min(height) {
                let start = ((height - 1 - y) * width + x) * 4;
                for p in rgba[start..start + count * 4].chunks_exact(4) {
                    raw.extend([p[2], p[1], p[0]]);
                }
            }
            let pos = data.len();
            data.extend([0, 0]);
            let mut encoder = ZlibEncoder::new(&mut data, Compression::fast());
            encoder.write_all(&raw)?;
            encoder.finish()?;
            let len = u16::try_from(data.len() - pos - 2)?;
            data[pos..pos + 2].copy_from_slice(&len.to_be_bytes());
        }
    }
    Ok(data)
}

pub(super) fn append(out: &mut impl Write, ms: u32, picture: &[u8]) -> Result<()> {
    tag(out, 9, ms, picture)
}

pub(super) fn sound(out: &mut impl Write, ms: u32, data: &[u8], adpcm: bool) -> Result<()> {
    // 44.1 kHz stereo, 16 bits. Format 1 is Flash ADPCM and 3 is PCM LE.
    let mut audio = Vec::with_capacity(data.len() + 1);
    audio.push(if adpcm { 0x1f } else { 0x3f });
    audio.extend(data);
    tag(out, 8, ms, &audio)
}

fn take<'a>(bytes: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (value, tail) = bytes.split_at_checked(length)?;
    *bytes = tail;
    Some(value)
}

fn next16(data: &mut &[u8]) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(
        take(data, 2)?.try_into().ok()?,
    )))
}

fn read_image(mut data: &[u8]) -> Option<Frame> {
    let (w, h) = (next16(&mut data)?, next16(&mut data)?);
    let (width, height) = (w & 0xfff, h & 0xfff);
    let (tw, th) = (((w >> 12) + 1) * 16, ((h >> 12) + 1) * 16);
    if width == 0 || height == 0 {
        return None;
    }
    let blocks = width.div_ceil(tw) * height.div_ceil(th);
    if data.len() < blocks * 3 {
        return None;
    }
    let mut rgba = vec![0; width * height * 4];
    let mut tile = Vec::new();
    for bottom in (0..height).step_by(th) {
        for x in (0..width).step_by(tw) {
            let len = next16(&mut data)?;
            let packet = take(&mut data, len)?;
            let count = tw.min(width - x);
            let size = count * th.min(height - bottom) * 3;
            tile.clear();
            ZlibDecoder::new(packet)
                .take(size as u64 + 1)
                .read_to_end(&mut tile)
                .ok()?;
            if tile.len() != size {
                return None;
            }
            for (row, pixels) in tile.chunks_exact(count * 3).enumerate() {
                let start = ((height - 1 - bottom - row) * width + x) * 4;
                let dest = &mut rgba[start..start + count * 4];
                for (dst, src) in dest.chunks_exact_mut(4).zip(pixels.chunks_exact(3)) {
                    dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
                }
            }
        }
    }
    Some(Frame {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

fn metadata(payload: &[u8], name: &[u8]) -> Option<f64> {
    let mut values = payload.strip_prefix(b"\x02\x00\x0aonMetaData")?;
    match take(&mut values, 1)?[0] {
        8 => {
            take(&mut values, 4)?;
        } // AMF mixed array, count is advisory.
        3 => {} // AMF object.
        _ => return None,
    }
    while !values.is_empty() {
        let len = next16(&mut values)?;
        let key = take(&mut values, len)?;
        match take(&mut values, 1)?[0] {
            0 => {
                let value = f64::from_be_bytes(take(&mut values, 8)?.try_into().ok()?);
                if key == name && value.is_finite() && value > 0. {
                    return Some(value);
                }
            }
            1 => {
                take(&mut values, 1)?;
            }
            2 => {
                let len = next16(&mut values)?;
                take(&mut values, len)?;
            }
            5 | 6 => {}
            _ => return None,
        }
    }
    None
}

fn duration(payload: &[u8]) -> Option<u64> {
    Some((metadata(payload, b"duration")? * 1000.).round() as u64)
}

fn packets(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(3) != Some(&1) {
        return None;
    }
    let start = usize::try_from(u32::from_be_bytes(bytes.get(5..9)?.try_into().ok()?)).ok()?;
    if start < 9 {
        return None;
    }
    bytes.get(start.checked_add(4)?..)
}

fn packet<'a>(data: &mut &'a [u8]) -> Option<(u8, u64, &'a [u8])> {
    let header = take(data, 11)?;
    let size = u32::from_be_bytes([0, header[1], header[2], header[3]]);
    let ms = u64::from(u32::from_be_bytes([
        header[7], header[4], header[5], header[6],
    ]));
    let payload = take(data, size as usize)?;
    if take(data, 4)? != (size + 11).to_be_bytes() {
        return None;
    }
    Some((header[0], ms, payload))
}

fn vp6_size(data: &[u8]) -> Option<[u32; 2]> {
    let adjust = *data.get(1)?;
    let frame = data.get(if data[0] & 15 == 5 { 5 } else { 2 }..)?;
    let flags = *frame.first()?;
    if flags & 0x80 != 0 {
        return None;
    }
    // An offset precedes the macroblock dimensions in separated partitions.
    let start = if flags & 1 != 0 || frame.get(1)? & 6 == 0 {
        4
    } else {
        2
    };
    let height = u32::from(*frame.get(start)?) * 16;
    let width = u32::from(*frame.get(start + 1)?) * 16;
    Some([
        width.checked_sub(u32::from(adjust >> 4))?,
        height.checked_sub(u32::from(adjust & 15))?,
    ])
}

pub(super) fn vp6_info(bytes: &[u8]) -> Option<super::StreamInfo> {
    let mut data = packets(bytes)?;
    let (mut duration_ms, mut framerate, mut dimensions) = (None, None, None);
    let (mut first, mut last, mut count) = (None, 0, 0u64);
    while !data.is_empty() {
        let (kind, ms, payload) = packet(&mut data)?;
        match kind {
            18 => {
                duration_ms = duration(payload).or(duration_ms);
                framerate = metadata(payload, b"framerate").or(framerate);
            }
            9 => {
                let tag = *payload.first()?;
                if !matches!(tag & 15, 4 | 5) {
                    return None;
                }
                if tag >> 4 == 5 {
                    continue;
                }
                if tag >> 4 == 1 && dimensions.is_none() {
                    dimensions = vp6_size(payload);
                }
                first.get_or_insert(ms);
                last = ms;
                count += 1;
                if dimensions.is_some() && duration_ms.is_some() && framerate.is_some() {
                    break;
                }
            }
            _ => {}
        }
    }
    let [width, height] = dimensions?;
    let elapsed = last.checked_sub(first?)?;
    let fps = framerate.or_else(|| {
        if count > 1 && elapsed != 0 {
            Some((count - 1) as f64 * 1000. / elapsed as f64)
        } else {
            Some(count as f64 * 1000. / duration_ms? as f64)
        }
    })?;
    let ms = duration_ms.unwrap_or_else(|| last.saturating_add((1000. / fps).round() as u64));
    Some(("flv", width, height, fps, ms))
}

pub(super) fn decode(bytes: &[u8], time_ms: u64) -> Option<(Frame, u64)> {
    let mut data = packets(bytes)?;
    let mut duration_ms = None;
    let mut selected = None;
    let mut last: Option<u64> = None;
    let mut period = 1;
    while !data.is_empty() {
        let (kind, ms, payload) = packet(&mut data)?;
        match kind {
            18 => duration_ms = duration(payload).or(duration_ms),
            9 if payload.first() == Some(&0x13) => {
                if let Some(previous) = last {
                    period = ms.checked_sub(previous)?.max(1);
                }
                last = Some(ms);
                if selected.is_none() || ms <= time_ms {
                    selected = payload.get(1..);
                }
                if ms > time_ms && duration_ms.is_some() {
                    break;
                }
            }
            _ => {}
        }
    }
    let actual = duration_ms.unwrap_or(last?.checked_add(period)?);
    Some((read_image(selected?)?, actual))
}
