mod attributes;
mod definitions;
mod inventory;
mod signature;
mod tables;

pub use attributes::methods_with_attribute;
pub use definitions::{
    definition_inventory, DefinitionInventory, MemberDefinition, TypeDefinition, TypeForward,
};
pub use inventory::{
    canonical_library_references, inventory, Assembly, CanonicalImports, CanonicalLibraryReference,
    LibraryReference, NativeMethod, NativeParameter,
};
pub use signature::{MemberSignature, MethodShape, NominalKind, PrimitiveType, TypeShape};

use crate::s3sa::{Error, Metadata};

pub(crate) fn read_module(image: &[u8]) -> Result<Metadata, Error> {
    let streams = streams(image)?;
    let module_name = module_name(streams.tables, streams.strings)?;
    Ok(Metadata {
        module_name: module_name.into(),
        version: streams.version.into(),
    })
}

struct Streams<'a> {
    tables: &'a [u8],
    strings: &'a [u8],
    blobs: Option<&'a [u8]>,
    version: &'a str,
    delta: bool,
}

fn streams(image: &[u8]) -> Result<Streams<'_>, Error> {
    let metadata = cli_metadata(image)?;
    if !metadata.starts_with(b"BSJB") {
        return Err(Error::Invalid("CLI metadata signature"));
    }
    let length = word(metadata, 12, "metadata version length")? as usize;
    let version_bytes = slice(metadata, 16, length, "metadata version")?;
    let version = string(version_bytes, "metadata version")?;
    let mut header = align_word(16 + version_bytes.len())?;
    let stream_count = short(metadata, header + 2, "metadata stream count")?;
    header += 4;
    let mut tables = None;
    let mut strings = None;
    let mut blobs = None;
    let mut delta = false;
    for _ in 0..stream_count {
        let offset = word(metadata, header, "metadata stream offset")? as usize;
        let size = word(metadata, header + 4, "metadata stream size")? as usize;
        let names = metadata
            .get(header + 8..)
            .ok_or(Error::Truncated("metadata stream name"))?;
        let name = string(&names[..names.len().min(32)], "metadata stream name")?;
        header += 8 + align_word(name.len() + 1)?;
        let contents = slice(metadata, offset, size, "metadata stream")?;
        let target = match name {
            "#~" | "#-" => &mut tables,
            "#Strings" => &mut strings,
            "#Blob" => &mut blobs,
            "#JTD" => {
                delta = true;
                continue;
            }
            _ => continue,
        };
        if target.replace(contents).is_some() {
            return Err(Error::Invalid("duplicate CLI metadata stream"));
        }
    }
    let tables = tables.ok_or(Error::Invalid("missing CLI tables stream"))?;
    let strings = strings.ok_or(Error::Invalid("missing CLI strings stream"))?;
    Ok(Streams {
        tables,
        strings,
        blobs,
        version,
        delta,
    })
}

fn cli_metadata(image: &[u8]) -> Result<&[u8], Error> {
    if !image.starts_with(b"MZ") {
        return Err(Error::Invalid("DOS signature"));
    }
    let offset = word(image, 0x3c, "PE header offset")? as usize;
    let pe = image.get(offset..).ok_or(Error::Truncated("PE header"))?;
    if offset < 64 || !pe.starts_with(b"PE\0\0") {
        return Err(Error::Invalid("PE signature"));
    }
    let sections = usize::from(short(pe, 6, "PE section count")?);
    let optional_size = usize::from(short(pe, 20, "PE optional header size")?);
    let optional = slice(pe, 24, optional_size, "PE optional header")?;
    let table = slice(pe, 24 + optional_size, sections * 40, "PE section table")?;
    let directories = match short(optional, 0, "PE optional header magic")? {
        0x10b => 96,
        0x20b => 112,
        _ => return Err(Error::Invalid("PE optional header magic")),
    };
    if word(optional, directories - 4, "PE data directory count")? <= 14 {
        return Err(Error::Invalid("PE has no CLI directory"));
    }
    let cli_rva = word(optional, directories + 14 * 8, "CLI RVA")?;
    let cli_size = word(optional, directories + 14 * 8 + 4, "CLI directory size")?;
    if cli_rva == 0 || cli_size < 72 {
        return Err(Error::Invalid("CLI directory"));
    }
    let cli = mapped(image, table, cli_rva, cli_size, "CLI header")?;
    let header_size = word(cli, 0, "CLI header size")?;
    if !(72..=cli_size).contains(&header_size) {
        return Err(Error::Invalid("CLI header size"));
    }
    let metadata_rva = word(cli, 8, "CLI metadata RVA")?;
    let metadata_size = word(cli, 12, "CLI metadata size")?;
    if metadata_rva == 0 || metadata_size == 0 {
        return Err(Error::Invalid("CLI metadata directory"));
    }
    mapped(image, table, metadata_rva, metadata_size, "CLI metadata")
}

