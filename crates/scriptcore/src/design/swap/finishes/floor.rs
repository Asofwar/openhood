//! Apply a floor brush to the exact sectors changed in the mounted grid.
use oh_dbpf::Tgi;
use oh_formats::character_materials::{encode_recipe, Recipe, Step, StepParameter};
use std::{collections::BTreeMap, sync::Arc};

use super::{paint_material, Finish, Map, Paint, Piece, Target};
use crate::design::{DIFFUSE, EMPTY, SPECULAR};

/// Rotate the composed surface once. Rotating every input separately would
/// leave masks in place and rotate shared fabric channels more than once.
/// Keep this operation in the TXTC program so the save has the same result.
fn turn(recipe: &mut Recipe, quarter: u8) {
    let quarter = quarter & 3;
    if quarter == 0 {
        return;
    }
    let parameter = |property, encoding, value: u32| StepParameter {
        property,
        encoding,
        value: value.to_le_bytes().to_vec(),
    };
    let step = |id, parameters| Step {
        id: Some(id),
        parameters,
        references: Vec::new(),
    };
    let angle = f32::from(quarter) * std::f32::consts::FRAC_PI_2;
    let set_target = |name| step(0xd6bd_8695, vec![parameter(0xa2c9_1332, 7, name)]);
    recipe.steps.extend([
        set_target(0x021e_9cd4),
        step(
            0xa152_00b1,
            vec![
                parameter(0x8a70_06db, 7, 0x021e_9cd3),
                parameter(0x49f9_96db, 9, angle.to_bits()),
            ],
        ),
        set_target(0x021e_9cd2),
        step(0xa152_00b1, vec![parameter(0x8a70_06db, 7, 0x021e_9cd5)]),
    ]);
}

/// The layer, the sectors by tile and the product of a covering.
type Laid<'a> = (u32, &'a BTreeMap<[u32; 2], u8>, Tgi);

/// The first designs of the coverings on these floors and on both sides of
/// these walls. A floor of no product is bare.
pub(crate) fn first_designs(lot: u64, floors: &[Laid], edges: &[(u32, Tgi)]) -> Option<Paint> {
    let mut finishes = Map::new();
    for &(layer, cells, product) in floors {
        let keys = [product, EMPTY, EMPTY];
        finishes.extend(floor_paint(lot, layer, cells, keys, None, 0)?.finishes);
    }
    let mut sides = BTreeMap::<Tgi, Finish>::new();
    for &(edge, product) in edges {
        let finish = match sides.get(&product) {
            Some(finish) => finish.clone(),
            None => {
                let finish = paint_material(3, [product, EMPTY, EMPTY], None)?;
                sides.entry(product).or_insert(finish).clone()
            }
        };
        for side in 0..2 {
            let piece = Piece::Edge { edge, side };
            let kind = 3;
            finishes.insert(Target { lot, kind, piece }, finish.clone());
        }
    }
    Some(Paint { lot, finishes })
}

/// Prepare the brush over the sectors of a floor, installed or not.
pub(crate) fn floor_paint(
    lot: u64,
    layer: u32,
    cells: &BTreeMap<[u32; 2], u8>,
    keys: [Tgi; 3],
    xml: Option<Vec<u16>>,
    quarter: u8,
) -> Option<Paint> {
    let mut finish = paint_material(2, keys, xml)?;
    if let Some(material) = finish.material.as_mut().filter(|_| quarter & 3 != 0) {
        let material = Arc::make_mut(material);
        for hash in [DIFFUSE, SPECULAR] {
            let Some(program) = material.programs.channels.get(&hash) else {
                continue;
            };
            let mut recipe = program.recipe.as_ref().clone();
            turn(&mut recipe, quarter);
            let bytes = encode_recipe(&recipe).ok()?;
            if !material.programs.channel(hash, &bytes) {
                return None;
            }
        }
        material.diffuse = material
            .programs
            .render(material.programs.channels.get(&DIFFUSE)?)?;
    }
    let mut painted = Map::new();
    for (&[x, z], &mask) in cells {
        let tile = [i32::try_from(x).ok()?, i32::try_from(z).ok()?];
        for sector in 0..4 {
            if mask & (1 << sector) != 0 {
                let piece = Piece::Tile {
                    layer,
                    tile,
                    sector,
                };
                painted.insert(
                    Target {
                        lot,
                        kind: 2,
                        piece,
                    },
                    finish.clone(),
                );
            }
        }
    }
    Some(Paint {
        lot,
        finishes: painted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_turn_is_identity_and_quarter_turn_has_one_rotation() {
        let mut recipe = Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 4,
            steps: vec![],
            embedded: vec![],
        };
        turn(&mut recipe, 4);
        assert!(recipe.steps.is_empty());
        turn(&mut recipe, 1);
        let bytes = encode_recipe(&recipe).unwrap();
        let restored = oh_formats::character_materials::parse_recipe(&bytes).unwrap();
        let angles = restored
            .steps
            .iter()
            .flat_map(|s| &s.parameters)
            .filter(|p| p.property == 0x49f9_96db)
            .collect::<Vec<_>>();
        assert_eq!(angles.len(), 1);
        assert_eq!(angles[0].value, std::f32::consts::FRAC_PI_2.to_le_bytes());
    }
}
