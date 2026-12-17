//! Portable compositor output for live editor recipes. Nested recipes share
//! the root IGT table, even when an inner reference first allocates a key.
use super::{scalar_size, Error, Recipe, Step, Tgi};

const OPERATION: u32 = 0x6877_20a6;

/// Encode a material recipe in standalone version 8 form without runtime handles.
pub fn encode_recipe(recipe: &Recipe) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    write(&mut bytes, &mut Vec::new(), recipe, 0)?;
    Ok(bytes)
}

fn index(keys: &mut Vec<Tgi>, key: Option<Tgi>) -> Result<u8, Error> {
    let Some(key) = key.filter(|key| key.type_id != 0) else {
        return Ok(u8::MAX);
    };
    if let Some(found) = keys.iter().position(|k| *k == key) {
        return Ok(found as u8);
    }
    if keys.len() >= usize::from(u8::MAX) {
        return Err(Error::Invalid("TXTC material key count"));
    }
    let slot = keys.len() as u8;
    keys.push(key);
    Ok(slot)
}

fn write_step<const N: usize>(
    bytes: &mut Vec<u8>,
    step: &Step,
    mut ordinal: impl FnMut(Option<Tgi>) -> Result<[u8; N], Error>,
) -> Result<(), Error> {
    if let Some(id) = step.id {
        bytes.extend(OPERATION.to_le_bytes());
        bytes.extend([0, 7]);
        bytes.extend(id.to_le_bytes());
    }
    for param in &step.parameters {
        if param.property == 0 || (param.property == OPERATION && param.encoding == 7) {
            return Err(Error::Invalid("TXTC property name"));
        }
        bytes.extend(param.property.to_le_bytes());
        bytes.extend([0, param.encoding]);
        if param.encoding == 13 {
            let size =
                u16::try_from(param.value.len()).map_err(|_| Error::Invalid("TXTC string size"))?;
            bytes.extend(size.to_le_bytes());
        } else if scalar_size(param.property, param.encoding)? != param.value.len() {
            return Err(Error::Invalid("TXTC property size"));
        }
        bytes.extend_from_slice(&param.value);
    }
    for reference in &step.references {
        if reference.property == 0 {
            return Err(Error::Invalid("TXTC reference name"));
        }
        bytes.extend(reference.property.to_le_bytes());
        bytes.extend([0, 12]);
        bytes.extend(ordinal(reference.key)?);
    }
    bytes.extend(0u32.to_le_bytes());
    Ok(())
}

