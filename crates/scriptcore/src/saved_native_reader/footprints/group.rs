//! Social placement works on copies. First try to admit the newcomers
//! around the existing group. A second search may exchange their roles.
use super::super::{lot_queries, Reader, READERS};
use crate::{route_plan::Unsupported, route_search::world::SavedSearchWorld};
use std::{
    f32::consts::{PI, TAU},
    ffi::c_void,
};

type Point = [f32; 3];
const ENTRY: &str = "RouteManager_PlaceGroupSocialImpl";
const BODY: f32 = 0.4;
const LIMIT: usize = 8;
const DEGREE: f32 = PI / 180.;

#[derive(Clone, Copy)]
struct Member {
    id: u64,
    position: Point,
}

fn distance(a: Point, b: Point) -> f32 {
    let x = a[0] - b[0];
    let z = a[2] - b[2];
    z * z + x * x
}
fn radial(centre: Point, angle: f32, radius: f32) -> Point {
    let (s, c) = angle.sin_cos();
    [centre[0] + c * radius, centre[1], centre[2] + s * radius]
}
fn direction(from: Point, to: Point) -> Point {
    let length = distance(from, to).sqrt();
    if length == 0. {
        return [0.; 3];
    }
    [(to[0] - from[0]) / length, 0., (to[2] - from[2]) / length]
}
fn angle(from: Point, to: Point) -> f32 {
    (to[2] - from[2]).atan2(to[0] - from[0])
}
fn mean(values: &[Member]) -> Point {
    let mut centre = [0.; 3];
    for m in values {
        for (x, v) in centre.iter_mut().zip(m.position) {
            *x += v;
        }
    }
    centre.map(|x| x / values.len() as f32)
}

struct Circle {
    centre: Point,
    radius: f32,
    incoming: Point,
    members: Vec<Member>,
}

impl Circle {
    fn build(fixed: &[Member], arriving: &[Member], half: f32) -> Option<Self> {
        if fixed.is_empty()
            || arriving.is_empty()
            || fixed.len() >= LIMIT
            || half <= 0.
            || !half.is_finite()
        {
            return None;
        }
        let mut all = fixed.to_vec();
        all.extend(arriving.iter().copied().take(LIMIT - fixed.len()));
        let incoming = mean(&all[fixed.len()..]);
        let mut min = fixed[0].position;
        let mut max = min;
        for m in &fixed[1..] {
            for i in 0..3 {
                min[i] = min[i].min(m.position[i]);
                max[i] = max[i].max(m.position[i]);
            }
        }
        let centre = std::array::from_fn(|i| 0.5 * (max[i] + min[i]));
        let mut radius = distance(centre, min).sqrt();
        if all.len() == 2 {
            radius = half;
            let axis = if distance(centre, incoming) <= 0.1 {
                [0., 0., 1.]
            } else {
                direction(centre, incoming)
            };
            all[1].position = std::array::from_fn(|i| centre[i] + 2. * half * axis[i]);
        } else {
            let spacing = |r: f32| {
                if r < half {
                    TAU
                } else {
                    2. * (half / r).asin()
                }
            };
            let enlarged = ((TAU / spacing(radius)) as usize) < all.len();
            if enlarged {
                // An even capacity keeps a place opposite the first participant.
                let count = (all.len() + 1) & !1;
                radius = half / (PI / count as f32).sin();
            }
            let step = spacing(radius).clamp(5. * DEGREE, TAU);
            let start = if fixed.len() == 1 {
                0.
            } else {
                angle(centre, fixed[0].position)
            };
            let mut angle = 0.;
            let mut ring = Vec::new();
            while angle <= TAU - step {
                ring.push(radial(centre, start + angle, radius));
                angle += step;
            }
            if ring.len() < all.len() {
                return None;
            }
            // Existing members preserve most of their radius unless the
            // spacing rule has just expanded the ring.
            for (i, actor) in all.iter_mut().enumerate() {
                let (best, _) = ring.iter().enumerate().min_by(|(_, a), (_, b)| {
                    distance(**a, actor.position).total_cmp(&distance(**b, actor.position))
                })?;
                let point = ring.remove(best);
                if i >= fixed.len() {
                    actor.position = point;
                } else {
                    let old = distance(centre, actor.position).sqrt();
                    let u = direction(centre, point);
                    let along: Point = std::array::from_fn(|i| centre[i] + u[i] * old);
                    let toward = if enlarged { point } else { along };
                    actor.position =
                        std::array::from_fn(|i| ((point[i] + along[i]) * 0.5 + toward[i]) * 0.5);
                }
            }
        }
        Some(Self {
            centre,
            radius: radius + half,
            incoming,
            members: all,
        })
    }

