use super::{reader::Reader, Error};

/// One member of an interleaved vertex.
#[derive(Debug, Clone, Copy)]
pub struct Element {
    /// Component semantic (position, normal, UV, or another attribute).
    pub usage: u32,
    /// Number of this channel within its semantic.
    pub index: u32,
    /// Numeric encoding ID.
    pub format: u32,
    /// Byte offset within a single vertex.
    pub offset: usize,
}

/// Layout of one vertex in the interleaved VBUF stream.
#[derive(Debug)]
pub struct Layout {
    /// Number of bytes between successive vertices.
    pub stride: usize,
    /// Vertex declarations in file order.
    pub elements: Vec<Element>,
}

/// Parses the compact or extended VRTF element declarations.
pub fn parse(data: &[u8]) -> Result<Layout, Error> {
    let mut reader = Reader::tagged(data, b"VRTF", "VRTF")?;
    reader.skip(4)?;
    let stride = reader.count()?;
    let count = reader.count()?;
    let extended = reader.word()? != 0;
    let size = if extended { 16 } else { 4 };
    if stride == 0 || count > reader.remaining().len() / size {
        return Err(Error::Invalid("VRTF layout"));
    }
    let elements = (0..count)
        .map(|_| {
            let [usage, index, format, offset] = if extended {
                [
                    reader.word()?,
                    reader.word()?,
                    reader.word()?,
                    reader.word()?,
                ]
            } else {
                reader.array::<4>()?.map(u32::from)
            };
            let offset = offset as usize;
            if offset >= stride {
                return Err(Error::Invalid("VRTF element offset"));
            }
            Ok(Element {
                usage,
                index,
                format,
                offset,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Layout { stride, elements })
}

impl Layout {
    pub(super) fn shadow(sun: bool) -> Self {
        let mut elements = vec![Element {
            usage: 0,
            index: 0,
            format: if sun { 7 } else { 12 },
            offset: 0,
        }];
        if !sun {
            elements.push(Element {
                usage: 2,
                index: 0,
                format: 6,
                offset: 8,
            });
        }
        Self {
            stride: if sun { 8 } else { 16 },
            elements,
        }
    }

    pub(super) fn channel(&self, usage: u32) -> Option<&Element> {
        self.elements
            .iter()
            .filter(|item| item.usage == usage)
            .min_by_key(|item| item.index)
    }

    pub(super) fn element(&self, usage: u32, index: u32) -> Option<&Element> {
        self.elements
            .iter()
            .find(|item| item.usage == usage && item.index == index)
    }

    pub(super) fn color0(&self) -> (bool, Option<&Element>) {
        let declaration = self
            .elements
            .iter()
            .find(|item| item.usage == 6 && item.index == 0);
        let supported = declaration.filter(|item| {
            item.format == 5
                && item
                    .offset
                    .checked_add(4)
                    .is_some_and(|end| end <= self.stride)
        });
        (declaration.is_some(), supported)
    }
}

impl Element {
    pub(super) fn decode_color(&self, vertex: &[u8]) -> Result<[f32; 3], Error> {
        let mut reader = Reader::new(
            vertex
                .get(self.offset..)
                .ok_or(Error::Truncated("vertex color"))?,
            "vertex color",
        );
        let [b, g, r, _] = reader.array()?;
        Ok([r, g, b].map(|channel| f32::from(channel) / 255.0))
    }

    pub(super) fn decode(&self, vertex: &[u8], uv_scale: f32) -> Result<[f32; 4], Error> {
        let mut reader = Reader::new(
            vertex
                .get(self.offset..)
                .ok_or(Error::Truncated("vertex element"))?,
            "vertex element",
        );
        let mut values = [0.0; 4];
        match self.format {
            0..=3 => {
                for value in &mut values[..=self.format as usize] {
                    *value = f32::from_le_bytes(reader.array()?);
                }
            }
            4 | 8 => {
                let raw = reader.array::<4>()?;
                values = raw.map(|value| f32::from(value) / 255.0);
            }
            5 => {
                let [z, y, x, scale] = reader.array::<4>()?;
                let scale = if scale == 255 {
                    128.0
                } else {
                    f32::from(255 - scale)
                };
                values = [
                    (f32::from(x) - 128.0) / scale,
                    (f32::from(y) - 128.0) / scale,
                    (f32::from(z) - 128.0) / scale,
                    0.0,
                ];
            }
            6 | 7 | 9 | 10 | 11 | 12 => {
                let span = if matches!(self.format, 6 | 9 | 11) {
                    2
                } else {
                    4
                };
                let mut raw = [0; 4];
                for item in &mut raw[..span] {
                    *item = u16::from_le_bytes(reader.array()?);
                }
                let positional = self.usage == 0;
                let scale = if self.usage == 2 && matches!(self.format, 6 | 7) {
                    uv_scale
                } else if positional && matches!(self.format, 7 | 12) {
                    let fallback = if self.format == 12 { 512 } else { 32767 };
                    1.0 / f32::from(if raw[3] == 0 { fallback } else { raw[3] })
                } else if matches!(self.format, 11 | 12) {
                    1.0 / 65535.0
                } else {
                    1.0 / 32767.0
                };
                let unsigned = !positional && matches!(self.format, 11 | 12);
                values = raw.map(|value| if unsigned { f32::from(value) } else { f32::from(value as i16) } * scale);
            }
            13 | 14 => {
                let word = reader.word()?;
                for (channel, value) in values[..3].iter_mut().enumerate() {
                    let raw = ((word >> (channel * 10)) & 1023) as i16;
                    *value = if self.format == 13 {
                        (f32::from(raw << 6 >> 6) / 511.0).max(-1.0)
                    } else {
                        f32::from(raw) / 1023.0
                    };
                }
            }
            15 | 16 => {
                let span = if self.format == 15 { 2 } else { 4 };
                for value in &mut values[..span] {
                    *value = half::f16::from_le_bytes(reader.array()?).to_f32();
                }
            }
            format => return Err(Error::VertexFormat(format)),
        }
        if values.iter().any(|value| !value.is_finite()) {
            return Err(Error::Invalid("non-finite vertex component"));
        }
        Ok(values)
    }
}
