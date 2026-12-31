use anyhow::{Context, Result};
use glam::{Vec2, Vec3};
use oh_assets::AssetServer;
use oh_dbpf::Tgi;
use oh_formats::{
    rcol::{Mesh, MeshPart},
    types,
};
use oh_render::preview::{prepare_mesh, PixelLayout, PreparedTexture};
use oh_sim::navigation::{
    Agent, Direction, Footprint, Location, Navigation, Transition, TransitionSurface,
};
use oh_vfs::Vfs;
use oh_world::lot::{
    AssetKey, Axis, FloorSpec, GridRect, LevelSpec, LotSpec, MaterialSpec, ObjectSpec, Opening,
    RoofShape, RoofSpec, RoomSpec, TerrainLayer, TerrainSpec, WallSpec,
};

use crate::viewer_data::{ColorLod, TextureOptions};

/// Authored Courtyard actions and targets.
pub mod actions;

/// Built-in preset name used by the lot viewer.
pub const PRESET: &str = "demo:courtyard";
/// Display name of the built-in lot.
pub const NAME: &str = "Courtyard Studio";
/// Start and approach points of the authored entrance-to-gallery route.
pub const NAVIGATION_ROUTE: [Location; 2] =
    [Location::new(1, [12., 15.]), Location::new(2, [12., 7.])];
const GROUP: u32 = 0x4f48_0007;
const STAIR_LENGTH: f32 = 3.6;
const STAIR_HALF_WIDTH: f32 = 0.51;
pub(super) const MISSING_MODEL: Tgi = key(types::MLOD, 999);

const fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: GROUP,
        instance,
    }
}

/// Opens a regular budgeted lot asset cache with the demo's authored resource provider.
pub fn open_assets(
    vfs: Vfs,
    workers: usize,
    budget: usize,
    locale: u8,
    textures: TextureOptions,
) -> Result<AssetServer> {
    super::objects::open(
        vfs,
        workers,
        budget,
        locale,
        textures,
        true,
        Default::default(),
    )
}

