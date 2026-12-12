use super::{streams, tables::Tables, Error};

const TYPE_REF: usize = 1;
const TYPE_DEF: usize = 2;
const METHOD_DEF: usize = 6;
const MEMBER_REF: usize = 10;
const CUSTOM_ATTRIBUTE: usize = 12;

/// Lists MethodDef tokens of methods that carry a custom attribute whose type has the
/// given namespace and simple name, in ascending token order without duplicates.
///
/// Reads the CustomAttribute table (ECMA-335 II.22.10): the parent is a `HasCustomAttribute`
/// coded index (5 tag bits, tag 0 is MethodDef) and the type is a `CustomAttributeType`
/// coded index (3 tag bits, 2 is a MethodDef constructor, 3 a MemberRef constructor).
/// The attribute type is matched by name only, not by assembly.
pub fn methods_with_attribute(
    image: &[u8],
    namespace: &str,
    name: &str,
) -> Result<Vec<u32>, Error> {
    marked_methods(&Tables::new(streams(image)?)?, namespace, name)
}

fn marked_methods(tables: &Tables<'_>, namespace: &str, name: &str) -> Result<Vec<u32>, Error> {
    let mut tokens = Vec::new();
    for id in tables.ids(CUSTOM_ATTRIBUTE) {
        let [parent, constructor] = tables.row(CUSTOM_ATTRIBUTE, id)?;
        if parent & 0x1f != 0 {
            continue;
        }
        let method = parent >> 5;
        if !tables.ids(METHOD_DEF).contains(&method) {
            return Err(Error::Invalid("CLI custom attribute parent"));
        }
        if attribute_type(tables, constructor)? == Some((namespace, name)) {
            let token = u32::try_from(method).map_err(|_| Error::Invalid("CLI method row"))?;
            tokens.push(0x0600_0000 | token);
        }
    }
    tokens.sort_unstable();
    tokens.dedup();
    Ok(tokens)
}

fn attribute_type<'a>(
    tables: &Tables<'a>,
    constructor: usize,
) -> Result<Option<(&'a str, &'a str)>, Error> {
    let row = constructor >> 3;
    match constructor & 7 {
        2 => owner_of_method(tables, row)?
            .map(|owner| type_def_name(tables, owner))
            .transpose(),
        3 => {
            let [class] = tables.row(MEMBER_REF, row)?;
            let index = class >> 3;
            match class & 7 {
                0 => type_def_name(tables, index).map(Some),
                1 => {
                    let [_, name, namespace] = tables.row(TYPE_REF, index)?;
                    Ok(Some((tables.string(namespace)?, tables.string(name)?)))
                }
                _ => Ok(None),
            }
        }
        _ => Err(Error::Invalid("CLI custom attribute type")),
    }
}

fn type_def_name<'a>(tables: &Tables<'a>, id: usize) -> Result<(&'a str, &'a str), Error> {
    let [_, name, namespace] = tables.row(TYPE_DEF, id)?;
    Ok((tables.string(namespace)?, tables.string(name)?))
}

/// TypeDef rows own contiguous MethodDef runs starting at their method list column.
fn owner_of_method(tables: &Tables<'_>, method: usize) -> Result<Option<usize>, Error> {
    let mut owner = None;
    for id in tables.ids(TYPE_DEF) {
        let [_, _, _, _, _, first] = tables.row(TYPE_DEF, id)?;
        if first > method {
            break;
        }
        owner = Some(id);
    }
    Ok(owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clr::Streams;

    #[test]
    fn finds_methods_marked_through_definitions_and_references() -> Result<(), Error> {
        let mut strings = vec![0];
        let mut string = |value: &str| {
            let index = strings.len() as u16;
            strings.extend_from_slice(value.as_bytes());
            strings.push(0);
            index
        };
        let module = string("<Module>");
        let namespace = string("Fixture");
        let host = string("Host");
        let marker = string("Marker");
        let other = string("Other");
        let run = string("Run");
        let constructor = string(".ctor");

        let method = |name| {
            let mut row = 0u32.to_le_bytes().to_vec();
            row.extend(shorts(&[0, 0x16, name, 0, 1]));
            row
        };
        let type_def = |name, ns, first_method| {
            let mut row = 1u32.to_le_bytes().to_vec();
            row.extend(shorts(&[name, ns, 0, 1, first_method]));
            row
        };
        let method_def_parent = |row: u16| row << 5;
        let rows = [
            (
                1,
                vec![
                    shorts(&[0, marker, namespace]),
                    shorts(&[0, other, namespace]),
                ],
            ),
            (
                2,
                vec![
                    type_def(module, 0, 1),
                    type_def(host, namespace, 1),
                    type_def(marker, namespace, 4),
                ],
            ),
            (
                6,
                vec![method(run), method(run), method(run), method(constructor)],
            ),
            (
                10,
                vec![
                    shorts(&[(1 << 3) | 1, constructor, 0]),
                    shorts(&[(2 << 3) | 1, constructor, 0]),
                ],
            ),
            (
                12,
                vec![
                    shorts(&[method_def_parent(1), (4 << 3) | 2, 0]),
                    shorts(&[method_def_parent(2), (2 << 3) | 3, 0]),
                    shorts(&[method_def_parent(3), (1 << 3) | 3, 0]),
                    shorts(&[method_def_parent(3), (1 << 3) | 3, 0]),
                    shorts(&[(2 << 5) | 3, (1 << 3) | 3, 0]),
                ],
            ),
        ];
        let valid = rows.iter().fold(0u64, |mask, (id, _)| mask | (1 << id));
        let mut data = vec![0; 24];
        data[8..16].copy_from_slice(&valid.to_le_bytes());
        for (_, rows) in &rows {
            data.extend((rows.len() as u32).to_le_bytes());
        }
        for (_, rows) in rows {
            data.extend(rows.into_iter().flatten());
        }
        let tables = Tables::new(Streams {
            tables: &data,
            strings: &strings,
            blobs: Some(&[0]),
            version: "fixture",
            delta: false,
        })?;

        assert_eq!(
            marked_methods(&tables, "Fixture", "Marker")?,
            [0x0600_0001, 0x0600_0003]
        );
        assert_eq!(marked_methods(&tables, "Fixture", "Other")?, [0x0600_0002]);
        assert!(marked_methods(&tables, "Elsewhere", "Marker")?.is_empty());
        Ok(())
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_images_do_not_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = methods_with_attribute(&bytes, "Fixture", "Marker");
        }
    }

    fn shorts(values: &[u16]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }
}
