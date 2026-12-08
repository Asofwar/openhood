use thiserror::Error;

mod blocks;

const HEADER_LEN: usize = 128;
const MAX_RGBA_BYTES: usize = 256 * 1024 * 1024;
const DDSD_PITCH: u32 = 0x8;
const DDPF_FOURCC: u32 = 0x4;
const DDSCAPS2_CUBE: u32 = 0x200;
const DDSCAPS2_FACES: u32 = 0xfc00;
const DDSCAPS2_VOLUME: u32 = 0x20_0000;

/// Storage layout of a DDS texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Format {
    /// DXT1, eight bytes per 4×4 block.
    Bc1,
    /// DXT3, explicit four-bit alpha.
    Bc2,
    /// DXT5, interpolated alpha.
    Bc3,
    /// Four unsigned eight-bit components in RGBA order.
    Rgba8,
    /// Four unsigned eight-bit components in BGRA order.
    Bgra8,
    /// BGR with an unused fourth byte.
    Bgrx8,
    /// One unsigned eight-bit luminance component.
    L8,
    /// Eight-bit luminance followed by eight-bit alpha.
    La8,
    /// Two signed eight-bit bump-map components.
    V8U8,
    /// Four signed eight-bit bump-map components.
    Q8W8V8U8,
    /// Four little-endian binary16 components in RGBA order.
    Rgba16Float,
}

impl Format {
    fn block_bytes(self) -> Option<usize> {
        match self {
            Self::Bc1 => Some(8),
            Self::Bc2 | Self::Bc3 => Some(16),
            _ => None,
        }
    }

    fn pixel_bytes(self) -> usize {
        match self {
            Self::L8 => 1,
            Self::La8 | Self::V8U8 => 2,
            Self::Rgba16Float => 8,
            _ => 4,
        }
    }
}

/// Borrowed bytes and dimensions for one mip level of one DDS face.
#[derive(Debug)]
pub struct Mip<'a> {
    width: u32,
    height: u32,
    pitch: usize,
    data: &'a [u8],
}

impl<'a> Mip<'a> {
    /// Returns the level width and height in pixels.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the byte stride between rows of pixels or compressed blocks.
    pub fn row_pitch(&self) -> usize {
        self.pitch
    }

    /// Returns the original on-disk bytes for this mip level.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }
}

/// A parsed DDS texture. Mip payloads borrow the input and remain in their native format.
#[derive(Debug)]
pub struct Texture<'a> {
    format: Format,
    levels: usize,
    mips: Vec<Mip<'a>>,
}

impl<'a> Texture<'a> {
    /// Returns the native pixel or block storage format.
    pub fn format(&self) -> Format {
        self.format
    }

    /// Returns the mip chain of the first or only face.
    pub fn mips(&self) -> &[Mip<'a>] {
        &self.mips[..self.levels]
    }

    /// Returns the number of faces in the texture.
    pub fn face_count(&self) -> usize {
        self.mips.len() / self.levels
    }

    /// Returns the mip chain of a face by its on-disk ordinal.
    pub fn face_mips(&self, face: usize) -> Option<&[Mip<'a>]> {
        (face < self.face_count()).then(|| {
            let start = face * self.levels;
            &self.mips[start..start + self.levels]
        })
    }

    /// Decodes one mip of the first face as tightly packed RGBA8 for previews.
    pub fn to_rgba8(&self, mip: usize) -> Result<Vec<u8>, Error> {
        self.to_rgba8_face(0, mip)
    }