/// Generates the pavilion, garden terrain, stairs and planting for the demo.
pub fn courtyard() -> LotSpec {
    let size = [24, 20];
    let mut heights = Vec::new();
    let mut path = Vec::new();
    for z in 0..=size[1] {
        for x in 0..=size[0] {
            let edge =
                (5u32.saturating_sub(x) + x.saturating_sub(19) + 3u32.saturating_sub(z)) as f32;
            heights.push(0.08 * edge * (0.5 + 0.5 * (x as f32 * 0.4 + z as f32 * 0.6).cos()));
            let walk = if z >= 13 {
                1. - ((x as f32 - 12.).abs() - 1.2).clamp(0., 1.)
            } else {
                0.
            };
            let plaza = if (4..=20).contains(&x) {
                1. - ((z as f32 - 15.).abs() - 0.7).clamp(0., 1.)
            } else {
                0.
            };
            path.push((255. * walk.max(plaza)) as u8);
        }
    }
    let rect = |min, max| GridRect { min, max };
    let bounds = rect([7, 5], [17, 13]);
    let room = |id| RoomSpec {
        id,
        level: id,
        bounds,
    };
    let opening = |along, vertical| Opening { along, vertical };
    let mut walls = Vec::new();
    for level in 1..=2 {
        for (i, (from, to)) in [
            ([7, 5], [17, 5]),
            ([17, 5], [17, 13]),
            ([17, 13], [7, 13]),
            ([7, 13], [7, 5]),
        ]
        .into_iter()
        .enumerate()
        {
            let openings = match (level, i) {
                (1, 2) => vec![
                    opening([0.39, 0.61], [0., 2.55]),
                    opening([0.07, 0.32], [0.77, 2.48]),
                    opening([0.68, 0.93], [0.77, 2.48]),
                ],
                (_, 2 | 3) => vec![opening([0.12, 0.88], [0.78, 2.24])],
                (_, 1) => vec![opening([0.28, 0.72], [1., 2.32])],
                _ => vec![opening([0.22, 0.78], [1., 2.32])],
            };
            walls.push(WallSpec {
                id: level * 10 + i as u32,
                level,
                room: Some(level),
                from,
                to,
                height: 3.,
                material: if level == 1 { 3 } else { 4 },
                openings,
            });
        }
    }
    let mut objects = Vec::new();
    let mut place = |model, level, position, yaw, scale, room| {
        objects.push(ObjectSpec {
            id: objects.len() as u32 + 1,
            level,
            room,
            model: AssetKey(key(types::MLOD, model)),
            position,
            yaw,
            tilt: None,
            scale,
        })
    };
    for (i, [x, z]) in [
        [3.2, 4.],
        [3.8, 9.],
        [4.5, 15.],
        [20.5, 5.],
        [21., 10.],
        [20.5, 16.5],
    ]
    .into_iter()
    .enumerate()
    {
        place(
            1,
            1,
            [x, 0.05, z],
            i as f32,
            0.85 + 0.13 * (i % 3) as f32,
            None,
        );
    }
    for x in [7., 9., 15., 17.] {
        place(2, 1, [x, 0., 15.6], 0., 0.9, None);
    }
    for (level, [x, z], yaw) in [
        (1, [9.6, 8.], 0.),
        (1, [9.6, 10.], 0.),
        (2, [10.0, 8.], 1.57),
        (2, [12., 10.], 0.),
    ] {
        place(3, level, [x, 0., z], yaw, 1., Some(level));
    }
    place(4, 1, [15.2, 0., 11.6], std::f32::consts::PI, 1., Some(1));
    place(MISSING_MODEL.instance, 1, [22., 0., 17.], 0., 1., None);
    LotSpec {
        version: 1,
        size,
        cell_size: 1.,
        terrain: TerrainSpec {
            heights,
            material: 1,
            layers: vec![TerrainLayer {
                coverage_size: None,
                material: 2,
                coverage: path,
            }],
        },
        materials: [
            [101, 141, 94, 255],
            [189, 169, 136, 255],
            [224, 207, 174, 255],
            [177, 125, 82, 255],
            [190, 151, 107, 255],
            [73, 95, 106, 255],
        ]
        .into_iter()
        .enumerate()
        .map(|(i, color)| MaterialSpec {
            id: i as u32 + 1,
            color,
            texture: None,
        })
        .collect(),
        levels: vec![
            LevelSpec {
                id: 1,
                elevation: 0.12,
            },
            LevelSpec {
                id: 2,
                elevation: 3.12,
            },
        ],
        rooms: vec![room(1), room(2)],
        walls,
        floors: [
            (1, bounds),
            (2, rect([7, 5], [17, 8])),
            (2, rect([7, 10], [17, 13])),
            (2, rect([7, 8], [14, 10])),
            (2, rect([16, 8], [17, 10])),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (level, bounds))| FloorSpec {
            id: index as u32 + 1,
            level,
            bounds,
            material: 5,
        })
        .collect(),
        roofs: vec![RoofSpec {
            id: 1,
            level: 2,
            bounds: rect([6, 4], [18, 14]),
            offset: 3.,
            material: 6,
            shape: RoofShape::Gable {
                axis: Axis::X,
                rise: 1.25,
            },
        }],
        objects,
    }
}

