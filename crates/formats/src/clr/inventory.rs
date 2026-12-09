use std::{cell::Cell, collections::BTreeMap};

use super::{
    module_name, signature, streams, tables::Tables, Error, MemberSignature, MethodShape, TypeShape,
};

/// Native imports and base-library references from one managed assembly.
#[derive(Debug)]
pub struct Assembly {
    pub name: String,
    pub module: String,
    pub references: Vec<String>,
    pub declared_types: Vec<String>,
    pub native_methods: Vec<NativeMethod>,
    pub library_references: Vec<LibraryReference>,
}

/// One P/Invoke or InternalCall declaration. Flags retain their ECMA-335 values.
#[derive(Debug)]
pub struct NativeMethod {
    /// MethodDef token in the declaring CLI module.
    pub metadata_token: u32,
    pub class: String,
    pub name: String,
    pub module: Option<String>,
    pub entry_point: Option<String>,
    pub signature: String,
    /// Structured managed types before the per-parameter marshaling rules apply.
    pub shape: MethodShape,
    pub method_flags: u16,
    pub implementation_flags: u16,
    pub signature_convention: u8,
    pub pinvoke_flags: Option<u16>,
    pub internal_call: bool,
    pub parameters: Vec<NativeParameter>,
}

/// Marshaling metadata for a parameter or the return value (sequence zero).
#[derive(Debug)]
pub struct NativeParameter {
    pub sequence: u16,
    pub name: String,
    pub flags: u16,
    /// NativeType blob from FieldMarshal, when explicitly declared.
    pub marshal: Option<Vec<u8>>,
}

/// A TypeRef or MemberRef into mscorlib, System or System.Xml.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct LibraryReference {
    pub assembly: String,
    pub class: String,
    pub member: Option<String>,
    pub signature: Option<String>,
    pub convention: Option<u8>,
}

/// Scoped TypeRef or MemberRef into mscorlib, System or System.Xml.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CanonicalLibraryReference {
    pub assembly: String,
    pub owner: TypeShape,
    pub member: Option<String>,
    pub signature: Option<MemberSignature>,
}

/// Imports grouped under the simple name of the referencing assembly.
#[derive(Debug)]
pub struct CanonicalImports {
    pub assembly: String,
    pub references: Vec<CanonicalLibraryReference>,
}

/// Reads structural base-library references without scanning native methods.
pub fn canonical_library_references(image: &[u8]) -> Result<CanonicalImports, Error> {
    let model = Model::new(Tables::new(streams(image)?)?)?;
    Ok(CanonicalImports {
        assembly: model.assembly.to_owned(),
        references: model.canonical_library_references()?,
    })
}

/// Parse CLI metadata from a managed PE image without loading or executing it.
pub fn inventory(image: &[u8]) -> Result<Assembly, Error> {
    let streams = streams(image)?;
    let module = module_name(streams.tables, streams.strings)?.to_owned();
    let tables = Tables::new(streams)?;
    let model = Model::new(tables)?;
    let tables = &model.tables;
    let mut references = Vec::new();
    for id in tables.ids(35) {
        references.push(model.assembly_ref(id)?.to_owned());
    }
    Ok(Assembly {
        name: model.assembly.to_owned(),
        module,
        references,
        declared_types: tables
            .ids(2)
            .map(|id| model.type_def(id, 0))
            .filter(|result| result.as_ref().map_or(true, |name| name != "<Module>"))
            .collect::<Result<_, _>>()?,
        native_methods: model.native_methods()?,
        library_references: model.library_references()?,
    })
}

pub(super) struct Model<'a> {
    pub(super) tables: Tables<'a>,
    pub(super) assembly: &'a str,
    nested: BTreeMap<usize, usize>,
}

impl<'a> Model<'a> {
    pub(super) fn new(tables: Tables<'a>) -> Result<Self, Error> {
        let [_, _, _, _, _, _, _, name, _] = tables.row(32, 1)?;
        let assembly = tables.string(name)?;
        let mut nested = BTreeMap::new();
        for id in tables.ids(41) {
            let [child, parent] = tables.row(41, id)?;
            if nested.insert(child, parent).is_some() {
                return Err(Error::Invalid("duplicate CLI nested class"));
            }
        }
        Ok(Self {
            tables,
            assembly,
            nested,
        })
    }