fn mapped<'a>(
    image: &'a [u8],
    sections: &[u8],
    rva: u32,
    size: u32,
    field: &'static str,
) -> Result<&'a [u8], Error> {
    for section in sections.chunks_exact(40) {
        let address = word(section, 12, "section address")?;
        let raw_size = word(section, 16, "section raw size")?;
        let raw_offset = word(section, 20, "section raw offset")?;
        if let Some(relative) = rva.checked_sub(address).filter(|&offset| offset < raw_size) {
            let start = raw_offset
                .checked_add(relative)
                .ok_or(Error::Invalid(field))?;
            if size > raw_size - relative {
                return Err(Error::Truncated(field));
            }
            return slice(image, start as usize, size as usize, field);
        }
    }
    Err(Error::Invalid(field))
}

fn module_name<'a>(tables: &[u8], strings: &'a [u8]) -> Result<&'a str, Error> {
    let header = slice(tables, 0, 24, "CLI tables header")?;
    let valid = u64::from_le_bytes(
        header[8..16]
            .try_into()
            .map_err(|_| Error::Truncated("CLI valid table mask"))?,
    );
    if valid & 1 == 0 || word(tables, 24, "Module row count")? != 1 {
        return Err(Error::Invalid("Module table row count"));
    }
    let name_width = if header[6] & 1 != 0 { 4 } else { 2 };
    let guid_width = if header[6] & 2 != 0 { 4 } else { 2 };
    let start = 24 + valid.count_ones() as usize * 4;
    let module = slice(
        tables,
        start,
        2 + name_width + guid_width * 3,
        "Module table row",
    )?;
    let index = if name_width == 4 {
        word(module, 2, "Module name index")? as usize
    } else {
        usize::from(short(module, 2, "Module name index")?)
    };
    let name = strings
        .get(index..)
        .filter(|_| index != 0)
        .ok_or(Error::Invalid("Module name index"))?;
    string(name, "Module name")
}

fn align_word(value: usize) -> Result<usize, Error> {
    value
        .checked_add(3)
        .map(|v| v & !3)
        .ok_or(Error::Invalid("metadata header alignment"))
}

fn string<'a>(data: &'a [u8], field: &'static str) -> Result<&'a str, Error> {
    let end = data
        .iter()
        .position(|&byte| byte == 0)
        .filter(|&at| at != 0)
        .ok_or(Error::Invalid(field))?;
    std::str::from_utf8(&data[..end]).map_err(|_| Error::Invalid(field))
}

fn slice<'a>(
    data: &'a [u8],
    offset: usize,
    len: usize,
    field: &'static str,
) -> Result<&'a [u8], Error> {
    data.get(offset..)
        .and_then(|tail| tail.get(..len))
        .ok_or(Error::Truncated(field))
}

fn short(data: &[u8], offset: usize, field: &'static str) -> Result<u16, Error> {
    let bytes = data
        .get(offset..)
        .and_then(|tail| tail.first_chunk())
        .ok_or(Error::Truncated(field))?;
    Ok(u16::from_le_bytes(*bytes))
}

fn word(data: &[u8], offset: usize, field: &'static str) -> Result<u32, Error> {
    let bytes = data
        .get(offset..)
        .and_then(|tail| tail.first_chunk())
        .ok_or(Error::Truncated(field))?;
    Ok(u32::from_le_bytes(*bytes))
}
