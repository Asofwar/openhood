mod support;

use oh_render::preview::{wgpu, OrbitCamera, PreviewRenderer, RenderTarget};
use oh_tools::lot_data::structures::{
    prepare_structures, BuildingView, RoofVisibility, StructureKind, Structures,
};
use oh_world::lot::{LotSpec, Opening};
use support::read_texture;

#[test]
fn preserves_openings_levels_materials_and_both_roof_shapes() -> anyhow::Result<()> {
    let mut lot = building()?;
    let building = prepare_structures(&lot)?.unwrap();
    let find = |kind, id| {
        building
            .parts()
            .iter()
            .position(|part| part.kind == kind && part.id == id)
            .unwrap()
    };
    let south = find(StructureKind::Wall, 10);
    assert_eq!(
        (
            building.parts()[south].level,
            building.parts()[south].material
        ),
        (8, 1)
    );
    assert!(!contains_wall_point(&building, south, [1., 1.]));
    assert!(!contains_wall_point(&building, south, [3., 1.5]));
    assert!(contains_wall_point(&building, south, [2., 1.5]));
    let floor = find(StructureKind::Floor, 31);
    assert!(vertices(&building, floor).all(|p| p[1] == 3.));
    let roof = find(StructureKind::Roof, 40);
    assert!(vertices(&building, roof).any(|p| p[1] == 7. && p[2] == 2.));
    assert!(vertices(&building, roof).all(|p| p[1] >= 6. && p[1] <= 7.));

    lot.roofs[0].shape = oh_world::lot::RoofShape::Flat;
    let flat = prepare_structures(&lot)?.unwrap();
    assert!(vertices(&flat, roof).all(|p| p[1] == 6.));
    lot.roofs[0].shape = oh_world::lot::RoofShape::Gable {
        axis: oh_world::lot::Axis::Z,
        rise: 1.,
    };
    let gable_z = prepare_structures(&lot)?.unwrap();
    assert!(vertices(&gable_z, roof)
        .filter(|p| p[1] == 7.)
        .all(|p| p[0] == 2.));
    lot.walls.clear();
    lot.floors.clear();
    lot.roofs.clear();
    assert!(prepare_structures(&lot)?.is_none());
    Ok(())
}

#[test]
fn camera_lowers_near_walls_and_keeps_far_walls_and_floors() -> anyhow::Result<()> {
    let lot = building()?;
    let building = prepare_structures(&lot)?.unwrap();
    let mut visible = Vec::new();
    for (eye, expected) in [
        ([2., 5., -6.], [11, 12, 13]),
        ([10., 5., 2.], [10, 12, 13]),
        ([2., 5., 10.], [10, 11, 13]),
        ([-6., 5., 2.], [10, 11, 12]),
    ] {
        building.visible_parts(
            eye,
            BuildingView::Cutaway(8),
            RoofVisibility::ExteriorOnly,
            &mut visible,
        )?;
        let parts: Vec<_> = visible
            .iter()
            .map(|&index| &building.parts()[index])
            .collect();
        assert!(parts.iter().all(|part| part.level == 8));
        // A wall draws its sides and its top cap as separate parts.
        let mut walls: Vec<_> = parts
            .iter()
            .filter(|part| part.kind == StructureKind::Wall && !part.lowered())
            .map(|part| part.id)
            .collect();
        walls.dedup();
        assert_eq!(walls, expected);
        let lowered: std::collections::BTreeSet<_> = parts
            .iter()
            .filter(|part| part.kind == StructureKind::Wall && part.lowered())
            .map(|part| part.id)
            .collect();
        // The near wall goes down whole, and stays there as a low strip.
        let near = (10..14).find(|id| !expected.contains(id)).unwrap();
        assert!(lowered.contains(&near), "{near} is gone: {lowered:?}");
        assert!(parts
            .iter()
            .any(|part| part.kind == StructureKind::Floor && part.id == 30));
    }
    building.visible_parts(
        [2., 5., -6.],
        BuildingView::Cutaway(2),
        RoofVisibility::Always,
        &mut visible,
    )?;
    assert!(visible
        .iter()
        .any(|&index| building.parts()[index].kind == StructureKind::Roof));
    assert!(visible
        .iter()
        .any(|&index| building.parts()[index].id == 30));
    building.visible_parts(
        [2., 5., -6.],
        BuildingView::Exterior,
        RoofVisibility::ExteriorOnly,
        &mut visible,
    )?;
    assert_eq!(
        visible.len(),
        building
            .parts()
            .iter()
            // Every floor is drawn in the exterior view, so caps under a floor stay hidden.
            .filter(|part| !part.lowered() && part.under_floor().is_none())
            .count()
    );
    assert!(building
        .visible_parts(
            [2., 5., -6.],
            BuildingView::Cutaway(99),
            RoofVisibility::Hidden,
            &mut visible
        )
        .is_err());
    Ok(())
}

