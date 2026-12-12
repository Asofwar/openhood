//! Resolve overlapping lot margins in the order of the world cells.

use super::super::boundary::within;
use super::{LotView, Unsupported, Xz};
use crate::route_search::world::SavedSearchWorld;

fn axis(p: f32, margin: f32, min: f32, max: f32) -> impl Iterator<Item = f32> {
    const STEP: f32 = 16.0;
    let snap = |v: f32| (v / STEP).trunc() * STEP;
    let first = snap(p - margin).max(min);
    let last = snap(p + margin).max(first).min(max);
    std::iter::successors((first <= last).then_some(first), move |&prev| {
        let next = prev + STEP;
        (prev < next && next <= last).then_some(next)
    })
}

pub(super) fn lookup<'a>(
    world: &'a SavedSearchWorld<'_>,
    p: Xz,
    margin: f32,
) -> Result<Option<&'a LotView>, Unsupported> {
    if margin == 0.0 || world.lots.is_empty() {
        return world.lot_containing(p[0], p[1]);
    }
    let bounds = world.candidate.sources.extents;
    #[cfg(native_stubs)]
    let bounds = bounds.or_else(|| world.routing.and_then(|w| w.extents));
    let [x0, z0, x1, z1] = bounds.ok_or(Unsupported)?;
    // Look up each cell by its anchor, then test the original point.
    for x in axis(p[0], margin, x0, x1) {
        for z in axis(p[1], margin, z0, z1) {
            if let Some(lot) = world.lots_near(x, z).find(|lot| within(lot, p, margin)) {
                return Ok(Some(lot));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;
    use oh_world::native_objects::NativeObjects;

    #[test]
    fn signed_coordinates_truncate_before_clipping_to_the_world() {
        let points = |x, lo, hi| axis(x, 0.499, lo, hi).collect::<Vec<_>>();
        assert_eq!(points(-15.75, -32., 32.), [-16., 0.]);
        assert_eq!(points(-0.25, -32., 32.), [0.]);
        assert_eq!(points(15.75, 0.25, 32.), [0.25]);
        assert!(points(33., 0., 31.).is_empty());
    }

    #[test]
    fn a_margin_search_requires_world_bounds_when_there_are_lots() {
        let package = lot_package(0., [0; 2]);
        let objects = NativeObjects::from_saved([]).unwrap();
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
        assert_eq!(lookup(&world, [1., 1.], 0.).unwrap().unwrap().id, 0x77);
        assert!(matches!(lookup(&world, [1., 1.], 0.499), Err(Unsupported)));
    }

    #[test]
    fn the_low_x_cell_wins_before_an_earlier_lot_in_a_high_x_cell() {
        let package = lot_package(0., [0; 2]);
        let objects = NativeObjects::from_saved([]).unwrap();
        let mut world = SavedSearchWorld::new(&objects, &package, [], None, &|_, _| None).unwrap();
        world.candidate.sources.extents = Some([0., 0., 64., 64.]);
        let lot = |id, x, z| {
            let mut view = LotView::read(&package, 0x77).unwrap();
            view.id = id;
            view.origin = [x, 0., z];
            view
        };
        world.lots = [lot(21, 16., 14.), lot(22, 14., 16.)].into();
        let owner = |p, margin| lookup(&world, p, margin).unwrap().map(|lot| lot.id);
        assert_eq!(owner([15.75, 15.75], 0.), None);
        assert_eq!(owner([15.75, 15.75], 0.499), Some(22));
        assert_eq!(owner([16., 16.], 0.), Some(21));
        assert_eq!(owner([16., 16.], 0.499), Some(22));
        assert_eq!(owner([15.5, 15.5], 0.5), None);
    }
}
