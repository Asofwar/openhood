//! Combine the active footprint groups, then apply the query's traversal flags.

use super::{open_class, Cell, Level, LotGeometry, PortalCheckCache, Sample, Unsupported};

const BLOCK_TUNNELS: u32 = 1 << 19;
const CLEARANCE: u32 = 1 << 21;
const IGNORE_CATEGORY_30: u32 = 1 << 25;

type Value = (i8, f32);

struct Selection {
    value: Value,
    preferred: Option<Value>,
    alternate: Option<Value>,
    hit: bool,
    keep_two: bool,
    final_value: bool,
    obstacles: u32,
    class_two: u32,
    count_two: bool,
}

impl Selection {
    fn new() -> Self {
        Self {
            value: (0, 1.0),
            preferred: None,
            alternate: None,
            hit: false,
            keep_two: false,
            final_value: false,
            obstacles: 0,
            class_two: 0,
            count_two: false,
        }
    }

    fn merge(&mut self, value: Value) {
        self.value.0 = self.value.0.max(value.0);
        if value.1 > self.value.1 {
            self.value.1 = value.1;
        }
    }

    /// Only the first priority group settles a subdivided leaf. A whole
    /// leaf still considers all ordinary groups regardless of their masks.
    fn visit(&mut self, category: i8, value: Value, metadata: u32, query: &Query<'_>, own: bool) {
        let split = query.bit.is_some();
        if self.final_value || (split && own) {
            return;
        }
        match category {
            22 => self.preferred = Some(value),
            10 => self.alternate = Some(value),
            31 => self.keep_two = true,
            _ if own => return,
            _ if split && query.blocked_tunnel(category) => {
                self.value = (12, f32::MAX);
                self.final_value = true;
            }
            _ if split && metadata & 0x800 != 0 => {
                self.value = value;
                self.final_value = true;
            }
            _ => {
                self.merge(query.adjusted(category, value));
                if split && metadata & 0x400 != 0 {
                    return;
                }
            }
        }
        self.hit = true;
    }

    /// The surcharge is based on distinct selectors, including groups
    /// following the first priority group. Class 2 needs a category 31.
    fn count(&mut self, category: i8, class: i8) {
        let bit = 1u32 << (category as u8 & 31);
        if category == 31 {
            self.count_two = true;
        } else if class == 2 {
            self.class_two |= bit;
        } else if !open_class(class) {
            self.obstacles |= bit;
        }
    }

    fn finish(mut self, fallback: Value, empty: bool, flags: u32) -> Value {
        if !self.hit {
            self.value = fallback;
        }
        if let Some(special) = self.preferred.or(self.alternate) {
            self.merge(special);
        }
        let (mut class, mut cost) = self.value;
        if !self.keep_two && class == 2 && !empty {
            class = 0;
        }
        if !open_class(class) {
            cost = f32::MAX;
        }
        let threshold = match flags & 15 {
            8..=15 => 10,
            4..=7 => 8,
            2..=3 => 6,
            1 => 4,
            _ => i8::MIN,
        };
        if flags & 15 != 0 && class <= threshold {
            cost = match class {
                ..=4 => 1.0,
                5..=6 => 2.0,
                7..=8 => 3.0,
                _ => 400.0,
            };
            class = 13;
            if flags & 0x20 != 0 {
                if self.count_two {
                    self.obstacles |= self.class_two;
                }
                cost += 50.0 * self.obstacles.count_ones().saturating_sub(1) as f32;
            }
        } else if flags & 0x10 != 0 && open_class(class) && class != 1 {
            cost = 1.0;
        }
        (class, cost)
    }
}

struct Query<'a> {
    cache: &'a PortalCheckCache,
    flags: u32,
    bit: Option<u64>,
}

impl Query<'_> {
    fn blocked_tunnel(&self, category: i8) -> bool {
        self.flags & BLOCK_TUNNELS != 0 && matches!(category, 19 | 24)
    }

    fn adjusted(&self, category: i8, value: Value) -> Value {
        if self.blocked_tunnel(category) && self.cache.params.is_some() {
            (12, f32::MAX)
        } else if category == 20 && !self.cache.options.is_some_and(|o| o.primary(0x1004)) {
            (1, 100_000.0)
        } else {
            value
        }
    }
}

/// What a footprint group is to a query, wherever the square lies.
#[derive(Clone, Copy)]
pub(super) struct Group {
    category: i8,
    value: Value,
    /// Its class for the surcharge.
    counted: i8,
    metadata: u32,
    own: bool,
    ignored: bool,
    /// The query passes the group.
    passed: bool,
}