    /// Decodes a mip of the face at the given zero-based storage ordinal as tightly packed RGBA8.
    pub fn to_rgba8_face(&self, face: usize, mip: usize) -> Result<Vec<u8>, Error> {
        let level = self
            .face_mips(face)
            .ok_or(Error::Face(face))?
            .get(mip)
            .ok_or(Error::Mip(mip))?;
        let width = level.width as usize;
        let height = level.height as usize;
        let size = width
            .checked_mul(height)
            .and_then(|count| count.checked_mul(4))
            .filter(|&bytes| bytes <= MAX_RGBA_BYTES)
            .ok_or(Error::Size)?;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(size).map_err(|_| Error::Size)?;
        if let Some(block_bytes) = self.format.block_bytes() {
            rgba.resize(size, 0);
            blocks::decode(
                self.format,
                level.data,
                block_bytes,
                width,
                height,
                &mut rgba,
            );
        } else {
            let stride = self.format.pixel_bytes();
            for row in level.data.chunks_exact(level.pitch) {
                for pixel in row[..width * stride].chunks_exact(stride) {
                    rgba.extend_from_slice(&unpack_pixel(self.format, pixel));
                }
            }
        }
        Ok(rgba)
    }
}

/// Failure to parse or preview a texture.
#[derive(Debug, Error)]
pub enum Error {
    /// The package contains a one-byte placeholder rather than a texture.
    #[error("empty texture placeholder")]
    Placeholder,
    /// The header is not a DDS header.
    #[error("invalid DDS signature or header size")]
    Header,
    /// A header or mip payload extends past the input.
    #[error("truncated DDS data")]
    Truncated,
    /// The dimensions or decoded allocation exceed supported limits.
    #[error("invalid or excessive texture dimensions or size")]
    Size,
    /// The requested storage format is unsupported.
    #[error(
        "unsupported DDS pixel format (flags {flags:#x}, FourCC {fourcc:#010x}, depth {bits})"
    )]
    PixelFormat {
        /// Flags from DDS_PIXELFORMAT.
        flags: u32,
        /// FourCC or legacy format code.
        fourcc: u32,
        /// Pixel depth from DDS_PIXELFORMAT.
        bits: u32,
    },
    /// The volume or cubemap header cannot be represented by this reader.
    #[error("unsupported DDS surface layout ({0:#x})")]
    Layout(u32),
    /// The header specifies more mip levels than the dimensions allow.
    #[error("invalid DDS mip count {count}, maximum is {max}")]
    MipCount {
        /// Mip count from the header.
        count: u32,
        /// Maximum number of levels down to one pixel.
        max: u32,
    },
    /// The caller selected a nonexistent face.
    #[error("face {0} does not exist")]
    Face(usize),
    /// The caller selected a nonexistent mip.
    #[error("mip {0} does not exist")]
    Mip(usize),
}

/// Parses the legacy DDS header and borrows each native mip payload.
pub fn parse(input: &[u8]) -> Result<Texture<'_>, Error> {
    if input == [0] {
        return Err(Error::Placeholder);
    }
    let (header, mut data) = input
        .split_first_chunk::<HEADER_LEN>()
        .ok_or(Error::Truncated)?;
    let word = |offset: usize| {
        u32::from_le_bytes([
            header[offset],
            header[offset + 1],
            header[offset + 2],
            header[offset + 3],
        ])
    };
    if !header.starts_with(b"DDS ") || word(4) != 124 || word(76) != 32 {
        return Err(Error::Header);
    }
    let flags = word(8);
    let height = word(12);
    let width = word(16);
    if width == 0 || height == 0 {
        return Err(Error::Size);
    }
    let pitch = word(20) as usize;
    let levels = word(28).max(1);
    let max = u32::BITS - width.max(height).leading_zeros();
    if levels > max {
        return Err(Error::MipCount { count: levels, max });
    }

    let caps2 = word(112);
    if caps2 & DDSCAPS2_VOLUME != 0 {
        return Err(Error::Layout(caps2));
    }
    let faces = if caps2 & DDSCAPS2_CUBE != 0 {
        let count = (caps2 & DDSCAPS2_FACES).count_ones();
        if count == 0 {
            return Err(Error::Layout(caps2));
        }
        count
    } else {
        1
    };

    let format = pixel_format(
        word(80),
        word(84),
        word(88),
        [word(92), word(96), word(100), word(104)],
    )?;
    let mut mips = Vec::with_capacity((faces * levels) as usize);
    for _ in 0..faces {
        for mip in 0..levels {
            let width = (width >> mip).max(1);
            let height = (height >> mip).max(1);
            let (row_pitch, rows) = if let Some(block_bytes) = format.block_bytes() {
                (
                    (width.div_ceil(4) as usize)
                        .checked_mul(block_bytes)
                        .ok_or(Error::Size)?,
                    height.div_ceil(4),
                )
            } else {
                let packed = (width as usize)
                    .checked_mul(format.pixel_bytes())
                    .ok_or(Error::Size)?;
                let stride = if mip == 0 && flags & DDSD_PITCH != 0 {
                    pitch.max(packed)
                } else {
                    packed
                };
                (stride, height)
            };
            let size = row_pitch.checked_mul(rows as usize).ok_or(Error::Size)?;
            let (payload, tail) = data.split_at_checked(size).ok_or(Error::Truncated)?;
            mips.push(Mip {
                width,
                height,
                pitch: row_pitch,
                data: payload,
            });
            data = tail;
        }
    }
    Ok(Texture {
        format,
        levels: levels as usize,
        mips,
    })
}

