use super::*;
use lot::{ModularRailing, ModularStairPlacement, ModularStairPoint};

fn courtyard() -> LotSpec {
    let mut spec = crate::lot_data::demo::courtyard();
    spec.levels.insert(
        0,
        oh_world::lot::LevelSpec {
            id: 0,
            elevation: 0.,
        },
    );
    spec
}

fn group(orientation: u32, to: [f32; 2]) -> ModularStairGroup {
    let point = |[x, z]: [f32; 2], level| ModularStairPoint { x, z, level };
    ModularStairGroup {
        placement: ModularStairPlacement {
            id: 14,
            owner: 123,
            orientation,
            from: point([5., 5.], 1),
            to: point(to, 0),
            state: None,
        },
        style: ModularStyle {
            catalog: 7,
            finishes: Some([1, 2, 3]),
        },
        railings: Vec::new(),
    }
}

fn build(group: ModularStairGroup, room: i16, lot: &LotSpec) -> Result<Flight> {
    let header = |side| [1u32, side, side, 2].into_iter().flat_map(u32::to_le_bytes);
    let heights = header(9)
        .chain(
            [0f32; 81]
                .into_iter()
                .chain([0.75; 81])
                .flat_map(f32::to_le_bytes),
        )
        .collect::<Vec<_>>();
    let rooms = header(8)
        .chain([room; 8 * 8 * 8].into_iter().flat_map(i16::to_le_bytes))
        .collect::<Vec<_>>();
    flight(
        &group,
        lot,
        0,
        &lot::parse_height_grid(&heights)?,
        &lot::rooms::parse(&rooms)?,
    )
}

fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance,
    }
}

#[test]
fn saved_doorway_uses_three_styled_tiles_instead_of_the_owner_model() -> Result<()> {
    let mut spec = courtyard();
    spec.objects.truncate(2);
    let previous = spec.objects[1].clone();
    let first = spec.objects[0].id;
    let mut appearance = ObjectAppearance::default();
    appearance.native_ids.insert(first, 123);
    appearance.hideable.insert(first);
    appearance.native_ids.insert(50, 88);
    let mut stairs = Stairs::default();
    stairs.flights.push(build(group(2, [2., 4.]), 0, &spec)?);
    let texture = key(types::TXTC, 8);
    let model = key(types::MODL, 9);
    stairs.bind(&BTreeMap::from([(7, key(types::STAIR_STYLE, 10))]), |id| {
        assert_eq!(id, 1);
        Some((
            texture,
            Recipe {
                version: 8,
                pattern_size: 0,
                part_type: 0,
                steps: vec![],
                embedded: vec![],
            },
        ))
    });
    let issues = stairs.expand(&mut spec, &mut appearance, |style, part| {
        assert_eq!(style, key(types::STAIR_STYLE, 10));
        assert_eq!(part, Part::Tile);
        Ok(Some(model))
    });
    assert!(issues.is_empty(), "{issues:?}");
    spec.validate()?;
    assert_eq!(spec.objects[1].model, previous.model);
    assert_eq!(spec.objects[1].position, previous.position);
    let pieces = spec
        .objects
        .iter()
        .filter(|object| appearance.native_ids.get(&object.id) == Some(&123))
        .collect::<Vec<_>>();
    assert_eq!(pieces.len(), 3);
    assert_eq!(pieces[0].id, first);
    assert_eq!([pieces[1].id, pieces[2].id], [51, 52]);
    for (piece, x) in pieces.iter().zip([4.5, 3.5, 2.5]) {
        assert_eq!(piece.position, [x, 0., 4.]);
        assert_eq!(piece.yaw, -FRAC_PI_2);
        assert_eq!(piece.model.0, model);
        assert_eq!(appearance.diffuse[&piece.id], texture);
        assert!(appearance.hideable.contains(&piece.id));
    }
    assert!(appearance.recipes.contains_key(&texture));
    Ok(())
}

#[test]
fn an_unresolved_railing_keeps_the_entire_saved_placement() -> Result<()> {
    let mut spec = courtyard();
    let mut stairs = Stairs::default();
    let mut source = group(0, [6., 4.]);
    source.style.finishes = None;
    source.railings.push(ModularRailing {
        id: 8,
        anchor: [5., 5.],
        style: ModularStyle {
            catalog: 8,
            finishes: None,
        },
    });
    stairs.flights.push(build(source, 0, &spec)?);
    stairs.bind(
        &BTreeMap::from([
            (7, key(types::STAIR_STYLE, 9)),
            (8, key(types::RAILING_STYLE, 10)),
        ]),
        |_| unreachable!(),
    );
    let original = spec.objects.clone();
    let mut appearance = ObjectAppearance::default();
    appearance.native_ids.insert(original[0].id, 123);
    let issues = stairs.expand(&mut spec, &mut appearance, |_, part| {
        Ok((part != Part::Rail).then_some(key(types::MODL, 55)))
    });
    assert_eq!(issues.len(), 1);
    assert!(issues[0].contains("missing stair component"));
    assert_eq!(spec.objects, original);
    assert_eq!(appearance.native_ids.len(), 1);
    Ok(())
}

