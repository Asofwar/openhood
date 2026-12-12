//! The portal a point connects to inside an area (`0x633FA0`,
//! "Routing/FindConnectivityComponent").

use super::connectivity::{LotConnectivity, PortalGoal};
use super::portal_search::NodePoint;
use super::portal_state::{PlanParams, PortalCheckCache};
use crate::route_plan::Unsupported;

/// No portal.
const NONE: u16 = 0xFFFF;

/// The cell search `0x633FA0` delegates to.
pub(crate) trait ComponentSearch {
    /// `0x632E40(cache, lot, area, nearest, size, records, path, &index, 0,
    /// flag)` with a fresh "Routing/Path" object (`0x64E5C0`): the cell A*
    /// from `nearest` to the goal records. `Some(index)` — the index it
    /// writes — when it answers 0; `None` for any other answer.
    #[allow(clippy::too_many_arguments)]
    fn find_component(
        &self,
        cache: &mut PortalCheckCache,
        lot: u64,
        area: u16,
        nearest: NodePoint,
        size: f32,
        records: &[PortalGoal],
        flag: bool,
    ) -> Result<Option<usize>, Unsupported>;
}

/// Squared distance in the plane, single precision (`subss`, `mulss`,
/// `addss`).
fn planar(a: NodePoint, b: NodePoint) -> f32 {
    let dx = a.x - b.x;
    let dz = a.z - b.z;
    dx * dx + dz * dz
}

