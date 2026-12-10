use std::collections::BTreeMap;

use super::{
    inventory::{check_depth, qualified, Model},
    signature, streams,
    tables::Tables,
    Error, MemberSignature, TypeShape,
};

/// Definitions and exported types in one managed assembly.
#[derive(Debug)]
pub struct DefinitionInventory {
    pub assembly: String,
    pub types: Vec<TypeDefinition>,
    pub forwards: Vec<TypeForward>,
}

/// A TypeDef and all of its member declarations, with their original visibility flags.
#[derive(Debug)]
pub struct TypeDefinition {
    pub name: String,
    pub flags: u32,
    /// Number of type-owned GenericParam rows, including outer parameters on nested types.
    pub generic_arity: usize,
    pub base: Option<TypeShape>,
    pub interfaces: Vec<TypeShape>,
    pub members: Vec<MemberDefinition>,
}

/// A field or method declared directly on the owning TypeDef.
#[derive(Debug)]
pub struct MemberDefinition {
    pub name: String,
    pub flags: u16,
    pub signature: MemberSignature,
}

/// An ExportedType row. A missing assembly leaves module-based exports unresolved.
#[derive(Debug)]
pub struct TypeForward {
    pub name: String,
    pub target_assembly: Option<String>,
}

/// Reads assembly definitions and forwarding metadata without loading managed code.
pub fn definition_inventory(image: &[u8]) -> Result<DefinitionInventory, Error> {
    Model::new(Tables::new(streams(image)?)?)?.definitions()
}