#[test]
fn four_directions_keep_the_uphill_axis_and_partial_steps_follow_full_tiles() -> Result<()> {
    let spec = courtyard();
    for (orientation, end, low, yaw) in [
        (0, [6., 4.], [6., 0., 4.5], PI),
        (2, [4., 4.], [4.5, 0., 4.], -FRAC_PI_2),
        (4, [4., 6.], [4., 0., 5.5], 0.),
        (6, [6., 6.], [5.5, 0., 6.], FRAC_PI_2),
    ] {
        let flight = build(group(orientation, end), 0, &spec)?;
        assert_eq!(flight.pieces.len(), 1);
        assert_eq!(flight.pieces[0].position, low);
        assert_eq!(flight.yaw, yaw);
    }
    let mut source = group(4, [3.5, 6.]);
    source.railings.push(ModularRailing {
        id: 1,
        anchor: [5., 6.],
        style: ModularStyle {
            catalog: 8,
            finishes: None,
        },
    });
    let flight = build(source, 1, &spec)?;
    assert_eq!(
        flight
            .pieces
            .iter()
            .map(|piece| piece.part)
            .collect::<Vec<_>>(),
        [
            Part::Tile,
            Part::Step,
            Part::Step,
            Part::Post,
            Part::Rail,
            Part::ShortRail,
            Part::ShortRail,
            Part::Post
        ]
    );
    assert_eq!(flight.pieces[2].position, [3.5, -0.375, 5.5]);
    assert_eq!(flight.pieces[3].position, [5., 0.75, 6.]);
    assert_eq!(flight.pieces.last().unwrap().position, [3.5, -0.375, 6.]);
    Ok(())
}

#[test]
fn interior_trim_uses_only_edges_without_a_wall() -> Result<()> {
    let mut spec = courtyard();
    spec.walls.truncate(1);
    let wall = &mut spec.walls[0];
    wall.level = 0;
    wall.from = [5, 5];
    wall.to = [5, 4];
    let flight = build(group(2, [4., 4.]), 1, &spec)?;
    assert_eq!(flight.pieces.len(), 2);
    assert_eq!(flight.pieces[1].part, Part::Trim);
    assert_eq!(flight.pieces[1].position, [4., 0., 4.]);
    assert!(build(group(3, [4., 4.]), 0, &spec).is_err());
    assert!(build(group(2, [4., 4.1]), 0, &spec).is_err());
    Ok(())
}

/// A tomb hides its stairs until a Sim finds the lever. Read as an ordinary
/// flight, the first case would be drawn like the other two.
#[test]
fn a_hidden_flight_is_not_drawn() -> Result<()> {
    let words = |words: &[u32]| -> Vec<u8> { words.iter().flat_map(|w| w.to_le_bytes()).collect() };
    let spec = courtyard();
    let mut heights = words(&[1, 9, 9, 2]);
    heights.extend([0_f32; 81].map(f32::to_le_bytes).concat());
    heights.extend([0.75_f32; 81].map(f32::to_le_bytes).concat());
    let heights = lot::parse_height_grid(&heights)?;
    let mut rooms = words(&[1, 8, 8, 2]);
    rooms.resize(rooms.len() + 8 * 8 * 8 * 2, 0);
    let lot = key(types::LDES, 5);
    for (state, drawn) in [(Some(1), 0), (Some(0), 1), (None, 1)] {
        let mut table = words(&[6, 1, 14]);
        table.extend([0; 8]);
        table.extend(123_u64.to_le_bytes());
        let [from, to] = [[5_f32, 5.], [6., 4.]].map(|p| p.map(f32::to_bits));
        table.extend(words(&[0, from[0], from[1], 1, to[0], to[1], 0, 0]));
        table.extend(words(&[u32::from(state.is_some())]));
        if let Some(state) = state {
            table.extend(14_u32.to_le_bytes());
            table.push(state);
        }
        let mut writer = oh_dbpf::PackageWriter::new();
        let stairs = lot::companion_key(lot, lot::MODULAR_STAIRS_TYPE);
        writer.add(stairs, &table, false)?;
        writer.add(lot::rooms::resource_key(lot.instance), &rooms, false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let mut issues = Vec::new();
        let stairs = read(&package, lot, &spec, &heights, 0, &mut issues)?;
        assert_eq!(issues, Vec::<String>::new());
        assert_eq!(stairs.flights.len(), drawn, "state {state:?}");
    }
    Ok(())
}
