//! Single-hit world queries, independent of a route job and its target lot.

use super::{Point, Refusal, RouteScene, ENABLED, SIGHT};
use crate::saved_native_reader::{
    record_unimplemented_in, with_query_cache, QueryCache, Reader, READERS,
};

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

impl QueryCache {
    /// The scene for sight probes, or for point probes, which admit
    /// different bodies. Lot buildings carry over from the previous
    /// revision; display levels are read afresh.
    pub(in crate::saved_native_reader) fn sight_scene(
        &mut self,
        reader: &Reader,
        point: bool,
    ) -> &mut RouteScene {
        let index = usize::from(point);
        let mask = if point { POINT } else { SIGHT };
        let kept = &mut self.buildings[index];
        let scene = self.sight[index]
            .get_or_insert_with(|| reader.scene_for(mask).with_buildings(std::mem::take(kept)));
        scene.begin_query();
        scene
    }
}

/// One `SIGHT_FAIL` line under `OPENHOOD_QUERY_TRACE` before a sight query
/// is recorded as unsupported.
pub(in crate::saved_native_reader) fn refused(
    entry: &str,
    refusal: Option<Refusal>,
    inputs: std::fmt::Arguments<'_>,
) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", refusal_line(entry, refusal, inputs));
    }
}

fn refusal_line(entry: &str, refusal: Option<Refusal>, inputs: impl std::fmt::Display) -> String {
    let (reason, about) = refusal.unwrap_or(("unknown", 0));
    format!("SIGHT_FAIL entry={entry} reason={reason} about={about:016X} {inputs}")
}

fn visible([start, end]: [Point; 2], target: Option<u64>) -> bool {
    if !start.into_iter().chain(end).all(f32::is_finite) {
        return false;
    }
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let entry = if target.is_some() {
        "World_CanSeePointImpl"
    } else {
        "World_CanSeeSkyFromPosImpl"
    };
    let result = with_query_cache(reader, |cache| {
        let scene = cache.sight_scene(reader, target.is_some());
        scene
            .first_hit(reader, start, end)
            .map_err(|_| scene.refusal())
    });
    match result {
        Ok(None) => true,
        Ok(Some((owner, _))) => target == Some(owner),
        Err(refusal) => {
            refused(
                entry,
                refusal,
                format_args!(
                    "start={start:?} end={end:?} owner={:016X}",
                    target.unwrap_or(0)
                ),
            );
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
    fn a_refusal_line_names_the_entry_reason_and_inputs() {
        let line = refusal_line(
            "World_CanSeeObjectImpl",
            Some(("window in wall", 0x2A)),
            format_args!("eye=[1.0, 2.0, 3.0] target=0000000000000007 pass_through=true"),
        );
        assert_eq!(
            line,
            "SIGHT_FAIL entry=World_CanSeeObjectImpl reason=window in wall \
             about=000000000000002A eye=[1.0, 2.0, 3.0] target=0000000000000007 \
             pass_through=true"
        );
        assert!(refusal_line("World_CanSeeSkyFromPosImpl", None, "")
            .starts_with("SIGHT_FAIL entry=World_CanSeeSkyFromPosImpl reason=unknown"));
    }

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
