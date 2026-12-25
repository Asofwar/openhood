use oh_formats::types;
use oh_world::lot::{AssetKey, CharacterFrame, LotScene, LotSpec, ObjectSpec, RoomSpec};
use serde_json::{json, Value};

#[test]
fn character_snapshot_validates_updates_and_clears_on_lot_replacement() {
    let spec = serde_json::to_vec(&fixture()).unwrap();
    let frame = |tick, x| CharacterFrame {
        id: 1,
        tick,
        level: 1,
        position: [x, 0.0, 0.0],
        palette: vec![[0.0; 16]],
    };
    let mut scene = LotScene::default();
    assert!(scene.publish_character(frame(0, 0.0)).is_err());
    scene.replace_json(&spec).unwrap();
    scene.publish_character(frame(2, 1.0)).unwrap();
    scene.publish_character(frame(2, 1.5)).unwrap();
    assert!(scene.publish_character(frame(1, 0.0)).is_err());
    assert!(scene.publish_character(frame(3, f32::NAN)).is_err());
    assert_eq!(scene.character(1).unwrap().position[0], 1.5);
    scene.remove_character(1);
    scene.remove_character(1);
    assert!(scene.character(1).is_none());
    scene.publish_character(frame(0, 0.5)).unwrap();
    scene.replace_json(&spec).unwrap();
    assert!(scene.character(1).is_none());
}

#[test]
fn ground_edits_preserve_characters_and_reject_mismatched_grids() -> anyhow::Result<()> {
    let mut scene = LotScene::default();
    scene.replace_json(&serde_json::to_vec(&fixture())?)?;
    scene.publish_character(CharacterFrame {
        id: 2,
        tick: 3,
        level: 1,
        position: [0.; 3],
        palette: vec![[0.; 16]],
    })?;
    let heights = [1., 2., 3., 4., 5., 6.];
    scene.set_ground_heights([2, 1], &heights)?;
    assert!(scene.set_ground_heights([1, 2], &heights).is_err());
    assert!(scene.set_ground_heights([2, 1], &[f32::NAN; 6]).is_err());
    assert_eq!(scene.snapshot().unwrap().terrain.heights, heights);
    assert_eq!(scene.character(2).unwrap().tick, 3);
    Ok(())
}

/// The live lot takes the finish of a painted surface as one of its materials.
#[test]
fn a_composed_finish_is_a_texture_of_the_lot() -> anyhow::Result<()> {
    let mut scene = LotScene::default();
    scene.replace_json(&serde_json::to_vec(&fixture())?)?;
    let mut lot = scene.snapshot().unwrap();
    let mut finish = |type_id| {
        lot.materials[0].texture = Some(AssetKey(oh_dbpf::Tgi {
            type_id,
            group: 0,
            instance: 1,
        }));
        lot.validate().is_ok()
    };
    assert!(finish(types::IMAG_PNG));
    assert!(!finish(types::OBJD));
    Ok(())
}

#[test]
fn demolition_retains_the_ground_and_published_character() -> anyhow::Result<()> {
    let mut scene = LotScene::default();
    scene.replace_json(&serde_json::to_vec(&fixture())?)?;
    scene.publish_character(CharacterFrame {
        id: 42,
        tick: 77,
        level: 2,
        position: [1., 3., 1.],
        palette: vec![[0.; 16]],
    })?;
    let before = scene.snapshot().unwrap();
    let ground = scene.clear_building();
    let after = scene.snapshot().unwrap();
    after.validate()?;
    assert_eq!(after.levels, [ground]);
    assert_eq!(after.terrain.heights, before.terrain.heights);
    assert_eq!(after.terrain.material, before.terrain.material);
    assert!(after.terrain.layers.is_empty());
    assert!(after.walls.is_empty() && after.floors.is_empty() && after.roofs.is_empty());
    assert!(after.objects.is_empty() && after.rooms.is_empty());
    let actor = scene.character(42).unwrap();
    assert_eq!((actor.tick, actor.level), (77, ground.id));
    assert_eq!(scene.clear_building(), ground);
    Ok(())
}

