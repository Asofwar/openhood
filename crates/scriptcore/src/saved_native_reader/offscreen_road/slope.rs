//! Terrain samples and slope exemptions for placing a world object.

use super::Unsupported;

use oh_world::native_objects::rotate_vector;

pub(in crate::saved_native_reader) type Bounds = [[f32; 3]; 2];

/// Settings absent from a world and a zero value both select the engine's
/// built-in limit. Other sections may use the same key.
fn tolerance(bytes: &[u8]) -> f32 {
    let mut active = false;
    let mut limit = 0.;
    for line in String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let line = line.split(';').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            active = line.eq_ignore_ascii_case("[WorldObjectPlacement]");
        } else if active {
            if let Some(n) = crate::clouds::ini_number(line.as_bytes(), "WorldFlatnessTolerance") {
                limit = n;
                break;
            }
        }
    }
    if limit == 0. {
        0.1
    } else {
        limit
    }
}

fn exempt(flags: u32, categories: u32) -> bool {
    flags & 0xa_0000 != 0 || categories & 0x800 != 0
}

/// Slope and depth sample the same rotated XZ rectangle. With no model
/// the fallback square stays parallel to the world axes.
pub(in crate::saved_native_reader) fn corners(
    [x, z]: [f32; 2],
    bounds: Option<Bounds>,
    rotation: [f32; 4],
) -> impl Iterator<Item = [f32; 2]> {
    (0..4).map(move |i| {
        let [dx, _, dz] = if let Some(corners) = bounds {
            rotate_vector(rotation, [corners[i / 2][0], 0., corners[i % 2][2]])
        } else {
            [(i / 2) as f32 - 0.5, 0., (i % 2) as f32 - 0.5]
        };
        [x + dx, z + dz]
    })
}

