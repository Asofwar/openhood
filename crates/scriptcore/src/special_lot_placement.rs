//! Candidate places for `World_FindGoodLocationForSpecialLotObject`, the
//! search that puts a lot's mailbox and trash can along its edges.
//!
//! Places are in lot coordinates (tiles). Each edge has a midpoint; an
//! edge pass walks two rows inward from the edge, starting at a midpoint
//! and alternating outward one tile at a time, wrapping along the edge.
//! Rings walk the lot's inner rectangles inward. The stages relax the
//! placement test step by step; the last stage draws random places from a
//! generator seeded by the processor clock, which cannot be reproduced.

#![cfg_attr(not(native_stubs), allow(dead_code))]

/// The quarter-turn steps of the facing for each edge: the object faces
/// out of the lot.
const EDGE_FACING: [u32; 4] = [2, 0, 6, 4];

/// The relaxations of the placement test a stage asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Modes {
    pub(crate) relaxed: bool,
    pub(crate) check_lot_objects: bool,
    pub(crate) strict: bool,
}

const FIRST: Modes = Modes {
    relaxed: false,
    check_lot_objects: true,
    strict: true,
};
const RELAXED: Modes = Modes {
    relaxed: true,
    ..FIRST
};
const WITHOUT_LOT_OBJECTS: Modes = Modes {
    check_lot_objects: false,
    ..RELAXED
};

/// A candidate place in lot tiles and its facing in eighths of a turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) facing: u32,
}

/// The lot as the search sees it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LotSize {
    pub(crate) width: i32,
    pub(crate) depth: i32,
    /// One tile kept free along every edge (houseboats), else zero.
    pub(crate) inset: i32,
}

impl LotSize {
    /// The edge midpoints in tiles: edge 0 at low Z, 1 at high X, 2 at
    /// high Z, 3 at low X.
    pub(crate) fn midpoints(&self) -> [[f32; 2]; 4] {
        let (w, d, e) = (self.width, self.depth, self.inset);
        [[w >> 1, e], [w - e, d >> 1], [w >> 1, d - e], [e, d >> 1]]
            .map(|[x, z]| [x as f32, z as f32])
    }

    fn contains(&self, candidate: Candidate) -> bool {
        (0. ..=self.width as f32).contains(&candidate.x)
            && (0. ..=self.depth as f32).contains(&candidate.z)
    }
}

/// The answer of a search, or why OpenHood cannot give it.
pub(crate) type Search = Result<Candidate, ()>;

struct Searcher<'a, F> {
    lot: LotSize,
    test: &'a mut F,
}

impl<F: FnMut(Candidate, Modes) -> Result<bool, ()>> Searcher<'_, F> {
    fn try_place(&mut self, candidate: Candidate, modes: Modes) -> Result<bool, ()> {
        if !self.lot.contains(candidate) {
            return Ok(false);
        }
        (self.test)(candidate, modes)
    }

    /// Two rows along an edge from a midpoint, alternating outward and
    /// wrapping by the edge length less one.
    fn edge(
        &mut self,
        edge: usize,
        midpoint: [f32; 2],
        modes: Modes,
    ) -> Result<Option<Candidate>, ()> {
        let LotSize {
            width,
            depth,
            inset,
        } = self.lot;
        let length = if edge % 2 == 0 {
            width - 2 * inset
        } else {
            depth - 2 * inset
        };
        let along_start = if edge % 2 == 0 {
            midpoint[0]
        } else {
            midpoint[1]
        };
        let e = f64::from(inset);
        for row in 0..2 {
            for step in 1..=length {
                let offset = step >> 1;
                let offset = if step % 2 == 1 { -offset } else { offset };
                let along = (f64::from(along_start) + f64::from(offset) - e - 0.5)
                    % f64::from(length - 1)
                    + e
                    + 0.5;
                let along = along as f32;
                let across_low = (inset + row) as f32 + 0.5;
                let (x, z) = match edge {
                    0 => (along, across_low),
                    1 => ((width - inset - row) as f32 - 0.5, along),
                    2 => (along, (depth - inset - row) as f32 - 0.5),
                    _ => (across_low, along),
                };
                let candidate = Candidate {
                    x,
                    z,
                    facing: EDGE_FACING[edge],
                };
                if self.try_place(candidate, modes)? {
                    return Ok(Some(candidate));
                }
            }
        }
        Ok(None)
    }

    /// The inner rectangles from two tiles inside the edges inward.
    fn rings(&mut self, modes: Modes) -> Result<Option<Candidate>, ()> {
        let LotSize {
            width,
            depth,
            inset,
        } = self.lot;
        let (mut low_x, mut low_z) = (inset + 2, inset + 2);
        let (mut high_x, mut high_z) = (width - inset - 2, depth - inset - 2);
        while high_x > low_x && high_z > low_z {
            let sides = [
                (low_x..high_x).map(|i| (i, low_z, 2)).collect::<Vec<_>>(),
                (low_z..high_z).map(|i| (high_x, i, 0)).collect(),
                (low_x..high_x).map(|i| (i, high_z, 6)).collect(),
                (low_z..high_z).map(|i| (low_x, i, 4)).collect(),
            ];
            for (x, z, facing) in sides.into_iter().flatten() {
                let candidate = Candidate {
                    x: x as f32 + 0.5,
                    z: z as f32 + 0.5,
                    facing,
                };
                if self.try_place(candidate, modes)? {
                    return Ok(Some(candidate));
                }
            }
            low_x += 1;
            low_z += 1;
            high_x -= 1;
            high_z -= 1;
        }
        Ok(None)
    }
}

