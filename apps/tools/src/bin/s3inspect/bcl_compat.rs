use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

use anyhow::{ensure, Context, Result};
use oh_formats::clr::{
    self, CanonicalLibraryReference, MemberSignature, NominalKind, TypeDefinition, TypeShape,
};

use super::assemblies;

const BASE_LIBRARIES: [&str; 3] = ["mscorlib", "System", "System.Xml"];

#[derive(Default)]
struct Library {
    types: BTreeMap<String, TypeDefinition>,
    forwards: BTreeMap<String, Option<String>>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Outcome {
    Declared,
    MissingType,
    MissingMember,
    UnresolvedForward,
    UnresolvedInheritance,
    UnresolvedGenericOwner,
    UnresolvedSignature,
}

impl Outcome {
    const ALL: [Self; 7] = [
        Self::Declared,
        Self::MissingType,
        Self::MissingMember,
        Self::UnresolvedForward,
        Self::UnresolvedInheritance,
        Self::UnresolvedGenericOwner,
        Self::UnresolvedSignature,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::MissingType => "missing-type",
            Self::MissingMember => "missing-member",
            Self::UnresolvedForward => "unresolved-forward",
            Self::UnresolvedInheritance => "unresolved-inheritance",
            Self::UnresolvedGenericOwner => "unresolved-generic-owner",
            Self::UnresolvedSignature => "unresolved-signature",
        }
    }
}

pub(super) fn run(game_dir: &Path, profile_dir: &Path, output: &mut impl Write) -> Result<()> {
    let profiles = BASE_LIBRARIES.map(|name| read_library(profile_dir, name));
    let [mscorlib, system, xml] = profiles;
    let profiles = [mscorlib?, system?, xml?];
    let mut inputs = BTreeMap::<CanonicalLibraryReference, BTreeSet<String>>::new();
    let mut retained = 0;
    let mut replaced = 0;
    assemblies::visit(game_dir, |key, package, image| {
        let imports = clr::canonical_library_references(&image.image).with_context(|| {
            format!(
                "read CLR imports from {} in {package} ({key})",
                image.metadata.module_name
            )
        })?;
        if library_index(&imports.assembly).is_some() {
            replaced += 1;
        } else {
            retained += 1;
            for reference in imports.references {
                inputs
                    .entry(reference)
                    .or_default()
                    .insert(imports.assembly.clone());
            }
        }
        Ok(())
    })?;
    ensure!(retained != 0, "no non-BCL managed assembly inputs found");

    let mut counts = [
        BTreeMap::<Outcome, usize>::new(),
        BTreeMap::new(),
        BTreeMap::new(),
    ];
    let mut unresolved_or_missing = Vec::new();
    for (reference, callers) in &inputs {
        let index = library_index(&reference.assembly).context("unexpected canonical BCL scope")?;
        let outcome = compare(&profiles, reference);
        *counts[index].entry(outcome).or_default() += 1;
        if outcome != Outcome::Declared {
            unresolved_or_missing.push((reference, callers, outcome));
        }
    }

    writeln!(output, "BCL compatibility metadata report")?;
    writeln!(
        output,
        "Candidate profile files: mscorlib.dll, System.dll, System.Xml.dll"
    )?;
    writeln!(output, "Managed inputs: {} scanned, {retained} retained, {replaced} replaced BCL inputs excluded as callers", retained + replaced)?;
    writeln!(output, "Unique references: {}", inputs.len())?;
    writeln!(output, "Scope: declared CLR shapes by simple assembly name. Accessibility, assembly binding and execution require separate checks.")?;
    for (name, counts) in BASE_LIBRARIES.into_iter().zip(&counts) {
        write!(output, "{name}")?;
        for status in Outcome::ALL {
            write!(
                output,
                "\t{}={}",
                status.label(),
                counts.get(&status).copied().unwrap_or_default()
            )?;
        }
        writeln!(output)?;
    }
    writeln!(
        output,
        "\nStatus\tAssembly\tType\tMember\tSignature\tImporters"
    )?;
    for (reference, callers, outcome) in unresolved_or_missing {
        let owner = match &reference.owner {
            TypeShape::Named { name, .. } => name.escape_debug().to_string(),
            other => format!("{other:?}"),
        };
        let signature = reference
            .signature
            .as_ref()
            .map_or_else(String::new, |shape| format!("{shape:?}"));
        let importers = callers
            .iter()
            .map(|caller| caller.escape_debug().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            output,
            "{}\t{}\t{owner}\t{}\t{signature}\t{importers}",
            outcome.label(),
            reference.assembly.escape_debug(),
            reference
                .member
                .as_deref()
                .unwrap_or_default()
                .escape_debug()
        )?;
    }
    Ok(())
}