pub(in crate::saved_native_reader) fn flat(
    [x, _, z]: [f32; 3],
    rotation: [f32; 4],
    bounds: Option<Bounds>,
    limit: f32,
    mut ground: impl FnMut([f32; 2]) -> Result<f32, Unsupported>,
) -> Result<bool, Unsupported> {
    let center = ground([x, z])?;
    for point in corners([x, z], bounds, rotation) {
        let corner = ground(point)?;
        if (f64::from(corner) - f64::from(center)).abs() > f64::from(limit) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(native_stubs)]
pub(in crate::saved_native_reader) fn mounted_limit() -> Result<f32, Unsupported> {
    use crate::{clouds, resources, save_resource_scope};

    let key = oh_dbpf::Tgi {
        type_id: clouds::SKY_INI_TYPE,
        group: 0,
        instance: clouds::ini_instance("LotSettings"),
    };
    if let Some(limit) = save_resource_scope::with_resource(&key, |data| Ok(tolerance(data)))
        .map_err(|_| Unsupported)?
    {
        return Ok(limit);
    }
    let vfs = resources::player_vfs().map_err(|_| Unsupported)?;
    let Some(entry) = vfs.get(&key) else {
        return Ok(tolerance(&[]));
    };
    Ok(tolerance(&vfs.read(&entry).map_err(|_| Unsupported)?))
}

/// How far the ground under the object may differ, `None` for any slope.
#[cfg(native_stubs)]
pub(in crate::saved_native_reader) fn limit(
    reader: &super::super::Reader,
    world: &crate::route_search::world::SavedSearchWorld<'_>,
    subject: &oh_world::native_objects::NativeObjectState,
) -> Result<Option<f32>, Unsupported> {
    if stands_on_slope(reader, world, subject)? {
        Ok(None)
    } else {
        mounted_limit().map(Some)
    }
}

/// Whether the object, or a Sim, can stand on uneven ground. No active
/// placement areas means no exemption. Registration controls spatial queries,
/// but the object's own areas count even before insertion.
#[cfg(native_stubs)]
pub(in crate::saved_native_reader) fn stands_on_slope(
    reader: &super::super::Reader,
    world: &crate::route_search::world::SavedSearchWorld<'_>,
    subject: &oh_world::native_objects::NativeObjectState,
) -> Result<bool, Unsupported> {
    use super::super::footprints::ObjectFootprint;
    use crate::footprints::{load, load_created};

    if subject.spatial.sim
        || world
            .catalog(subject.guid)?
            .is_some_and(|c| exempt(c.object_flags, c.build_categories))
    {
        return Ok(true);
    }
    let pending;
    let state = match reader.footprints.get(&subject.guid) {
        Some(ObjectFootprint::Saved(saved)) => {
            pending = load(saved.clone())
                .map_err(|_| Unsupported)?
                .ok_or(Unsupported)?;
            Some(&pending)
        }
        Some(ObjectFootprint::Created(keys, _)) => {
            pending = load_created(*keys)
                .map_err(|_| Unsupported)?
                .ok_or(Unsupported)?;
            Some(&pending)
        }
        Some(ObjectFootprint::Loaded(state)) => Some(state),
        None if !subject.spatial.footprint => None,
        None | Some(ObjectFootprint::Unavailable) => return Err(Unsupported),
    };
    Ok(state.is_some_and(|state| state.all_placement_surfaces(4)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_only_the_world_section_and_keep_the_zero_default() {
        let input = b"[Other]\nWorldFlatnessTolerance=2\n[WorldObjectPlacement]\nWorldFlatnessTolerance= .125 ; m\n";
        assert_eq!(tolerance(input), 0.125);
        assert_eq!(
            tolerance(b"[WorldObjectPlacement]\nWorldFlatnessTolerance=0\n"),
            0.1
        );
        assert_eq!(tolerance(b""), 0.1);
    }

    #[test]
    fn the_catalog_checks_object_flags_and_build_categories_independently() {
        for (object_flags, build_categories, skip) in [
            (0x8_0000, 0, true),
            (0x2_0000, 0, true),
            (0, 0x800, true),
            (0, 0, false),
            (0x800, 0x2_0000, false),
        ] {
            assert_eq!(exempt(object_flags, build_categories), skip);
        }
    }

    #[test]
    fn use_local_xz_model_corners_and_the_terrain_at_the_center() {
        let mut probes = Vec::new();
        let bounds = [[-2., -1., 1.], [3., 2., 5.]];
        let accepted = flat(
            [10., 100., 20.],
            [0., 1., 0., 0.],
            Some(bounds),
            0.125,
            |xz| {
                probes.push(xz);
                Ok(if xz == [10., 20.] { 3. } else { 3.125 })
            },
        )
        .unwrap();
        assert!(accepted);
        assert_eq!(
            probes,
            [[10., 20.], [12., 19.], [12., 15.], [7., 19.], [7., 15.]]
        );
    }

    #[test]
    fn an_empty_model_box_is_flat_only_where_the_ground_is_missing_too() {
        let empty = Some([[f32::MAX; 3], [f32::MIN; 3]]);
        // The corners leave any map, and a turn can make them infinite or
        // NaN. The ground is missing there like past any other map edge.
        let ground = |[x, z]: [f32; 2]| {
            let inside = (0. ..2048.).contains(&x) && (0. ..2048.).contains(&z);
            Ok(if inside { 11. } else { -100. })
        };
        for step in 0..8 {
            let (s, c) = (step as f32 * std::f32::consts::FRAC_PI_8).sin_cos();
            let flat = |at| flat(at, [0., s, 0., c], empty, 0.1, ground);
            assert_eq!(flat([1382., 11., 1506.]), Ok(false), "{step}");
            assert_eq!(flat([-20000.; 3]), Ok(true), "{step}");
        }
    }

    #[test]
    fn unmodelled_objects_use_the_world_square_and_stop_on_the_first_rise() {
        let mut probes = Vec::new();
        let accepted = flat([3., 1., 1.], [0., 1., 0., 0.], None, 0.25, |xz| {
            probes.push(xz);
            Ok(if xz == [3., 1.] { 0. } else { -0.251 })
        })
        .unwrap();
        assert!(!accepted);
        assert_eq!(probes, [[3., 1.], [2.5, 0.5]]);
    }
}
