use oh_dbpf::Tgi;

/// Failure while reading a dependency-bearing record.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported {format} version {version:#x}")]
    Version { format: &'static str, version: u32 },
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("SIMO {field} index {index} outside a table of {count} keys")]
    KeyIndex {
        field: &'static str,
        index: usize,
        count: usize,
    },
}

/// A definition's declared keys. The appearance property stream is opaque.
#[derive(Debug)]
pub struct Definition {
    pub version: u16,
    pub dependencies: Vec<Tgi>,
}

/// An ordered CAS part slot and the pairs of material resources assigned to it.
#[derive(Debug)]
pub struct OutfitPart {
    pub key: Option<Tgi>,
    pub category: Option<u32>,
    pub material_pairs: Vec<[Option<Tgi>; 2]>,
}

/// An outfit's typed part slots and resource keys.
#[derive(Debug)]
pub struct Outfit {
    pub version: u32,
    pub parts: Vec<OutfitPart>,
    pub dependencies: Vec<Tgi>,
}

/// Reads the IGT directory of a version 3 or 4 definition without decoding its payload.
pub fn parse_sime(data: &[u8]) -> Result<Definition, Error> {
    let mut reader = Reader(data, "SIME directory");
    let version = reader.short()?;
    if !matches!(version, 3 | 4) {
        return Err(Error::Version {
            format: "SIME",
            version: u32::from(version),
        });
    }
    let count = usize::from(reader.short()?);
    let mut table = Reader(reader.take(count * 16)?, "SIME key table");
    let mut dependencies = Vec::new();
    for _ in 0..count {
        dependencies.extend(table.igt()?);
    }
    reader.skip(6)?; // Reserved word and offset before the opaque property data.
    Ok(Definition {
        version,
        dependencies,
    })
}

/// Reads version 7 through 21 outfit slots and their declared dependencies.
pub fn parse_simo(data: &[u8]) -> Result<Outfit, Error> {
    let mut reader = Reader(data, "SIMO header");
    let version = reader.word()?;
    match version {
        7 => parse_inline_outfit(reader),
        8..=21 => parse_indexed_outfit(reader, version),
        _ => Err(Error::Version {
            format: "SIMO",
            version,
        }),
    }
}

fn parse_inline_outfit(mut body: Reader<'_>) -> Result<Outfit, Error> {
    body.skip(24)?;
    let mut dependencies = Vec::new();
    dependencies.extend(body.igt()?);
    dependencies.extend(body.igt()?);
    body.skip(8)?;
    let mut parts = Vec::new();
    for _ in 0..body.byte()? {
        let key = body.tgi()?;
        dependencies.extend(key);
        let mut material_pairs = Vec::new();
        for _ in 0..body.byte()? {
            let pair = [body.tgi()?, body.tgi()?];
            dependencies.extend(pair.into_iter().flatten());
            material_pairs.push(pair);
        }
        let category = Some(body.word()?);
        parts.push(OutfitPart {
            key,
            category,
            material_pairs,
        });
    }
    body.short()?;
    if !body.0.is_empty() {
        return Err(Error::Invalid("SIMO v7 record length"));
    }
    Ok(Outfit {
        version: 7,
        parts,
        dependencies,
    })
}