/// `0x633FA0(params, lot, area, point, flag)`: the root portal of the
/// component of `area` that `point` reaches, `0xFFFF` for none.
///
/// * Area outside the table or no components — `0xFFFF`; one component —
///   0 (the root of the only component is always portal 0).
/// * Otherwise each component gets a goal record: the member end
///   ([`LotConnectivity::area_end`]) nearest to the point in the plane —
///   the root first, then its link group, a later end replacing only a
///   strictly smaller distance — weight 1, index = component number, size =
///   members + 1. The nearest record overall (first wins ties) gives the
///   start point and size of the search.
/// * The search ([`ComponentSearch::find_component`]) runs with a check
///   cache over `params`; its index selects the component root.
pub(crate) fn find_link<W: ComponentSearch>(
    world: &W,
    params: Option<PlanParams>,
    lot: &LotConnectivity,
    area: u16,
    point: NodePoint,
    flag: bool,
) -> Result<u16, Unsupported> {
    let Some(record) = lot.areas.get(usize::from(area)) else {
        return Ok(NONE);
    };
    let components = &record.components;
    match components.len() {
        0 => return Ok(NONE),
        1 => return Ok(0),
        _ => {}
    }
    let mut cache = PortalCheckCache::new(params);
    // TS3W reads invalid memory for a missing portal or group; OpenHood
    // takes the zero point and an empty group.
    let end = |portal: u16| {
        record
            .portals
            .get(usize::from(portal))
            .and_then(Option::as_ref)
            .map_or_else(NodePoint::default, |p| lot.area_end(p, area))
    };
    let mut records = Vec::with_capacity(components.len());
    let mut best = -1.0f32;
    // Unset in TS3W until the first record; every record sets it unless
    // all distances are NaN.
    let mut best_point = NodePoint::default();
    let mut best_size = 0.0f32;
    for (index, &root) in components.iter().enumerate() {
        let group = record
            .links
            .get(usize::from(root))
            .map_or(&[][..], Vec::as_slice);
        let mut nearest = end(root);
        let mut distance = planar(nearest, point);
        for link in group {
            let candidate = end(link.portal);
            let d = planar(candidate, point);
            if distance > d {
                distance = d;
                nearest = candidate;
            }
        }
        let size = (group.len() as i32).wrapping_add(1) as f32;
        records.push(PortalGoal {
            point: nearest,
            weight: 1.0,
            extra: 0.0,
            index: index as u32,
            size,
        });
        if 0.0 > best || best > distance {
            best = distance;
            best_point = nearest;
            best_size = size;
        }
    }
    let found = world.find_component(
        &mut cache, lot.lot_id, area, best_point, best_size, &records, flag,
    )?;
    // An index past the components reads past the vector in TS3W.
    Ok(found.map_or(NONE, |index| components.get(index).copied().unwrap_or(NONE)))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::connectivity::PortalLink;
    use super::super::portal_cost::PortalObject;
    use super::*;

    type Call = (u64, u16, NodePoint, f32, Vec<PortalGoal>, bool);

    struct Search {
        answer: Option<usize>,
        calls: RefCell<Vec<Call>>,
    }

    impl ComponentSearch for Search {
        fn find_component(
            &self,
            cache: &mut PortalCheckCache,
            lot: u64,
            area: u16,
            nearest: NodePoint,
            size: f32,
            records: &[PortalGoal],
            flag: bool,
        ) -> Result<Option<usize>, Unsupported> {
            assert_eq!(cache.params.map(|p| p.router), Some(3));
            self.calls
                .borrow_mut()
                .push((lot, area, nearest, size, records.to_vec(), flag));
            Ok(self.answer)
        }
    }

    fn at(x: f32, z: f32) -> NodePoint {
        NodePoint { x, z, level: 0 }
    }

    fn link(portal: u16) -> PortalLink {
        PortalLink {
            portal,
            weight: 1.0,
        }
    }

    /// Area 0: components rooted at 0 (members 1, 2) and 3 (member 4).
    fn lot() -> LotConnectivity {
        let mut lot = LotConnectivity {
            lot_id: 11,
            ..LotConnectivity::default()
        };
        lot.resize_areas(1);
        let xs = [10.0, 4.0, 6.0, -1.0, -5.0];
        let area = &mut lot.areas[0];
        area.portals = xs
            .iter()
            .map(|&x| {
                Some(PortalObject {
                    ends: [at(x, 0.0), at(99.0, 99.0)],
                    sides: [0, 1],
                    ..PortalObject::default()
                })
            })
            .collect();
        area.components = vec![0, 3];
        area.links = vec![
            vec![link(1), link(2)],
            vec![link(0)],
            vec![link(0)],
            vec![link(4)],
            vec![link(3)],
        ];
        lot
    }

    fn params() -> Option<PlanParams> {
        Some(PlanParams {
            path_type: 0x800,
            router: 3,
        })
    }

    #[test]
    fn records_hold_the_nearest_member_of_each_component() {
        let search = Search {
            answer: Some(1),
            calls: RefCell::new(Vec::new()),
        };
        let lot = lot();
        assert_eq!(
            find_link(&search, params(), &lot, 0, at(3.0, 0.0), true).unwrap(),
            3
        );
        let calls = search.calls.borrow();
        let (lot_id, area, nearest, size, records, flag) = &calls[0];
        assert_eq!((*lot_id, *area, *flag), (11, 0, true));
        // Component 0: portal 1 at x 4 (distance 1); component 1: portal 3
        // at x −1 (distance 16).
        assert_eq!(records[0].point, at(4.0, 0.0));
        assert_eq!(records[0].size, 3.0);
        assert_eq!(records[1].point, at(-1.0, 0.0));
        assert_eq!((records[1].index, records[1].size), (1, 2.0));
        assert_eq!((records[1].weight, records[1].extra), (1.0, 0.0));
        assert_eq!((*nearest, *size), (at(4.0, 0.0), 3.0));
    }

    #[test]
    fn trivial_and_failed_searches() {
        let search = Search {
            answer: None,
            calls: RefCell::new(Vec::new()),
        };
        let mut lot = lot();
        assert_eq!(
            find_link(&search, params(), &lot, 0, at(0.0, 0.0), false).unwrap(),
            NONE
        );
        assert_eq!(
            find_link(&search, params(), &lot, 1, at(0.0, 0.0), false).unwrap(),
            NONE
        );
        lot.areas[0].components = vec![3];
        assert_eq!(
            find_link(&search, params(), &lot, 0, at(0.0, 0.0), false).unwrap(),
            0
        );
        lot.areas[0].components.clear();
        assert_eq!(
            find_link(&search, params(), &lot, 0, at(0.0, 0.0), false).unwrap(),
            NONE
        );
        assert_eq!(search.calls.borrow().len(), 1);
    }

    #[test]
    fn ties_keep_the_first_end() {
        let search = Search {
            answer: Some(0),
            calls: RefCell::new(Vec::new()),
        };
        let mut lot = lot();
        // Portal 2 at the same distance as portal 1 from x 5.
        assert_eq!(
            find_link(&search, params(), &lot, 0, at(5.0, 0.0), false).unwrap(),
            0
        );
        assert_eq!(search.calls.borrow()[0].4[0].point, at(4.0, 0.0));
        // Equal component distances: the first component stays the start.
        lot.areas[0].portals[3].as_mut().unwrap().ends[0] = at(6.0, 0.0);
        find_link(&search, params(), &lot, 0, at(5.0, 0.0), false).unwrap();
        assert_eq!(search.calls.borrow()[1].3, 3.0);
    }
}
