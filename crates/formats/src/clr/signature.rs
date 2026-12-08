use super::tables::{byte, compressed};
use super::Error;

const MAX_NESTING: usize = 48;

pub(super) struct Signature {
    pub result: String,
    pub parameters: Vec<String>,
    pub convention: u8,
    pub generic_arity: u32,
    pub vararg_start: Option<usize>,
}

impl Signature {
    pub fn display(&self) -> String {
        let generic = if self.generic_arity == 0 {
            String::new()
        } else {
            format!("<{}>", self.generic_arity)
        };
        let mut parameters = self.parameters.clone();
        if let Some(start) = self.vararg_start {
            parameters.insert(start, "...".into());
        }
        format!("{}{generic}({})", self.result, parameters.join(", "))
    }
}

pub(super) fn method(
    data: &[u8],
    resolve: &impl Fn(u32, usize) -> Result<String, Error>,
) -> Result<Signature, Error> {
    let mut data = data;
    let signature = read_method(&mut data, resolve, 0)?;
    if !data.is_empty() {
        return Err(Error::Invalid("trailing CLI method signature bytes"));
    }
    Ok(signature)
}

pub(super) fn field(
    data: &[u8],
    resolve: &impl Fn(u32, usize) -> Result<String, Error>,
) -> Result<String, Error> {
    let tail = data
        .strip_prefix(&[0x06])
        .ok_or(Error::Invalid("CLI field signature"))?;
    type_spec(tail, resolve, 0)
}

pub(super) fn type_spec(
    mut data: &[u8],
    resolve: &impl Fn(u32, usize) -> Result<String, Error>,
    depth: usize,
) -> Result<String, Error> {
    let kind = read_type(&mut data, resolve, depth)?;
    if !data.is_empty() {
        return Err(Error::Invalid("trailing CLI type signature bytes"));
    }
    Ok(kind)
}

fn read_method(
    data: &mut &[u8],
    resolve: &impl Fn(u32, usize) -> Result<String, Error>,
    depth: usize,
) -> Result<Signature, Error> {
    let convention = byte(data)?;
    if !matches!(convention & 0x0f, 0..=5 | 9 | 11) {
        return Err(Error::Invalid("CLI method calling convention"));
    }
    let generic_arity = if convention & 0x10 != 0 {
        compressed(data)?.0
    } else {
        0
    };
    let count = count(data)?;
    let result = read_type(data, resolve, depth)?;
    let mut parameters = Vec::new();
    let mut vararg_start = None;
    for index in 0..count {
        if let Some(rest) = data.strip_prefix(&[0x41]) {
            if vararg_start.replace(index).is_some() || convention & 0xf != 5 {
                return Err(Error::Invalid("CLI vararg sentinel"));
            }
            *data = rest;
        }
        parameters.push(read_type(data, resolve, depth)?);
    }
    Ok(Signature {
        convention,
        generic_arity,
        result,
        parameters,
        vararg_start,
    })
}

fn read_type(
    data: &mut &[u8],
    resolve: &impl Fn(u32, usize) -> Result<String, Error>,
    depth: usize,
) -> Result<String, Error> {
    if depth >= MAX_NESTING {
        return Err(Error::Invalid("CLI type nesting limit"));
    }
    let element = byte(data)?;
    let name = match element {
        0x01 => "void",
        0x02 => "bool",
        0x03 => "char",
        0x04 => "int8",
        0x05 => "uint8",
        0x06 => "int16",
        0x07 => "uint16",
        0x08 => "int32",
        0x09 => "uint32",
        0x0a => "int64",
        0x0b => "uint64",
        0x0c => "float32",
        0x0d => "float64",
        0x0e => "string",
        0x16 => "typedref",
        0x18 => "native int",
        0x19 => "native uint",
        0x1c => "object",
        0x0f | 0x10 | 0x1d | 0x45 => {
            let child = read_type(data, resolve, depth + 1)?;
            let suffix = match element {
                0x0f => "*",
                0x10 => "&",
                0x1d => "[]",
                _ => " pinned",
            };
            return Ok(format!("{child}{suffix}"));
        }
        0x11 | 0x12 => return resolve(compressed(data)?.0, depth + 1),
        0x13 => return Ok(format!("!{}", compressed(data)?.0)),
        0x1e => return Ok(format!("!!{}", compressed(data)?.0)),
        0x14 => {
            let item = read_type(data, resolve, depth + 1)?;
            let rank = compressed(data)?.0;
            let size_count = count(data)?;
            let sizes = (0..size_count)
                .map(|_| compressed(data).map(|value| value.0))
                .collect::<Result<Vec<_>, _>>()?;
            let bound_count = count(data)?;
            let bounds = (0..bound_count)
                .map(|_| signed(data))
                .collect::<Result<Vec<_>, _>>()?;
            if rank == 0 || size_count > rank as usize || bound_count > rank as usize {
                return Err(Error::Invalid("CLI array shape"));
            }
            return Ok(format!(
                "{item}[rank={rank}, sizes={sizes:?}, bounds={bounds:?}]"
            ));
        }
        0x15 => {
            if !matches!(byte(data)?, 0x11 | 0x12) {
                return Err(Error::Invalid("CLI generic type kind"));
            }
            let base = resolve(compressed(data)?.0, depth + 1)?;
            let args = (0..count(data)?)
                .map(|_| read_type(data, resolve, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(format!("{base}<{}>", args.join(", ")));
        }
        0x1b => {
            let call = read_method(data, resolve, depth + 1)?;
            return Ok(format!(
                "fnptr({:#04x} {})",
                call.convention,
                call.display()
            ));
        }
        0x1f | 0x20 => {
            let modifier = resolve(compressed(data)?.0, depth + 1)?;
            let child = read_type(data, resolve, depth + 1)?;
            let kind = if element == 0x1f { "modreq" } else { "modopt" };
            return Ok(format!("{kind}({modifier}) {child}"));
        }
        _ => return Err(Error::Invalid("unsupported CLI signature element")),
    };
    Ok(name.into())
}

fn count(data: &mut &[u8]) -> Result<usize, Error> {
    let count = compressed(data)?.0 as usize;
    if count > data.len() {
        return Err(Error::Truncated("CLI signature elements"));
    }
    Ok(count)
}

fn signed(data: &mut &[u8]) -> Result<i32, Error> {
    let (value, bits) = compressed(data)?;
    let signed = (value >> 1) as i32;
    Ok(if value & 1 == 0 {
        signed
    } else {
        signed - (1 << (bits - 1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_generic_byref_and_multidimensional_array_shapes() {
        let blob = [
            0x10, 1, 2, 0x1e, 0, 0x10, 0x1d, 0x08, 0x14, 0x12, 5, 2, 1, 3, 2, 0x7f, 0,
        ];
        let resolve = |token, _| {
            assert_eq!(token, 5);
            Ok("Fixture.Element".into())
        };
        assert_eq!(
            method(&blob, &resolve).unwrap().display(),
            "!!0<1>(int32[]&, Fixture.Element[rank=2, sizes=[3], bounds=[-1, 0]])"
        );
        for length in 0..blob.len() {
            assert!(method(&blob[..length], &resolve).is_err());
        }
    }
}