    fn translate(&mut self, to: Point) {
        for m in &mut self.members {
            m.position[0] += to[0] - self.centre[0];
            m.position[1] = self.centre[1];
            m.position[2] += to[2] - self.centre[2];
        }
        self.centre = to;
    }

    fn pair(&mut self, world: &SavedSearchWorld<'_>) -> Result<bool, Unsupported> {
        let start = self.centre;
        let second = self.members[1];
        let inside = world.lot_containing(start[0], start[2])?.is_some();
        let room = world.social_room(start)?;
        if !world.social_free(second.position, BODY, &[second.id])? {
            return Ok(false);
        }
        if inside
            && (world.social_room(second.position)? != room
                || !world.social_link(start, second.position)?)
        {
            let heading = angle(start, self.incoming);
            let fine = 2. * DEGREE;
            let coarse = (2. * (0.0625 / self.radius).min(1.).asin()).clamp(fine, TAU);
            let mut chosen = None;
            for step in [coarse, fine] {
                let mut offset = 0.;
                while offset <= TAU - step {
                    let candidate = radial(start, heading + offset, self.radius);
                    if world.social_free(candidate, BODY, &[self.members[0].id, second.id])?
                        && world.social_room(candidate)? == room
                        && world.social_link(start, candidate)?
                    {
                        chosen = Some(candidate);
                        break;
                    }
                    offset += step;
                }
                if chosen.is_some() {
                    break;
                }
            }
            let Some(candidate) = chosen else {
                return Ok(false);
            };
            self.members[1].position = candidate;
        }
        self.translate(start);
        Ok(!world.social_near_portal(start, self.radius)?)
    }

