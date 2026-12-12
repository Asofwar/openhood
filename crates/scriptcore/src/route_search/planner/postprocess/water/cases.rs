use std::cell::RefCell;

use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Probe {
    Ground(PlanPoint, bool, bool),
    Surface(PlanPoint, bool, bool),
    Pond(PlanPoint, bool),
    Lot(PlanPoint, f32),
    Local(PlanPoint),
}

pub(crate) struct Coast {
    pub(crate) ground: fn(PlanPoint) -> f32,
    pub(crate) pond: fn(PlanPoint) -> Option<f32>,
    pub(crate) local: fn(PlanPoint) -> Option<bool>,
    pub(crate) pool: bool,
    pub(crate) broken: bool,
    pub(crate) manager: Option<(f32, u64)>,
    pub(crate) probes: RefCell<Vec<Probe>>,
}

impl Default for Coast {
    fn default() -> Self {
        Self {
            ground: |_| 0.0,
            pond: |_| None,
            local: |_| None,
            pool: false,
            broken: false,
            manager: Some((40.0, 0x1_0000_0042)),
            probes: RefCell::default(),
        }
    }
}

impl WaterWorld for Coast {
    fn water_floor(&self, p: PlanPoint, lots: bool, bridges: bool) -> Result<f32, Unsupported> {
        self.probes
            .borrow_mut()
            .push(Probe::Ground(p, lots, bridges));
        if self.broken {
            return Err(Unsupported);
        }
        Ok((self.ground)(p))
    }

    fn water_surface(
        &self,
        p: PlanPoint,
        bridges: bool,
        ponds: bool,
    ) -> Result<(f32, bool), Unsupported> {
        self.probes
            .borrow_mut()
            .push(Probe::Surface(p, bridges, ponds));
        let pond = (self.pond)(p).filter(|_| ponds);
        Ok((pond.unwrap_or(7.0), pond.is_some()))
    }

    fn pond_level(&self, p: PlanPoint, bridges: bool) -> Result<Option<f32>, Unsupported> {
        self.probes.borrow_mut().push(Probe::Pond(p, bridges));
        Ok((self.pond)(p))
    }

    fn swimming_lot(&self, p: PlanPoint, y: f32) -> Result<bool, Unsupported> {
        self.probes.borrow_mut().push(Probe::Lot(p, y));
        Ok(!self.pool)
    }

    fn pond_on_lot(&self, p: PlanPoint) -> Result<Option<bool>, Unsupported> {
        self.probes.borrow_mut().push(Probe::Local(p));
        Ok((self.local)(p))
    }

    fn water_travel(&self) -> Result<Option<(f32, u64)>, Unsupported> {
        Ok(self.manager)
    }
}

pub(crate) fn node(x: f32, flags: u16) -> PlanNode {
    PlanNode {
        position: [x, 9.0, 0.0],
        flags,
        ..PlanNode::default()
    }
}

#[test]
fn water_depth_thresholds_are_strict() {
    let coast = Coast::default();
    let sample =
        |level| water_kind(&coast, PlanPoint::default(), 1.5, level, false, None, false).unwrap();
    assert_eq!(sample(-1.0), 0);
    assert_eq!(sample(0.0), 0);
    assert_eq!(sample(0.5), 0x1000);
    assert_eq!(sample(0.50001), 0x80);
    assert_eq!(sample(1.5), 0x80);
    assert_eq!(sample(1.50001), 0x100);
}

#[test]
fn water_probes_ground_on_level_zero_and_skips_output_in_pools() {
    let mut coast = Coast {
        ground: |_| 2.0,
        pond: |_| Some(4.0),
        pool: true,
        ..Coast::default()
    };
    let p = PlanPoint {
        x: 20.0,
        z: 4.0,
        level: 1,
    };
    let mut height = -80.0;
    assert_eq!(
        water_kind(&coast, p, 1.5, 2.0, false, Some(&mut height), true),
        Ok(0)
    );
    assert_eq!(height, -80.0);
    assert_eq!(
        coast.probes.take(),
        [
            Probe::Ground(PlanPoint { level: 0, ..p }, true, true),
            Probe::Lot(p, 2.0)
        ]
    );

    coast.pool = false;
    assert_eq!(
        water_kind(&coast, p, 1.5, 2.0, false, Some(&mut height), true),
        Ok(0x100)
    );
    assert_eq!(height, 2.0);
    assert_eq!(coast.probes.borrow().last(), Some(&Probe::Pond(p, true)));
    assert_eq!(water_kind(&coast, p, 1.5, 2.0, true, None, false), Ok(0));
    coast.broken = true;
    assert!(water_kind(&coast, p, 1.5, 2.0, false, None, false).is_err());
}