/// Write a rule in the wall/floor compositor's external u16 index space.
pub fn encode_lot_step(
    step: &Step,
    mut ordinal: impl FnMut(Option<Tgi>) -> Option<u16>,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    write_step(&mut bytes, step, |key| {
        Ok(ordinal(key)
            .ok_or(Error::Invalid("lot compositor key"))?
            .to_le_bytes())
    })?;
    Ok(bytes)
}
fn set_size(bytes: &mut [u8], slot: usize) -> Result<(), Error> {
    let end = slot + 4;
    let size = u32::try_from(bytes.len() - end).map_err(|_| Error::Invalid("TXTC body size"))?;
    bytes[slot..end].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

fn write(
    bytes: &mut Vec<u8>,
    keys: &mut Vec<Tgi>,
    recipe: &Recipe,
    depth: u8,
) -> Result<(), Error> {
    if depth >= 32 {
        return Err(Error::Invalid("TXTC nesting depth"));
    }
    if recipe.steps.len() > 64 {
        return Err(Error::Invalid("TXTC step count"));
    }
    bytes.extend(8u32.to_le_bytes());
    let body_size = bytes.len();
    bytes.extend([0; 4]);
    let count =
        u8::try_from(recipe.embedded.len()).map_err(|_| Error::Invalid("TXTC embedded count"))?;
    bytes.push(count);
    for child in &recipe.embedded {
        bytes.push(index(keys, child.key)?);
        let size = bytes.len();
        bytes.extend([0; 4]);
        write(bytes, keys, &child.recipe, depth + 1)?;
        bytes.extend([0; 3]);
        set_size(bytes, size)?;
    }
    bytes.extend(recipe.pattern_size.to_le_bytes());
    bytes.extend(recipe.part_type.to_le_bytes());
    bytes.push(0);
    bytes.extend((recipe.steps.len() as u32).to_le_bytes());
    bytes.push(0);
    for op in &recipe.steps {
        write_step(bytes, op, |key| Ok([index(keys, key)?]))?;
    }
    set_size(bytes, body_size)?;
    if depth == 0 {
        bytes.push(keys.len() as u8);
        for key in keys {
            bytes.extend(key.instance.to_le_bytes());
            bytes.extend(key.group.to_le_bytes());
            bytes.extend(key.type_id.to_le_bytes());
        }
    } else {
        bytes.push(0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character_materials::{
        parse_recipe, EmbeddedRecipe, PropertyReference, StepParameter,
    };

    fn sample() -> Recipe {
        Recipe {
            version: 8,
            pattern_size: 35,
            part_type: 3,
            steps: vec![Step {
                id: Some(23),
                parameters: vec![StepParameter {
                    property: 7,
                    encoding: 13,
                    value: vec![1, 2, 0, 4],
                }],
                references: vec![PropertyReference {
                    property: 9,
                    key: None,
                }],
            }],
            embedded: Vec::new(),
        }
    }

    #[test]
    fn embedded_and_parent_properties_use_the_same_directory() -> Result<(), Error> {
        let key = Tgi {
            type_id: 8,
            group: 19,
            instance: 0x1234_5678_90ab_cdef,
        };
        let mut root = sample();
        let mut child = sample();
        child.steps[0].references[0].key = Some(key);
        root.embedded.push(EmbeddedRecipe {
            key: Some(key),
            recipe: child,
        });
        let data = encode_recipe(&root)?;
        let parsed = parse_recipe(&data)?;
        assert_eq!(parsed.embedded[0].key, Some(key));
        assert_eq!(
            parsed.embedded[0].recipe.steps[0].references[0].key,
            Some(key)
        );
        assert_eq!(parsed.steps[0].references[0].key, None);
        assert_eq!(parsed.steps[0].parameters[0].value, [1, 2, 0, 4]);
        assert_eq!(parsed.steps[0].id, Some(23));
        assert_eq!(encode_recipe(&parsed)?, data);
        Ok(())
    }

    #[test]
    fn malformed_scalar_and_overflowing_key_table_are_rejected() {
        let mut recipe = sample();
        recipe.steps[0].parameters[0].encoding = 4;
        assert!(encode_recipe(&recipe).is_err());
        recipe.steps[0].parameters.clear();
        recipe.steps[0].references = (0..256)
            .map(|instance| PropertyReference {
                property: instance as u32 + 1,
                key: Some(Tgi {
                    type_id: 1,
                    group: 2,
                    instance,
                }),
            })
            .collect();
        assert!(encode_recipe(&recipe).is_err());
        recipe.steps[0].references.pop();
        assert!(encode_recipe(&recipe).is_ok());
    }

    #[test]
    fn programs_keep_nested_and_null_references_in_a_single_table() {
        let key = Tgi {
            type_id: crate::types::TXTF,
            group: 3,
            instance: 7,
        };
        let nested_key = Tgi {
            type_id: crate::types::DDS,
            instance: 99,
            ..key
        };
        let recipe = |key| Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 4,
            embedded: Vec::new(),
            steps: vec![Step {
                id: Some(11),
                references: vec![
                    PropertyReference {
                        property: 4,
                        key: Some(key),
                    },
                    PropertyReference {
                        property: 5,
                        key: None,
                    },
                ],
                parameters: vec![StepParameter {
                    property: 7,
                    encoding: 13,
                    value: vec![1, 2, 3],
                }],
            }],
        };
        let mut outer = recipe(key);
        outer.embedded.push(EmbeddedRecipe {
            key: Some(key),
            recipe: recipe(nested_key),
        });
        let encoded = encode_recipe(&outer).unwrap();
        let result = parse_recipe(&encoded).unwrap();
        assert_eq!(result.steps[0].references[0].key, Some(key));
        assert_eq!(result.steps[0].references[1].key, None);
        assert_eq!(
            result.embedded[0].recipe.steps[0].references[0].key,
            Some(nested_key)
        );
        assert_eq!(
            result.embedded[0].recipe.steps[0].parameters[0].value,
            [1, 2, 3]
        );
    }
}
