use std::fmt;

use super::tables::{byte, compressed};
use super::Error;

const MAX_NESTING: usize = 48;

/// A primitive type encoded directly in a CLI signature.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PrimitiveType {
    Void,
    Bool,
    Char,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    String,
    TypedRef,
    NativeInt,
    NativeUInt,
    Object,
}

impl fmt::Display for PrimitiveType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Void => "void",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::I8 => "int8",
            Self::U8 => "uint8",
            Self::I16 => "int16",
            Self::U16 => "uint16",
            Self::I32 => "int32",
            Self::U32 => "uint32",
            Self::I64 => "int64",
            Self::U64 => "uint64",
            Self::F32 => "float32",
            Self::F64 => "float64",
            Self::String => "string",
            Self::TypedRef => "typedref",
            Self::NativeInt => "native int",
            Self::NativeUInt => "native uint",
            Self::Object => "object",
        })
    }
}

/// Nominal encoding of a CLI class or value type in a signature.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum NominalKind {
    Class,
    ValueType,
}

/// A CLI type in its metadata scope. Assembly names are ASCII-case-folded simple names.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum TypeShape {
    Primitive(PrimitiveType),
    Named {
        assembly: Option<String>,
        name: String,
    },
    Nominal {
        kind: NominalKind,
        target: Box<TypeShape>,
    },
    TypeParameter(u32),
    MethodParameter(u32),
    Pointer(Box<TypeShape>),
    ByRef(Box<TypeShape>),
    SzArray(Box<TypeShape>),
    Pinned(Box<TypeShape>),
    Array {
        element: Box<TypeShape>,
        rank: u32,
        sizes: Vec<u32>,
        bounds: Vec<i32>,
    },
    Generic {
        kind: NominalKind,
        definition: Box<TypeShape>,
        arguments: Vec<TypeShape>,
    },
    FunctionPointer(Box<MethodShape>),
    Modifier {
        required: bool,
        modifier: Box<TypeShape>,
        inner: Box<TypeShape>,
    },
}

// Display retains the unscoped spelling used by the S02 report.
impl fmt::Display for TypeShape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Primitive(value) => fmt::Display::fmt(value, f),
            Self::Named { name, .. } => f.write_str(name),
            Self::Nominal { target, .. } => fmt::Display::fmt(target, f),
            Self::TypeParameter(index) => write!(f, "!{index}"),
            Self::MethodParameter(index) => write!(f, "!!{index}"),
            Self::Pointer(element) => write!(f, "{element}*"),
            Self::ByRef(element) => write!(f, "{element}&"),
            Self::SzArray(element) => write!(f, "{element}[]"),
            Self::Pinned(element) => write!(f, "{element} pinned"),
            Self::Array {
                element,
                rank,
                sizes,
                bounds,
            } => {
                write!(
                    f,
                    "{element}[rank={rank}, sizes={sizes:?}, bounds={bounds:?}]"
                )
            }
            Self::Generic {
                definition,
                arguments,
                ..
            } => {
                write!(f, "{definition}<")?;
                for (index, argument) in arguments.iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    fmt::Display::fmt(argument, f)?;
                }
                f.write_str(">")
            }
            Self::FunctionPointer(call) => {
                write!(f, "fnptr({:#04x} {})", call.convention, call.display())
            }
            Self::Modifier {
                required,
                modifier,
                inner,
            } => {
                let kind = if *required { "modreq" } else { "modopt" };
                write!(f, "{kind}({modifier}) {inner}")
            }
        }
    }
}

/// Calling convention and typed shape of a CLI method signature.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MethodShape {
    pub result: TypeShape,
    pub parameters: Vec<TypeShape>,
    pub convention: u8,
    pub generic_arity: u32,
    pub vararg_start: Option<usize>,
}

impl MethodShape {
    /// Formats the unscoped display signature used by the native API inventory.
    pub fn display(&self) -> String {
        let generic = if self.generic_arity == 0 {
            String::new()
        } else {
            format!("<{}>", self.generic_arity)
        };
        let mut parameters: Vec<_> = self.parameters.iter().map(ToString::to_string).collect();
        if let Some(start) = self.vararg_start {
            parameters.insert(start.min(parameters.len()), "...".into());
        }
        format!("{}{generic}({})", self.result, parameters.join(", "))
    }
}

/// Canonical shape of a referenced or declared CLI member.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum MemberSignature {
    Method(MethodShape),
    Field(TypeShape),
}

pub(super) fn method(
    data: &[u8],
    resolve: &impl Fn(u32, usize) -> Result<TypeShape, Error>,
) -> Result<MethodShape, Error> {
    let mut data = data;
    let signature = read_method(&mut data, resolve, 0)?;
    if !data.is_empty() {
        return Err(Error::Invalid("trailing CLI method signature bytes"));
    }
    Ok(signature)
}

pub(super) fn field(
    data: &[u8],
    resolve: &impl Fn(u32, usize) -> Result<TypeShape, Error>,
) -> Result<TypeShape, Error> {
    let tail = data
        .strip_prefix(&[0x06])
        .ok_or(Error::Invalid("CLI field signature"))?;
    type_spec(tail, resolve, 0)
}

pub(super) fn type_spec(
    mut data: &[u8],
    resolve: &impl Fn(u32, usize) -> Result<TypeShape, Error>,
    depth: usize,
) -> Result<TypeShape, Error> {
    let kind = read_type(&mut data, resolve, depth)?;
    if !data.is_empty() {
        return Err(Error::Invalid("trailing CLI type signature bytes"));
    }
    Ok(kind)
}

