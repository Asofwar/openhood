//! First room publication required by the lot-detail lighting stage (TS3W 1.67.2).

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_formats::lot::room_grid::RoomGrid;
use oh_world::lot_detail::Status;

pub(in crate::lot_data) struct RoomPublication {
    /// All active type-9 surface jobs for this room.
    pub(in crate::lot_data) floor: Status,
    /// All active type-10 surface jobs for this room.
    pub(in crate::lot_data) ceiling: Status,
    /// Every directed light-wall surface, or a verified empty span list.
    pub(in crate::lot_data) walls: Status,
    /// Room prepare and remaining active surface groups, including spillover.
    pub(in crate::lot_data) auxiliary: Status,
    published: bool,
}

impl Default for RoomPublication {
    fn default() -> Self {
        Self {
            floor: Status::Unknown,
            ceiling: Status::Unknown,
            walls: Status::Unknown,
            auxiliary: Status::Unknown,
            published: false,
        }
    }
}

impl RoomPublication {
    fn jobs(&self) -> Status {
        combine([self.floor, self.ceiling, self.walls, self.auxiliary])
    }

    /// Acknowledge a completed publication after binding the room's outputs.
    pub(in crate::lot_data) fn publish(&mut self) {
        self.published = self.jobs() == Status::Complete;
    }

    fn status(&self) -> Status {
        match self.jobs() {
            Status::Complete if !self.published => Status::Pending,
            status => status,
        }
    }
}

pub(in crate::lot_data) struct LevelPublication {
    wall_ao: Status,
    roof_ao: Status,
    rooms: BTreeMap<u16, RoomPublication>,
}

impl LevelPublication {
    /// Computes the rooms polled by this solver. A missing selected level
    /// retains all potentially relevant rooms. AO stages only apply at or
    /// above the ground floor, even when the renderer selects a basement.
    pub(in crate::lot_data) fn from_grid(
        grid: &RoomGrid<'_>,
        layer: u32,
        lowest_level: i32,
        selected_level: Option<i32>,
        exterior: &BTreeSet<u16>,
        wall_ao: Status,
        roof_ao: Status,
    ) -> Result<Self> {
        ensure!(layer < grid.levels, "missing lighting solver level");
        let level = lowest_level
            .checked_add(i32::try_from(layer)?)
            .context("lighting level overflow")?;
        // The native renderer can materialize exterior room 0 on a populated
        // level. Merely omitting its sector ID does not prove it is absent.
        let mut ids = BTreeSet::from([0]);
        for x in 0..grid.size[0] {
            for z in 0..grid.size[1] {
                ids.extend(grid.cell(layer, x, z).context("missing lighting tile")?);
            }
        }
        let rooms = ids
            .into_iter()
            .filter(|id| {
                let outside = *id == 0 || exterior.contains(id);
                if outside && level < 0 {
                    return false;
                }
                selected_level
                    .is_none_or(|selected| level == selected || (outside && level < selected))
            })
            .map(|id| (id, RoomPublication::default()))
            .collect();
        Ok(Self {
            wall_ao: if level < 0 { Status::Complete } else { wall_ao },
            roof_ao: if level < 0 { Status::Complete } else { roof_ao },
            rooms,
        })
    }

    pub(in crate::lot_data) fn room_mut(&mut self, id: u16) -> Option<&mut RoomPublication> {
        self.rooms.get_mut(&id)
    }

    pub(in crate::lot_data) fn status(&self) -> Status {
        combine(
            [self.wall_ao, self.roof_ao]
                .into_iter()
                .chain(self.rooms.values().map(RoomPublication::status)),
        )
    }
}

fn combine(statuses: impl IntoIterator<Item = Status>) -> Status {
    let mut result = Status::Complete;
    for status in statuses {
        match status {
            Status::Failed => return Status::Failed,
            Status::Pending => result = Status::Pending,
            Status::Unknown | Status::Absent if result == Status::Complete => {
                result = Status::Unknown
            }
            _ => {}
        }
    }
    result
}

pub(in crate::lot_data) fn readiness(levels: &[LevelPublication]) -> Status {
    if levels.is_empty() {
        return Status::Unknown;
    }
    combine(levels.iter().map(LevelPublication::status))
}

