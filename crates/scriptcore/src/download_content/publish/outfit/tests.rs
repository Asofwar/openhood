use super::*;
use oh_formats::{
    character_materials::{PropertyReference, Step},
    sim_presets::BuilderPart,
    types,
};

fn recipe(next: Tgi) -> Arc<Recipe> {
    Arc::new(Recipe {
        version: 8,
        pattern_size: 5,
        part_type: 11,
        steps: vec![Step {
            id: Some(43),
            references: vec![PropertyReference {
                property: 30,
                key: Some(next),
            }],
            parameters: vec![],
        }],
        embedded: vec![],
    })
}

#[test]
fn archive_selection_traverses_only_materials_reachable_from_exported_slots() {
    let empty = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    let diffuse = Tgi {
        type_id: TXTC,
        instance: 6,
        ..empty
    };
    let fabric = Tgi {
        type_id: TXTF,
        instance: 8,
        ..empty
    };
    let installed = Tgi {
        instance: 12,
        ..diffuse
    };
    let extra = Tgi {
        instance: 19,
        ..diffuse
    };
    let outfit = Tgi {
        type_id: user_outfits::COAT,
        group: 0x500,
        instance: 44,
    };
    let mut materials = [[empty; 2]; 5];
    materials[2] = [diffuse, installed];
    materials[3] = [diffuse, empty];
    let part = BuilderPart {
        key: Tgi {
            type_id: types::CASP,
            instance: 17,
            ..empty
        },
        category: 54,
        preset: "A&B Ж".encode_utf16().collect(),
        materials,
    };
    let selected = BuilderOutfit {
        uniform_components: 1 << 54,
        age_gender_species: 0x2510,
        skin_tone: empty,
        skin_tone_index: 0.,
        morph_weights: [0.; 4],
        secondary_normal_map_weights: [0.; 2],
        hair_colors: [0; 3],
        num_curls: 0.,
        curl_pixel_radius: 0.,
        fur_map: empty,
        parts: &[part],
        face_blends: &[],
    };
    let recipes = [
        (diffuse, recipe(fabric)),
        (fabric, recipe(diffuse)),
        (extra, recipe(extra)),
    ]
    .into();
    let entries = records(outfit, &selected, &recipes, |k| {
        assert_eq!(k, installed);
        None
    })
    .unwrap();
    assert_eq!(entries.len(), 3);
    assert!(!entries.contains_key(&installed));
    assert!(!entries.contains_key(&extra));
    assert_eq!(flags("coatset", &entries), 0x2510);
    assert_eq!(flags("household", &entries), 0);
    assert_eq!(
        parse_recipe(&entries[&diffuse]).unwrap().steps[0].references[0].key,
        Some(fabric)
    );
    assert_eq!(
        parse_recipe(&entries[&fabric]).unwrap().steps[0].references[0].key,
        Some(diffuse)
    );
    assert!(cover("coatset", 0x0580_a2cd));
    assert!(!cover("outfit", 0x0580_a2cf));
    assert!(!cover("household", 0x0580_a2cd));
}