fn library_index(name: &str) -> Option<usize> {
    BASE_LIBRARIES
        .iter()
        .position(|expected| name.eq_ignore_ascii_case(expected))
}

fn read_library(directory: &Path, name: &str) -> Result<Library> {
    let path = directory.join(format!("{name}.dll"));
    let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    let candidate = clr::definition_inventory(&bytes)
        .with_context(|| format!("read CLR definitions from {}", path.display()))?;
    ensure!(
        candidate.assembly.eq_ignore_ascii_case(name),
        "{} declares assembly {}, expected {name}",
        path.display(),
        candidate.assembly
    );
    let mut types = BTreeMap::new();
    for definition in candidate.types {
        let name = definition.name.clone();
        ensure!(
            types.insert(name.clone(), definition).is_none(),
            "duplicate type {name} in {}",
            path.display()
        );
    }
    let mut forwards = BTreeMap::new();
    for forward in candidate.forwards {
        forwards
            .entry(forward.name)
            .and_modify(|target| *target = None)
            .or_insert(forward.target_assembly);
    }
    Ok(Library { types, forwards })
}

fn resolve_type<'a>(
    profiles: &'a [Library; 3],
    mut index: usize,
    name: &str,
) -> Result<(&'a TypeDefinition, usize), Outcome> {
    let origin = index;
    let mut visited = 0u8;
    loop {
        let bit = 1u8 << index;
        if visited & bit != 0 {
            return Err(Outcome::UnresolvedForward);
        }
        visited |= bit;
        let library = &profiles[index];
        let declared = library.types.get(name);
        match (declared, library.forwards.get(name)) {
            (Some(ty), None) => return Ok((ty, index)),
            (None, Some(Some(target))) => {
                index = library_index(target).ok_or(Outcome::UnresolvedForward)?
            }
            (None, None) if index == origin => return Err(Outcome::MissingType),
            _ => return Err(Outcome::UnresolvedForward),
        }
    }
}

fn nominal_kind(ty: &TypeDefinition) -> Option<NominalKind> {
    const INTERFACE: u32 = 0x20;
    match &ty.base {
        Some(TypeShape::Named {
            assembly: Some(assembly),
            name,
        }) => {
            if matches!(name.as_str(), "System.ValueType" | "System.Enum") {
                assembly
                    .eq_ignore_ascii_case("mscorlib")
                    .then_some(NominalKind::ValueType)
            } else {
                Some(NominalKind::Class)
            }
        }
        Some(
            base @ TypeShape::Generic {
                kind: NominalKind::Class,
                ..
            },
        ) if comparable_type(base) => Some(NominalKind::Class),
        None if ty.flags & INTERFACE != 0 => Some(NominalKind::Class),
        _ => None,
    }
}

fn signature_with_resolved_scopes(
    profiles: &[Library; 3],
    signature: &MemberSignature,
) -> Result<MemberSignature, Outcome> {
    let mut signature = signature.clone();
    match &mut signature {
        MemberSignature::Field(ty) => resolve_scopes(profiles, ty)?,
        MemberSignature::Method(method) => {
            resolve_scopes(profiles, &mut method.result)?;
            for parameter in &mut method.parameters {
                resolve_scopes(profiles, parameter)?;
            }
        }
    }
    Ok(signature)
}