/// First-pass lightmap sample for an interior surface with an empty native
/// LightList. The ceiling atlas includes the room palette in its RGB channels.
pub(in crate::lot_data) fn unlit_texel(
    ceiling: bool,
    relative_y: f32,
    ambient: [f32; 3],
) -> Result<[u8; 4]> {
    ensure!(
        relative_y.is_finite() && ambient.iter().all(|channel| channel.is_finite()),
        "invalid interior lightmap input"
    );
    let exposure = 1. - 0.16 + 2. * 0.16 * (relative_y * (1. / 3.));
    let rgb = if ceiling {
        ambient.map(|c| c * exposure)
    } else {
        [0.; 3]
    };
    Ok(
        [rgb[0], rgb[1], rgb[2], exposure]
            .map(|v| (v.clamp(0., 1.) * 255.).round_ties_even() as u8),
    )
}

/// Base-profile light map of a flat, three-metre axial interior wall run
/// with no light sources. The caller supplies the native wall origin and
/// room solver base, both in the same coordinate frame as the mesh.
pub(in crate::lot_data) fn unlit_wall_map(
    wall_y: f32,
    solver_base_y: f32,
    ambient: [f32; 3],
) -> Result<super::floor_light::FloorMap> {
    use oh_render::preview::{PixelLayout, PreparedTexture};
    let mut data = Vec::with_capacity(16);
    // Wall profile zero allocates one vertical interval per metre plus the
    // end texel. The writer reverses rows; its sampling divisor is the full
    // allocation height (4), while the reader interpolates centre-to-centre.
    for j in (0..4).rev() {
        data.extend(unlit_texel(
            false,
            wall_y + 3. * j as f32 / 4. - solver_base_y,
            ambient,
        )?);
    }
    // Every column is identical in an unlit room, including the end column.
    Ok(super::floor_light::FloorMap {
        image: PreparedTexture {
            size: [1, 4],
            row_pitch: 4,
            data,
            layout: PixelLayout::Rgba8,
        },
        uv_planes: [[0., 0., 0., 0.5], [0., -0.25, 0., (3.5 + wall_y) * 0.25]],
        ambient,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::room_grid;

    #[test]
    fn ceiling_bakes_ambient_before_saturating_height_alpha() {
        let ambient = [0.15, 0.15, 0.3];
        assert_eq!(unlit_texel(false, 0., ambient).unwrap(), [0, 0, 0, 214]);
        assert_eq!(unlit_texel(false, 3., ambient).unwrap(), [0, 0, 0, 255]);
        assert_eq!(unlit_texel(true, 3., ambient).unwrap(), [44, 44, 89, 255]);
        assert!(unlit_texel(true, f32::INFINITY, ambient).is_err());
    }

    #[test]
    fn axial_wall_reverses_native_rows_and_addresses_their_centres() {
        let map = unlit_wall_map(4., 4., [0.15, 0.15, 0.3]).unwrap();
        assert_eq!(map.image.size, [1, 4]);
        let alpha = map
            .image
            .data
            .chunks_exact(4)
            .map(|rgba| rgba[3])
            .collect::<Vec<_>>();
        assert_eq!(alpha, [255, 255, 235, 214]);
        let [_, v, _, offset] = map.uv_planes[1];
        assert_eq!(4. * v + offset, 3.5 / 4.);
        assert_eq!(7. * v + offset, 0.5 / 4.);
    }

    fn grid_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        for field in [1u32, 1, 1, 1] {
            bytes.extend(field.to_le_bytes());
        }
        for id in [1u16, 2, 2, 0] {
            bytes.extend(id.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn skips_rooms_by_floor_and_still_checks_above_ground_ao() {
        let bytes = grid_bytes();
        let grid = room_grid::parse(&bytes).unwrap();
        let exterior = BTreeSet::from([2]);
        let level = |level, selected| {
            LevelPublication::from_grid(
                &grid,
                0,
                level,
                selected,
                &exterior,
                Status::Unknown,
                Status::Failed,
            )
            .unwrap()
        };
        assert_eq!(level(2, Some(1)).status(), Status::Failed);
        assert_eq!(level(-1, Some(1)).status(), Status::Complete);
        assert_eq!(level(-1, None).status(), Status::Unknown);
        assert_eq!(
            level(0, Some(1)).rooms.keys().copied().collect::<Vec<_>>(),
            [0, 2]
        );
    }

    #[test]
    fn publishing_a_floor_alone_cannot_finish_its_room() {
        let mut room = RoomPublication {
            floor: Status::Complete,
            ..Default::default()
        };
        room.publish();
        assert_eq!(room.status(), Status::Unknown);
        room.walls = Status::Complete;
        room.ceiling = Status::Complete;
        room.auxiliary = Status::Complete;
        assert_eq!(room.status(), Status::Pending);
        room.publish();
        assert_eq!(room.status(), Status::Complete);
    }
}
