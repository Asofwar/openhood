use std::collections::BTreeMap;

use thiserror::Error;

const HEADER_SIZE: usize = 17;
const ENTRY_HEADER_SIZE: usize = 12;

/// A map from 64-bit localization keys to UTF-8 strings.
#[derive(Debug)]
pub struct StringTable(BTreeMap<u64, String>);

impl StringTable {
    /// Looks up a string by its localization key.
    pub fn get(&self, key: &u64) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// Iterates over the strings in key order.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &str)> {
        self.0.iter().map(|(&key, value)| (key, value.as_str()))
    }

    /// Returns the number of distinct localization keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Reports whether the table has any strings.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Failure to parse a version 2 string table.
#[derive(Debug, Error)]
pub enum Error {
    /// The STBL signature is absent.
    #[error("invalid STBL signature")]
    Signature,
    /// The version byte is unsupported.
    #[error("unsupported STBL version {0}")]
    Version(u8),
    /// A header, entry, or encoded string extends past the input.
    #[error("truncated STBL data")]
    Truncated,
    /// The string contains an invalid UTF-16 sequence.
    #[error("invalid UTF-16 for STBL key {key:016X}")]
    Utf16 {
        /// The offending string key.
        key: u64,
    },
    /// Bytes remain after the declared records.
    #[error("unexpected trailing STBL bytes")]
    TrailingData,
}

/// Parses STBL v2. When a key repeats, the first value is retained.
pub fn parse(bytes: &[u8]) -> Result<StringTable, Error> {
    let (header, mut input) = bytes
        .split_first_chunk::<HEADER_SIZE>()
        .ok_or(Error::Truncated)?;
    if !header.starts_with(b"STBL") {
        return Err(Error::Signature);
    }
    if header[4] != 2 {
        return Err(Error::Version(header[4]));
    }
    let count = u32::from_le_bytes([header[7], header[8], header[9], header[10]]) as usize;
    if count > input.len() / ENTRY_HEADER_SIZE {
        return Err(Error::Truncated);
    }
    let mut strings = BTreeMap::new();
    for _ in 0..count {
        let (&[a, b, c, d, e, f, g, h, n0, n1, n2, n3], tail) = input
            .split_first_chunk::<ENTRY_HEADER_SIZE>()
            .ok_or(Error::Truncated)?;
        let key = u64::from_le_bytes([a, b, c, d, e, f, g, h]);
        let units = u32::from_le_bytes([n0, n1, n2, n3]) as usize;
        let length = units.checked_mul(2).ok_or(Error::Truncated)?;
        let (text, tail) = tail.split_at_checked(length).ok_or(Error::Truncated)?;
        input = tail;

        let words = text
            .chunks_exact(2)
            .map(|word| u16::from_le_bytes([word[0], word[1]]));
        let mut string = String::with_capacity(units);
        for character in char::decode_utf16(words) {
            string.push(character.map_err(|_| Error::Utf16 { key })?);
        }
        strings.entry(key).or_insert(string);
    }
    if !input.is_empty() {
        return Err(Error::TrailingData);
    }
    Ok(StringTable(strings))
}

/// Maps a supported locale code or language alias to the high byte of an STBL instance.
pub fn locale_id(locale: &str) -> Option<u8> {
    // Source: https://modthesims.info/wiki.php?title=Sims_3%3ALocales
    let code = locale.to_ascii_lowercase();
    match code.as_str() {
        "en" | "en-us" => Some(0x00),
        "zh-cn" | "zh-hans" => Some(0x01),
        "zh-tw" | "zh-hant" => Some(0x02),
        "cs" | "cs-cz" => Some(0x03),
        "da" | "da-dk" => Some(0x04),
        "nl" | "nl-nl" => Some(0x05),
        "fi" | "fi-fi" => Some(0x06),
        "fr" | "fr-fr" => Some(0x07),
        "de" | "de-de" => Some(0x08),
        "el" | "el-gr" => Some(0x09),
        "hu" | "hu-hu" => Some(0x0a),
        "it" | "it-it" => Some(0x0b),
        "ja" | "ja-jp" => Some(0x0c),
        "ko" | "ko-kr" => Some(0x0d),
        "no" | "nb" | "nb-no" | "no-no" => Some(0x0e),
        "pl" | "pl-pl" => Some(0x0f),
        "pt" | "pt-pt" => Some(0x10),
        "pt-br" => Some(0x11),
        "ru" | "ru-ru" => Some(0x12),
        "es" | "es-es" => Some(0x13),
        "es-mx" => Some(0x14),
        "sv" | "sv-se" => Some(0x15),
        "th" | "th-th" => Some(0x16),
        _ => None,
    }
}