    fn native_methods(&self) -> Result<Vec<NativeMethod>, Error> {
        let tables = &self.tables;
        let mut imports = BTreeMap::new();
        for id in tables.ids(28) {
            let [flags, forwarded, name, module] = tables.row(28, id)?;
            if forwarded & 1 == 1
                && imports
                    .insert(forwarded >> 1, (flags, name, module))
                    .is_some()
            {
                return Err(Error::Invalid("duplicate CLI method import"));
            }
        }
        let mut marshaling = BTreeMap::new();
        for id in tables.ids(13) {
            let [parent, blob] = tables.row(13, id)?;
            if marshaling.insert(parent, tables.blob(blob)?).is_some() {
                return Err(Error::Invalid("duplicate CLI marshaling descriptor"));
            }
        }
        let mut result = Vec::new();
        let mut classes = tables.ids(2).peekable();
        while let Some(class) = classes.next() {
            let [_, _, _, _, first_field, first_method] = tables.row(2, class)?;
            let next = classes
                .peek()
                .map(|&id| tables.row::<6>(2, id))
                .transpose()?;
            for field in tables.list(3, 4, first_field, next.map(|row| row[4]))? {
                let _: [usize; 3] = tables.row(4, field?)?;
            }
            for id in tables.list(5, 6, first_method, next.map(|row| row[5]))? {
                let id = id?;
                let [_, impl_flags, flags, name, blob, first_param] = tables.row(6, id)?;
                let internal_call = impl_flags & 0x1000 != 0;
                let pinvoke = flags & 0x2000 != 0;
                if !internal_call && !pinvoke {
                    continue;
                }
                let import = imports.get(&id).copied();
                if pinvoke && import.is_none() {
                    return Err(Error::Invalid("CLI P/Invoke method without ImplMap"));
                }
                let resolve = self.type_resolver();
                let signature = signature::method(tables.blob(blob)?, &resolve)?;
                let next_param = tables
                    .ids(6)
                    .contains(&(id + 1))
                    .then(|| tables.row::<6>(6, id + 1))
                    .transpose()?
                    .map(|row| row[5]);
                let parameters = tables
                    .list(7, 8, first_param, next_param)?
                    .map(|param| {
                        let param = param?;
                        let [flags, sequence, name] = tables.row(8, param)?;
                        Ok(NativeParameter {
                            sequence: sequence as u16,
                            name: tables.string(name)?.to_owned(),
                            flags: flags as u16,
                            marshal: marshaling.get(&(param * 2 + 1)).map(|bytes| bytes.to_vec()),
                        })
                    })
                    .collect::<Result<Vec<_>, Error>>()?;
                let (module, entry_point, pinvoke_flags) = match import {
                    Some((flags, name, module)) => {
                        let [module] = tables.row(26, module)?;
                        (
                            Some(tables.string(module)?.to_owned()),
                            Some(tables.string(name)?.to_owned()),
                            Some(flags as u16),
                        )
                    }
                    None => (None, None, None),
                };
                result.push(NativeMethod {
                    metadata_token: 0x0600_0000
                        | u32::try_from(id)
                            .ok()
                            .filter(|&id| id <= 0x00ff_ffff)
                            .ok_or(Error::Invalid("CLI MethodDef token overflow"))?,
                    class: self.type_def(class, 0)?,
                    name: tables.string(name)?.to_owned(),
                    module,
                    entry_point,
                    signature: signature.display(),
                    method_flags: flags as u16,
                    implementation_flags: impl_flags as u16,
                    signature_convention: signature.convention,
                    shape: signature,
                    pinvoke_flags,
                    internal_call,
                    parameters,
                });
            }
        }
        Ok(result)
    }

    fn library_references(&self) -> Result<Vec<LibraryReference>, Error> {
        let mut result: Vec<_> = self
            .scoped_library_references()?
            .into_iter()
            .map(|reference| {
                let (signature, convention) = match reference.signature {
                    Some(MemberSignature::Field(shape)) => (Some(shape.to_string()), None),
                    Some(MemberSignature::Method(shape)) => {
                        (Some(shape.display()), Some(shape.convention))
                    }
                    None => (None, None),
                };
                LibraryReference {
                    assembly: reference.assembly,
                    class: reference.owner.to_string(),
                    member: reference.member,
                    signature,
                    convention,
                }
            })
            .collect();
        result.sort_unstable();
        result.dedup();
        Ok(result)
    }

    pub(super) fn canonical_library_references(
        &self,
    ) -> Result<Vec<CanonicalLibraryReference>, Error> {
        let mut references = self.scoped_library_references()?;
        for reference in &mut references {
            reference.assembly.make_ascii_lowercase();
        }
        references.sort_unstable();
        references.dedup();
        Ok(references)
    }

