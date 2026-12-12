//! Resolve saved shapes and per-route proxy permissions.

use oh_formats::lot_routing::{GeometryData, LevelGeometryRef, ObjectShape};

use super::{LotGeometry, PortalCheckCache, Unsupported};
use crate::route_search::planner::portal_cost::path_type_mask;

/// Attributes after resolving a level entry against the current route.
/// Unlike the register key, the owner for a proxy belongs to its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShapeInfo<'a> {
    pub(crate) selector: i8,
    pub(crate) owner: u64,
    pub(crate) shape: &'a ObjectShape,
    pub(crate) class: i8,
    pub(crate) cost: f32,
    pub(crate) padding: f32,
}

fn proxy_class(permissions: u64) -> i8 {
    if permissions != 0 && permissions & 0xffff_f020_3fff_f87f == 0 {
        2
    } else {
        0
    }
}

impl LotGeometry {
    /// Read a direct footprint by its saved owner ID.
    pub(crate) fn footprint(
        &self,
        id: u64,
        level: i32,
    ) -> Result<Option<&ObjectShape>, Unsupported> {
        let Some(entries) = self.entries(level) else {
            return Ok(None);
        };
        for entry in entries {
            let record = self.register.record(entry.geometry_id).ok_or(Unsupported)?;
            if record.owner == Some(id) && record.proxy_target.is_none() {
                return self.live_shape(entry.geometry_id).map(Some);
            }
        }
        Ok(None)
    }

    pub(crate) fn shape_info(
        &self,
        entry: LevelGeometryRef,
        cache: &PortalCheckCache,
    ) -> Result<Option<ShapeInfo<'_>>, Unsupported> {
        let path = cache.params.map_or(0, |p| p.path_type);
        if !self.allows_path(entry, path)? {
            return Ok(None);
        }
        let info = self.raw_info(entry, cache)?;
        if info.shape.index == entry.geometry_id
            && self
                .register
                .record(entry.geometry_id)
                .is_some_and(|r| r.kind == 7)
            && self.houseboats.contains(&info.owner)
        {
            return Ok(None);
        }
        Ok(Some(info))
    }

    pub(crate) fn allows_path(
        &self,
        entry: LevelGeometryRef,
        path: u32,
    ) -> Result<bool, Unsupported> {
        let record = self.register.record(entry.geometry_id).ok_or(Unsupported)?;
        let GeometryData::Proxy { permissions, .. } = record.data else {
            return Ok(true);
        };
        let mask = path_type_mask(path);
        Ok((path != 0 || permissions == u64::MAX) && permissions & mask == mask)
    }

    /// The virtual values of an already selected shape. Callers that
    /// collect footprints from the tree should use shape_info instead.
    pub(crate) fn raw_info(
        &self,
        entry: LevelGeometryRef,
        cache: &PortalCheckCache,
    ) -> Result<ShapeInfo<'_>, Unsupported> {
        let mut id = entry.geometry_id;
        let mut record = self.register.record(id).ok_or(Unsupported)?;
        // Resolving owners in the reader also detects broken or circular references.
        let mut owner = record.owner.ok_or(Unsupported)?;
        if record.proxy_target.is_some() {
            owner = !owner;
        }

        // The first non-inheriting proxy sets the result. Its price can
        // depend on the class given by the next non-inheriting proxy.
        let mut replacement = None;
        let mut target_class = None;
        let mut distance = 0.0;
        while let GeometryData::Proxy {
            padding,
            inherit,
            permissions,
        } = record.data
        {
            distance = padding;
            if !inherit {
                if replacement.is_none() {
                    replacement = Some(permissions);
                } else {
                    target_class.get_or_insert_with(|| proxy_class(permissions));
                }
            }
            id = record.proxy_target.ok_or(Unsupported)?;
            record = self.register.record(id).ok_or(Unsupported)?;
        }
        let GeometryData::Shape {
            cost,
            subject,
            has_proxies,
            ..
        } = record.data
        else {
            return Err(Unsupported);
        };
        let shape = self.live_shape(id)?;
        let mut info = ShapeInfo {
            shape,
            owner,
            selector: if record.kind == 7 {
                10
            } else {
                shape.selector()
            },
            class: shape.flags as i8,
            cost,
            padding: if shape.flags & 0x0200_0000 == 0 {
                0.0
            } else if has_proxies {
                distance
            } else {
                shape.clearance
            },
        };
        info.apply_filter(record.kind, entry.metadata as u8, subject, cache);
        if let Some(permissions) = replacement {
            info.cost = if permissions == u64::MAX && target_class.unwrap_or(info.class) != 0 {
                50.0
            } else {
                1.0
            };
            info.class = proxy_class(permissions);
        }
        Ok(info)
    }
}

impl ShapeInfo<'_> {
    fn apply_filter(&mut self, kind: u32, part: u8, subject: u64, cache: &PortalCheckCache) {
        let own = cache.params.is_some_and(|p| p.router == self.shape.owner);
        let filter = cache.params.and(cache.options);
        let flags = self.shape.options;
        let primary = |bit| filter.is_some_and(|f| f.primary(1u64 << bit));
        match kind {
            4 | 5 => {
                let solid = matches!(part, 0 | 2);
                let flier = flags & 2 != 0 && primary(49);
                if solid || flier {
                    self.cost = 1.0;
                }
                if kind == 4 {
                    let allowed = cache.params.is_some_and(|p| {
                        flags & 12 == 12
                            || flier
                            || (flags & 1 != 0
                                && p.path_type & 0xcf00 == 0x300
                                && filter.is_some()
                                && !primary(48))
                    });
                    self.class = match part {
                        _ if allowed => 0,
                        0 | 2 => 8,
                        1 => self.class,
                        _ => 0,
                    };
                } else if own {
                    self.class = 0;
                }
            }
            6 if self.selector == 30 && filter.is_some_and(|f| !f.secondary(2) && !primary(60)) => {
                self.class = 10;
                self.cost = f32::MAX;
            }
            7 => self.class = 0,
            11 if primary(56) || !cache.params.is_some_and(|p| p.router == subject) => {
                self.class = 0;
                self.cost = 1.0;
            }
            2 | 3 | 6 | 8 | 9 | 10 => {
                if own && kind != 9 {
                    self.cost = 1.0;
                }
                if (kind == 6 && matches!(self.selector, 26 | 27) && primary(61))
                    || (cache.params.is_some() && cache.ignored.contains(&self.shape.owner))
                {
                    self.class = 0;
                }
            }
            _ => {}
        }
    }
}
