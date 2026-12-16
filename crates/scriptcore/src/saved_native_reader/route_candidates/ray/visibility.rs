//! Single-hit world queries, independent of a route job and its target lot.

use super::{Point, ENABLED, SIGHT};
use crate::saved_native_reader::{record_unimplemented_in, with_query_cache, READERS};

pub(super) const POINT: u32 = ENABLED | 0x013c;

fn point_segment(eye: Point, goal: Point) -> Option<[Point; 2]> {
    let delta = [0, 1, 2].map(|i| goal[i] - eye[i]);
    if delta.iter().all(|d| d.abs() <= f32::EPSILON) {
        return None;
    }
    let [x, y, z] = delta.map(|d| d * 1.001);
    let length = (z * z + y * y + x * x).sqrt();
    if !length.is_finite() || length == 0. {
        return None;
    }
    let shift = [x, y, z].map(|d| d / length * 0.001);
    let start = [0, 1, 2].map(|i| eye[i] + shift[i]);
    Some([start, [start[0] + x, start[1] + y, start[2] + z]])
}

fn visible([start, end]: [Point; 2], target: Option<u64>) -> bool {
    if !start.into_iter().chain(end).all(f32::is_finite) {
        return false;
    }
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.routing.is_some()) else {
        return false;
    };
    let (mask, entry) = if target.is_some() {
        (POINT, "World_CanSeePointImpl")
    } else {
        (SIGHT, "World_CanSeeSkyFromPosImpl")
    };
    let result = with_query_cache(reader, |cache| {
        let scene = cache.sight[usize::from(target.is_some())]
            .get_or_insert_with(|| reader.scene_for(mask));
        // Display levels can change without moving an object.
        scene.levels.get_mut().clear();
        scene.first_hit(reader, start, end)
    });
    match result {
        Ok(None) => true,
        Ok(Some((owner, _))) => target == Some(owner),
        Err(_) => {
            record_unimplemented_in(reader, entry);
            false
        }
    }
}

/// A point can lie inside its owning body. Only the first hit matters.
pub(crate) fn can_see_point(eye: Point, goal: Point, owner: u64) -> bool {
    point_segment(eye, goal).is_some_and(|segment| visible(segment, Some(owner)))
}

/// Vertical line of sight has no owner exemption.
pub(crate) fn can_see_sky(position: Point) -> bool {
    let [x, y, z] = position;
    visible([position, [x, y + 30., z]], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_offset_is_absolute_but_the_far_extension_is_relative() {
        let [a, b] = point_segment([0., 1., 2.], [10., 1., 2.]).unwrap();
        assert_eq!(a, [0.001, 1., 2.]);
        assert!((b[0] - 10.011).abs() < 2e-6);
        let [a, b] = point_segment([0.; 3], [0., 0., -1.]).unwrap();
        assert_eq!(a, [0., 0., -0.001]);
        assert!((b[2] + 1.002).abs() < 2e-6);
        assert!(point_segment([0.; 3], [f32::EPSILON; 3]).is_none());
        assert!(point_segment([0.; 3], [f32::NAN; 3]).is_none());
    }
}