fn read_method(
    data: &mut &[u8],
    resolve: &impl Fn(u32, usize) -> Result<TypeShape, Error>,
    depth: usize,
) -> Result<MethodShape, Error> {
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
    Ok(MethodShape {
        convention,
        generic_arity,
        result,
        parameters,
        vararg_start,
    })
}

fn read_type(
    data: &mut &[u8],
    resolve: &impl Fn(u32, usize) -> Result<TypeShape, Error>,
    depth: usize,
) -> Result<TypeShape, Error> {
    if depth >= MAX_NESTING {
        return Err(Error::Invalid("CLI type nesting limit"));
    }
    let element = byte(data)?;
    let kind = match element {
        0x01 => PrimitiveType::Void,
        0x02 => PrimitiveType::Bool,
        0x03 => PrimitiveType::Char,
        0x04 => PrimitiveType::I8,
        0x05 => PrimitiveType::U8,
        0x06 => PrimitiveType::I16,
        0x07 => PrimitiveType::U16,
        0x08 => PrimitiveType::I32,
        0x09 => PrimitiveType::U32,
        0x0a => PrimitiveType::I64,
        0x0b => PrimitiveType::U64,
        0x0c => PrimitiveType::F32,
        0x0d => PrimitiveType::F64,
        0x0e => PrimitiveType::String,
        0x16 => PrimitiveType::TypedRef,
        0x18 => PrimitiveType::NativeInt,
        0x19 => PrimitiveType::NativeUInt,
        0x1c => PrimitiveType::Object,
        0x0f | 0x10 | 0x1d | 0x45 => {
            let child = Box::new(read_type(data, resolve, depth + 1)?);
            return Ok(match element {
                0x0f => TypeShape::Pointer(child),
                0x10 => TypeShape::ByRef(child),
                0x1d => TypeShape::SzArray(child),
                _ => TypeShape::Pinned(child),
            });
        }
        0x11 | 0x12 => {
            return Ok(TypeShape::Nominal {
                kind: nominal_kind(element)?,
                target: Box::new(resolve(compressed(data)?.0, depth + 1)?),
            });
        }
        0x13 => return Ok(TypeShape::TypeParameter(compressed(data)?.0)),
        0x1e => return Ok(TypeShape::MethodParameter(compressed(data)?.0)),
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
            return Ok(TypeShape::Array {
                element: Box::new(item),
                rank,
                sizes,
                bounds,
            });
        }
        0x15 => {
            let kind = nominal_kind(byte(data)?)?;
            let base = resolve(compressed(data)?.0, depth + 1)?;
            let arguments = (0..count(data)?)
                .map(|_| read_type(data, resolve, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(TypeShape::Generic {
                kind,
                definition: Box::new(base),
                arguments,
            });
        }
        0x1b => {
            let call = read_method(data, resolve, depth + 1)?;
            return Ok(TypeShape::FunctionPointer(Box::new(call)));
        }
        0x1f | 0x20 => {
            let modifier = resolve(compressed(data)?.0, depth + 1)?;
            let child = read_type(data, resolve, depth + 1)?;
            return Ok(TypeShape::Modifier {
                required: element == 0x1f,
                modifier: Box::new(modifier),
                inner: Box::new(child),
            });
        }
        _ => return Err(Error::Invalid("unsupported CLI signature element")),
    };
    Ok(TypeShape::Primitive(kind))
}

fn nominal_kind(element: u8) -> Result<NominalKind, Error> {
    match element {
        0x11 => Ok(NominalKind::ValueType),
        0x12 => Ok(NominalKind::Class),
        _ => Err(Error::Invalid("CLI nominal type kind")),
    }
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
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_signature_blobs_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            // A resolver that accepts every token keeps the parser on its own
            // nesting and length checks.
            let resolve = |_token: u32, depth: usize| {
                if depth >= MAX_NESTING {
                    Err(Error::Invalid("fixture nesting"))
                } else {
                    Ok(TypeShape::Primitive(PrimitiveType::Object))
                }
            };
            let _ = method(&bytes, &resolve);
            let _ = field(&bytes, &resolve);
            let _ = type_spec(&bytes, &resolve, 0);
        }
    }

    #[test]
    fn reads_generic_byref_and_multidimensional_array_shapes() {
        let blob = [
            0x10, 1, 2, 0x1e, 0, 0x10, 0x1d, 0x08, 0x14, 0x12, 5, 2, 1, 3, 2, 0x7f, 0,
        ];
        let resolve = |token, _| {
            assert_eq!(token, 5);
            Ok(TypeShape::Named {
                assembly: Some("Fixture".into()),
                name: "Fixture.Element".into(),
            })
        };
        assert_eq!(
            method(&blob, &resolve).unwrap().display(),
            "!!0<1>(int32[]&, Fixture.Element[rank=2, sizes=[3], bounds=[-1, 0]])"
        );
        let signature = method(&blob, &resolve).unwrap();
        assert_eq!(signature.convention, 0x10);
        assert_eq!(signature.generic_arity, 1);
        assert_eq!(signature.result, TypeShape::MethodParameter(0));
        assert_eq!(
            signature.parameters[0],
            TypeShape::ByRef(Box::new(TypeShape::SzArray(Box::new(
                TypeShape::Primitive(PrimitiveType::I32,)
            ))))
        );
        assert_eq!(
            signature.parameters[1],
            TypeShape::Array {
                element: Box::new(TypeShape::Nominal {
                    kind: NominalKind::Class,
                    target: Box::new(TypeShape::Named {
                        assembly: Some("Fixture".into()),
                        name: "Fixture.Element".into(),
                    }),
                }),
                rank: 2,
                sizes: vec![3],
                bounds: vec![-1, 0],
            }
        );
        for length in 0..blob.len() {
            assert!(method(&blob[..length], &resolve).is_err());
        }
    }
}