/// Builds navigation using Courtyard's authored stairs and scaled object footprints.
pub fn courtyard_navigation(lot: &LotSpec) -> Result<Navigation> {
    let agent = Agent::default();
    let stair = lot
        .objects
        .iter()
        .find(|object| object.model.0 == key(types::MLOD, 4))
        .context("Courtyard stair placement is missing")?;
    let position = |object: &ObjectSpec, local: Vec2| {
        let (sin, cos) = object.yaw.sin_cos();
        Vec2::new(object.position[0], object.position[2])
            + object.scale * Vec2::new(cos * local.x + sin * local.y, cos * local.y - sin * local.x)
    };
    let offset = agent.radius + agent.spacing * 0.75;
    let from = position(stair, Vec2::new(0., -offset / stair.scale));
    let to = position(stair, Vec2::new(0., STAIR_LENGTH + offset / stair.scale));
    let stairs = Transition {
        id: stair.id,
        from: Location::new(stair.level, from.to_array()),
        to: Location::new(2, to.to_array()),
        direction: Direction::Both,
        through: Some(stair.id),
        surface: TransitionSurface::Stairs {
            treads: 12,
            landing: offset,
            width: 2. * STAIR_HALF_WIDTH * stair.scale,
        },
    };
    let footprints: Vec<_> = lot
        .objects
        .iter()
        .filter_map(|object| {
            let model = object.model.0;
            if model != key(types::MLOD, model.instance) {
                return None;
            }
            let (half, center) = match model.instance {
                1 => (Vec2::splat(0.14), Vec2::ZERO),
                2 => (Vec2::new(0.8, 0.36), Vec2::ZERO),
                3 => (Vec2::new(0.96, 0.32), Vec2::ZERO),
                4 => (
                    Vec2::new(STAIR_HALF_WIDTH, STAIR_LENGTH / 2.),
                    Vec2::new(0., STAIR_LENGTH / 2.),
                ),
                _ => return None,
            };
            let center = position(object, center);
            let (sin, cos) = object.yaw.sin_cos();
            let extent = object.scale
                * Vec2::new(
                    cos.abs() * half.x + sin.abs() * half.y,
                    sin.abs() * half.x + cos.abs() * half.y,
                );
            Some((
                object.id,
                Footprint {
                    level: object.level,
                    min: (center - extent).to_array(),
                    max: (center + extent).to_array(),
                },
            ))
        })
        .collect();
    Ok(Navigation::build(lot, agent, &[stairs], &footprints)?)
}

pub(super) fn model(resource: Tgi) -> Result<Option<Vec<ColorLod>>> {
    if resource.group != GROUP
        || resource.type_id != types::MLOD
        || !(1..=4).contains(&resource.instance)
    {
        return Ok(None);
    }
    let mut lods = Vec::new();
    for (id, sides) in [(0, 9), (1, 5)] {
        let mut mesh = Mesh::default();
        let palette: &[u64] = match resource.instance {
            1 => &[1, 2, 3],
            2 => &[4, 3],
            _ => &[1, 5],
        };
        for (part, &color) in palette.iter().enumerate() {
            let first = mesh.indices.len();
            match (resource.instance, part) {
                (1, 0) => cuboid(&mut mesh, [-0.14, 0., -0.14], [0.14, 2.45, 0.14]),
                (1, 1) => canopy(&mut mesh, 1.1, 1.65, 3.5, sides),
                (1, 2) => canopy(&mut mesh, 0.82, 2.42, 4.1, sides),
                (2, 0) => cuboid(&mut mesh, [-0.8, 0., -0.36], [0.8, 0.46, 0.36]),
                (2, 1) => {
                    for x in [-0.46, 0., 0.46] {
                        cuboid(
                            &mut mesh,
                            [x - 0.17, 0.43, -0.23],
                            [x + 0.17, 0.8 + x.abs() * 0.3, 0.23],
                        );
                    }
                }
                (3, 0) => {
                    for x in [-0.81, 0.67] {
                        cuboid(&mut mesh, [x, 0., -0.29], [x + 0.14, 0.49, 0.29]);
                    }
                }
                (3, 1) => {
                    cuboid(&mut mesh, [-0.96, 0.43, -0.32], [0.96, 0.55, 0.32]);
                    cuboid(&mut mesh, [-0.95, 0.6, 0.23], [0.95, 0.91, 0.3]);
                }
                (4, 0) => cuboid(&mut mesh, [-0.48, 0.03, 0.], [0.48, 0.15, STAIR_LENGTH]),
                (4, 1) => {
                    let steps = if id == 0 { 12 } else { 6 };
                    for step in 0..steps {
                        let depth = STAIR_LENGTH / steps as f32;
                        let z = depth * step as f32;
                        let height = 3. * (step + 1) as f32 / steps as f32;
                        cuboid(
                            &mut mesh,
                            [-STAIR_HALF_WIDTH, 0., z],
                            [STAIR_HALF_WIDTH, height, z + depth],
                        );
                    }
                }
                _ => unreachable!(),
            }
            mesh.parts.push(MeshPart {
                name: color as u32,
                indices: first..mesh.indices.len(),
                flags: 0,
                materials: Vec::new(),
                textures: Vec::new(),
            });
        }
        lods.push(ColorLod {
            media_parts: Box::default(),
            source: resource,
            id,
            key: key(types::MLOD, resource.instance * 10 + u64::from(id)),
            distances: None,
            source_groups: (0..palette.len()).map(Some).collect(),
            overlay_slots: Box::default(),
            geometry_states: Box::default(),
            lit_room: None,
            glow: None,
            diffuse_uses: Default::default(),
            mesh: prepare_mesh(&mesh)?,
            placement_diffuse: vec![false; palette.len()],
            mirror_parts: Vec::new(),
            blends: Vec::new(),
            blend_states: Vec::new(),
            fullbright_parts: Box::default(),
            fullbright_states: Vec::new(),
            particle_jets: Vec::new(),
            vertex_colors: Box::default(),
            vertical_billboard: None,
            colors: palette
                .iter()
                .map(|&color| vec![key(types::DDS, color)])
                .collect(),
        });
    }
    Ok(Some(lods))
}

