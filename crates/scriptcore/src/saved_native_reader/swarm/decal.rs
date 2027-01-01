//! Kind 3 lays a picture on the ground of a lot, straight down and without
//! light. TS3W draws the ground again with up to four pictures at once; here
//! every picture is a cut piece of that ground for the cutout pass.

use std::sync::Arc;

use anyhow::{ensure, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_dbpf::Package;
use oh_formats::lot::floors::{height_grid_key, HeightGrid};
use oh_formats::swarm::{ComponentPlacement, Decal as Row, ParticleDraw, ParticleEffect};
use oh_world::particles::{ParticleDrawable, ParticlePose, RibbonQuad};

use super::{
    draw_order,
    emitter::dds,
    graph::IDENTITY,
    meta::{sample, sample_color, split, transform_point},
    parameters::Controls,
    SpritePackets,
};
use crate::particle_frame::{
    ParticlePacketV1, ParticlePacketV2, ParticlePacketV3, ParticlePacketV4,
};
use crate::route_search::world_lot::{LotPoint, LotView};
use crate::saved_native_reader::tool_edit::ground;

/// The pictures that the ground of one lot takes. A further one is not made.
const PER_LOT: usize = 4;
/// How far the pictures lie above the ground.
const LIFT: f32 = 0.03;
/// The draw mode that drops a texel below half opacity and blends nothing.
const CUTOUT: u8 = 0xc3;

/// What follows the lifetime of a row.
const ONCE: u8 = 1;
const HOLD: u8 = 2;

pub(super) struct Decal {
    effect: Arc<ParticleEffect>,
    index: usize,
    active: bool,
    age: f32,
    owner: ParticlePose,
    place: ParticlePose,
    lod: [f32; 3],
    controls: Controls,
    draw: ParticleDraw,
}

/// How long the row lasts, or `None` if only a stop ends it.
pub(super) fn lifespan(row: &Row) -> Option<f32> {
    (row.unknown.2 == ONCE).then_some(row.lifetime)
}

impl Decal {
    pub(super) fn new(
        effect: Arc<ParticleEffect>,
        index: usize,
        placement: &ComponentPlacement,
    ) -> Result<Self> {
        let row = &effect.decals[index];
        ensure!(
            row.lifetime.is_finite() && row.lifetime > 0. && row.unknown.2 <= HOLD,
            "invalid decal lifetime"
        );
        ensure!(
            placement.size_scale == [1.; 2] && placement.alpha_scale == [1.; 2],
            "unsupported decal placement modifiers"
        );
        let draw = ParticleDraw {
            primary: row.texture,
            // No second picture.
            secondary: u64::MAX,
            format: 0,
            mode: CUTOUT,
            mode_word: None,
            mode_byte: None,
            // Without the light of the scene.
            flags: 1,
            buffer: 0,
            layer: 0,
            sort_offset: 0.,
        };
        Ok(Self {
            effect,
            index,
            active: false,
            age: 0.,
            owner: IDENTITY,
            place: IDENTITY,
            lod: [1.; 3],
            controls: Controls::default(),
            draw,
        })
    }

    pub(super) fn floats(&mut self, id: i32, values: &[f32]) {
        if matches!(id, 2 | 5) {
            let set = self.effect.decals[self.index].trailing;
            self.controls.floats(id, values, set);
        }
    }

    pub(super) fn start(&mut self) {
        self.age = 0.;
        self.active = true;
    }

    pub(super) fn stop(&mut self) {
        self.active = false;
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn advance(
        &mut self,
        dt: f32,
        owner: ParticlePose,
        place: ParticlePose,
        lod: [f32; 3],
    ) {
        if !self.active || dt < 0. {
            return;
        }
        (self.owner, self.place, self.lod) = (owner, place, lod);
        self.age += dt;
        let row = &self.effect.decals[self.index];
        self.active = row.unknown.2 != ONCE || self.age < row.lifetime;
    }

    pub(super) fn visit<'a>(
        &'a self,
        source: &'a Arc<LoadedParticleEffect>,
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        if !self.active {
            return;
        }
        let row = &self.effect.decals[self.index];
        let phase = match row.unknown.2 {
            0 => (self.age / row.lifetime).fract(),
            _ => (self.age / row.lifetime).min(1.),
        };
        let scale = split(&self.owner).1 * split(&self.place).1;
        let size = sample(&row.size, phase, 1.) * self.controls.size * self.lod[1] * scale;
        let alpha = sample(&row.alpha, phase, 1.) * self.controls.alpha * self.lod[2];
        let [r, g, b] = sample_color(&row.color, phase);
        let position = transform_point(&self.owner, self.place.map(|line| line[3]));
        visit(
            source,
            ParticleDrawable {
                batch_id: -1,
                override_set: None,
                sort_center: position,
                position,
                rgba: [r, g, b, alpha],
                size: [size; 2],
                rotation: 0.,
                uv: [[0.; 2], [1.; 2]],
                velocity: [0.; 3],
                velocity_stretch: 0.,
                emitter_axes: [[0.; 3]; 2],
                align_mode: 0,
                texture: dds(row.texture),
                model: None,
                decal: true,
                ribbon: None,
                draw: &self.draw,
            },
        );
    }
}

type Found<'a> = (u64, &'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>);

