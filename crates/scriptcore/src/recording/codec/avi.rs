//! RIFF AVI 1.0 with one indexed video stream and optional PCM/DVI stereo.
use super::{
    adpcm::{DVI_BYTES, DVI_SAMPLES},
    Encoding, Format, Frame,
};
use anyhow::{ensure, Context, Result};
use image::{
    codecs::jpeg::{JpegDecoder, JpegEncoder},
    DynamicImage, ExtendedColorType, ImageDecoder,
};
use std::io::{Cursor, Seek, Write};

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().flat_map(|v| v.to_le_bytes()));
}

fn chunk(bytes: &mut Vec<u8>, id: &[u8; 4], value: &[u8]) {
    bytes.extend(id);
    bytes.extend((value.len() as u32).to_le_bytes());
    bytes.extend(value);
    if value.len() % 2 != 0 {
        bytes.push(0);
    }
}

fn header(format: &Format, frames: u32, movi_len: u32, riff_len: u32) -> Result<Vec<u8>> {
    let [width, height] = format.size;
    let rate = (format.fps * 1000.).round() as u32;
    let audio = format.sample_rate;
    let (block, samples) = if format.adpcm {
        (DVI_BYTES, DVI_SAMPLES)
    } else {
        (4, 1)
    };
    let bytes_per_second = audio * block / samples;
    let compressed = matches!(format.encoding, Encoding::Mjpeg | Encoding::Vp6Avi);
    let depth = if format.encoding == Encoding::Rgb32 {
        32
    } else {
        24
    };
    let buffer = (width * (depth / 8)).next_multiple_of(4) * height;
    let handler = format.handler;
    let mut avih = Vec::new();
    words(
        &mut avih,
        &[
            (1_000_000. / format.fps).round() as u32,
            (f64::from(buffer) * format.fps + f64::from(bytes_per_second)) as u32,
            0,
            if audio == 0 { 0x10 } else { 0x110 },
            frames,
            0,
            1 + u32::from(audio != 0),
            buffer,
            width,
            height,
            0,
            0,
            0,
            0,
        ],
    );
    let mut hdrl = b"hdrl".to_vec();
    chunk(&mut hdrl, b"avih", &avih);

    let mut video = b"strl".to_vec();
    let mut info = b"vids".to_vec();
    info.extend(handler);
    words(
        &mut info,
        &[
            0,
            0,
            0,
            1000,
            rate,
            0,
            frames,
            buffer,
            u32::MAX,
            0,
            0,
            width | (height << 16),
        ],
    );
    chunk(&mut video, b"strh", &info);
    let mut bitmap = Vec::new();
    words(
        &mut bitmap,
        &[
            40,
            width,
            height,
            1 | depth << 16,
            if compressed {
                u32::from_le_bytes(handler)
            } else {
                0
            },
            buffer,
            0,
            0,
            0,
            0,
        ],
    );
    chunk(&mut video, b"strf", &bitmap);
    chunk(&mut hdrl, b"LIST", &video);
    if audio != 0 {
        let mut sound = b"strl".to_vec();
        let mut info = b"auds".to_vec();
        words(
            &mut info,
            &[
                0,
                0,
                0,
                0,
                block,
                bytes_per_second,
                0,
                u32::try_from(format.samples(frames).div_ceil(u64::from(samples)))?,
                ((f64::from(audio) / format.fps).ceil() as u32).div_ceil(samples) * block,
                u32::MAX,
                block,
                0,
                0,
            ],
        );
        chunk(&mut sound, b"strh", &info);
        let mut wave = Vec::new();
        let (tag, bits) = if format.adpcm { (0x11, 4) } else { (1, 16) };
        words(
            &mut wave,
            &[
                tag | (2 << 16),
                audio,
                bytes_per_second,
                block | (bits << 16),
            ],
        );
        if format.adpcm {
            // WAVEFORMATEX.cbSize followed by IMAADPCMWAVEFORMAT.wSamplesPerBlock.
            words(&mut wave, &[2 | DVI_SAMPLES << 16]);
        }
        chunk(&mut sound, b"strf", &wave);
        chunk(&mut hdrl, b"LIST", &sound);
    }
    let mut result = b"RIFF".to_vec();
    result.extend(riff_len.to_le_bytes());
    result.extend(b"AVI ");
    chunk(&mut result, b"LIST", &hdrl);
    result.extend(b"LIST");
    result.extend(movi_len.to_le_bytes());
    result.extend(b"movi");
    Ok(result)
}

