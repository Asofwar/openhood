//! The answers of the cell searches of one route.

use std::cell::RefCell;

use super::{
    flood::FloodCells, quadtree, Cell, CellStart, LotGeometry, NodePoint, PlanNode,
    PortalCheckCache, PortalGoal, Unsupported,
};

/// The chosen goal and the way to it.
type Found = Option<(usize, Vec<PlanNode>)>;

/// What a search asks, besides the lot and the filters of its cache.
#[derive(Clone, Copy)]
pub(crate) struct CellQuery<'a> {
    pub(crate) starts: &'a [CellStart],
    pub(crate) focus: NodePoint,
    pub(crate) weight: f32,
    pub(crate) goals: &'a [PortalGoal],
}

struct Search {
    lot: u64,
    /// Index into [`Searches::filters`].
    filter: usize,
    starts: Vec<CellStart>,
    focus: NodePoint,
    weight: f32,
    goals: Vec<PortalGoal>,
    /// Whether the search collected the traversed cells too.
    traced: bool,
    found: Found,
    cells: Vec<Cell>,
}

impl Search {
    fn answers(&self, lot: u64, query: CellQuery<'_>, traced: bool) -> bool {
        self.lot == lot
            && self.traced == traced
            && self.focus == query.focus
            && self.weight == query.weight
            && self.starts == query.starts
            && self.goals == query.goals
    }
}

/// A route that finds no way asks the same question again at its next step,
/// and a search without an answer visits every cell it can reach. The owner
/// is the view of the world for one pass of a route, whose lots stay as they
/// are; the next pass starts without answers.
#[derive(Default)]
pub(crate) struct Searches {
    filters: Vec<PortalCheckCache>,
    done: Vec<Search>,
}

impl Searches {
    /// The number of searches that ran.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.done.len()
    }

    /// The cheapest way over the cells of a floor, see [`quadtree::search`].
    pub(crate) fn search(
        this: &RefCell<Self>,
        geometry: &LotGeometry,
        cache: &PortalCheckCache,
        query: CellQuery<'_>,
        mut cells: Option<&mut Vec<Cell>>,
    ) -> Result<Found, Unsupported> {
        let lot = geometry.placement.id();
        let traced = cells.is_some();
        let known = this
            .borrow()
            .filters
            .iter()
            .position(|f| f.same_filters(cache));
        if let Some(filter) = known {
            let searches = this.borrow();
            let mut done = searches.done.iter().filter(|s| s.filter == filter);
            if let Some(same) = done.find(|s| s.answers(lot, query, traced)) {
                if let Some(out) = cells.as_mut() {
                    out.clone_from(&same.cells);
                }
                return Ok(same.found.clone());
            }
        }
        let found = quadtree::search(
            &mut FloodCells::new(geometry, cache),
            cache,
            query.starts,
            query.focus,
            query.weight,
            query.goals,
            cells.as_deref_mut(),
        )?;
        let mut searches = this.borrow_mut();
        let filter = known.unwrap_or_else(|| {
            searches.filters.push(cache.filters());
            searches.filters.len() - 1
        });
        searches.done.push(Search {
            lot,
            filter,
            starts: query.starts.to_vec(),
            focus: query.focus,
            weight: query.weight,
            goals: query.goals.to_vec(),
            traced,
            found: found.clone(),
            cells: cells.map(|cells| cells.clone()).unwrap_or_default(),
        });
        Ok(found)
    }
}