/// An axis-aligned piece of the ground that one quad can show.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    /// The two halves of the quad meet between the second and third corner.
    corners: [[f32; 3]; 4],
    uv: [[f32; 2]; 2],
}

/// The ground below a square of `size` around a point, in lot space. A cell of
/// the ground is two triangles over its higher diagonal. It is divided where
/// that diagonal leaves the square, so every piece is flat or has the
/// diagonal of its cell.
fn pieces(grid: &HeightGrid<'_>, layer: u32, [x, z]: [f32; 2], size: f32) -> Option<Vec<Piece>> {
    let low = [x, z].map(|v| v - size / 2.);
    let [width, depth, _] = grid.dimensions();
    let cells = [width, depth].map(|n| n.saturating_sub(1));
    let first = low.map(|v| v.floor().max(0.) as u32);
    let end: [u32; 2] =
        std::array::from_fn(|i| cells[i].min((low[i] + size).ceil().max(0.) as u32));
    let point = |x: f32, z: f32| {
        let y = grid.height([x, z], layer)? as f32;
        Some([x, y + LIFT, z])
    };
    let uv = |x: f32, z: f32| [(x - low[0]) / size, (z - low[1]) / size];
    let mut out = Vec::new();
    for cell_x in first[0]..end[0] {
        for cell_z in first[1]..end[1] {
            let y = |dx, dz| grid.vertex([cell_x + dx, cell_z + dz], layer);
            let rising = y(0, 0)? + y(1, 1)? > y(0, 1)? + y(1, 0)?;
            let base = [cell_x as f32, cell_z as f32];
            let from: [f32; 2] = std::array::from_fn(|i| (low[i] - base[i]).max(0.));
            let to: [f32; 2] = std::array::from_fn(|i| (low[i] + size - base[i]).min(1.));
            // The diagonal takes either axis to the other by the same rule.
            let across = |v: f32| if rising { v } else { 1. - v };
            let cuts = |own: usize| {
                let other = 1 - own;
                let inner = [from[other], to[other]].map(|v| across(v).clamp(from[own], to[own]));
                let mut cuts = [from[own], inner[0], inner[1], to[own]];
                cuts.sort_by(f32::total_cmp);
                cuts
            };
            let (columns, rows) = (cuts(0), cuts(1));
            for column in columns.windows(2).filter(|w| w[0] < w[1]) {
                for row in rows.windows(2).filter(|w| w[0] < w[1]) {
                    let [z0, z1] = [row[0], row[1]].map(|v| v + base[1]);
                    let [mut x0, mut x1] = [column[0], column[1]].map(|v| v + base[0]);
                    if rising {
                        std::mem::swap(&mut x0, &mut x1);
                    }
                    out.push(Piece {
                        corners: [
                            point(x0, z0)?,
                            point(x0, z1)?,
                            point(x1, z0)?,
                            point(x1, z1)?,
                        ],
                        uv: [uv(x0, z0), uv(x1, z1)],
                    });
                }
            }
        }
    }
    Some(out)
}