/// Runs the stages in order. `near_edge` is the edge whose midpoint lies
/// nearest the object to stand by; `street_edge` the edge the passes start
/// from. `test` is the placement test with the stage's relaxations.
/// Reaching the random stage is `Err(())`.
pub(crate) fn search(
    lot: LotSize,
    near_edge: Option<usize>,
    street_edge: usize,
    mut test: impl FnMut(Candidate, Modes) -> Result<bool, ()>,
) -> Search {
    let midpoints = lot.midpoints();
    let mut searcher = Searcher {
        lot,
        test: &mut test,
    };
    if let Some(edge) = near_edge {
        if let Some(found) = searcher.edge(edge, midpoints[edge], FIRST)? {
            return Ok(found);
        }
    }
    for turn in 0..4 {
        let edge = (street_edge + turn) % 4;
        if let Some(found) = searcher.edge(edge, midpoints[edge], FIRST)? {
            return Ok(found);
        }
    }
    if let Some(found) = searcher.rings(FIRST)? {
        return Ok(found);
    }
    // The game pairs the turned edge with the unturned edge's midpoint here.
    for (turn, &midpoint) in midpoints.iter().enumerate() {
        let edge = (street_edge + turn) % 4;
        if let Some(found) = searcher.edge(edge, midpoint, RELAXED)? {
            return Ok(found);
        }
    }
    for modes in [RELAXED, WITHOUT_LOT_OBJECTS] {
        if let Some(found) = searcher.rings(modes)? {
            return Ok(found);
        }
    }
    Err(())
}

/// The facing of a candidate in radians, added to the lot's own rotation.
pub(crate) fn facing_angle(facing: u32) -> f32 {
    // One unit in the last place below the nearest float to a quarter pi.
    let eighth_turn = f32::from_bits(0x3F49_0FDA);
    facing as f32 * eighth_turn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lot(width: i32, depth: i32) -> LotSize {
        LotSize {
            width,
            depth,
            inset: 0,
        }
    }

    fn tried(
        lot: LotSize,
        near: Option<usize>,
        street: usize,
        accept: usize,
    ) -> (Vec<(Candidate, Modes)>, Search) {
        let mut seen = Vec::new();
        let result = search(lot, near, street, |candidate, modes| {
            seen.push((candidate, modes));
            Ok(seen.len() > accept)
        });
        (seen, result)
    }

    #[test]
    fn an_edge_pass_starts_at_the_midpoint_and_alternates_outward() {
        let (seen, result) = tried(lot(10, 20), None, 0, 3);
        let along: Vec<f32> = seen.iter().map(|(c, _)| c.x).collect();
        assert_eq!(along, [5., 6., 4., 7.]);
        assert!(seen
            .iter()
            .all(|(c, m)| c.z == 0.5 && c.facing == 2 && *m == FIRST));
        assert_eq!(result.unwrap().x, 7.);
    }

    #[test]
    fn edge_passes_wrap_and_take_the_second_row() {
        // Edge 1 of a 10 by 4 lot: the along range wraps by length - 1.
        let (seen, _) = tried(lot(10, 4), None, 1, 100);
        let first: Vec<(f32, f32)> = seen.iter().take(5).map(|(c, _)| (c.x, c.z)).collect();
        // The fourth step (offset 2) wraps from 3.5 back to 1.
        assert_eq!(
            first,
            [(9.5, 2.), (9.5, 3.), (9.5, 1.), (9.5, 1.), (8.5, 2.)]
        );
        assert!(seen.iter().take(8).all(|(c, _)| c.facing == 0));
    }

    #[test]
    fn the_near_edge_goes_first_then_the_street_edges_in_turn() {
        let (seen, _) = tried(lot(4, 4), Some(2), 3, 1000);
        let facings: Vec<u32> = seen.iter().map(|(c, _)| c.facing).collect();
        // Near edge 2 (8 places), then edges 3, 0, 1, 2.
        assert_eq!(&facings[..8], &[6; 8]);
        assert_eq!(&facings[8..16], &[4; 8]);
        assert_eq!(&facings[16..24], &[2; 8]);
        assert_eq!(&facings[24..32], &[0; 8]);
        assert_eq!(&facings[32..40], &[6; 8]);
    }

    #[test]
    fn every_stage_failing_reaches_the_random_stage() {
        let (seen, result) = tried(lot(8, 8), None, 0, usize::MAX);
        assert!(result.is_err());
        // Rings of an 8 by 8 lot: one 2..6 square of 16 places per mode.
        let rings = seen
            .iter()
            .filter(|(c, _)| {
                c.x.fract() == 0.5
                    && c.z.fract() == 0.5
                    && (2.5..=6.5).contains(&c.x)
                    && (2.5..=6.5).contains(&c.z)
            })
            .count();
        assert!(rings >= 48, "{rings}");
        assert!(seen.iter().any(|(_, m)| *m == WITHOUT_LOT_OBJECTS));
        // A failing test answer stops the search.
        assert!(search(lot(8, 8), None, 0, |_, _| Err(())).is_err());
    }

    #[test]
    fn facings_are_eighths_of_a_turn() {
        assert_eq!(facing_angle(0), 0.);
        assert!((facing_angle(2) - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }
}
