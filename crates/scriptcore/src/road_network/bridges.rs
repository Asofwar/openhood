//! Routing on the road network after the bridge objects have been set up.

use oh_formats::world_roads::Bridge;

use crate::route_plan::Unsupported;

use super::{BridgeDeck, Curve, Roads, BRIDGE_HALF_WIDTH};

type Slots = [[f32; 3]; 3];

impl BridgeDeck {
    /// Test the full width, including the edges of the road. The footprint
    /// only matters beyond an end, where the extended curve can still pass.
    pub(crate) fn holds(
        &self,
        point: [f32; 2],
        footprint: impl FnOnce(u64) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        self.within(point, BRIDGE_HALF_WIDTH, footprint)
    }

    fn within(
        &self,
        point: [f32; 2],
        width: f32,
        footprint: impl FnOnce(u64) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if !self.curve.in_box(point) {
            return Ok(false);
        }
        let t = self.curve.nearest(point);
        if !(0.0..=1.0).contains(&t) && !footprint(self.object)? {
            return Ok(false);
        }
        let d = super::sub(self.curve.polynomial(t), point);
        Ok(super::dot(d, d) <= width * width)
    }

    fn centre(&self) -> [f32; 2] {
        [0, 1].map(|i| ((f64::from(self.curve.min[i]) + f64::from(self.curve.max[i])) * 0.5) as f32)
    }
}

impl Roads {
    fn setup_bridge(
        &self,
        bridge: &Bridge,
        slots: &mut impl FnMut(u64) -> Result<Option<Slots>, Unsupported>,
    ) -> Result<Option<BridgeDeck>, Unsupported> {
        let Some(spline) = self.network.spline(bridge.spline) else {
            return Ok(None);
        };
        let slots = if bridge.object == 0 {
            None
        } else {
            slots(bridge.object)?
        };
        let curve = match slots {
            Some([a, _, b]) if !spline.flag_b => {
                let start = [a[0], a[2]];
                let end = [b[0], b[2]];
                Curve::from_points([start, start, end, end])
            }
            _ => Curve::new(spline),
        };
        Ok(Some(BridgeDeck {
            object: bridge.object,
            curve,
            slots,
        }))
    }

    /// Select the first bridge in reverse network order. Retain its identity
    /// when testing whether a segment stays on that same bridge.
    pub(crate) fn bridge_for_point(
        &self,
        point: [f32; 2],
        slots: impl FnMut(u64) -> Result<Option<Slots>, Unsupported>,
        footprint: impl FnMut(u64) -> Result<bool, Unsupported>,
    ) -> Result<Option<BridgeDeck>, Unsupported> {
        self.find_bridge(point, BRIDGE_HALF_WIDTH, slots, footprint)
    }

    /// A driving waypoint on a bridge must belong to its centre line.
    pub(crate) fn on_bridge_axis(
        &self,
        point: [f32; 2],
        slots: impl FnMut(u64) -> Result<Option<Slots>, Unsupported>,
        footprint: impl FnMut(u64) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        Ok(self.find_bridge(point, 0.05, slots, footprint)?.is_some())
    }

    fn find_bridge(
        &self,
        point: [f32; 2],
        width: f32,
        mut slots: impl FnMut(u64) -> Result<Option<Slots>, Unsupported>,
        mut footprint: impl FnMut(u64) -> Result<bool, Unsupported>,
    ) -> Result<Option<BridgeDeck>, Unsupported> {
        for bridge in self.network.bridges.iter().rev() {
            // A spline that keeps its shape tells without the slots that the
            // bridge is elsewhere.
            let spline = self.network.spline(bridge.spline);
            if spline.is_some_and(|s| s.flag_b && !Curve::new(s).in_box(point)) {
                continue;
            }
            if let Some(deck) = self.setup_bridge(bridge, &mut slots)? {
                if deck.within(point, width, &mut footprint)? {
                    return Ok(Some(deck));
                }
            }
        }
        Ok(None)
    }

    #[cfg(test)]
    fn bridge_at(
        &self,
        point: [f32; 2],
        slots: impl FnMut(u64) -> Result<Option<Slots>, Unsupported>,
        footprint: impl FnMut(u64) -> Result<bool, Unsupported>,
    ) -> Result<Option<Slots>, Unsupported> {
        Ok(self
            .bridge_for_point(point, slots, footprint)?
            .and_then(|deck| deck.slots))
    }

    /// Prepare the water grid's low bridges once. The height with bridges
    /// is rounded before subtracting the height of the surface below it.
    pub(crate) fn low_bridges(
        &self,
        limit: f32,
        mut slots: impl FnMut(u64) -> Result<Option<Slots>, Unsupported>,
        mut heights: impl FnMut([f32; 2], Slots) -> Result<(f32, f64), Unsupported>,
    ) -> Result<Vec<BridgeDeck>, Unsupported> {
        let mut low = Vec::new();
        for bridge in self.network.bridges.iter().rev() {
            let Some(deck) = self.setup_bridge(bridge, &mut slots)? else {
                continue;
            };
            let clearance = match deck.slots {
                Some(points) => {
                    let (top, below) = heights(deck.centre(), points)?;
                    f64::from(top) - below
                }
                // Without a configured deck the height query uses the surface itself.
                None => 0.0,
            };
            if clearance <= f64::from(limit) {
                low.push(deck);
            }
        }
        Ok(low)
    }
}