fn resolve_scopes(profiles: &[Library; 3], ty: &mut TypeShape) -> Result<(), Outcome> {
    match ty {
        TypeShape::Named {
            assembly: Some(assembly),
            name,
        } => {
            if let Some(index) = library_index(assembly) {
                match resolve_type(profiles, index, name) {
                    Ok((_, declaring)) if declaring != index => {
                        *assembly = BASE_LIBRARIES[declaring].to_ascii_lowercase();
                    }
                    Ok(_) | Err(Outcome::MissingType) => {}
                    Err(outcome) => return Err(outcome),
                }
            }
        }
        TypeShape::Nominal {
            target: element, ..
        }
        | TypeShape::Pointer(element)
        | TypeShape::ByRef(element)
        | TypeShape::SzArray(element)
        | TypeShape::Array { element, .. } => resolve_scopes(profiles, element)?,
        TypeShape::Generic {
            definition,
            arguments,
            ..
        } => {
            resolve_scopes(profiles, definition)?;
            for argument in arguments {
                resolve_scopes(profiles, argument)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn compare(profiles: &[Library; 3], reference: &CanonicalLibraryReference) -> Outcome {
    let (definition, constructed) = match &reference.owner {
        TypeShape::Generic {
            kind,
            definition,
            arguments,
        } => (definition.as_ref(), Some((*kind, arguments))),
        owner => (owner, None),
    };
    let unresolved_owner = if constructed.is_some() {
        Outcome::UnresolvedGenericOwner
    } else {
        Outcome::UnresolvedSignature
    };
    let TypeShape::Named {
        assembly: Some(assembly),
        name,
    } = definition
    else {
        return unresolved_owner;
    };
    let Some(index) = library_index(&reference.assembly)
        .filter(|_| assembly.eq_ignore_ascii_case(&reference.assembly))
    else {
        return unresolved_owner;
    };
    let (ty, declaring) = match resolve_type(profiles, index, name) {
        Ok(found) => found,
        Err(Outcome::MissingType) if constructed.is_some() => return unresolved_owner,
        Err(outcome) => return outcome,
    };
    if let Some((kind, arguments)) = constructed {
        if arguments.is_empty()
            || arguments.len() != ty.generic_arity
            || nominal_kind(ty) != Some(kind)
            || !arguments.iter().all(comparable_type)
        {
            return Outcome::UnresolvedGenericOwner;
        }
    }
    let (member, signature) = match (&reference.member, &reference.signature) {
        (None, None) => return Outcome::Declared,
        (Some(member), Some(signature)) if comparable_signature(signature) => (member, signature),
        _ => return Outcome::UnresolvedSignature,
    };
    let mut unknown_overload = false;
    let mut unresolved_forward = false;
    let mut resolved_signature = None;
    for candidate in ty
        .members
        .iter()
        .filter(|candidate| &candidate.name == member)
    {
        if &candidate.signature == signature {
            return Outcome::Declared;
        }
        if comparable_signature(&candidate.signature) {
            let expected = resolved_signature
                .get_or_insert_with(|| signature_with_resolved_scopes(profiles, signature));
            match (
                expected.as_ref(),
                signature_with_resolved_scopes(profiles, &candidate.signature),
            ) {
                (Ok(expected), Ok(candidate)) if expected == &candidate => {
                    return Outcome::Declared
                }
                (Err(_), _) | (_, Err(_)) => unresolved_forward = true,
                _ => {}
            }
        } else {
            unknown_overload = true;
        }
    }
    if unknown_overload {
        return Outcome::UnresolvedSignature;
    }
    if unresolved_forward {
        return Outcome::UnresolvedForward;
    }
    if constructed.is_some() {
        return Outcome::UnresolvedGenericOwner;
    }
    if declaring != index {
        return Outcome::UnresolvedForward;
    }
    let constructor = matches!(signature, MemberSignature::Method(_))
        && matches!(member.as_str(), ".ctor" | ".cctor");
    if !constructor && (ty.base.is_some() || !ty.interfaces.is_empty()) {
        Outcome::UnresolvedInheritance
    } else {
        Outcome::MissingMember
    }
}

fn comparable_signature(signature: &MemberSignature) -> bool {
    match signature {
        MemberSignature::Field(ty) => comparable_type(ty),
        MemberSignature::Method(method) => {
            method.convention & 0x0f == 0
                && method.vararg_start.is_none()
                && comparable_type(&method.result)
                && method.parameters.iter().all(comparable_type)
        }
    }
}

fn comparable_type(ty: &TypeShape) -> bool {
    match ty {
        TypeShape::Primitive(_) | TypeShape::TypeParameter(_) | TypeShape::MethodParameter(_) => {
            true
        }
        TypeShape::Named { assembly, .. } => assembly.is_some(),
        TypeShape::Nominal {
            target: element, ..
        }
        | TypeShape::Pointer(element)
        | TypeShape::ByRef(element)
        | TypeShape::SzArray(element) => comparable_type(element),
        TypeShape::Array {
            element,
            sizes,
            bounds,
            ..
        } => comparable_type(element) && sizes.is_empty() && bounds.is_empty(),
        TypeShape::Generic {
            definition,
            arguments,
            ..
        } => comparable_type(definition) && arguments.iter().all(comparable_type),
        TypeShape::FunctionPointer(_) | TypeShape::Pinned(_) | TypeShape::Modifier { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use oh_formats::clr::{MemberDefinition, MethodShape, PrimitiveType};

    use super::*;

    fn named(assembly: &str, name: &str) -> TypeShape {
        TypeShape::Named {
            assembly: Some(assembly.into()),
            name: name.into(),
        }
    }

    fn method(convention: u8, generic_arity: u32) -> MemberSignature {
        MemberSignature::Method(MethodShape {
            convention,
            generic_arity,
            result: TypeShape::Primitive(PrimitiveType::Void),
            parameters: vec![TypeShape::Nominal {
                kind: NominalKind::Class,
                target: Box::new(named("system", "Synthetic.Argument")),
            }],
            vararg_start: None,
        })
    }

    #[test]
    fn declarations_compare_convention_and_generic_arity() {
        let signature = method(0x30, 1);
        let mut profiles: [Library; 3] = std::array::from_fn(|_| Library::default());
        profiles[1].types.insert(
            "Synthetic.Widget".into(),
            TypeDefinition {
                name: "Synthetic.Widget".into(),
                flags: 0,
                generic_arity: 0,
                base: None,
                interfaces: Vec::new(),
                members: vec![MemberDefinition {
                    name: "Transform".into(),
                    flags: 0,
                    signature: signature.clone(),
                }],
            },
        );
        let mut reference = CanonicalLibraryReference {
            assembly: "System".into(),
            owner: named("System", "Synthetic.Widget"),
            member: Some("Transform".into()),
            signature: Some(signature),
        };
        assert_eq!(compare(&profiles, &reference), Outcome::Declared);
        reference.signature = Some(method(0x10, 1));
        assert_eq!(compare(&profiles, &reference), Outcome::MissingMember);
        reference.signature = Some(method(0x30, 2));
        assert_eq!(compare(&profiles, &reference), Outcome::MissingMember);
        let MemberSignature::Method(mut wrong_kind) = method(0x30, 1) else {
            unreachable!();
        };
        wrong_kind.parameters[0] = TypeShape::Nominal {
            kind: NominalKind::ValueType,
            target: Box::new(named("system", "Synthetic.Argument")),
        };
        reference.signature = Some(MemberSignature::Method(wrong_kind));
        assert_eq!(compare(&profiles, &reference), Outcome::MissingMember);
    }

    #[test]
    fn uncertain_resolution_does_not_count_as_missing() {
        let mut profiles: [Library; 3] = std::array::from_fn(|_| Library::default());
        let mut reference = CanonicalLibraryReference {
            assembly: "System".into(),
            owner: named("System", "Synthetic.Widget"),
            member: Some("Transform".into()),
            signature: Some(method(0x20, 0)),
        };
        assert_eq!(compare(&profiles, &reference), Outcome::MissingType);
        profiles[1].forwards.insert("Synthetic.Widget".into(), None);
        assert_eq!(compare(&profiles, &reference), Outcome::UnresolvedForward);
        profiles[1].forwards.clear();
        profiles[1].types.insert(
            "Synthetic.Widget".into(),
            TypeDefinition {
                name: "Synthetic.Widget".into(),
                flags: 0,
                generic_arity: 0,
                base: Some(named("mscorlib", "System.Object")),
                interfaces: Vec::new(),
                members: Vec::new(),
            },
        );
        assert_eq!(
            compare(&profiles, &reference),
            Outcome::UnresolvedInheritance
        );
        reference.member = Some(".ctor".into());
        assert_eq!(compare(&profiles, &reference), Outcome::MissingMember);
        reference.signature = Some(MemberSignature::Field(TypeShape::Named {
            assembly: None,
            name: "Synthetic.Unscoped".into(),
        }));
        assert_eq!(compare(&profiles, &reference), Outcome::UnresolvedSignature);
        reference.owner = TypeShape::Generic {
            kind: NominalKind::Class,
            definition: Box::new(named("System", "Synthetic.Box`1")),
            arguments: vec![named("mscorlib", "System.Int32")],
        };
        assert_eq!(
            compare(&profiles, &reference),
            Outcome::UnresolvedGenericOwner
        );
    }

    #[test]
    fn constructed_owner_requires_matching_open_shape_kind_and_arity() {
        const NAME: &str = "Synthetic.Box`1";
        let mut profiles: [Library; 3] = std::array::from_fn(|_| Library::default());
        profiles[1].types.insert(
            NAME.into(),
            TypeDefinition {
                name: NAME.into(),
                flags: 0,
                generic_arity: 1,
                base: Some(named("mscorlib", "System.ValueType")),
                interfaces: Vec::new(),
                members: vec![MemberDefinition {
                    name: "Value".into(),
                    flags: 0,
                    signature: MemberSignature::Field(TypeShape::TypeParameter(0)),
                }],
            },
        );
        let mut reference = CanonicalLibraryReference {
            assembly: "system".into(),
            owner: TypeShape::Generic {
                kind: NominalKind::ValueType,
                definition: Box::new(named("system", NAME)),
                arguments: vec![TypeShape::Primitive(PrimitiveType::I32)],
            },
            member: Some("Value".into()),
            signature: Some(MemberSignature::Field(TypeShape::TypeParameter(0))),
        };
        assert_eq!(compare(&profiles, &reference), Outcome::Declared);

        let mut mismatch = reference.clone();
        mismatch.signature = Some(MemberSignature::Field(TypeShape::Primitive(
            PrimitiveType::I32,
        )));
        assert_eq!(
            compare(&profiles, &mismatch),
            Outcome::UnresolvedGenericOwner
        );

        let TypeShape::Generic { arguments, .. } = &mut mismatch.owner else {
            unreachable!()
        };
        arguments.push(TypeShape::Primitive(PrimitiveType::I32));
        mismatch.signature = reference.signature.clone();
        assert_eq!(
            compare(&profiles, &mismatch),
            Outcome::UnresolvedGenericOwner
        );

        let TypeShape::Generic { kind, .. } = &mut reference.owner else {
            unreachable!()
        };
        *kind = NominalKind::Class;
        assert_eq!(
            compare(&profiles, &reference),
            Outcome::UnresolvedGenericOwner
        );
    }

    #[test]
    fn forward_follows_loaded_profile_only_once_per_assembly() {
        const NAME: &str = "Synthetic.Forwarded";
        let mut profiles: [Library; 3] = std::array::from_fn(|_| Library::default());
        let reference = CanonicalLibraryReference {
            assembly: "system".into(),
            owner: named("system", NAME),
            member: None,
            signature: None,
        };
        profiles[1]
            .forwards
            .insert(NAME.into(), Some("mscorlib".into()));
        profiles[0]
            .forwards
            .insert(NAME.into(), Some("System".into()));
        assert_eq!(compare(&profiles, &reference), Outcome::UnresolvedForward);

        profiles[0]
            .forwards
            .insert(NAME.into(), Some("External".into()));
        assert_eq!(compare(&profiles, &reference), Outcome::UnresolvedForward);

        profiles[0].forwards.clear();
        profiles[0].types.insert(
            NAME.into(),
            TypeDefinition {
                name: NAME.into(),
                flags: 0,
                generic_arity: 0,
                base: None,
                interfaces: Vec::new(),
                members: Vec::new(),
            },
        );
        assert_eq!(compare(&profiles, &reference), Outcome::Declared);
    }

    #[test]
    fn closed_owner_accepts_open_signature_with_forwarded_nested_return() {
        const OWNER: &str = "Synthetic.Queue`1";
        const NESTED: &str = "Synthetic.Queue`1+Enumerator";
        let mut profiles: [Library; 3] = std::array::from_fn(|_| Library::default());
        let signature = |assembly: &str, variable| {
            MemberSignature::Method(MethodShape {
                convention: 0x20,
                generic_arity: 0,
                result: TypeShape::Generic {
                    kind: NominalKind::ValueType,
                    definition: Box::new(named(assembly, NESTED)),
                    arguments: vec![TypeShape::TypeParameter(variable)],
                },
                parameters: Vec::new(),
                vararg_start: None,
            })
        };
        for (name, base, members) in [
            (
                OWNER,
                "System.Object",
                vec![MemberDefinition {
                    name: "GetEnumerator".into(),
                    flags: 0,
                    signature: signature("mscorlib", 0),
                }],
            ),
            (NESTED, "System.ValueType", Vec::new()),
        ] {
            profiles[0].types.insert(
                name.into(),
                TypeDefinition {
                    name: name.into(),
                    flags: 0,
                    generic_arity: 1,
                    base: Some(named("mscorlib", base)),
                    interfaces: Vec::new(),
                    members,
                },
            );
            profiles[1]
                .forwards
                .insert(name.into(), Some("mscorlib".into()));
        }
        let mut reference = CanonicalLibraryReference {
            assembly: "system".into(),
            owner: TypeShape::Generic {
                kind: NominalKind::Class,
                definition: Box::new(named("system", OWNER)),
                arguments: vec![TypeShape::Primitive(PrimitiveType::I32)],
            },
            member: Some("GetEnumerator".into()),
            signature: Some(signature("system", 0)),
        };
        assert_eq!(compare(&profiles, &reference), Outcome::Declared);
        reference.signature = Some(signature("system", 1));
        assert_eq!(
            compare(&profiles, &reference),
            Outcome::UnresolvedGenericOwner
        );

        reference.signature = Some(signature("system", 0));
        profiles[1]
            .forwards
            .insert(NESTED.into(), Some("External".into()));
        assert_eq!(compare(&profiles, &reference), Outcome::UnresolvedForward);
        profiles[1]
            .forwards
            .insert(NESTED.into(), Some("System.Xml".into()));
        profiles[2]
            .forwards
            .insert(NESTED.into(), Some("System".into()));
        assert_eq!(compare(&profiles, &reference), Outcome::UnresolvedForward);
    }
}