pub(super) fn texture(resource: Tgi) -> Option<PreparedTexture> {
    let colors = [
        [115, 75, 48, 255],
        [62, 108, 80, 255],
        [91, 141, 94, 255],
        [171, 102, 75, 255],
        [197, 144, 87, 255],
    ];
    let index = usize::try_from(resource.instance).ok()?.checked_sub(1)?;
    (resource.type_id == types::DDS && resource.group == GROUP).then_some(PreparedTexture {
        size: [1, 1],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: colors.get(index)?.to_vec(),
    })
}

fn face(mesh: &mut Mesh, positions: &[Vec3]) {
    let start = mesh.positions.len() as u32;
    let normal = (positions[1] - positions[0])
        .cross(positions[2] - positions[0])
        .normalize();
    mesh.positions
        .extend(positions.iter().map(|p| p.to_array()));
    mesh.normals
        .extend(positions.iter().map(|_| normal.to_array()));
    mesh.uvs
        .extend_from_slice(&[[0., 0.], [0., 1.], [1., 1.], [1., 0.]][..positions.len()]);
    for index in 1..positions.len() as u32 - 1 {
        mesh.indices
            .extend([start, start + index, start + index + 1]);
    }
}

fn cuboid(mesh: &mut Mesh, min: [f32; 3], max: [f32; 3]) {
    for axis in 0..3 {
        for upper in [false, true] {
            let corners =
                [[false, false], [true, false], [true, true], [false, true]].map(|[a, b]| {
                    let mut point = min;
                    if upper {
                        point[axis] = max[axis];
                    }
                    if a {
                        point[(axis + 1) % 3] = max[(axis + 1) % 3];
                    }
                    if b {
                        point[(axis + 2) % 3] = max[(axis + 2) % 3];
                    }
                    Vec3::from_array(point)
                });
            let mut points = corners;
            if !upper {
                points.reverse();
            }
            face(mesh, &points);
        }
    }
}

fn canopy(mesh: &mut Mesh, radius: f32, base: f32, top: f32, sides: u32) {
    let point = |side: u32| {
        let angle = side as f32 * std::f32::consts::TAU / sides as f32;
        Vec3::new(radius * angle.cos(), base, radius * angle.sin())
    };
    for side in 0..sides {
        face(
            mesh,
            &[point(side), Vec3::new(0., top, 0.), point(side + 1)],
        );
        face(
            mesh,
            &[point(side), point(side + 1), Vec3::new(0., base - 0.35, 0.)],
        );
    }
}
