//! Typed parameters submitted to the native object factory.

use oh_dbpf::Tgi;

/// Invalid object factory parameter bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated object overrides")]
    Truncated,
    #[error("invalid object override count")]
    InvalidCount,
    #[error("unsupported object override type {0}")]
    ValueType(u8),
    #[error("unsupported object override string encoding")]
    StringEncoding,
}

/// One typed parameter and its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Override<'a> {
    /// Parameter name as stored on the wire.
    pub key: &'a str,
    /// Parameter payload.
    pub value: Value<'a>,
}

/// A decoded native factory parameter value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value<'a> {
    /// String parameter in the supported ASCII subset of the legacy encoding.
    String(&'a str),
    /// Resource key in instance, group, type wire order.
    Resource(Tgi),
    /// Little-endian unsigned integer.
    Integer(u32),
}

/// Reads overrides in wire order without interpreting their names.
///
/// The managed caller can pass its backing buffer, which may contain unused
/// capacity after the declared number of entries.
pub fn parse(data: &[u8]) -> Result<Vec<Override<'_>>, Error> {
    let mut reader = Reader(data);
    let count =
        usize::try_from(i32::from_le_bytes(reader.array()?)).map_err(|_| Error::InvalidCount)?;
    if count > reader.0.len() / 3 {
        return Err(Error::Truncated);
    }
    let mut result = Vec::new();
    for _ in 0..count {
        let [tag] = reader.array()?;
        let key = reader.string()?;
        let value = match tag {
            0 => Value::String(reader.string()?),
            1 => Value::Resource(Tgi {
                instance: u64::from_le_bytes(reader.array()?),
                group: u32::from_le_bytes(reader.array()?),
                type_id: u32::from_le_bytes(reader.array()?),
            }),
            2 => Value::Integer(u32::from_le_bytes(reader.array()?)),
            other => return Err(Error::ValueType(other)),
        };
        result.push(Override { key, value });
    }
    Ok(result)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (bytes, rest) = self.0.split_first_chunk().ok_or(Error::Truncated)?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn string(&mut self) -> Result<&'a str, Error> {
        let [length] = self.array()?;
        let (bytes, rest) = self
            .0
            .split_at_checked(usize::from(length))
            .ok_or(Error::Truncated)?;
        self.0 = rest;
        if !bytes.is_ascii() || bytes.contains(&0) {
            return Err(Error::StringEncoding);
        }
        std::str::from_utf8(bytes).map_err(|_| Error::StringEncoding)
    }
}