impl LotGeometry {
    pub(super) fn group(
        &self,
        level: &Level,
        index: u32,
        cache: &PortalCheckCache,
        flags: u32,
    ) -> Result<Option<Group>, Unsupported> {
        let Some((entry, info)) = self.group_info(level, index, cache, false)? else {
            return Ok(None);
        };
        let query = Query {
            cache,
            flags,
            bit: None,
        };
        let category = info.selector;
        let value = (info.class, info.cost);
        let ignored = cache.ignored.contains(&info.owner);
        Ok(Some(Group {
            category,
            value,
            counted: query.adjusted(category, value).0,
            metadata: entry.metadata,
            own: cache.params.is_some_and(|p| p.router == info.owner),
            ignored,
            passed: ignored || (category == 30 && flags & IGNORE_CATEGORY_30 != 0),
        }))
    }

    fn clearance_blocked(
        &self,
        sample: &Sample<'_>,
        cache: &PortalCheckCache,
        flags: u32,
        groups: &mut impl FnMut(u32) -> Result<Option<Group>, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let (Some(area), true) = (sample.clearance, cache.params.is_some()) else {
            return Ok(false);
        };
        let mut blocked = false;
        for mask in sample.masks {
            if self.beyond_unknown(mask.level_index, area) {
                continue;
            }
            let Some(group) = groups(mask.level_index)? else {
                continue;
            };
            let category = group.category;
            if category == 31 || (category == 30 && flags & IGNORE_CATEGORY_30 != 0) {
                continue;
            }
            if group.own || matches!(category, 9 | 18 | 19 | 24) {
                return Ok(false);
            }
            if blocked
                || !matches!(category, 1 | 12 | 13 | 16 | 17 | 21 | 23 | 29)
                || (category == 1 && group.ignored)
            {
                continue;
            }
            let info = self.group_info(sample.level, mask.level_index, cache, false)?;
            let Some((mut entry, info)) = info.filter(|&(_, info)| area.overlaps(info)) else {
                continue;
            };
            let kind = self
                .register
                .record(info.shape.index)
                .ok_or(Unsupported)?
                .kind;
            let parts = if matches!(kind, 4 | 5) { 3 } else { 1 };
            for part in 0..parts {
                entry.metadata = part;
                if !open_class(self.raw_info(entry, &PortalCheckCache::default())?.class) {
                    blocked = true;
                    break;
                }
            }
        }
        Ok(blocked)
    }

    pub(super) fn classify(
        &self,
        sample: Sample<'_>,
        cache: &PortalCheckCache,
        flags: u32,
        mut groups: impl FnMut(u32) -> Result<Option<Group>, Unsupported>,
    ) -> Result<Cell, Unsupported> {
        let Sample {
            level,
            masks,
            square,
            bit,
            ..
        } = sample;
        let query = Query { cache, flags, bit };
        let mut result = Selection::new();
        let mut tunnel = false;
        let mut lock = false;
        for mask in masks {
            if self.beyond_unknown(mask.level_index, square) {
                continue;
            }
            let Some(group) = groups(mask.level_index)? else {
                continue;
            };
            if group.passed {
                continue;
            }
            let category = group.category;
            if matches!(category, 19 | 24) {
                let info = self.group_info(level, mask.level_index, cache, false)?;
                let over = info.is_some_and(|(_, info)| square.overlaps(info));
                if category == 19 {
                    tunnel |= over;
                } else {
                    lock |= over;
                }
            }
            if bit.map_or(true, |b| mask.mask & b != 0) {
                result.visit(category, group.value, group.metadata, &query, group.own);
            }
            if flags & 0x20 != 0 && !group.own && mask.mask & bit.unwrap_or(1) != 0 {
                result.count(category, group.counted);
            }
        }
        let (mut class, mut cost) = result.finish(level.fallback, masks.is_empty(), flags);
        if flags & CLEARANCE != 0
            && open_class(class)
            && self.clearance_blocked(&sample, cache, flags, &mut groups)?
        {
            class = 10;
            cost = f32::MAX;
        }
        if flags & 0x100 != 0 && cost > 1.0 {
            class = 10;
        }
        Ok(Cell {
            x: square.x,
            z: square.z,
            size: square.size,
            level: level.floor,
            class,
            cost,
            tunnel,
            lock,
        })
    }
}