    fn scoped_library_references(&self) -> Result<Vec<CanonicalLibraryReference>, Error> {
        let tables = &self.tables;
        let mut result = Vec::new();
        for id in tables.ids(1) {
            let (assembly, class) = self.type_ref(id, 0)?;
            if let Some(assembly) = assembly.filter(|name| is_base_library(name)) {
                result.push(CanonicalLibraryReference {
                    assembly: assembly.into(),
                    owner: scoped_name(Some(assembly), class),
                    member: None,
                    signature: None,
                });
            }
        }
        for id in tables.ids(10) {
            let [parent, name, blob] = tables.row(10, id)?;
            let (assembly, owner) = match parent & 7 {
                1 => {
                    let (assembly, name) = self.type_ref(parent >> 3, 0)?;
                    (assembly, scoped_name(assembly, name))
                }
                4 => {
                    let [spec] = tables.row(27, parent >> 3)?;
                    let assembly = Cell::new(None);
                    let first = Cell::new(true);
                    let resolve = self.type_resolver();
                    let owner = signature::type_spec(
                        tables.blob(spec)?,
                        &|coded, depth| {
                            if first.replace(false) && coded & 3 == 1 {
                                let (scope, name) = self.type_ref((coded >> 2) as usize, depth)?;
                                assembly.set(scope);
                                Ok(scoped_name(scope, name))
                            } else {
                                resolve(coded, depth)
                            }
                        },
                        0,
                    )?;
                    (assembly.get(), owner)
                }
                _ => continue,
            };
            if let Some(assembly) = assembly.filter(|name| is_base_library(name)) {
                let blob = tables.blob(blob)?;
                let resolve = self.type_resolver();
                let signature = if blob.starts_with(&[6]) {
                    MemberSignature::Field(signature::field(blob, &resolve)?)
                } else {
                    MemberSignature::Method(signature::method(blob, &resolve)?)
                };
                result.push(CanonicalLibraryReference {
                    assembly: assembly.into(),
                    owner,
                    member: Some(tables.string(name)?.to_owned()),
                    signature: Some(signature),
                });
            }
        }
        Ok(result)
    }

    pub(super) fn assembly_ref(&self, id: usize) -> Result<&'a str, Error> {
        let [_, _, _, _, _, _, name] = self.tables.row(35, id)?;
        self.tables.string(name)
    }

    pub(super) fn type_def(&self, id: usize, depth: usize) -> Result<String, Error> {
        check_depth(depth)?;
        let [_, name, namespace] = self.tables.row(2, id)?;
        let name = self.tables.string(name)?;
        if let Some(parent) = self.nested.get(&id) {
            return Ok(format!("{}+{name}", self.type_def(*parent, depth + 1)?));
        }
        Ok(qualified(self.tables.string(namespace)?, name))
    }

    fn type_ref(&self, id: usize, depth: usize) -> Result<(Option<&'a str>, String), Error> {
        check_depth(depth)?;
        let [scope, name, namespace] = self.tables.row(1, id)?;
        let name = self.tables.string(name)?;
        if scope & 3 == 3 {
            let (assembly, parent) = self.type_ref(scope >> 2, depth + 1)?;
            return Ok((assembly, format!("{parent}+{name}")));
        }
        let assembly = if scope & 3 == 2 {
            Some(self.assembly_ref(scope >> 2)?)
        } else {
            None
        };
        Ok((assembly, qualified(self.tables.string(namespace)?, name)))
    }

    fn current_module_type_scope(&self, id: usize, depth: usize) -> Result<Option<&'a str>, Error> {
        check_depth(depth)?;
        let [scope] = self.tables.row(1, id)?;
        match scope & 3 {
            0 if scope >> 2 == 1 => Ok(Some(self.assembly)),
            3 => self.current_module_type_scope(scope >> 2, depth + 1),
            _ => Ok(None),
        }
    }

    pub(super) fn type_resolver(&self) -> impl Fn(u32, usize) -> Result<TypeShape, Error> + '_ {
        let remaining = Cell::new(256);
        move |coded, depth| self.signature_type(coded, depth, &remaining)
    }

    fn signature_type(
        &self,
        coded: u32,
        depth: usize,
        remaining: &Cell<usize>,
    ) -> Result<TypeShape, Error> {
        check_depth(depth)?;
        let id = (coded >> 2) as usize;
        match coded & 3 {
            0 => Ok(scoped_name(Some(self.assembly), self.type_def(id, depth)?)),
            1 => {
                let (assembly, name) = self.type_ref(id, depth)?;
                let assembly = match assembly {
                    Some(_) => assembly,
                    None => self.current_module_type_scope(id, depth)?,
                };
                Ok(scoped_name(assembly, name))
            }

            2 => {
                // Bound transitive expansion even when a DAG repeats the same TypeSpec.
                remaining.set(
                    remaining
                        .get()
                        .checked_sub(1)
                        .ok_or(Error::Invalid("CLI TypeSpec expansion limit"))?,
                );
                let [blob] = self.tables.row(27, id)?;
                signature::type_spec(
                    self.tables.blob(blob)?,
                    &|coded, depth| self.signature_type(coded, depth, remaining),
                    depth,
                )
            }
            _ => Err(Error::Invalid("CLI signature type token")),
        }
    }
}

fn scoped_name(assembly: Option<&str>, name: String) -> TypeShape {
    TypeShape::Named {
        assembly: assembly.map(str::to_ascii_lowercase),
        name,
    }
}

fn is_base_library(name: &str) -> bool {
    ["mscorlib", "System", "System.Xml"]
        .iter()
        .any(|library| name.eq_ignore_ascii_case(library))
}

pub(super) fn qualified(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.into()
    } else {
        format!("{namespace}.{name}")
    }
}

pub(super) fn check_depth(depth: usize) -> Result<(), Error> {
    if depth > 48 {
        Err(Error::Invalid("CLI type scope nesting limit"))
    } else {
        Ok(())
    }
}