pub(super) struct Index {
    entries: Vec<u8>,
    position: u32,
    header_size: u32,
}

impl Index {
    pub(super) fn begin(out: &mut impl Write, format: &Format) -> Result<Self> {
        let initial = header(format, 0, 4, 0)?;
        out.write_all(&initial)?;
        Ok(Self {
            entries: Vec::new(),
            position: 4,
            header_size: initial.len() as u32,
        })
    }

    fn packet(&mut self, out: &mut impl Write, tag: &[u8; 4], data: &[u8]) -> Result<()> {
        let length = u32::try_from(data.len())?;
        let padded = length
            .checked_add(length % 2)
            .context("AVI packet too large")?;
        let next = self
            .position
            .checked_add(8)
            .and_then(|pos| pos.checked_add(padded))
            .context("AVI 1.0 frame limit exceeded")?;
        ensure!(
            u64::from(next) + self.entries.len() as u64 + u64::from(self.header_size) + 24
                <= u64::from(u32::MAX),
            "AVI 1.0 size limit exceeded"
        );
        out.write_all(tag)?;
        out.write_all(&length.to_le_bytes())?;
        out.write_all(data)?;
        if padded != length {
            out.write_all(&[0])?
        }
        self.entries.extend(tag);
        words(&mut self.entries, &[0x10, self.position, length]);
        self.position = next;
        Ok(())
    }

    pub(super) fn append(
        &mut self,
        out: &mut impl Write,
        encoding: Encoding,
        picture: &[u8],
    ) -> Result<()> {
        self.packet(
            out,
            if matches!(encoding, Encoding::Mjpeg | Encoding::Vp6Avi) {
                b"00dc"
            } else {
                b"00db"
            },
            picture,
        )
    }

    pub(super) fn sound(&mut self, out: &mut impl Write, data: &[u8]) -> Result<()> {
        self.packet(out, b"01wb", data)
    }

    pub(super) fn finish(
        self,
        out: &mut (impl Write + Seek),
        format: &Format,
        frames: u32,
    ) -> Result<()> {
        out.write_all(b"idx1")?;
        out.write_all(&u32::try_from(self.entries.len())?.to_le_bytes())?;
        out.write_all(&self.entries)?;
        let file_len = out.stream_position()?;
        let riff = u32::try_from(file_len.checked_sub(8).context("short AVI file")?)?;
        out.rewind()?;
        out.write_all(&header(format, frames, self.position, riff)?)?;
        Ok(())
    }
}

pub(super) fn picture(format: &Format, rgba: &[u8], quality: u8) -> Result<Vec<u8>> {
    let [w, h] = format.size;
    if format.encoding == Encoding::Mjpeg {
        let rgb: Vec<u8> = rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut encoded = Vec::new();
        JpegEncoder::new_with_quality(&mut encoded, quality).encode(
            &rgb,
            w,
            h,
            ExtendedColorType::Rgb8,
        )?;
        return Ok(encoded);
    }
    let step = if format.encoding == Encoding::Rgb32 {
        4
    } else {
        3
    };
    let pitch = (w as usize * step).next_multiple_of(4);
    let mut dib = vec![0; pitch * h as usize];
    for (src, dst) in rgba
        .chunks_exact(w as usize * 4)
        .rev()
        .zip(dib.chunks_exact_mut(pitch))
    {
        for (pixel, out) in src.chunks_exact(4).zip(dst.chunks_exact_mut(step)) {
            out[..3].copy_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            if step == 4 {
                out[3] = 255;
            }
        }
    }
    Ok(dib)
}

fn le(data: &[u8], start: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(start..start + 4)?.try_into().ok()?,
    ))
}

/// Bounded traversal; only the known LIST levels are ever entered.
fn chunks(mut bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let id = bytes.get(..4)?;
        let size = usize::try_from(le(bytes, 4)?).ok()?;
        let end = 8usize.checked_add(size)?;
        let payload = bytes.get(8..end)?;
        bytes = bytes.get(end.checked_add(size % 2)?..)?;
        Some((id, payload))
    })
}