fn pixel_format(flags: u32, fourcc: u32, bits: u32, masks: [u32; 4]) -> Result<Format, Error> {
    let format = if flags & DDPF_FOURCC != 0 {
        match &fourcc.to_le_bytes() {
            b"DXT1" => Some(Format::Bc1),
            b"DXT3" => Some(Format::Bc2),
            b"DXT5" => Some(Format::Bc3),
            [113, 0, 0, 0] => Some(Format::Rgba16Float),
            _ => None,
        }
    } else {
        match (bits, masks) {
            (32, [0xff, 0xff00, 0xff0000, 0xff000000]) if flags & 0x80000 != 0 => {
                Some(Format::Q8W8V8U8)
            }
            (16, [0xff, 0xff00, 0, 0]) if flags & 0x80000 != 0 => Some(Format::V8U8),
            (32, [0xff, 0xff00, 0xff0000, 0xff000000]) => Some(Format::Rgba8),
            (32, [0xff0000, 0xff00, 0xff, 0xff000000]) => Some(Format::Bgra8),
            (32, [0xff0000, 0xff00, 0xff, 0]) => Some(Format::Bgrx8),
            (8, [0xff, 0, 0, 0]) if flags & 0x20000 != 0 => Some(Format::L8),
            (16, [0xff, 0, 0, 0xff00]) if flags & 0x20000 != 0 => Some(Format::La8),
            _ => None,
        }
    };
    format.ok_or(Error::PixelFormat {
        flags,
        fourcc,
        bits,
    })
}

fn unpack_pixel(format: Format, pixel: &[u8]) -> [u8; 4] {
    match format {
        Format::Rgba8 => [pixel[0], pixel[1], pixel[2], pixel[3]],
        Format::Bgra8 => [pixel[2], pixel[1], pixel[0], pixel[3]],
        Format::Bgrx8 => [pixel[2], pixel[1], pixel[0], 255],
        Format::L8 => [pixel[0], pixel[0], pixel[0], 255],
        Format::La8 => [pixel[0], pixel[0], pixel[0], pixel[1]],
        Format::V8U8 => [pixel[0] ^ 128, pixel[1] ^ 128, 128, 255],
        Format::Q8W8V8U8 => [
            pixel[0] ^ 128,
            pixel[1] ^ 128,
            pixel[2] ^ 128,
            pixel[3] ^ 128,
        ],
        Format::Rgba16Float => std::array::from_fn(|channel| {
            let offset = channel * 2;
            let value = half::f16::from_le_bytes([pixel[offset], pixel[offset + 1]]);
            (value.to_f32().clamp(0.0, 1.0) * 255.0).round() as u8
        }),
        Format::Bc1 | Format::Bc2 | Format::Bc3 => {
            unreachable!("compressed textures use block decoding")
        }
    }
}
