//! Room-local light candidates. TS3W 1.67.2 assigns a transformed emitter to a
//! room before applying render-object visibility, effective color or occlusion.

use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use glam::{Affine3A, Vec3};
use oh_formats::{lot::rooms::RoomGrid, rcol::lite};

#[derive(Default)]
pub(in crate::lot_data) struct RoomSources {
    by_room: BTreeMap<(u32, i16), Vec<usize>>,
}

/// Queries the face of a lighting tile. The native lighting solver breaks
/// diagonal ties towards the Z axis, including the exact centre of the tile.
pub(in crate::lot_data) fn emitter_room(
    grid: &RoomGrid<'_>,
    layer: u32,
    [x, z]: [f32; 2],
) -> Result<i16> {
    ensure!(layer < grid.dimensions()[2], "missing light solver level");
    ensure!(x.is_finite() && z.is_finite(), "non-finite light position");
    let cell = [x.floor(), z.floor()];
    let delta = [x - cell[0] - 0.5, z - cell[1] - 0.5];
    // Read the selected sector away from either diagonal. The ordinary saved
    // object location lookup has different rules for exact boundary samples.
    let [sx, sz] = if delta[0].abs() > delta[1].abs() {
        [if delta[0] > 0. { 0.75 } else { 0.25 }, 0.5]
    } else {
        [0.5, if delta[1] > 0. { 0.75 } else { 0.25 }]
    };
    Ok(grid.room([cell[0] + sx, cell[1] + sz], layer).unwrap_or(0))
}

impl RoomSources {
    /// Registers the possible rooms of a single LITE record. The index is its
    /// caller-owned inventory index. The transform includes the object scale.
    pub(in crate::lot_data) fn record(
        &mut self,
        grid: &RoomGrid<'_>,
        layer: u32,
        index: usize,
        source: &lite::Light,
        object_to_lot: Affine3A,
        has_world_light: bool,
    ) -> Result<()> {
        // The game creates only these nine source types. A WorldLight in the
        // rig sets an object-wide flag that excludes all its other sources.
        if !(3..=11).contains(&source.kind) || (has_world_light && source.kind != 11) {
            return Ok(());
        }
        let local = Vec3::from_array(source.position);
        let rooms_for = |position| -> Result<i16> {
            let lot = object_to_lot.transform_point3(position);
            ensure!(lot.is_finite(), "non-finite light position");
            // Native lookup falls back to exterior when the sample misses the lot.
            emitter_room(grid, layer, [lot.x, lot.z])
        };
        let first = rooms_for(local)?;
        // Both window factories instantiate two sources. Flipping the second
        // side translates its local Z by -0.1 before applying the object pose.
        let second = if matches!(source.kind, 7 | 8) {
            Some(rooms_for(local - Vec3::Z * 0.1)?)
        } else {
            None
        };
        self.by_room.entry((layer, first)).or_default().push(index);
        if let Some(other) = second.filter(|&room| room != first) {
            self.by_room.entry((layer, other)).or_default().push(index);
        }
        Ok(())
    }

    /// A complete placement inventory with no candidates proves that an
    /// interior room's LightList is empty. Exterior rooms also receive a
    /// spatial query for world lights outside the lot.
    pub(in crate::lot_data) fn candidates(&self, layer: u32, room: i16) -> Option<&[usize]> {
        (room != 0).then(|| {
            self.by_room
                .get(&(layer, room))
                .map_or(&[][..], Vec::as_slice)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn grid_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        for field in [1_u32, 2, 2, 1] {
            bytes.extend(field.to_le_bytes());
        }
        for room in [1_i16, 2, 3, 4] {
            bytes.extend(room.to_le_bytes().repeat(4));
        }
        bytes
    }

    fn light(kind: u32, position: [f32; 3]) -> lite::Light {
        lite::Light {
            kind,
            position,
            color: [1.; 3],
            intensity: 1.,
            parameters: [0.; 24],
        }
    }

    #[test]
    fn assigns_each_window_side_and_uses_the_point_offset() {
        let data = grid_bytes();
        let grid = oh_formats::lot::rooms::parse(&data).unwrap();
        let pose = Affine3A::from_scale_rotation_translation(
            Vec3::splat(2.),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.55, 0., 0.5),
        );
        let mut rooms = RoomSources::default();
        let offset = [0., 0., 0.25];
        rooms
            .record(&grid, 0, 0, &light(3, offset), pose, false)
            .unwrap();
        rooms
            .record(&grid, 0, 1, &light(7, offset), pose, false)
            .unwrap();
        rooms
            .record(&grid, 0, 2, &light(8, [0.; 3]), pose, false)
            .unwrap();
        assert_eq!(rooms.candidates(0, 1), Some(&[1, 2][..]));
        assert_eq!(rooms.candidates(0, 3), Some(&[0, 1][..]));
        assert_eq!(rooms.candidates(0, 2), Some(&[][..]));
        assert_eq!(rooms.candidates(0, 0), None);
    }

    #[test]
    fn mixed_world_rig_excludes_other_lights() {
        let data = grid_bytes();
        let grid = oh_formats::lot::rooms::parse(&data).unwrap();
        let mut rooms = RoomSources::default();
        for kind in [1, 2, 3, 7, 11, 12] {
            rooms
                .record(
                    &grid,
                    0,
                    kind as usize,
                    &light(kind, [0.5; 3]),
                    Affine3A::IDENTITY,
                    true,
                )
                .unwrap();
        }
        assert_eq!(rooms.candidates(0, 1), Some(&[11][..]));
    }

    #[test]
    fn lighting_uses_z_at_all_diagonal_ties() {
        let mut bytes = grid_bytes();
        for (slot, room) in bytes[16..24].chunks_exact_mut(2).zip([11_i16, 12, 13, 14]) {
            slot.copy_from_slice(&room.to_le_bytes());
        }
        let grid = oh_formats::lot::rooms::parse(&bytes).unwrap();
        for (p, expected) in [
            ([0.25, 0.25], 11),
            ([0.75, 0.25], 11),
            ([0.25, 0.75], 13),
            ([0.75, 0.75], 13),
            ([0.5, 0.5], 11),
            ([0.75, 0.5], 12),
            ([0.25, 0.5], 14),
            ([-0.01, 0.5], 0),
        ] {
            assert_eq!(emitter_room(&grid, 0, p).unwrap(), expected);
        }
        assert!(emitter_room(&grid, 1, [0.5; 2]).is_err());
        assert!(emitter_room(&grid, 0, [f32::NAN; 2]).is_err());
    }
}
