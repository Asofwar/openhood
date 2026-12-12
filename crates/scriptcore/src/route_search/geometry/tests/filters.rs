//! Route filter combinations that cannot be expressed by a point check.

use super::{at, words, CellWorld, Fixture, PlanParams, PortalCheckCache};
use crate::route_search::options::RouteOptions;

fn plan() -> PortalCheckCache {
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x304,
        router: 99,
    }));
    cache.options = Some(RouteOptions::default());
    cache
}

#[test]
fn type_specific_filters_use_their_own_option_banks_and_subjects() {
    let mut f = Fixture::default();
    let path = f.shape(4, 1, 6, 7.0, 1);
    *f.shapes.last_mut().unwrap() = 1;
    let air = f.shape(4, 1, 6, 7.0, 1);
    *f.shapes.last_mut().unwrap() = 2;
    let gate = f.shape(4, 1, 6, 7.0, 1);
    *f.shapes.last_mut().unwrap() = 12;
    let pond = f.shape(6, 27, 5, 3.0, 0);
    let water = f.shape(6, 30, 4, 3.0, 0);
    let subject = f.shape(11, 2, 7, 5.0, 0);
    let g = f.geometry();
    let mut cache = plan();
    let shape = |index: u32, cache: &PortalCheckCache| {
        let entry = g.entries(-1).unwrap()[index as usize];
        let info = g.raw_info(entry, cache).unwrap();
        (info.class, info.cost)
    };
    assert_eq!(shape(path, &cache), (0, 7.0));
    assert_eq!(shape(air, &cache), (6, 7.0));
    assert_eq!(shape(gate, &cache), (0, 7.0));
    assert_eq!(shape(pond, &cache), (5, 3.0));
    assert_eq!(shape(water, &cache), (10, f32::MAX));
    assert_eq!(shape(subject, &cache), (7, 5.0));
    cache.options.as_mut().unwrap().primary = (1 << 48) | (1 << 49) | (1 << 56) | (1 << 61);
    assert_eq!(shape(path, &cache), (6, 7.0));
    assert_eq!(shape(air, &cache), (0, 1.0));
    assert_eq!(shape(pond, &cache), (0, 3.0));
    assert_eq!(shape(subject, &cache), (0, 1.0));
    cache.options.as_mut().unwrap().secondary = 2;
    assert_eq!(shape(water, &cache), (4, 3.0));
    cache.options = Some(RouteOptions {
        primary: 1 << 60,
        secondary: 0,
    });
    assert_eq!(shape(water, &cache), (4, 3.0));
    cache.ignored.push(104);
    assert_eq!(shape(pond, &cache), (0, 3.0));
    assert_eq!(shape(gate, &PortalCheckCache::default()), (6, 7.0));
}

#[test]
fn crossing_counts_unique_categories_with_a_separate_marker_scan() {
    let mut f = Fixture::default();
    let wall = f.shape(3, 12, 8, 3.0, 0x800);
    let duplicate = f.shape(3, 12, 6, 7.0, 0);
    let hedge = f.shape(3, 17, 5, 7.0, 0);
    let other = f.shape(3, 15, 2, 7.0, 0);
    let keep = f.shape(3, 31, 8, 7.0, 0);
    f.leaf(
        0,
        &[(wall, 3), (duplicate, 3), (hedge, 3), (other, 3), (keep, 2)],
    );
    let g = f.geometry();
    let mut cache = plan();
    cache.flags = 0x24;
    let cost = |x, cache: &PortalCheckCache| g.cell(at(x, -0.5), cache).unwrap().unwrap().cost;
    assert_eq!(cost(-0.5, &cache), 53.0);
    assert_eq!(cost(0.5, &cache), 103.0);
    cache.ignored.push(103);
    assert_eq!(cost(-0.5, &cache), 3.0);
    cache.flags = 0x124;
    let crossed = g.cell(at(-0.5, -0.5), &cache).unwrap().unwrap();
    assert_eq!((crossed.class, crossed.cost), (10, 3.0));
}

fn tight_space(category: i8, cancel: Option<i8>) -> super::LotGeometry {
    let mut f = Fixture::default();
    let ground = f.shape(7, 10, 0, 1.0, 0);
    let panel = f.shape(4, category, 0, 1.0, 0);
    let count = f.shapes.len() - 6;
    let mut group = Vec::new();
    words(&mut group, [1, 1, 4]);
    words(
        &mut group,
        [
            -0.7_f32, -0.7, -0.6, -0.7, -0.6, -0.6, -0.7, -0.6, -0.7, -0.7, -0.6, -0.6,
        ]
        .map(f32::to_bits),
    );
    group.push(1);
    f.shapes.splice(count..count + 4, group);
    let mut masks = vec![(ground, u64::MAX), (panel, 1 << 9)];
    if let Some(selector) = cancel {
        let other = f.shape(3, selector, 0, 1.0, 0);
        masks.push((other, 1 << 2));
    }
    f.branch(0b1000);
    f.branch(0b1000);
    f.leaf(0, &masks);
    f.geometry()
}

#[test]
fn half_metre_clearance_uses_the_whole_leaf_and_contour() {
    let mut cache = plan();
    cache.flags = 1 << 21;
    let probe = |g: &super::LotGeometry, cache: &PortalCheckCache| {
        g.cell(at(-0.9, -0.9), cache).unwrap().unwrap().class
    };
    let panel = tight_space(12, None);
    assert_eq!(probe(&panel, &cache), 10);
    assert_eq!(probe(&tight_space(9, None), &cache), 0);
    for selector in [9, 18, 19, 24] {
        assert_eq!(
            probe(&tight_space(12, Some(selector)), &cache),
            0,
            "selector {selector}"
        );
    }
    cache.ignored.push(102);
    assert_eq!(probe(&tight_space(1, None), &cache), 0);
    assert_eq!(probe(&panel, &cache), 10);
    cache.ignored.clear();
    cache.params.as_mut().unwrap().router = 102;
    assert_eq!(probe(&panel, &cache), 0);
    cache.params = None;
    assert_eq!(probe(&panel, &cache), 0);
}