    fn valid(
        &self,
        world: &SavedSearchWorld<'_>,
        centre: Point,
        lot: Option<u64>,
        room: u16,
    ) -> Result<bool, Unsupported> {
        if world.lot_containing(centre[0], centre[2])?.map(|l| l.id) != lot
            || world.social_room(centre)? != room
        {
            return Ok(false);
        }
        for m in &self.members {
            let point = [
                m.position[0] + (centre[0] - self.centre[0]),
                centre[1],
                m.position[2] + (centre[2] - self.centre[2]),
            ];
            if !world.social_free(point, BODY, &[m.id])? {
                return Ok(false);
            }
            if lot.is_some() {
                let dir = direction(centre, point);
                let outer = [point[0] + dir[0] * BODY, point[1], point[2] + dir[2] * BODY];
                if !world.social_link(centre, outer)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn solve(&mut self, world: &SavedSearchWorld<'_>) -> Result<bool, Unsupported> {
        if self.members.len() == 2 {
            return self.pair(world);
        }
        let centre = self.centre;
        let lot = world.lot_containing(centre[0], centre[2])?.map(|l| l.id);
        let room = world.social_room(centre)?;
        if self.valid(world, centre, lot, room)? {
            self.translate(centre);
            return Ok(true);
        }
        let heading = angle(self.incoming, centre);
        let span = self.radius * 1.5;
        for step in 0..=36 {
            for sign in [1., -1.].into_iter().take(if step == 0 { 1 } else { 2 }) {
                for k in 1..=10 {
                    let shifted = radial(
                        centre,
                        heading + sign * step as f32 * 5. * DEGREE,
                        span * 0.1 * k as f32,
                    );
                    if self.valid(world, shifted, lot, room)? {
                        self.translate(shifted);
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn pack<T>(&self, encode: impl Fn(f32) -> T + Copy) -> (Vec<T>, Vec<T>) {
        let centre = mean(&self.members);
        let mut positions = Vec::with_capacity(self.members.len() * 3);
        let mut headings = Vec::with_capacity(self.members.len() * 3);
        for m in &self.members {
            positions.extend(m.position.map(encode));
            headings.extend(direction(m.position, centre).map(encode));
        }
        (positions, headings)
    }
}

fn gather(r: &Reader, ids: &[u64]) -> Vec<Member> {
    ids.iter()
        .filter_map(|&id| {
            let position = r.world.world_pose(id)?.position;
            position
                .iter()
                .all(|x| x.is_finite())
                .then_some(Member { id, position })
        })
        .take(LIMIT)
        .collect()
}

fn place(a: &[u64], b: &[u64], separation: f32) -> Result<Option<Circle>, Unsupported> {
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(None);
    };
    let fixed = gather(reader, a);
    let free = gather(reader, b);
    if fixed.is_empty() || free.is_empty() || fixed.len() + free.len() > LIMIT {
        return Ok(None);
    }
    lot_queries::with_world(reader, package.as_deref(), |world| {
        for (group, more) in [(&fixed, &free), (&free, &fixed)] {
            let Some(mut circle) = Circle::build(group, more, separation * 0.5) else {
                return Ok(None);
            };
            if circle.solve(world)? {
                return Ok(Some(circle));
            }
            if circle.members.len() == 2 {
                break;
            }
        }
        Ok(None)
    })
}

/// # Safety
/// The two reference slots contain live, independently writable SAFEARRAYs.
/// Acquire and validate both spans before changing any result. The managed
/// wrapper owns the buffers, including any unused trailing triples.
unsafe fn write_circle(circle: &Circle, positions: *mut c_void, headings: *mut c_void) -> bool {
    use crate::native::safearray;
    if positions.is_null() || headings.is_null() || positions == headings {
        return false;
    }
    let positions = unsafe { positions.cast::<*mut c_void>().read_unaligned() };
    let headings = unsafe { headings.cast::<*mut c_void>().read_unaligned() };
    if positions.is_null() || headings.is_null() || positions == headings {
        return false;
    }
    let (p, q) = circle.pack(std::convert::identity);
    // SAFETY: neither visitor releases or replaces a descriptor. Distinct
    // caller-owned output arrays remain exclusively borrowed throughout.
    unsafe {
        safearray::with_mut(positions, |a: &mut [f32]| {
            safearray::with_mut(headings, |b: &mut [f32]| {
                if a.len() < p.len() || b.len() < q.len() {
                    return false;
                }
                a[..p.len()].copy_from_slice(&p);
                b[..q.len()].copy_from_slice(&q);
                true
            })
        }) == Some(Some(true))
    }
}

/// # Safety
/// The first pair contains borrowed UI8 array pointers. The last pair
/// contains the addresses of the wrapper's two preallocated R4 arrays.
pub(crate) unsafe fn native_arrays(
    group: *mut c_void,
    free: *mut c_void,
    positions: *mut c_void,
    headings: *mut c_void,
    separation: f32,
) -> i8 {
    use crate::native::safearray;
    // SAFETY: both reads copy the input and release the access locks.
    let first = unsafe { safearray::read::<u64>(group) };
    let second = unsafe { safearray::read::<u64>(free) };
    let (Some(first), Some(second)) = (first, second) else {
        super::super::record_unimplemented(ENTRY);
        return 0;
    };
    let (Some(first), Some(second)) = (first, second) else {
        return 0;
    };
    let circle = match place(&first, &second, separation) {
        Ok(Some(circle)) => circle,
        Ok(None) => return 0,
        Err(_) => {
            super::super::record_unimplemented(ENTRY);
            return 0;
        }
    };
    // SAFETY: only the output slots are accessed, without reallocating.
    if unsafe { write_circle(&circle, positions, headings) } {
        1
    } else {
        super::super::record_unimplemented(ENTRY);
        0
    }
}

/// The inputs are two counted GUID lists. The managed wrapper adopts both
/// counted float buffers after a successful call, in the selected circle order.
pub(crate) unsafe fn arrays(
    group: *const c_void,
    free: *const c_void,
    positions: *mut c_void,
    headings: *mut c_void,
    separation: f32,
) -> i8 {
    if positions.is_null() || headings.is_null() || positions == headings {
        return 0;
    }
    let (Some(Some(first)), Some(Some(second))) =
        (unsafe { crate::native::object_ids(group) }, unsafe {
            crate::native::object_ids(free)
        })
    else {
        return 0;
    };
    let circle = match place(&first, &second, separation) {
        Ok(Some(circle)) => circle,
        Ok(None) => return 0,
        Err(_) => {
            super::super::record_unimplemented(ENTRY);
            return 0;
        }
    };
    let (p, q) = circle.pack(f32::to_bits);
    let Ok((p, q)) = crate::slots::allocate_word_pair(&p, &q) else {
        return 0;
    };
    unsafe {
        positions.cast::<*mut c_void>().write_unaligned(p);
        headings.cast::<*mut c_void>().write_unaligned(q);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(x: f32, z: f32) -> Member {
        Member {
            id: 1,
            position: [x, 3., z],
        }
    }
    #[test]
    fn a_pair_uses_the_specified_separation_and_faces_inward() {
        let c = Circle::build(&[at(1., 1.)], &[at(1., 10.)], 0.75).unwrap();
        assert_eq!(c.members[1].position, [1., 3., 2.5]);
        let (p, h) = c.pack(f32::to_bits);
        assert_eq!(p.len(), 6);
        assert_eq!(
            h.into_iter().map(f32::from_bits).collect::<Vec<_>>(),
            [0., 0., 1., 0., 0., -1.]
        );
    }

    #[test]
    fn an_empty_side_cannot_form_a_group() {
        assert!(Circle::build(&[], &[at(1., 1.)], 0.75).is_none());
        assert!(Circle::build(&[at(1., 1.)], &[], 0.75).is_none());
    }

    #[test]
    fn social_arrays_are_paired_in_place_and_keep_unused_triples() {
        use crate::native::safearray;
        let circle = Circle::build(&[at(1., 1.)], &[at(1., 10.)], 0.75).unwrap();
        let mut a = safearray::allocate(&[12f32; 9]).unwrap();
        let mut b = safearray::allocate(&[15f32; 9]).unwrap();
        let mut short = safearray::allocate(&[2f32; 5]).unwrap();
        let mut wrong = safearray::allocate(&[7u32; 9]).unwrap();
        let initial = [a, b];
        let slot = |value: &mut *mut c_void| std::ptr::from_mut(value).cast::<c_void>();
        // SAFETY: no pointer is released until all visitors have returned.
        unsafe {
            assert!(!write_circle(&circle, slot(&mut a), slot(&mut short)));
            assert!(!write_circle(&circle, slot(&mut a), slot(&mut wrong)));
            let mut other = a;
            assert!(!write_circle(&circle, slot(&mut a), slot(&mut other)));
            assert_eq!(safearray::read::<f32>(a), Some(Some(vec![12.; 9])));
            assert!(write_circle(&circle, slot(&mut a), slot(&mut b)));
            assert_eq!([a, b], initial);
            assert_eq!(
                safearray::read::<f32>(a).unwrap().unwrap(),
                [1., 3., 1., 1., 3., 2.5, 12., 12., 12.]
            );
            assert_eq!(
                safearray::read::<f32>(b).unwrap().unwrap(),
                [0., 0., 1., 0., 0., -1., 15., 15., 15.]
            );
            for array in [a, b, short, wrong] {
                safearray::destroy(array);
            }
        }
    }
}