/// The pictures of one lot as they are drawn. Equal pictures in one place add
/// their opacity before the cut, as all pictures of a texel do in TS3W.
fn merge(found: &[&Found<'_>]) -> Vec<(usize, f32)> {
    let mut merged: Vec<(usize, f32)> = Vec::new();
    for (i, (_, _, p)) in found.iter().enumerate().take(PER_LOT) {
        let same = merged.iter_mut().find(|(other, _)| {
            let q = &found[*other].2;
            (q.position, q.size, q.texture) == (p.position, p.size, p.texture)
                && q.rgba[..3] == p.rgba[..3]
        });
        match same {
            Some((_, alpha)) => *alpha += p.rgba[3],
            None => merged.push((i, p.rgba[3])),
        }
    }
    merged
}

/// Adds the pictures to the sprites of the frame. What the game draws for one
/// beside all lots is not established, and it is left out. `None` when the
/// ground cannot be read.
pub(super) fn lay(
    reader: &super::super::Reader,
    found: &[Found<'_>],
    out: &mut SpritePackets,
) -> Option<()> {
    let eye = reader.particle_scene.view?.eye;
    let package = crate::save_resource_scope::active_package().ok()?;
    super::super::lot_queries::with_world(reader, package.as_deref(), |world| {
        let mut lots: Vec<(&LotView, Vec<&Found<'_>>)> = Vec::new();
        for entry in found {
            let [x, _, z] = entry.2.position;
            let Some(lot) = world.lot_containing(x, z)? else {
                continue;
            };
            match lots.iter_mut().find(|(other, _)| std::ptr::eq(*other, lot)) {
                Some((_, list)) => list.push(entry),
                None => lots.push((lot, vec![entry])),
            }
        }
        for (lot, list) in lots {
            let shown = package.as_ref();
            let shown = shown.and_then(|base| ground::package(lot.id, base));
            lay_on(lot, shown.as_deref(), &list, eye, out).ok_or(crate::route_plan::Unsupported)?;
        }
        Ok(())
    })
    .ok()
}

fn lay_on(
    lot: &LotView,
    shown: Option<&Package>,
    found: &[&Found<'_>],
    eye: [f32; 3],
    out: &mut SpritePackets,
) -> Option<()> {
    // A held brush raises the ground that is seen, and its mark goes with it.
    let key = height_grid_key(lot.id);
    let raised = shown.and_then(|package| package.stream(key).ok()?);
    let grid = match &raised {
        Some(raised) => HeightGrid::parse(raised).ok()?,
        None => lot.floor_grid().ok()?,
    };
    let layer = lot.layer(0)?;
    for (i, alpha) in merge(found) {
        let (guid, source, particle) = found[i];
        if !(particle.size[0] > 0. && particle.size[0].is_finite()) {
            continue;
        }
        let draw = particle.draw;
        let texture = source.textures.get(&draw.primary)?;
        let center = lot.local(particle.position);
        let [r, g, b, _] = particle.rgba;
        let color = [r, g, b, alpha];
        let order = draw_order(draw.mode, draw.layer, 0., particle.position, eye);
        for piece in pieces(&grid, layer, [center.x, center.z], particle.size[0])? {
            let [[u0, v0], [u1, v1]] = piece.uv;
            let base = ParticlePacketV1 {
                owner: *guid,
                lot_id: lot.id,
                primary: draw.primary,
                secondary: draw.secondary,
                texture_type: texture.key.type_id,
                texture_group: texture.key.group,
                position: particle.position,
                color,
                size: [0.; 2],
                rotation: 0.,
                uv: [u0, v0, u1, v1],
                sort_offset: 0.,
                mode_word: 0,
                flags: draw.flags,
                layer: draw.layer,
                format: draw.format,
                mode: draw.mode,
                mode_byte: 0,
                buffer: draw.buffer,
                width: texture.dimensions[0],
                height: texture.dimensions[1],
                pixels: texture.rgba8.as_ptr(),
                pixel_bytes: texture.rgba8.len(),
            };
            let base = ParticlePacketV2 {
                base,
                velocity: [0.; 3],
                velocity_stretch: 0.,
                align_mode: 0,
                emitter_axes: [[0.; 3]; 2],
            };
            let quad = RibbonQuad {
                corners: piece
                    .corners
                    .map(|[x, y, z]| lot.world_point(LotPoint { x, y, z })),
                colors: [color; 4],
            };
            let packet = ParticlePacketV4 {
                base: ParticlePacketV3 {
                    base,
                    attached_to: 0,
                },
                ribbon: 1,
                quad,
            };
            out.push((packet, Arc::clone(source), order, None, particle.batch_id));
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::super::{
        graph::{tests::TestHost, Graph},
        meta::tests::{effect_with, placement},
    };
    use super::*;
    use oh_audio::ObjectSounds;
    use oh_formats::swarm::{CommandTarget, VisualCommand};
    use oh_world::particles::ParticleRandom;

    fn row(trailing: u8, mode: u8) -> Row {
        Row {
            flags: 2,
            texture: 7,
            unknown: (0, 0, mode),
            lifetime: 0.5,
            rotation: vec![0.],
            size: vec![1.],
            alpha: vec![1.],
            color: vec![[0.5, 0.25, 1.]],
            aspect: vec![1.],
            alpha_variation: 0.,
            size_variation: 0.,
            rotation_variation: 0.,
            texture_repeat: 1.,
            texture_offset: [0.; 2],
            emit_color_map: u64::MAX,
            trailing,
        }
    }

    fn source(rows: Vec<Row>) -> Arc<LoadedParticleEffect> {
        let mut effect = effect_with(Vec::new(), Vec::new());
        effect.commands = (0..rows.len())
            .map(|i| VisualCommand {
                target: CommandTarget::Decal(i),
                placement: ComponentPlacement {
                    lod: [1, 2],
                    options: [1, 3],
                    ..placement()
                },
            })
            .collect();
        effect.decals = rows;
        Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        })
    }

    fn heights(samples: [f32; 9]) -> Vec<u8> {
        let mut data = Vec::new();
        for word in [1u32, 3, 3, 1] {
            data.extend(word.to_le_bytes());
        }
        data.extend(samples.iter().flat_map(|v| v.to_le_bytes()));
        data
    }

    fn view() -> super::super::graph::View {
        super::super::graph::View {
            eye: [0., 0., -1.],
            forward: [0., 0., 1.],
        }
    }

    #[test]
    fn a_numbered_width_reaches_the_picture_with_that_number() -> Result<()> {
        let mut host = TestHost::default();
        let mut mixer = ObjectSounds::default();
        let mut rng = ParticleRandom::new(7);
        let mut graph = Graph::new(source(vec![row(0, 0), row(1, 0), row(0, ONCE)]), &mut host)?;
        graph.float_parameter(2, &[4., 0., 2., 1.]);
        graph.float_parameter(5, &[0.5]);
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        let mut owner = IDENTITY;
        owner[0][3] = 3.;
        let mut seen = |seconds, host: &mut TestHost| -> Result<Vec<(f32, f32, f32)>> {
            graph.advance(seconds, owner, view(), &mut rng, &mut mixer, host)?;
            let mut seen = Vec::new();
            graph.visit([1.; 4], &mut |_, p| {
                assert!(p.decal);
                // The application draws no other picture on the ground.
                assert_eq!((p.draw.secondary, p.draw.flags), (u64::MAX, 1));
                seen.push((p.position[0], p.size[0], p.rgba[3]));
            });
            Ok(seen)
        };
        // A paused game shows the mark too.
        let first = seen(0., &mut host)?;
        assert_eq!(first, [(3., 4., 0.5), (3., 2., 0.5), (3., 4., 0.5)]);
        assert_eq!(seen(0.6, &mut host)?.len(), 2);
        Ok(())
    }

    #[test]
    fn the_ground_below_a_picture_is_covered_once_and_follows_its_cells() {
        let samples = [0., 0., 0., 0., 2., 0., 0., 0., 1.];
        let data = heights(samples);
        let grid = HeightGrid::parse(&data).unwrap();
        for (center, size, area) in [
            ([1., 1.], 1.5, 1.),
            ([0.9, 1.2], 0.7, 1.),
            ([0., 1.], 1., 0.5),
        ] {
            let pieces = pieces(&grid, 0, center, size).unwrap();
            let mut covered = 0.;
            for piece in &pieces {
                let [[u0, v0], [u1, v1]] = piece.uv;
                covered += ((u1 - u0) * (v1 - v0)).abs();
                let [a, b, c, d] = piece.corners;
                for (p, q, r) in [(a, b, c), (c, b, d)] {
                    let middle: [f32; 3] = std::array::from_fn(|i| (p[i] + q[i] + r[i]) / 3.);
                    let ground = grid.height([middle[0], middle[2]], 0).unwrap() as f32;
                    assert!((middle[1] - ground - LIFT).abs() < 1e-4, "{piece:?}");
                }
            }
            assert!((covered - area).abs() < 1e-4, "{center:?} {covered}");
        }
    }

    #[test]
    fn a_lot_takes_four_pictures_and_equal_ones_add_their_opacity() -> Result<()> {
        let mut host = TestHost::default();
        let mut mixer = ObjectSounds::default();
        let mut rng = ParticleRandom::new(7);
        let source = source([0, 0, 1, 1, 0].into_iter().map(|set| row(set, 0)).collect());
        let mut graph = Graph::new(source, &mut host)?;
        graph.float_parameter(2, &[4., 0., 2., 1.]);
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        graph.advance(0., IDENTITY, view(), &mut rng, &mut mixer, &mut host)?;
        let mut found = Vec::new();
        graph.visit([1.; 4], &mut |source, p| found.push((1, source, p)));
        let found: Vec<_> = found.iter().collect();
        assert_eq!(merge(&found), [(0, 2.), (2, 2.)]);
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed Swarm library"]
    fn installed_visuals_with_pictures_on_the_ground_are_complete() -> Result<()> {
        let vfs = crate::resources::player_vfs()?;
        let resource = vfs.find(&oh_formats::swarm::RESOURCE_KEY).unwrap();
        let bytes = vfs.read(&resource)?;
        let library = oh_formats::swarm::Library::read(&bytes)?;
        let mut count = 0;
        for name in library.names() {
            // A camera or a filter of the screen is still not read.
            let Ok(Some(effect)) = library.effect(&name) else {
                continue;
            };
            if effect.decals.is_empty() {
                continue;
            }
            let Some(source) = oh_assets::swarm::load_particle_effect(vfs, &name)? else {
                continue;
            };
            let graph = Graph::new(Arc::new(source), &mut TestHost::default())?;
            count += usize::from(graph.gaps.parts.is_empty());
        }
        assert_eq!(count, 60);
        Ok(())
    }
}