#[cfg(test)]
mod tests {
    use oh_formats::world_roads::{Bridge, Spline, WorldRoads};

    use super::{Roads, Unsupported};

    const SLOTS: [[f32; 3]; 3] = [[0., 8., 18.], [15., 9., 18.], [30., 8., 18.]];

    fn network(locked: bool) -> Roads {
        Roads::new(WorldRoads {
            roads: vec![Spline {
                points: [[0., 0.], [10., 0.], [20., 0.], [30., 0.]],
                texture_set: 0,
                flag: false,
                flag_b: locked,
                flag_c: false,
                links: vec![],
            }],
            bridges: vec![Bridge {
                spline: 1,
                embedded: None,
                object: 17,
                flag: false,
            }],
            ..Default::default()
        })
    }

    #[test]
    fn setup_moves_the_bridge_to_the_route_slots() {
        let roads = network(false);
        let on_deck = roads.bridge_at([15., 18.], |_| Ok(Some(SLOTS)), |_| Err(Unsupported));
        assert_eq!(on_deck, Ok(Some(SLOTS)));
        let locked = network(true);
        assert_eq!(
            locked.bridge_at([15., 18.], |_| Ok(Some(SLOTS)), |_| Err(Unsupported)),
            Ok(None)
        );
        assert_eq!(
            locked.bridge_at([15., 0.], |_| Ok(Some(SLOTS)), |_| Err(Unsupported)),
            Ok(Some(SLOTS))
        );
    }

    #[test]
    fn a_far_bridge_that_keeps_its_shape_needs_no_slots() {
        let at = |locked, z| {
            network(locked).bridge_at([15., z], |_| Err(Unsupported), |_| Err(Unsupported))
        };
        assert_eq!(at(true, 100.), Ok(None));
        assert_eq!(at(true, 0.), Err(Unsupported));
        // The slots move this one, so it may be anywhere.
        assert_eq!(at(false, 100.), Err(Unsupported));
    }

    #[test]
    fn driving_waypoints_must_lie_on_the_axis_of_a_covering_bridge() {
        let roads = network(true);
        let on_axis = |z| roads.on_bridge_axis([15., z], |_| Ok(Some(SLOTS)), |_| Err(Unsupported));
        assert_eq!(on_axis(0.05), Ok(true));
        assert_eq!(on_axis(-0.051), Ok(false));
        assert_eq!(on_axis(4.), Ok(false));
        assert!(roads
            .bridge_for_point([15., 4.], |_| Ok(Some(SLOTS)), |_| Err(Unsupported))
            .unwrap()
            .is_some());
    }

    #[test]
    fn selection_keeps_the_last_covering_bridge_and_checks_the_same_one_at_the_other_end() {
        let mut roads = network(false);
        roads.network.bridges.push(Bridge {
            object: 27,
            ..roads.network.bridges[0].clone()
        });
        let slots = |object| {
            let mut slots = SLOTS;
            if object == 27 {
                for point in &mut slots {
                    point[2] += 3.;
                }
            }
            Ok(Some(slots))
        };
        let selected = roads
            .bridge_for_point([15., 20.], slots, |_| Err(Unsupported))
            .unwrap()
            .unwrap();
        assert_eq!(selected.object, 27);
        assert_eq!(selected.holds([15., 15.], |_| Err(Unsupported)), Ok(true));
        assert_eq!(selected.holds([15., 27.], |_| Err(Unsupported)), Ok(false));
        assert_eq!(selected.holds([15., 14.], |_| Err(Unsupported)), Ok(false));
        assert_eq!(
            selected.holds([-1., 21.], |_| Err(Unsupported)),
            Err(Unsupported)
        );
        assert_eq!(selected.holds([-1., 21.], |id| Ok(id == 27)), Ok(true));
        assert_eq!(selected.holds([-1., 21.], |_| Ok(false)), Ok(false));
    }

    #[test]
    fn clearance_is_inclusive_and_keeps_the_lower_height_in_double_precision() {
        let roads = network(false);
        let slots = |_| Ok(Some(SLOTS));
        let low = roads
            .low_bridges(25., slots, |point, slots| {
                assert_eq!(point, [15., 18.]);
                assert_eq!(slots, SLOTS);
                Ok((27., 2.))
            })
            .unwrap();
        assert_eq!(low.len(), 1);
        assert!(roads
            .low_bridges(25., slots, |_, _| Ok((27., 2. - 1e-10)))
            .unwrap()
            .is_empty());
        assert_eq!(
            roads.bridge_at([15., 18.], |_| Err(Unsupported), |_| Ok(true)),
            Err(Unsupported)
        );
    }
}