#[test]
fn the_lot_decides_before_a_world_pond_and_bridges_can_hide_water() {
    let mut coast = Coast {
        ground: |_| 2.0,
        pond: |_| Some(2.0),
        local: |_| Some(false),
        ..Coast::default()
    };
    let p = PlanPoint {
        x: 2.0,
        z: 1.5,
        level: 4,
    };
    assert_eq!(pond_kind(&coast, p), Ok(0));
    assert_eq!(coast.probes.take(), [Probe::Local(p)]);
    coast.local = |_| Some(true);
    assert_eq!(pond_kind(&coast, p), Ok(0x200));
    coast.probes.take();
    coast.local = |_| None;
    assert_eq!(pond_kind(&coast, p), Ok(0));
    assert_eq!(
        coast.probes.take(),
        [
            Probe::Local(p),
            Probe::Pond(p, true),
            Probe::Ground(PlanPoint { level: 0, ..p }, false, true)
        ]
    );
    coast.ground = |_| 1.99;
    assert_eq!(pond_kind(&coast, p), Ok(0x200));
}

#[test]
fn lot_water_is_compared_at_the_nearest_vertex_on_level_zero() {
    use crate::route_search::world_lot::tests::lot_package;
    use oh_dbpf::{Package, PackageWriter};
    use oh_formats::lot::floors;
    use oh_world::native_objects::NativeObjects;

    let lot = lot_package(0.25, [0; 2]);
    let mut package = PackageWriter::new();
    for entry in lot.entries() {
        package
            .add(entry.tgi, &lot.read(entry).unwrap(), false)
            .unwrap();
    }
    let mut water: Vec<_> = [1_u32, 3, 3]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut values = [0.0_f32; 9];
    values[4] = 0.5;
    values[8] = 0.25;
    water.extend(values.into_iter().flat_map(f32::to_le_bytes));
    package
        .add(floors::terrain_grid_key(0x77), &water, false)
        .unwrap();
    let package = Package::from_bytes(package.finish().unwrap()).unwrap();
    let objects = NativeObjects::from_saved([]).unwrap();
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let sample = |x, z, level| world.pond_on_lot(PlanPoint { x, z, level }).unwrap();
    assert_eq!(sample(0.499, 0.5, 0), Some(false));
    assert_eq!(sample(0.5, 0.5, 0), Some(true));
    assert_eq!(sample(1.0, 1.0, 1), Some(false));
    assert_eq!(sample(2.0, 2.0, 0), Some(true));
    assert_eq!(sample(2.01, 2.0, 0), None);
    let point = PlanPoint {
        x: 1.0,
        z: 1.0,
        level: 1,
    };
    assert_eq!(world.swimming_lot(point, 5.25), Ok(false));
    assert_eq!(
        world.swimming_lot(PlanPoint { level: 0, ..point }, 5.25),
        Ok(true)
    );
}

#[test]
fn a_boundary_stops_after_ten_probes_or_under_one_centimeter() {
    let mut count = 0;
    let pair = boundary([0.0, 0.0], [1024.0, 0.0], |q| {
        count += 1;
        Ok(q[0] < 20.0)
    })
    .unwrap();
    assert_eq!(count, 10);
    assert_eq!(pair, [[19.0, 0.0], [20.0, 0.0]]);
    assert_eq!(
        boundary([0.0, 0.0], [0.009, 0.0], |_| Err(Unsupported)),
        Ok([[0.0, 0.0], [0.009, 0.0]])
    );
    assert!(boundary([0.0, 0.0], [0.01, 0.0], |_| Err(Unsupported)).is_err());
}