fn find<'a>(bytes: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    chunks(bytes).find_map(|(id, p)| (id == name).then_some(p))
}

fn list<'a>(bytes: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    chunks(bytes).find_map(|(id, data)| {
        if id == b"LIST" {
            data.strip_prefix(name)
        } else {
            None
        }
    })
}

fn body(bytes: &[u8]) -> Option<&[u8]> {
    let length = usize::try_from(le(bytes, 4)?).ok()?;
    bytes
        .get(8..8usize.checked_add(length)?)?
        .strip_prefix(b"AVI ")
}

pub(super) fn vp6_info(bytes: &[u8]) -> Option<super::StreamInfo> {
    let body = body(bytes)?;
    let hdrl = list(body, b"hdrl")?;
    let (info, bitmap) = chunks(hdrl).find_map(|(id, data)| {
        let stream = (id == b"LIST").then_some(data)?.strip_prefix(b"strl")?;
        let info = find(stream, b"strh")?;
        info.starts_with(b"vids")
            .then_some((info, find(stream, b"strf")?))
    })?;
    let vp6 = |tag: &[u8]| {
        [b"VP60", b"VP61", b"VP62", b"VP6F", b"VP6A"]
            .iter()
            .any(|id| tag.eq_ignore_ascii_case(*id))
    };
    if !vp6(info.get(4..8)?) && !vp6(bitmap.get(16..20)?) {
        return None;
    }
    let width = le(bitmap, 4)?;
    let height = (le(bitmap, 8)? as i32).unsigned_abs();
    let scale = f64::from(le(info, 20)?);
    let rate = f64::from(le(info, 24)?);
    let frames = match le(info, 32)? {
        0 => le(find(hdrl, b"avih")?, 16)?,
        n => n,
    };
    let fps = rate / scale;
    let duration = (1000. * f64::from(frames) / fps).round() as u64;
    Some(("avi", width, height, fps, duration))
}

pub(super) fn decode(bytes: &[u8], ms: u64) -> Option<(Frame, u64)> {
    let body = body(bytes)?;
    let hdrl = list(body, b"hdrl")?;
    let video = list(hdrl, b"strl")?;
    let info = find(video, b"strh")?;
    if !info.starts_with(b"vids") {
        return None;
    }
    let (scale, rate, frames) = (le(info, 20)?, le(info, 24)?, le(info, 32)?);
    if scale == 0 || rate == 0 || frames == 0 {
        return None;
    }
    let step = u128::from(scale) * 1000;
    let duration = (u128::from(frames) * step).div_ceil(u128::from(rate));
    let duration = u64::try_from(duration).ok()?;
    let index = ((u128::from(ms) * u128::from(rate) / step).min(u128::from(frames - 1))) as usize;
    let bitmap = find(video, b"strf")?;
    let (w, h) = (le(bitmap, 4)?, le(bitmap, 8)?);
    if !(1..4096).contains(&w) || !(1..4096).contains(&h) {
        return None;
    }
    let mut samples =
        chunks(list(body, b"movi")?).filter(|(id, _)| *id == b"00dc" || *id == b"00db");
    let (_, data) = samples.nth(index)?;
    let compression = le(bitmap, 16)?;
    let rgba = if compression == u32::from_le_bytes(*b"MJPG") {
        let decoder = JpegDecoder::new(Cursor::new(data)).ok()?;
        if decoder.dimensions() != (w, h) {
            return None;
        }
        DynamicImage::from_decoder(decoder)
            .ok()?
            .into_rgba8()
            .into_raw()
    } else {
        if compression != 0 {
            return None;
        }
        let pixel = match le(bitmap, 12)? >> 16 {
            24 => 3,
            32 => 4,
            _ => return None,
        };
        let pitch = (w as usize * pixel).next_multiple_of(4);
        let rows = data.get(..pitch * h as usize)?.chunks_exact(pitch).rev();
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for row in rows {
            for p in row.chunks_exact(pixel).take(w as usize) {
                rgba.extend([p[2], p[1], p[0], 255]);
            }
        }
        rgba
    };
    Some((
        Frame {
            width: w,
            height: h,
            rgba,
        },
        duration,
    ))
}