#[test]
fn subtracts_overlapping_openings_and_omits_a_fully_open_wall() -> anyhow::Result<()> {
    let mut lot = building()?;
    lot.walls[0].openings.push(Opening {
        along: [0.25, 0.75],
        vertical: [1.5, 2.5],
    });
    lot.walls[1].openings.push(Opening {
        along: [0., 1.],
        vertical: [0., 3.],
    });
    let building = prepare_structures(&lot)?.unwrap();
    assert!(!building
        .parts()
        .iter()
        .any(|part| part.kind == StructureKind::Wall && part.id == 11));
    assert!(!contains_wall_point(&building, 0, [1.25, 1.75]));
    assert!(!contains_wall_point(&building, 0, [1.25, 2.25]));
    assert!(contains_wall_point(&building, 0, [1.25, 2.75]));
    assert!(contains_wall_point(&building, 0, [2., 1.25]));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn gpu_orbit_opens_the_lower_floor_and_restores_the_building() -> anyhow::Result<()> {
    let lot = building()?;
    let building = prepare_structures(&lot)?.unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    println!("Adapter: {}", adapter.get_info().name);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let renderer = PreviewRenderer::new(&device, &queue);
    let target = RenderTarget::new(&device, [256, 256]);
    let (mesh, errors) = building.upload(&device, &queue, &renderer, |_| unreachable!())?;
    assert!(errors.is_empty());
    let dominant = |pixel: [u8; 4], channel: usize| {
        (0..3)
            .filter(|&i| i != channel)
            .all(|i| i16::from(pixel[channel]) - i16::from(pixel[i]) > 50)
    };
    let count = |pixels: &[[u8; 4]], channel| {
        pixels
            .iter()
            .filter(|&&pixel| dominant(pixel, channel))
            .count()
    };
    let mut visible = Vec::new();
    for direction in 0..4 {
        let mut camera = OrbitCamera::default();
        let yaw = direction as f32 * std::f32::consts::FRAC_PI_2;
        camera.orbit((0.65 - yaw) / 0.009, 55.);
        let eye = mesh.camera_eye(&camera, target.size);
        // The mesh also holds the lowered copies of walls, which this view leaves out.
        building.visible_parts(
            eye,
            BuildingView::Exterior,
            RoofVisibility::ExteriorOnly,
            &mut visible,
        )?;
        renderer.draw_parts(&device, &queue, &target, &mesh, &camera, &visible)?;
        let exterior = read_texture(&device, &queue, target.color.texture())?;
        assert!(count(&exterior, 2) > 300, "roof from direction {direction}");
        building.visible_parts(
            eye,
            BuildingView::Cutaway(8),
            RoofVisibility::ExteriorOnly,
            &mut visible,
        )?;
        // Each wall draws its sides and its top cap as separate parts.
        let walls: std::collections::BTreeSet<_> = visible
            .iter()
            .filter_map(|&part| {
                let part = &building.parts()[part];
                (part.kind == StructureKind::Wall && !part.lowered()).then_some(part.id)
            })
            .collect();
        let near_wall = [12, 11, 10, 13][direction];
        assert_eq!(walls.len(), 3);
        assert!(!walls.contains(&near_wall));
        renderer.draw_parts(&device, &queue, &target, &mesh, &camera, &visible)?;
        let cutaway = read_texture(&device, &queue, target.color.texture())?;
        assert!(
            count(&cutaway, 0) > 300,
            "remaining walls from direction {direction}"
        );
        assert!(
            count(&cutaway, 1) > 300,
            "exposed floor from direction {direction}"
        );
        assert_eq!(count(&cutaway, 2), 0);
        building.visible_parts(
            eye,
            BuildingView::Exterior,
            RoofVisibility::ExteriorOnly,
            &mut visible,
        )?;
        renderer.draw_parts(&device, &queue, &target, &mesh, &camera, &visible)?;
        assert_eq!(
            read_texture(&device, &queue, target.color.texture())?,
            exterior
        );
    }

    let wall = building
        .parts()
        .iter()
        .position(|part| part.kind == StructureKind::Wall && part.id == 10)
        .unwrap();
    let mut camera = OrbitCamera::default();
    camera.orbit((0.65 - std::f32::consts::PI) / 0.009, -20.);
    renderer.draw_parts(&device, &queue, &target, &mesh, &camera, &[wall])?;
    let pixels = read_texture(&device, &queue, target.color.texture())?;
    let runs = |row: &[[u8; 4]]| {
        row.iter()
            .enumerate()
            .filter(|&(i, &pixel)| dominant(pixel, 0) && (i == 0 || !dominant(row[i - 1], 0)))
            .count()
    };
    let rows: Vec<_> = pixels
        .as_chunks::<256>()
        .0
        .iter()
        .map(|row| runs(row))
        .collect();
    assert!(
        rows.iter().filter(|&&runs| runs == 3).count() > 5,
        "door and window cross-sections"
    );
    assert!(
        rows.iter().filter(|&&runs| runs == 2).count() > 5,
        "door-only cross-sections"
    );
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

fn building() -> anyhow::Result<LotSpec> {
    LotSpec::from_json(
        br#"{
      "version": 1, "size": [2, 2], "cell_size": 2,
      "terrain": {"heights": [0,0,0,0,0,0,0,0,0], "material": 2},
      "materials": [
        {"id": 1, "color": [235,55,38,255]},
        {"id": 2, "color": [30,220,75,255]},
        {"id": 3, "color": [48,79,235,255]}
      ],
      "levels": [{"id": 8, "elevation": 0}, {"id": 2, "elevation": 3}],
      "rooms": [{"id": 1, "level": 8, "bounds": {"min": [0,0], "max": [2,2]}}],
      "walls": [
        {"id": 10, "level": 8, "room": 1, "from": [0,0], "to": [2,0], "height": 3, "material": 1,
         "openings": [{"along": [0.125,0.375], "vertical": [0,2]},
                      {"along": [0.625,0.875], "vertical": [1,2]}]},
        {"id": 11, "level": 8, "room": 1, "from": [2,2], "to": [2,0], "height": 3, "material": 1},
        {"id": 12, "level": 8, "room": 1, "from": [2,2], "to": [0,2], "height": 3, "material": 1},
        {"id": 13, "level": 8, "room": 1, "from": [0,2], "to": [0,0], "height": 3, "material": 1},
        {"id": 20, "level": 2, "from": [0,0], "to": [2,0], "height": 3, "material": 1},
        {"id": 21, "level": 2, "from": [2,0], "to": [2,2], "height": 3, "material": 1},
        {"id": 22, "level": 2, "from": [2,2], "to": [0,2], "height": 3, "material": 1},
        {"id": 23, "level": 2, "from": [0,2], "to": [0,0], "height": 3, "material": 1}
      ],
      "floors": [
        {"id": 30, "level": 8, "bounds": {"min": [0,0], "max": [2,2]}, "material": 2},
        {"id": 31, "level": 2, "bounds": {"min": [0,0], "max": [2,2]}, "material": 2}
      ],
      "roofs": [{"id": 40, "level": 2, "bounds": {"min": [0,0], "max": [2,2]}, "offset": 3,
                 "material": 3, "shape": {"kind": "gable", "axis": "x", "rise": 1}}]
    }"#,
    )
}

fn vertices(building: &Structures, part: usize) -> impl Iterator<Item = [f32; 3]> + '_ {
    let mesh = building.mesh();
    mesh.triangles[mesh.parts[part].start as usize..mesh.parts[part].end as usize]
        .iter()
        .map(|&index| mesh.vertices[index as usize].position)
}

fn contains_wall_point(building: &Structures, part: usize, [x, y]: [f32; 2]) -> bool {
    let positions: Vec<_> = vertices(building, part).collect();
    positions.as_chunks::<3>().0.iter().any(|triangle| {
        let signs = (0..3).map(|i| {
            let [ax, ay, _] = triangle[i];
            let [bx, by, _] = triangle[(i + 1) % 3];
            (bx - ax) * (y - ay) - (by - ay) * (x - ax)
        });
        signs.clone().all(|value| value >= 0.) || signs.into_iter().all(|value| value <= 0.)
    })
}