fn parse_indexed_outfit(mut reader: Reader<'_>, version: u32) -> Result<Outfit, Error> {
    let offset = reader.count()?;
    let (body, table) = reader
        .0
        .split_at_checked(offset)
        .ok_or(Error::Truncated("SIMO key table offset"))?;
    let mut table = Reader(table, "SIMO key table");
    let wide = version >= 21;
    let count = table.index(wide)?;
    if table.0.len() != count * 16 {
        return Err(Error::Invalid("SIMO key table size"));
    }
    let keys = (0..count)
        .map(|_| table.igt())
        .collect::<Result<Vec<_>, _>>()?;
    let mut dependencies: Vec<_> = keys.iter().copied().flatten().collect();
    let mut body = Reader(body, "SIMO body");
    skip_preset_fields(&mut body, version)?;
    indexed(&mut body, &keys, wide, "skin tone")?;
    if version == 8 {
        indexed(&mut body, &keys, false, "hair tone")?;
    }
    body.skip(4)?; // Tone slider.
    dependencies.extend(read_detail_fields(&mut body, version)?);

    let mut parts = Vec::new();
    for _ in 0..body.byte()? {
        let key = indexed(&mut body, &keys, wide, "CAS part")?;
        let category = (version >= 14).then(|| body.word()).transpose()?;
        let mut material_pairs = Vec::new();
        for _ in 0..body.byte()? {
            material_pairs.push([
                indexed(&mut body, &keys, wide, "material")?,
                indexed(&mut body, &keys, wide, "material")?,
            ]);
        }
        parts.push(OutfitPart {
            key,
            category,
            material_pairs,
        });
    }
    if body.byte()? != 0 {
        return Err(Error::Invalid("SIMO separator"));
    }
    for _ in 0..body.byte()? {
        indexed(&mut body, &keys, wide, "face part")?;
        body.skip(4)?; // Weight.
    }
    if version < 10 {
        body.skip(4)?;
    }
    if !body.0.is_empty() {
        return Err(Error::Invalid("SIMO body length"));
    }
    Ok(Outfit {
        version,
        parts,
        dependencies,
    })
}

fn skip_preset_fields(body: &mut Reader<'_>, version: u32) -> Result<(), Error> {
    if version >= 15 {
        for _ in 0..body.count()? {
            body.skip(1)?;
            let units = body.count()?;
            body.skip(
                units
                    .checked_mul(2)
                    .ok_or(Error::Invalid("SIMO XML preset length"))?,
            )?;
        }
    } else if version >= 9 {
        let words = body.count()?;
        body.skip(
            words
                .checked_mul(4)
                .ok_or(Error::Invalid("SIMO prefix word count"))?,
        )?;
    }
    if version >= 14 {
        body.skip(8)?;
    }
    body.skip(if version >= 9 { 32 } else { 24 })
}

fn read_detail_fields(body: &mut Reader<'_>, version: u32) -> Result<Option<Tgi>, Error> {
    match version {
        8 => body.skip(4)?,
        9..=13 => body.skip(1)?,
        _ => {
            if version >= 17 {
                body.skip(if version >= 18 { 8 } else { 4 })?;
            }
            body.skip(12)?; // Hair color words.
            if version >= 19 {
                body.skip(8)?;
            }
            if version >= 20 {
                return body.tgi();
            }
        }
    }
    Ok(None)
}

fn indexed(
    body: &mut Reader<'_>,
    keys: &[Option<Tgi>],
    wide: bool,
    field: &'static str,
) -> Result<Option<Tgi>, Error> {
    let index = body.index(wide)?;
    let empty = if wide {
        usize::from(u16::MAX)
    } else {
        usize::from(u8::MAX)
    };
    if index == empty {
        return Ok(None);
    }
    keys.get(index).copied().ok_or(Error::KeyIndex {
        field,
        index,
        count: keys.len(),
    })
}

struct Reader<'a>(&'a [u8], &'static str);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (bytes, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(Error::Truncated(self.1))?;
        self.0 = rest;
        Ok(bytes)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (bytes, rest) = self.0.split_first_chunk().ok_or(Error::Truncated(self.1))?;
        self.0 = rest;
        Ok(*bytes)
    }
    fn skip(&mut self, count: usize) -> Result<(), Error> {
        self.take(count).map(|_| ())
    }
    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>()?[0])
    }
    fn short(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn count(&mut self) -> Result<usize, Error> {
        Ok(self.word()? as usize)
    }
    fn index(&mut self, wide: bool) -> Result<usize, Error> {
        if wide {
            Ok(usize::from(self.short()?))
        } else {
            Ok(usize::from(self.byte()?))
        }
    }
    fn igt(&mut self) -> Result<Option<Tgi>, Error> {
        let instance = u64::from_le_bytes(self.array()?);
        let group = self.word()?;
        let type_id = self.word()?;
        Ok((type_id != 0).then_some(Tgi {
            type_id,
            group,
            instance,
        }))
    }
    fn tgi(&mut self) -> Result<Option<Tgi>, Error> {
        let type_id = self.word()?;
        let group = self.word()?;
        let instance = u64::from_le_bytes(self.array()?);
        Ok((type_id != 0).then_some(Tgi {
            type_id,
            group,
            instance,
        }))
    }
}