impl Model<'_> {
    fn definitions(&self) -> Result<DefinitionInventory, Error> {
        let tables = &self.tables;
        let mut generic_arities = self.type_generic_arities()?;
        let mut interfaces = BTreeMap::<usize, Vec<TypeShape>>::new();
        for id in tables.ids(9) {
            let [owner, interface] = tables.row(9, id)?;
            if !tables.ids(2).contains(&owner) || interface == 0 {
                return Err(Error::Invalid("CLI interface implementation"));
            }
            interfaces
                .entry(owner)
                .or_default()
                .push(self.type_resolver()(interface as u32, 0)?);
        }
        let mut types = Vec::new();
        let mut classes = tables.ids(2).peekable();
        while let Some(id) = classes.next() {
            let name = self.type_def(id, 0)?;
            if name == "<Module>" {
                continue;
            }
            let [flags, _, _, extends, first_field, first_method] = tables.row(2, id)?;
            let next = classes
                .peek()
                .map(|&next| tables.row::<6>(2, next))
                .transpose()?;
            let base = (extends != 0)
                .then(|| self.type_resolver()(extends as u32, 0))
                .transpose()?;
            let mut members = Vec::new();
            for field in tables.list(3, 4, first_field, next.map(|row| row[4]))? {
                let [flags, name, blob] = tables.row(4, field?)?;
                let ty = signature::field(tables.blob(blob)?, &self.type_resolver())?;
                members.push(MemberDefinition {
                    name: tables.string(name)?.to_owned(),
                    flags: flags as u16,
                    signature: MemberSignature::Field(ty),
                });
            }
            for method in tables.list(5, 6, first_method, next.map(|row| row[5]))? {
                let [_, _, flags, name, blob, _] = tables.row(6, method?)?;
                let shape = signature::method(tables.blob(blob)?, &self.type_resolver())?;
                members.push(MemberDefinition {
                    name: tables.string(name)?.to_owned(),
                    flags: flags as u16,
                    signature: MemberSignature::Method(shape),
                });
            }
            types.push(TypeDefinition {
                name,
                flags: flags as u32,
                generic_arity: generic_arities.remove(&id).unwrap_or_default(),
                base,
                interfaces: interfaces.remove(&id).unwrap_or_default(),
                members,
            });
        }
        let forwards = tables
            .ids(39)
            .map(|id| self.exported_type(id, 0))
            .collect::<Result<_, _>>()?;
        Ok(DefinitionInventory {
            assembly: self.assembly.to_owned(),
            types,
            forwards,
        })
    }

    fn type_generic_arities(&self) -> Result<BTreeMap<usize, usize>, Error> {
        let tables = &self.tables;
        let mut parameters = BTreeMap::<usize, Vec<usize>>::new();
        for id in tables.ids(42) {
            let [number, _, owner] = tables.row(42, id)?;
            let owner_table = if owner & 1 == 0 { 2 } else { 6 };
            if !tables.ids(owner_table).contains(&(owner >> 1)) {
                return Err(Error::Invalid("CLI generic parameter owner"));
            }
            parameters.entry(owner).or_default().push(number);
        }

        let mut types = BTreeMap::new();
        for (owner, mut numbers) in parameters {
            numbers.sort_unstable();
            if numbers.iter().copied().ne(0..numbers.len()) {
                return Err(Error::Invalid("CLI generic parameter ordinals"));
            }
            if owner & 1 == 0 {
                types.insert(owner >> 1, numbers.len());
            }
        }
        Ok(types)
    }

    fn exported_type(&self, id: usize, depth: usize) -> Result<TypeForward, Error> {
        const FORWARDER: usize = 0x0020_0000;
        check_depth(depth)?;
        let [flags, _, name, namespace, implementation] = self.tables.row(39, id)?;
        let name = self.tables.string(name)?;
        let target = implementation >> 2;
        let kind = implementation & 3;
        if target == 0 {
            return Err(Error::Invalid("CLI exported type implementation"));
        }
        if kind == 2 {
            let parent = self.exported_type(target, depth + 1)?;
            return Ok(TypeForward {
                name: format!("{}+{name}", parent.name),
                target_assembly: parent.target_assembly,
            });
        }
        let target_assembly = match kind {
            0 => {
                let _: [usize; 3] = self.tables.row(38, target)?;
                None
            }
            1 => {
                let target = self.assembly_ref(target)?;
                (flags & FORWARDER != 0).then(|| target.to_owned())
            }
            _ => return Err(Error::Invalid("CLI exported type implementation")),
        };
        Ok(TypeForward {
            name: qualified(self.tables.string(namespace)?, name),
            target_assembly,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clr::{PrimitiveType, Streams};
    use proptest::prelude::*;

    /// Synthetic `#~`, `#Strings` and `#Blob` streams covering every table
    /// that definitions and canonical references read.
    fn fixture() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut strings = vec![0];
        let mut string = |value: &str| {
            let index = strings.len() as u16;
            strings.extend_from_slice(value.as_bytes());
            strings.push(0);
            index
        };
        let module = string("<Module>");
        let assembly = string("MsCorLib");
        let identical_assembly = string("MSCORLIB");
        let other = string("Other");
        let namespace = string("Fixture");
        let demo = string("Demo");
        let base = string("Base");
        let parent = string("Parent");
        let value = string("Value");
        let get = string("Get");
        let hidden = string("Hidden");
        let forwarded = string("Moved");
        let nested = string("Nested");
        let inner = string("Inner`1");
        let generic_t = string("T");
        let generic_u = string("U");
        let external = string("External");
        let file = string("Part.netmodule");

        let mut blobs = vec![0];
        let mut blob = |bytes: &[u8]| {
            let index = blobs.len() as u16;
            blobs.push(bytes.len() as u8);
            blobs.extend_from_slice(bytes);
            index
        };
        let definition = blob(&[0x20, 1, 0x12, 12, 0x10, 0x08]);
        let reference = blob(&[0x20, 1, 0x12, 13, 0x10, 0x08]);
        let generic_method = blob(&[0x30, 1, 0, 0x1e, 0]);
        let field = blob(&[0x06, 0x08]);

        let mut manifest = vec![0; 16];
        manifest.extend(shorts(&[0, assembly, 0]));
        let assembly_ref = |name| {
            let mut record = vec![0; 12];
            record.extend(shorts(&[0, name, 0, 0]));
            record
        };
        let type_def = |name, ns, extends, first_field, first_method| {
            words_and_shorts(&[1], &[name, ns, extends, first_field, first_method])
        };
        let method = |flags, name, blob| words_and_shorts(&[0], &[0, flags, name, blob, 1]);
        let rows = [
            (
                1,
                vec![
                    shorts(&[6, demo, namespace]),
                    shorts(&[10, parent, namespace]),
                    shorts(&[6, base, namespace]),
                    shorts(&[14, demo, namespace]),
                ],
            ),
            (
                2,
                vec![
                    type_def(module, 0, 0, 1, 1),
                    type_def(demo, namespace, 9, 1, 1),
                    type_def(base, namespace, 0, 2, 3),
                    words_and_shorts(&[2], &[inner, 0, 0, 2, 3]),
                ],
            ),
            (4, vec![shorts(&[4, value, field])]),
            (
                6,
                vec![
                    method(6, get, definition),
                    method(1, hidden, generic_method),
                ],
            ),
            (9, vec![shorts(&[2, 9])]),
            (
                10,
                vec![shorts(&[9, get, reference]), shorts(&[9, value, field])],
            ),
            (14, vec![shorts(&[2, 8, 0])]),
            (32, vec![manifest]),
            (
                35,
                vec![
                    assembly_ref(assembly),
                    assembly_ref(other),
                    assembly_ref(identical_assembly),
                ],
            ),
            (38, vec![words_and_shorts(&[0], &[file, 0])]),
            (
                39,
                vec![
                    words_and_shorts(&[0x0020_0000, 0], &[forwarded, namespace, 9]),
                    words_and_shorts(&[0, 0], &[nested, 0, 6]),
                    words_and_shorts(&[1, 0], &[external, namespace, 4]),
                ],
            ),
            (41, vec![shorts(&[4, 2])]),
            (
                42,
                vec![
                    shorts(&[0, 0, 4, generic_t]),
                    shorts(&[0, 0, 5, generic_t]),
                    shorts(&[0, 0, 8, generic_t]),
                    shorts(&[1, 0, 8, generic_u]),
                ],
            ),
        ];
        let valid = rows.iter().fold(0u64, |mask, (id, _)| mask | (1 << id));
        let mut tables = vec![0; 24];
        tables[8..16].copy_from_slice(&valid.to_le_bytes());
        for (_, rows) in &rows {
            tables.extend((rows.len() as u32).to_le_bytes());
        }
        for (_, rows) in rows {
            tables.extend(rows.into_iter().flatten());
        }
        (tables, strings, blobs)
    }

    fn model<'a>(tables: &'a [u8], strings: &'a [u8], blobs: &'a [u8]) -> Result<Model<'a>, Error> {
        Model::new(Tables::new(Streams {
            tables,
            strings,
            blobs: Some(blobs),
            version: "fixture",
            delta: false,
        })?)
    }

    #[test]
    fn definitions_and_imports_share_shapes_and_keep_owners() -> Result<(), Error> {
        let (tables, strings, blobs) = fixture();
        let model = Model::new(Tables::new(Streams {
            tables: &tables,
            strings: &strings,
            blobs: Some(&blobs),
            version: "fixture",
            delta: false,
        })?)?;

        let result = model.definitions()?;
        assert_eq!(result.assembly, "MsCorLib");
        assert_eq!(result.types.len(), 3);
        let demo = &result.types[0];
        assert_eq!(demo.name, "Fixture.Demo");
        assert_eq!(demo.generic_arity, 1);
        assert_eq!(result.types[1].generic_arity, 0);
        assert_eq!(result.types[2].name, "Fixture.Demo+Inner`1");
        assert_eq!(result.types[2].generic_arity, 2);
        let parent = TypeShape::Named {
            assembly: Some("other".into()),
            name: "Fixture.Parent".into(),
        };
        assert_eq!(demo.base.as_ref(), Some(&parent));
        assert_eq!(demo.interfaces, [parent]);
        assert_eq!(demo.members.len(), 3);
        assert_eq!(demo.members[2].name, "Hidden");
        assert_eq!(demo.members[2].flags & 7, 1);
        assert_eq!(demo.members[0].flags & 7, 4);
        assert_eq!(
            demo.members[0].signature,
            MemberSignature::Field(TypeShape::Primitive(PrimitiveType::I32))
        );
        let imports = model.canonical_library_references()?;
        assert_eq!(imports.len(), 4);
        assert!(imports
            .iter()
            .all(|reference| reference.assembly == "mscorlib"));
        for member in &demo.members[..2] {
            let reference = imports
                .iter()
                .find(|item| item.member.as_ref() == Some(&member.name))
                .unwrap();
            assert_eq!(
                reference.owner,
                TypeShape::Named {
                    assembly: Some("mscorlib".into()),
                    name: demo.name.clone(),
                }
            );
            assert_eq!(reference.signature.as_ref(), Some(&member.signature));
        }
        let MemberSignature::Method(shape) = &demo.members[1].signature else {
            panic!("missing method signature");
        };
        assert_eq!(shape.convention, 0x20);
        assert_eq!(shape.display(), "Fixture.Base(int32&)");
        assert_eq!(result.forwards[0].name, "Fixture.Moved");
        assert_eq!(result.forwards[0].target_assembly.as_deref(), Some("Other"));
        assert_eq!(result.forwards[1].name, "Fixture.Moved+Nested");
        assert_eq!(result.forwards[1].target_assembly.as_deref(), Some("Other"));
        assert_eq!(result.forwards[2].name, "Fixture.External");
        assert_eq!(result.forwards[2].target_assembly, None);
        Ok(())
    }

    proptest! {
        #[test]
        fn corrupted_streams_never_panic(
            edits in prop::collection::vec((0usize..3, any::<prop::sample::Index>(), any::<u8>()), 1..16),
            truncate in prop::option::of((0usize..3, any::<prop::sample::Index>())),
        ) {
            let mut streams = {
                let (tables, strings, blobs) = fixture();
                [tables, strings, blobs]
            };
            for (stream, index, value) in edits {
                let stream = &mut streams[stream];
                let position = index.index(stream.len());
                stream[position] = value;
            }
            if let Some((stream, index)) = truncate {
                let stream = &mut streams[stream];
                let length = index.index(stream.len() + 1);
                stream.truncate(length);
            }
            let [tables, strings, blobs] = &streams;
            if let Ok(model) = model(tables, strings, blobs) {
                let _ = model.definitions();
                let _ = model.canonical_library_references();
            }
        }

        #[test]
        fn arbitrary_images_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..2048)) {
            let _ = definition_inventory(&bytes);
            let _ = crate::clr::inventory(&bytes);
            let _ = crate::clr::canonical_library_references(&bytes);
        }
    }

    fn shorts(values: &[u16]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn words_and_shorts(words: &[u32], tail: &[u16]) -> Vec<u8> {
        let mut bytes: Vec<_> = words.iter().flat_map(|value| value.to_le_bytes()).collect();
        bytes.extend(shorts(tail));
        bytes
    }
}