fn fixture() -> Value {
    json!({
        "version": 1,
        "size": [2, 1],
        "cell_size": 2.0,
        "terrain": {
            "heights": [0.0, 0.5, 1.0, 0.0, 0.4, 0.9],
            "material": 3,
            "layers": [{ "material": 2, "coverage": [0, 10, 50, 150, 200, 255] }]
        },
        "materials": [
            { "id": 3, "color": [20, 60, 80, 255] },
            { "id": 2, "color": [60, 80, 20, 255] }
        ],
        "levels": [{ "id": 2, "elevation": 3.0 }, { "id": 1, "elevation": 0.0 }],
        "rooms": [
            { "id": 23, "level": 2, "bounds": { "min": [0, 0], "max": [2, 1] } },
            { "id": 17, "level": 1, "bounds": { "min": [0, 0], "max": [1, 1] } }
        ],
        "walls": [{
            "id": 5, "level": 1, "room": 17, "from": [0, 0], "to": [1, 0],
            "height": 2.8, "material": 3,
            "openings": [{ "along": [0.15, 0.8], "vertical": [0.0, 2.0] }]
        }],
        "floors": [{ "id": 1, "level": 2, "bounds": { "min": [0, 0], "max": [1, 1] }, "material": 2 }],
        "roofs": [{
            "id": 1, "level": 2, "bounds": { "min": [0, 0], "max": [1, 1] },
            "offset": 2.7, "material": 3, "shape": { "kind": "gable", "axis": "x", "rise": 0.8 }
        }],
        "objects": [
            { "id": 9, "level": 2, "room": 23, "model": "319E4F1D:00000000:FEDCBA9876543210",
              "position": [2.5, 0.0, 0.5], "yaw": 0.5 },
            { "id": 4, "level": 1, "room": 17, "model": "319E4F1D:00000000:FEDCBA9876543210",
              "position": [0.5, 0.0, 0.5], "yaw": 1.0, "scale": 1.2 }
        ]
    })
}

#[test]
fn documented_example_loads_in_the_ecs() -> anyhow::Result<()> {
    let document = include_str!("../../../docs/lot-spec.md");
    let (_, example) = document.split_once("```json").unwrap();
    let (json, _) = example.split_once("```").unwrap();
    let mut scene = LotScene::default();
    scene.replace_json(json.as_bytes())?;
    let loaded = scene.snapshot().unwrap();
    assert_eq!(loaded.walls.len(), 1);
    assert_eq!(loaded.floors.len(), 1);
    assert_eq!(loaded.roofs.len(), 1);
    Ok(())
}

#[test]
fn snapshots_are_deterministic_and_replacements_remove_old_entities() -> anyhow::Result<()> {
    let original = fixture();
    let mut scene = LotScene::default();
    assert!(scene.snapshot().is_none());
    scene.replace_json(&serde_json::to_vec(&original)?)?;
    let first = scene.snapshot().unwrap();
    assert_eq!(
        first.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
        [4, 9]
    );
    assert_eq!(first.objects[0].model.0.instance, 0xfedcba9876543210);
    assert_eq!(first.objects[0].model, first.objects[1].model);
    assert_eq!(first.levels[1].elevation, 3.0);
    assert_eq!(LotSpec::from_json(&first.to_json()?)?, first);

    let mut shuffled = original.clone();
    for field in ["materials", "levels", "rooms", "objects"] {
        shuffled[field].as_array_mut().unwrap().reverse();
    }
    scene.replace_json(&serde_json::to_vec(&shuffled)?)?;
    assert_eq!(scene.snapshot().unwrap(), first);

    let mut smaller = original;
    smaller["objects"].as_array_mut().unwrap().remove(0);
    smaller["rooms"].as_array_mut().unwrap().remove(0);
    scene.replace_json(&serde_json::to_vec(&smaller)?)?;
    let second = scene.snapshot().unwrap();
    assert_eq!(second.objects.len(), 1);
    assert_eq!(second.rooms.len(), 1);
    assert_eq!(
        scene
            .world()
            .iter_entities()
            .filter(|e| e.contains::<ObjectSpec>())
            .count(),
        1
    );
    assert_eq!(
        scene
            .world()
            .iter_entities()
            .filter(|e| e.contains::<RoomSpec>())
            .count(),
        1
    );
    Ok(())
}

#[test]
fn bad_versions_references_ranges_and_ids_preserve_the_open_lot() -> anyhow::Result<()> {
    let original = fixture();
    let mut scene = LotScene::default();
    scene.replace_json(&serde_json::to_vec(&original)?)?;
    let before = scene.snapshot().unwrap();
    for (field, value, error) in [
        ("/version", json!(2), "version"),
        ("/objects/1/id", json!(9), "duplicate object"),
        ("/objects/0/room", json!(17), "room"),
        ("/objects/0/level", json!(10), "level"),
        ("/objects/0/position/0", json!(4.1), "position"),
        (
            "/objects/0/model",
            json!("00000000:00000000:0000000000000000"),
            "model",
        ),
        ("/terrain/heights", json!([0, 1]), "height samples"),
        ("/terrain/layers/0/coverage", json!([0]), "coverage"),
        ("/walls/0/openings/0/vertical/1", json!(4), "opening"),
        ("/floors/0/material", json!(99), "material"),
        ("/roofs/0/bounds/max/0", json!(3), "bounds"),
    ] {
        let mut modified = original.clone();
        *modified.pointer_mut(field).unwrap() = value;
        let result = scene
            .replace_json(&serde_json::to_vec(&modified)?)
            .unwrap_err();
        assert!(result.to_string().contains(error), "{result:#}");
        assert_eq!(scene.snapshot().unwrap(), before);
    }
    assert!(scene.replace_json(b"{").is_err());
    let mut nonfinite = before.clone();
    nonfinite.objects[0].yaw = f32::NAN;
    assert!(scene.replace(nonfinite).is_err());
    assert_eq!(scene.snapshot().unwrap(), before);
    Ok(())
}
