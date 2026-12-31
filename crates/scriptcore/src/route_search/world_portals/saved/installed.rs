//! Routes across the lots of an installed world. No saved slot is opened.

use std::{collections::BTreeSet, fmt::Write, time::Instant};

use anyhow::{Context, Result};
use oh_formats::types;
use oh_world::native_objects::NativeObjects;

use crate::route_search::{
    planner::{
        job::{GoalRecord, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord},
        path::PathWorld,
    },
    world::{RouteFilter, SavedSearchWorld},
};

fn closed_doors(world: &SavedSearchWorld<'_>, lots: &[u64]) -> RouteFilter {
    let (mut doors, mut owners) = (BTreeSet::new(), BTreeSet::new());
    for tables in lots.iter().filter_map(|&id| world.lot_portals(id, None)) {
        for area in &tables.lot.connectivity.areas {
            let portals = area.portals.iter().flatten().chain(&area.internal);
            doors.extend(portals.map(|portal| portal.owner));
        }
        for level in tables.lot.geometry.iter().flat_map(|g| g.levels()) {
            let geometry = tables.lot.geometry.as_ref().unwrap();
            let entries = geometry.entries(level.floor).unwrap_or_default();
            owners.extend(entries.iter().filter_map(|e| {
                let info = geometry.raw_info(*e, &Default::default()).ok()?;
                Some(info.owner)
            }));
        }
    }
    RouteFilter {
        forbidden_portals: doors.into_iter().step_by(2).collect(),
        ignored: owners.into_iter().step_by(3).take(64).collect(),
        ..RouteFilter::default()
    }
}

/// Plans between made-up points of every lot and prints what it costs, first
/// with the saved doors and then with half of them forbidden and every third
/// owner of a shape ignored. With
/// `OPENHOOD_ROUTE_GOLDEN` set, the exact answers are written to that file
/// when it is absent and must equal it otherwise.
#[test]
#[ignore = "requires OPENHOOD_TEST_ROUTE_WORLD pointing to an installed world with routing lots"]
fn installed_lot_routes_match_the_golden_record() -> Result<()> {
    const ROUTES: usize = 24;
    let path = std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD").context("world package")?;
    let package = oh_dbpf::Package::open(std::path::PathBuf::from(path))?;
    let records: std::collections::HashSet<_> = package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LOT_LOCATION && e.tgi.group == 0)
        .map(|e| e.tgi.instance)
        .collect();
    let lots: Vec<_> = crate::saved_world_objects::placement_order(&package)?
        .into_iter()
        .filter(|id| records.contains(id))
        .collect();
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut world =
        SavedSearchWorld::new(&objects, &package, lots.iter().copied(), None, &|_, _| None)
            .context("installed lot views")?;
    let params = PlanParams {
        path_type: 0x104,
        ..PlanParams::default()
    };
    let mut seed = 1u64;
    let mut unit = || {
        seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        (seed >> 40) as f32 / (1u64 << 24) as f32
    };
    let mut text = String::new();
    let mut times = Vec::new();
    for closed in [false, true] {
        if closed {
            world.filter = closed_doors(&world, &lots);
        }
        for &id in &lots {
            let lot = world.lot(id).context("missing lot")?;
            let [a, b, _, d] = lot.corners();
            let tables = world.lot_portals(id, Some(params.path_type));
            let tables = tables.with_context(|| format!("lot {id:016X} has no routing tables"))?;
            let ground = tables.lot.connectivity.ground_level();
            let Some(geometry) = tables.lot.geometry.as_ref() else {
                continue;
            };
            let floors: Vec<i32> = geometry.levels().map(|level| level.floor).collect();
            for route in 0..ROUTES {
                let mut point = |any: bool| {
                    let (u, v, floor) = (unit(), unit(), unit());
                    PlanPoint {
                        x: a[0] + (b[0] - a[0]) * u + (d[0] - a[0]) * v,
                        z: a[1] + (b[1] - a[1]) * u + (d[1] - a[1]) * v,
                        level: if any {
                            floors[(floor * floors.len() as f32) as usize % floors.len()]
                        } else {
                            ground
                        },
                    }
                };
                let from = point(route % 4 == 3);
                let goals: Vec<_> = (0..1 + route % 3)
                    .map(|index| {
                        let to = point(route % 4 > 1);
                        GoalRecord {
                            x: to.x,
                            z: to.z,
                            level: to.level,
                            index: index as u32,
                            weight: 1.0 - index as f32 * 0.25,
                            ..GoalRecord::default()
                        }
                    })
                    .collect();
                let start = StartRecord {
                    x: from.x,
                    z: from.z,
                    level: from.level,
                    height: -999.0,
                    ..StartRecord::default()
                };
                let goal = PlanPoint {
                    x: goals[0].x,
                    z: goals[0].z,
                    level: goals[0].level,
                };
                let call = PlanCall {
                    params: &params,
                    starts: &[start],
                    goal,
                    weight: goals[0].weight,
                    goals: &goals,
                    flags: 0,
                    mode: 1,
                };
                for output in [PlanOutput::Plan, PlanOutput::Obstacles] {
                    let began = Instant::now();
                    let answer = world.portal_path(id, &call, output);
                    times.push((began.elapsed().as_secs_f64() * 1e3, id));
                    writeln!(text, "{closed} {id:016X} {route} {output:?} {answer:?}")?;
                }
                let clear = world.lot_ray(id, from, goal, &params, false);
                writeln!(text, "{closed} {id:016X} {route} ray {clear:?}")?;
            }
        }
    }
    let plans = times.len();
    let total: f64 = times.iter().map(|t| t.0).sum();
    times.sort_by(|a, b| b.0.total_cmp(&a.0));
    let status = |s: &str| text.matches(s).count();
    println!(
        "LOT_ROUTES lots={} plans={plans} found={} failed={} refused={} total_ms={total:.0} median_ms={:.3} longest={:.1?}",
        lots.len(),
        status("status: 0"),
        status("answer: PlanAnswer") - status("status: 0"),
        status("Err("),
        times[plans / 2].0,
        times[..6].iter().map(|t| t.0).collect::<Vec<_>>(),
    );
    if let Some(golden) = std::env::var_os("OPENHOOD_ROUTE_GOLDEN") {
        match std::fs::read_to_string(&golden) {
            Ok(expected) => {
                let first = expected.lines().zip(text.lines()).position(|(a, b)| a != b);
                assert!(expected == text, "another answer at line {first:?}");
            }
            Err(_) => std::fs::write(&golden, &text)?,
        }
    }
    Ok(())
}
