//! Typed rows of every Swarm effect section.
//!
//! See `docs/formats/swarm.md`, section «Component records».

use super::{read_draw, read_particle_head, skip_effect_row, Error, ParticleDraw, ParticleEmitter};
use super::{Reader, SoundEffect};

/// A scalar curve; the runtime samples it over the component's lifetime.
pub type Curve = Vec<f32>;
/// An RGB curve stored as little-endian float triples.
pub type ColorCurve = Vec<[f32; 3]>;

/// One effect section of the binary with its rows in file order.
#[derive(Debug, PartialEq)]
pub struct ComponentSection {
    pub kind: u16,
    pub version: u16,
    pub rows: Vec<Component>,
}

/// A row of one effect section. The section kind selects the variant.
#[derive(Debug, PartialEq)]
pub enum Component {
    /// Kind 1.
    Particle(Box<ParticleRecord>),
    /// Kind 2.
    Metaparticle(Box<Metaparticle>),
    /// Kind 3.
    Decal(Decal),
    /// Kind 4.
    Sequence(Sequence),
    /// Kind 5.
    Sound(SoundEffect),
    /// Kind 6.
    Shake(Shake),
    /// Kind 7.
    Camera(Camera),
    /// Kind 8.
    Model(Model),
    /// Kind 9.
    Screen(Screen),
    /// Kind 11.
    Game(Game),
    /// Kind 12.
    FastParticle(Box<FastParticle>),
    /// Kind 13.
    Distribute(Box<Distribute>),
    /// Kind 14.
    Ribbon(Box<Ribbon>),
    /// Kind 15.
    Sprite(Box<Sprite>),
}

/// Emission timing and source volume shared by particle-like records.
#[derive(Clone, Debug, PartialEq)]
pub struct EmitParams {
    pub lifetime: [f32; 2],
    pub preroll: f32,
    pub delay: [f32; 2],
    pub retrigger: [f32; 2],
    pub direction: [[f32; 3]; 2],
    pub speed: [f32; 2],
    pub volume: [[f32; 3]; 2],
    /// Absent in fast particle rows.
    pub torus_width: Option<f32>,
}

/// A periodic offset added to particle motion.
#[derive(Clone, Debug, PartialEq)]
pub struct Wiggle {
    pub rate: f32,
    pub rate_direction: [f32; 3],
    pub direction: [f32; 3],
}

/// A collision surface that particles bounce on, slide along or die at.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub flags: u32,
    pub id: u64,
    pub bounce: f32,
    pub slide: f32,
    pub collision_radius: f32,
    pub death_probability: f32,
    pub pin_offset: f32,
    pub hit_effect: String,
    pub death_effect: String,
    pub points: Vec<[f32; 3]>,
}

/// World interaction of particles: wiggles, bloom, surfaces and terrain maps.
#[derive(Clone, Debug, PartialEq)]
pub struct Environment {
    pub wiggles: Vec<Wiggle>,
    /// Alpha rate, alpha base, size rate and size base of the screen bloom.
    pub bloom: [u8; 4],
    pub loop_box_color: ColorCurve,
    pub loop_box_alpha: Curve,
    pub surfaces: Vec<Surface>,
    pub map_bounce: f32,
    pub map_repulse_height: f32,
    pub map_repulse_strength: f32,
    pub map_repulse_scout_distance: f32,
    pub map_repulse_vertical: f32,
    pub map_repulse_kill_height: f32,
    pub death_probability: f32,
    pub altitude_range: [f32; 2],
    pub force_map: u64,
    pub emit_rate_map: u64,
    pub emit_color_map: u64,
}

/// Random heading changes over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct RandomWalk {
    pub time: [f32; 2],
    pub strength: [f32; 2],
    pub turn_range: f32,
    pub turn_offset: f32,
    pub mix: f32,
    pub turn_offsets: Curve,
    pub loop_type: u8,
}

/// Pull toward the attractor origin.
#[derive(Clone, Debug, PartialEq)]
pub struct Attractor {
    pub strength: Curve,
    pub range: f32,
    pub kill_range: f32,
}

/// One key of an authored particle path.
#[derive(Clone, Debug, PartialEq)]
pub struct PathPoint {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub time: f32,
}

/// A full kind 1 row: the emitter fields used by the runtime and the rest of the row.
#[derive(Debug, PartialEq)]
pub struct ParticleRecord {
    pub emitter: ParticleEmitter,
    pub environment: Environment,
    pub random_walk: RandomWalk,
    pub attractor_origin: [f32; 3],
    pub attractor: Attractor,
    pub path: Vec<PathPoint>,
    /// Version 2 and later: an unnamed vector and point list.
    pub extra_vector: [f32; 3],
    pub extra_points: Vec<[f32; 3]>,
    /// Version 3 and later.
    pub extra_byte: u8,
    /// Version 4 and later.
    pub extra_float: f32,
    /// Version 5: one scale applied to all three axes.
    pub uniform_scale: f32,
}

impl std::ops::Deref for ParticleRecord {
    type Target = ParticleEmitter;

    fn deref(&self) -> &ParticleEmitter {
        &self.emitter
    }
}

/// A particle whose every instance runs a named child effect.
#[derive(Debug, PartialEq)]
pub struct Metaparticle {
    pub flags: u64,
    pub emit: EmitParams,
    pub rate: Curve,
    pub rate_period: f32,
    pub rate_cycles: u32,
    pub size: Curve,
    pub size_variation: f32,
    pub pitch: Curve,
    pub roll: Curve,
    pub heading: Curve,
    /// Pitch, roll and heading variation.
    pub orientation_variation: [f32; 3],
    /// Pitch, roll and heading offset.
    pub orientation_offset: [f32; 3],
    pub color: ColorCurve,
    pub color_variation: [f32; 3],
    pub alpha: Curve,
    pub alpha_variation: f32,
    /// Visual started for each particle.
    pub component: String,
    /// Visual started when a particle dies.
    pub death_component: String,
    pub align_mode: u8,
    pub directional_force: [f32; 3],
    pub global_force: [f32; 3],
    pub wind: f32,
    pub gravity: f32,
    pub radial_force: f32,
    pub radial_force_location: [f32; 3],
    pub drag: f32,
    pub screw_rate: f32,
    pub environment: Environment,
    pub random_walks: [RandomWalk; 2],
    pub preferred_direction: [f32; 3],
    pub align_damping: f32,
    pub bank: f32,
    pub bank_restore: f32,
    pub attractor_origin: [f32; 3],
    pub attractor: Attractor,
    pub path: Vec<PathPoint>,
    pub tractor_reset_speed: f32,
}

/// A projected texture.
#[derive(Debug, PartialEq)]
pub struct Decal {
    pub flags: u32,
    pub texture: u64,
    /// The last byte tells what follows the lifetime: 0 starts it again, 1 ends
    /// the decal and 2 keeps the last frame. The other two are not established.
    pub unknown: (u8, u32, u8),
    pub lifetime: f32,
    pub rotation: Curve,
    pub size: Curve,
    pub alpha: Curve,
    pub color: ColorCurve,
    pub aspect: Curve,
    pub alpha_variation: f32,
    pub size_variation: f32,
    pub rotation_variation: f32,
    pub texture_repeat: f32,
    pub texture_offset: [f32; 2],
    pub emit_color_map: u64,
    /// Present from version 2. The number of the value that a parameter with
    /// pairs of value and number holds for this record.
    pub trailing: u8,
}

/// Named visuals started over time windows.
#[derive(Debug, PartialEq)]
pub struct Sequence {
    pub elements: Vec<SequenceElement>,
    pub flags: u32,
}

/// One step of a sequence.
#[derive(Debug, PartialEq)]
pub struct SequenceElement {
    pub time_range: [f32; 2],
    pub effect: String,
}

/// A camera shake.
#[derive(Debug, PartialEq)]
pub struct Shake {
    pub lifetime: f32,
    pub fade_time: f32,
    pub strength: Curve,
    pub frequency: Curve,
    pub aspect_ratio: f32,
    pub base_table: u8,
    pub falloff: f32,
}

/// A camera move.
#[derive(Debug, PartialEq)]
pub struct Camera {
    pub flags: u32,
    pub view_flags: u16,
    pub lifetime: f32,
    pub heading: Curve,
    pub pitch: Curve,
    pub roll: Curve,
    pub distance: Curve,
    pub field_of_view: Curve,
    pub near_clip: Curve,
    pub far_clip: Curve,
    pub camera: u64,
    pub cubemap: u16,
}

/// A placed model.
#[derive(Debug, PartialEq)]
pub struct Model {
    pub flags: u32,
    pub model: u64,
    pub size: f32,
    pub color: [f32; 3],
    pub alpha: f32,
    pub animations: Vec<ModelAnimation>,
    pub material: u64,
    pub override_set: u8,
}

/// One animated model channel.
#[derive(Debug, PartialEq)]
pub struct ModelAnimation {
    pub length_range: [f32; 2],
    pub curve: Curve,
    pub curve_variation: f32,
    pub speed_scale: f32,
    pub channel: u8,
    pub mode: u8,
}

/// A full-screen filter effect.
#[derive(Debug, PartialEq)]
pub struct Screen {
    pub mode: u8,
    pub flags: u32,
    pub color: ColorCurve,
    pub strength: Curve,
    pub distance: Curve,
    pub lifetime: f32,
    pub delay: f32,
    pub falloff: f32,
    pub distance_base: f32,
    pub texture: u64,
    pub filters: Vec<ScreenFilter>,
    /// Screen ratio and size of each temporary buffer.
    pub temporary_buffers: Vec<[i32; 2]>,
    pub float_parameters: Vec<f32>,
    pub vector3_parameters: Vec<[f32; 3]>,
    pub vector2_parameters: Vec<[f32; 2]>,
    pub resource_parameters: Vec<u32>,
}

/// One filter pass of a screen effect.
#[derive(Debug, PartialEq)]
pub struct ScreenFilter {
    pub kind: u8,
    pub destination: u8,
    pub source: u64,
    pub parameters: Vec<u8>,
}

/// A message sent to the game.
#[derive(Debug, PartialEq)]
pub struct Game {
    pub flags: u32,
    pub message: u32,
    pub data: [u32; 4],
    pub text: String,
    pub lifetime: f32,
}

/// A particle without per-particle rotation or environment.
#[derive(Debug, PartialEq)]
pub struct FastParticle {
    pub flags: u32,
    pub emit: EmitParams,
    pub rate: Curve,
    pub rate_period: f32,
    pub rate_cycles: u16,
    pub rate_speed_scale: f32,
    pub size: Curve,
    pub color: ColorCurve,
    pub alpha: Curve,
    pub draw: ParticleDraw,
    pub align_mode: u8,
    pub directional_force: [f32; 3],
    pub wind: f32,
    pub gravity: f32,
    pub radial_force: f32,
    pub radial_force_location: [f32; 3],
    pub drag: f32,
}

/// The local frame stored before a distribution's source.
#[derive(Debug, PartialEq)]
pub struct DistributeTransform {
    pub flags: u16,
    pub scale: f32,
    pub orientation: [[f32; 3]; 3],
    pub position: [f32; 3],
}

/// Copies of a named visual scattered over a source.
#[derive(Debug, PartialEq)]
pub struct Distribute {
    pub flags: u32,
    pub density: i32,
    pub component: String,
    pub start: i32,
    pub source_type: u8,
    pub source_size: f32,
    pub transform: DistributeTransform,
    pub size: Curve,
    pub size_variation: f32,
    pub pitch: Curve,
    pub roll: Curve,
    pub heading: Curve,
    pub orientation_variation: [f32; 3],
    pub orientation_offset: [f32; 3],
    pub color: ColorCurve,
    pub color_variation: [f32; 3],
    pub alpha: Curve,
    pub alpha_variation: f32,
    pub surfaces: Vec<Surface>,
    pub emit_map: u64,
    pub color_map: u64,
    pub pin_map: u64,
    pub altitude_range: [f32; 2],
    pub draw: ParticleDraw,
    pub override_set: u8,
    pub message: u32,
}

/// A textured strip that follows the emitter.
#[derive(Debug, PartialEq)]
pub struct Ribbon {
    pub flags: u32,
    pub lifetime: [f32; 2],
    pub offset: Curve,
    pub width: Curve,
    pub taper: f32,
    pub fade: f32,
    pub alpha_decay: f32,
    pub color: ColorCurve,
    pub alpha: Curve,
    pub length_color: ColorCurve,
    pub length_alpha: Curve,
    pub edge_color: ColorCurve,
    pub edge_alpha: Curve,
    pub start_edge_alpha: Curve,
    pub end_edge_alpha: Curve,
    pub segment_count: i32,
    pub segment_length: f32,
    pub draw: ParticleDraw,
    pub tile_uv: i32,
    pub slip_curve_speed: f32,
    pub slip_uv_speed: f32,
    /// Version 2; version 1 rows repeat the texture once.
    pub uv_repeat: f32,
    pub directional_force: [f32; 3],
    pub wind: f32,
    pub gravity: f32,
    pub emit_color_map: u64,
    pub force_map: u64,
    pub map_repulse_strength: f32,
}

/// A kind 15 beam. The original public reader named this record Sprite.
#[derive(Debug, PartialEq)]
pub struct Sprite {
    pub flags: u32,
    /// Segment count followed by the secondary subdivision word.
    pub words: [u32; 2],
    /// Seconds per cycle.
    pub value: f32,
    /// Cycle count, or zero for continuous animation.
    pub short: u16,
    /// Width over the cycle.
    pub curve: Curve,
    pub color: ColorCurve,
    /// Opacity over the cycle.
    pub second_curve: Curve,
    /// Texture scroll and repetitions, followed by fade-in and fade-out rates.
    pub scalars: [f32; 4],
    /// Local start and end points, both little endian.
    pub vectors: [[f32; 3]; 2],
    /// Endpoint tangent angles and lengths, angular animation and noise.
    pub parameters: [f32; 15],
    pub draw: ParticleDraw,
    pub trailing: u8,
}

/// Reads every effect section and types each row.
///
/// Row boundaries come from the section layouts; each typed row must consume
/// exactly its bytes.
pub fn component_sections(input: &[u8]) -> Result<Vec<ComponentSection>, Error> {
    let mut reader = Reader::new(input);
    if reader.u16()? != 2 {
        return Err(Error::Unsupported("binary"));
    }
    let mut sections = Vec::new();
    loop {
        let kind = reader.u16()?;
        if kind == u16::MAX {
            return Ok(sections);
        }
        let version = reader.u16()?;
        let count = reader.count()?;
        let mut rows = Vec::new();
        for _ in 0..count {
            let start = reader.offset;
            skip_effect_row(&mut reader, kind, version)?;
            rows.push(read_component(kind, version, &input[start..reader.offset])?);
        }
        sections.push(ComponentSection {
            kind,
            version,
            rows,
        });
    }
}

/// One typed value of a Swarm material.
#[derive(Clone, Debug, PartialEq)]
pub enum MaterialValue {
    Float(f32),
    Integer(u32),
    Byte(u8),
    Floats(Vec<f32>),
    Integers(Vec<u32>),
    Bytes(Vec<u8>),
    Resource(u64),
}

/// A named material from the resource part of the Swarm binary.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub id: u64,
    pub header: u64,
    pub properties: Vec<(u64, MaterialValue)>,
}

/// Reads the material records that follow the effect sections.
pub fn materials(input: &[u8]) -> Result<Vec<Material>, Error> {
    let mut reader = Reader::new(input);
    if reader.u16()? != 2 {
        return Err(Error::Unsupported("binary"));
    }
    loop {
        let kind = reader.u16()?;
        if kind == u16::MAX {
            break;
        }
        let version = reader.u16()?;
        for _ in 0..reader.count()? {
            skip_effect_row(&mut reader, kind, version)?;
        }
    }
    let mut out = Vec::new();
    loop {
        let kind = reader.u16()?;
        if kind == u16::MAX {
            return Ok(out);
        }
        let version = reader.u16()?;
        for _ in 0..reader.count()? {
            match (kind, version) {
                (0, 0) => reader.skip(135)?,
                (1, 0) => {
                    let id = reader.u64()?;
                    let header = reader.u64()?;
                    let properties = reader.values(9, |reader| {
                        let key = reader.u64()?;
                        let value = match reader.u8()? {
                            0 => MaterialValue::Float(reader.float()?),
                            1 => MaterialValue::Integer(reader.u32()?),
                            2 => MaterialValue::Byte(reader.u8()?),
                            3 => MaterialValue::Floats(reader.values(4, Reader::float)?),
                            4 => MaterialValue::Integers(reader.values(4, Reader::u32)?),
                            5 => MaterialValue::Bytes(reader.values(1, Reader::u8)?),
                            6 => MaterialValue::Resource(reader.u64()?),
                            _ => return Err(Error::Unsupported("material property")),
                        };
                        Ok((key, value))
                    })?;
                    out.push(Material {
                        id,
                        header,
                        properties,
                    });
                }
                _ => return Err(Error::Unsupported("resource section")),
            }
        }
    }
}

/// Types one row of a section. The row must be consumed exactly.
pub fn read_component(kind: u16, version: u16, data: &[u8]) -> Result<Component, Error> {
    let mut reader = Reader::new(data);
    let component = match (kind, version) {
        (1, 5) => Component::Particle(Box::new(read_particle_record(&mut reader)?)),
        (2, 1) => Component::Metaparticle(Box::new(read_metaparticle(&mut reader)?)),
        (3, 2) => Component::Decal(read_decal(&mut reader)?),
        (4, 1) => Component::Sequence(Sequence {
            elements: reader.values(9, |reader| {
                Ok(SequenceElement {
                    time_range: reader.floats_le()?,
                    effect: text(reader)?,
                })
            })?,
            flags: reader.u32()?,
        }),
        (5, 1) => Component::Sound(SoundEffect {
            flags: reader.u32()?,
            sound_id: reader.u64()?,
            location_update_delta: reader.float()?,
            play_time: reader.float()?,
            volume: reader.float()?,
        }),
        (6, 1) => Component::Shake(Shake {
            lifetime: reader.float()?,
            fade_time: reader.float()?,
            strength: curve(&mut reader)?,
            frequency: curve(&mut reader)?,
            aspect_ratio: reader.float()?,
            base_table: reader.u8()?,
            falloff: reader.float()?,
        }),
        (7, 1) => Component::Camera(Camera {
            flags: reader.u32()?,
            view_flags: reader.u16()?,
            lifetime: reader.float()?,
            heading: curve(&mut reader)?,
            pitch: curve(&mut reader)?,
            roll: curve(&mut reader)?,
            distance: curve(&mut reader)?,
            field_of_view: curve(&mut reader)?,
            near_clip: curve(&mut reader)?,
            far_clip: curve(&mut reader)?,
            camera: reader.u64()?,
            cubemap: reader.u16()?,
        }),
        (8, 1) => Component::Model(Model {
            flags: reader.u32()?,
            model: reader.u64()?,
            size: reader.float()?,
            color: reader.floats_le()?,
            alpha: reader.float()?,
            animations: reader.values(22, |reader| {
                Ok(ModelAnimation {
                    length_range: reader.floats_le()?,
                    curve: curve(reader)?,
                    curve_variation: reader.float()?,
                    speed_scale: reader.float()?,
                    channel: reader.u8()?,
                    mode: reader.u8()?,
                })
            })?,
            material: reader.u64()?,
            override_set: reader.u8()?,
        }),
        (9, 1) => Component::Screen(read_screen(&mut reader)?),
        (11, 1) => Component::Game(Game {
            flags: reader.u32()?,
            message: reader.u32()?,
            data: [reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?],
            text: text(&mut reader)?,
            lifetime: reader.float()?,
        }),
        (12, 1) => Component::FastParticle(Box::new(read_fast_particle(&mut reader)?)),
        (13, 1) => Component::Distribute(Box::new(read_distribute(&mut reader)?)),
        (14, 2) => Component::Ribbon(Box::new(read_ribbon(&mut reader, version)?)),
        (15, 2) => Component::Sprite(Box::new(read_sprite(&mut reader)?)),
        _ => return Err(Error::Unsupported("component section")),
    };
    if reader.offset != data.len() {
        return Err(Error::Invalid("component row length"));
    }
    Ok(component)
}

fn curve(reader: &mut Reader<'_>) -> Result<Curve, Error> {
    reader.values(4, Reader::float)
}

fn color_curve(reader: &mut Reader<'_>) -> Result<ColorCurve, Error> {
    reader.values(12, Reader::floats_le)
}

fn text(reader: &mut Reader<'_>) -> Result<String, Error> {
    String::from_utf8(reader.string()?.to_vec()).map_err(|_| Error::Invalid("component text"))
}

pub(super) fn read_emit(reader: &mut Reader<'_>, torus: bool) -> Result<EmitParams, Error> {
    Ok(EmitParams {
        lifetime: reader.floats_le()?,
        preroll: reader.float()?,
        delay: reader.floats_le()?,
        retrigger: reader.floats_le()?,
        direction: [reader.floats_le()?, reader.floats_le()?],
        speed: reader.floats_le()?,
        volume: [reader.floats_le()?, reader.floats_le()?],
        torus_width: torus.then(|| reader.float()).transpose()?,
    })
}

fn read_surface(reader: &mut Reader<'_>) -> Result<Surface, Error> {
    Ok(Surface {
        flags: reader.u32()?,
        id: reader.u64()?,
        bounce: reader.float()?,
        slide: reader.float()?,
        collision_radius: reader.float()?,
        death_probability: reader.float()?,
        pin_offset: reader.float()?,
        hit_effect: text(reader)?,
        death_effect: text(reader)?,
        points: reader.values(12, Reader::floats_le)?,
    })
}

fn read_environment(reader: &mut Reader<'_>) -> Result<Environment, Error> {
    Ok(Environment {
        wiggles: reader.values(28, |reader| {
            Ok(Wiggle {
                rate: reader.float()?,
                rate_direction: reader.floats_le()?,
                direction: reader.floats_le()?,
            })
        })?,
        bloom: reader.bytes()?,
        loop_box_color: color_curve(reader)?,
        loop_box_alpha: curve(reader)?,
        surfaces: reader.values(38, read_surface)?,
        map_bounce: reader.float()?,
        map_repulse_height: reader.float()?,
        map_repulse_strength: reader.float()?,
        map_repulse_scout_distance: reader.float()?,
        map_repulse_vertical: reader.float()?,
        map_repulse_kill_height: reader.float()?,
        death_probability: reader.float()?,
        altitude_range: reader.floats_le()?,
        force_map: reader.u64()?,
        emit_rate_map: reader.u64()?,
        emit_color_map: reader.u64()?,
    })
}

fn read_random_walk(reader: &mut Reader<'_>) -> Result<RandomWalk, Error> {
    Ok(RandomWalk {
        time: reader.floats_le()?,
        strength: reader.floats_le()?,
        turn_range: reader.float()?,
        turn_offset: reader.float()?,
        mix: reader.float()?,
        turn_offsets: curve(reader)?,
        loop_type: reader.u8()?,
    })
}

fn read_attractor(reader: &mut Reader<'_>) -> Result<Attractor, Error> {
    Ok(Attractor {
        strength: curve(reader)?,
        range: reader.float()?,
        kill_range: reader.float()?,
    })
}

fn read_path(reader: &mut Reader<'_>) -> Result<Vec<PathPoint>, Error> {
    reader.values(28, |reader| {
        Ok(PathPoint {
            position: reader.floats_le()?,
            velocity: reader.floats_le()?,
            time: reader.float()?,
        })
    })
}

fn read_particle_record(reader: &mut Reader<'_>) -> Result<ParticleRecord, Error> {
    let emitter = read_particle_head(reader)?;
    Ok(ParticleRecord {
        emitter,
        environment: read_environment(reader)?,
        random_walk: read_random_walk(reader)?,
        attractor_origin: reader.floats_le()?,
        attractor: read_attractor(reader)?,
        path: read_path(reader)?,
        extra_vector: reader.floats_le()?,
        extra_points: reader.values(12, Reader::floats_le)?,
        extra_byte: reader.u8()?,
        extra_float: reader.float()?,
        uniform_scale: reader.float()?,
    })
}

fn read_metaparticle(reader: &mut Reader<'_>) -> Result<Metaparticle, Error> {
    Ok(Metaparticle {
        flags: reader.u64()?,
        emit: read_emit(reader, true)?,
        rate: curve(reader)?,
        rate_period: reader.float()?,
        rate_cycles: reader.u32()?,
        size: curve(reader)?,
        size_variation: reader.float()?,
        pitch: curve(reader)?,
        roll: curve(reader)?,
        heading: curve(reader)?,
        orientation_variation: reader.floats()?,
        orientation_offset: reader.floats()?,
        color: color_curve(reader)?,
        color_variation: reader.floats_le()?,
        alpha: curve(reader)?,
        alpha_variation: reader.float()?,
        component: text(reader)?,
        death_component: text(reader)?,
        align_mode: reader.u8()?,
        directional_force: reader.floats_le()?,
        global_force: reader.floats_le()?,
        wind: reader.float()?,
        gravity: reader.float()?,
        radial_force: reader.float()?,
        radial_force_location: reader.floats_le()?,
        drag: reader.float()?,
        screw_rate: reader.float()?,
        environment: read_environment(reader)?,
        random_walks: [read_random_walk(reader)?, read_random_walk(reader)?],
        preferred_direction: reader.floats_le()?,
        align_damping: reader.float()?,
        bank: reader.float()?,
        bank_restore: reader.float()?,
        attractor_origin: reader.floats_le()?,
        attractor: read_attractor(reader)?,
        path: read_path(reader)?,
        tractor_reset_speed: reader.float()?,
    })
}

fn read_decal(reader: &mut Reader<'_>) -> Result<Decal, Error> {
    Ok(Decal {
        flags: reader.u32()?,
        texture: reader.u64()?,
        unknown: (reader.u8()?, reader.u32()?, reader.u8()?),
        lifetime: reader.float()?,
        rotation: curve(reader)?,
        size: curve(reader)?,
        alpha: curve(reader)?,
        color: color_curve(reader)?,
        aspect: curve(reader)?,
        alpha_variation: reader.float()?,
        size_variation: reader.float()?,
        rotation_variation: reader.float()?,
        texture_repeat: reader.float()?,
        texture_offset: reader.floats_le()?,
        emit_color_map: reader.u64()?,
        trailing: reader.u8()?,
    })
}

fn read_screen(reader: &mut Reader<'_>) -> Result<Screen, Error> {
    Ok(Screen {
        mode: reader.u8()?,
        flags: reader.u32()?,
        color: color_curve(reader)?,
        strength: curve(reader)?,
        distance: curve(reader)?,
        lifetime: reader.float()?,
        delay: reader.float()?,
        falloff: reader.float()?,
        distance_base: reader.float()?,
        texture: reader.u64()?,
        filters: reader.values(14, |reader| {
            Ok(ScreenFilter {
                kind: reader.u8()?,
                destination: reader.u8()?,
                source: reader.u64()?,
                parameters: reader.values(1, Reader::u8)?,
            })
        })?,
        temporary_buffers: reader
            .values(8, |reader| Ok([reader.u32()? as i32, reader.u32()? as i32]))?,
        float_parameters: curve(reader)?,
        vector3_parameters: reader.values(12, Reader::floats_le)?,
        vector2_parameters: reader.values(8, Reader::floats_le)?,
        resource_parameters: reader.values(4, Reader::u32)?,
    })
}

fn read_fast_particle(reader: &mut Reader<'_>) -> Result<FastParticle, Error> {
    Ok(FastParticle {
        flags: reader.u32()?,
        emit: read_emit(reader, false)?,
        rate: curve(reader)?,
        rate_period: reader.float()?,
        rate_cycles: reader.u16()?,
        rate_speed_scale: reader.float()?,
        size: curve(reader)?,
        color: color_curve(reader)?,
        alpha: curve(reader)?,
        draw: read_draw(reader)?,
        align_mode: reader.u8()?,
        directional_force: reader.floats_le()?,
        wind: reader.float()?,
        gravity: reader.float()?,
        radial_force: reader.float()?,
        radial_force_location: reader.floats_le()?,
        drag: reader.float()?,
    })
}

fn read_distribute(reader: &mut Reader<'_>) -> Result<Distribute, Error> {
    Ok(Distribute {
        flags: reader.u32()?,
        density: reader.u32()? as i32,
        component: text(reader)?,
        start: reader.u32()? as i32,
        source_type: reader.u8()?,
        source_size: reader.float()?,
        transform: DistributeTransform {
            flags: reader.u16()?,
            scale: reader.float()?,
            orientation: [
                reader.floats_le()?,
                reader.floats_le()?,
                reader.floats_le()?,
            ],
            position: reader.floats_le()?,
        },
        size: curve(reader)?,
        size_variation: reader.float()?,
        pitch: curve(reader)?,
        roll: curve(reader)?,
        heading: curve(reader)?,
        orientation_variation: reader.floats()?,
        orientation_offset: reader.floats()?,
        color: color_curve(reader)?,
        color_variation: reader.floats_le()?,
        alpha: curve(reader)?,
        alpha_variation: reader.float()?,
        surfaces: reader.values(38, read_surface)?,
        emit_map: reader.u64()?,
        color_map: reader.u64()?,
        pin_map: reader.u64()?,
        altitude_range: reader.floats_le()?,
        draw: read_draw(reader)?,
        override_set: reader.u8()?,
        message: reader.u32()?,
    })
}

fn read_ribbon(reader: &mut Reader<'_>, version: u16) -> Result<Ribbon, Error> {
    Ok(Ribbon {
        flags: reader.u32()?,
        lifetime: reader.floats_le()?,
        offset: curve(reader)?,
        width: curve(reader)?,
        taper: reader.float()?,
        fade: reader.float()?,
        alpha_decay: reader.float()?,
        color: color_curve(reader)?,
        alpha: curve(reader)?,
        length_color: color_curve(reader)?,
        length_alpha: curve(reader)?,
        edge_color: color_curve(reader)?,
        edge_alpha: curve(reader)?,
        start_edge_alpha: curve(reader)?,
        end_edge_alpha: curve(reader)?,
        segment_count: reader.u32()? as i32,
        segment_length: reader.float()?,
        draw: read_draw(reader)?,
        tile_uv: reader.u32()? as i32,
        slip_curve_speed: reader.float()?,
        slip_uv_speed: reader.float()?,
        uv_repeat: if version >= 2 { reader.float()? } else { 1.0 },
        directional_force: reader.floats_le()?,
        wind: reader.float()?,
        gravity: reader.float()?,
        emit_color_map: reader.u64()?,
        force_map: reader.u64()?,
        map_repulse_strength: reader.float()?,
    })
}

fn read_sprite(reader: &mut Reader<'_>) -> Result<Sprite, Error> {
    Ok(Sprite {
        flags: reader.u32()?,
        words: [reader.u32()?, reader.u32()?],
        value: reader.float()?,
        short: reader.u16()?,
        curve: curve(reader)?,
        color: color_curve(reader)?,
        second_curve: curve(reader)?,
        scalars: reader.floats()?,
        vectors: [reader.floats_le()?, reader.floats_le()?],
        parameters: reader.floats()?,
        draw: read_draw(reader)?,
        trailing: reader.u8()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Big-endian scalars and little-endian vectors, as in the binary.
    #[derive(Default)]
    struct Row(Vec<u8>);

    impl Row {
        fn u8(mut self, value: u8) -> Self {
            self.0.push(value);
            self
        }
        fn u16(mut self, value: u16) -> Self {
            self.0.extend(value.to_be_bytes());
            self
        }
        fn u32(mut self, value: u32) -> Self {
            self.0.extend(value.to_be_bytes());
            self
        }
        fn u64(mut self, value: u64) -> Self {
            self.0.extend(value.to_be_bytes());
            self
        }
        fn f(mut self, value: f32) -> Self {
            self.0.extend(value.to_be_bytes());
            self
        }
        fn fs(self, count: usize, value: f32) -> Self {
            (0..count).fold(self, |row, _| row.f(value))
        }
        fn le(mut self, count: usize, value: f32) -> Self {
            for _ in 0..count {
                self.0.extend(value.to_le_bytes());
            }
            self
        }
        fn text(mut self, value: &str) -> Self {
            self.0.extend(value.as_bytes());
            self.0.push(0);
            self
        }
        /// A one-entry scalar curve.
        fn curve(self, value: f32) -> Self {
            self.u32(1).f(value)
        }
        /// A one-entry color curve.
        fn colors(self, value: f32) -> Self {
            self.u32(1).le(3, value)
        }
        fn emit(self, torus: bool) -> Self {
            let row = self
                .le(2, 1.0)
                .f(0.5)
                .le(4, 0.0)
                .le(6, 0.25)
                .le(2, 2.0)
                .le(6, 0.5);
            if torus {
                row.f(0.1)
            } else {
                row
            }
        }
        fn draw(self, instance: u64) -> Self {
            self.u64(instance)
                .u8(1)
                .u8(0)
                .u8(2)
                .u8(0)
                .u16(3)
                .f(0.0)
                .u64(0)
        }
        fn surface(self) -> Self {
            self.u32(1)
                .u64(2)
                .fs(5, 0.5)
                .text("hit")
                .text("death")
                .u32(1)
                .le(3, 1.0)
        }
        fn environment(self) -> Self {
            self.u32(1)
                .f(2.0)
                .le(6, 0.0)
                .u8(1)
                .u8(2)
                .u8(3)
                .u8(4)
                .colors(1.0)
                .curve(1.0)
                .u32(1)
                .surface()
                .fs(7, 0.0)
                .le(2, 5.0)
                .u64(7)
                .u64(8)
                .u64(9)
        }
        fn random_walk(self) -> Self {
            self.le(4, 1.0).fs(3, 0.0).curve(0.5).u8(1)
        }
        fn path(self) -> Self {
            self.u32(1).le(6, 1.0).f(2.0)
        }
    }

    /// Checks the typed reader, the row-length walker and every truncation.
    fn read(kind: u16, version: u16, row: Row) -> Component {
        let data = row.0;
        let mut walker = Reader::new(&data);
        skip_effect_row(&mut walker, kind, version).expect("walker");
        assert_eq!(walker.offset, data.len(), "walker length of kind {kind}");
        for end in 0..data.len() {
            assert!(
                read_component(kind, version, &data[..end]).is_err(),
                "{kind} {end}"
            );
        }
        let mut longer = data.clone();
        longer.push(0);
        assert_eq!(
            read_component(kind, version, &longer),
            Err(Error::Invalid("component row length"))
        );
        read_component(kind, version, &data).expect("component")
    }

    fn particle_head(row: Row) -> Row {
        row.u32(1)
            .emit(true)
            .curve(1.0)
            .f(1.0)
            .u16(2)
            .f(1.0)
            .curve(1.0)
            .f(0.0)
            .curve(1.0)
            .fs(3, 0.0)
            .curve(0.0)
            .curve(1.0)
            .f(0.0)
            .colors(1.0)
            .le(3, 0.0)
            .draw(0xAB)
            .u8(0)
            .u8(0)
            .u8(1)
            .u8(1)
            .u8(0)
            .f(1.0)
            .u8(0)
            .u8(1)
            .u8(0)
            .le(3, 0.0)
            .fs(3, 0.0)
            .le(3, 0.0)
            .fs(3, 0.0)
    }

    #[test]
    fn reads_a_full_particle_row() {
        let row = particle_head(Row::default())
            .environment()
            .random_walk()
            .le(3, 0.0)
            .curve(1.0)
            .f(2.0)
            .f(3.0)
            .path()
            .le(3, 0.0)
            .u32(1)
            .le(3, 4.0)
            .u8(5)
            .f(6.0)
            .f(7.0);
        let Component::Particle(particle) = read(1, 5, row) else {
            panic!("kind")
        };
        assert_eq!(particle.emitter.draw.primary, 0xAB);
        assert_eq!(particle.environment.bloom, [1, 2, 3, 4]);
        assert_eq!(particle.environment.surfaces[0].death_effect, "death");
        assert_eq!(particle.environment.emit_color_map, 9);
        assert_eq!(particle.attractor.kill_range, 3.0);
        assert_eq!(particle.path[0].time, 2.0);
        assert_eq!(particle.extra_points, [[4.0; 3]]);
        assert_eq!(
            (
                particle.extra_byte,
                particle.extra_float,
                particle.uniform_scale
            ),
            (5, 6.0, 7.0)
        );
    }

    #[test]
    fn reads_a_metaparticle_with_its_child_visual_names() {
        let row = Row::default()
            .u64(0x10)
            .emit(true)
            .curve(4.0)
            .f(1.0)
            .u32(2)
            .curve(1.0)
            .f(0.0)
            .curve(0.1)
            .curve(0.2)
            .curve(0.3)
            .fs(3, 0.0)
            .f(1.0)
            .f(2.0)
            .f(3.0)
            .colors(1.0)
            .le(3, 0.0)
            .curve(1.0)
            .f(0.0)
            .text("butterflyWings")
            .text("")
            .u8(2)
            .le(6, 0.0)
            .fs(3, 0.0)
            .le(3, 0.0)
            .fs(2, 0.0)
            .environment()
            .random_walk()
            .random_walk()
            .le(3, 0.0)
            .fs(3, 0.0)
            .le(3, 1.0)
            .curve(1.0)
            .f(1.0)
            .f(0.5)
            .path()
            .f(9.0);
        let Component::Metaparticle(meta) = read(2, 1, row) else {
            panic!("kind")
        };
        assert_eq!(meta.flags, 0x10);
        assert_eq!(meta.emit.torus_width, Some(0.1));
        assert_eq!(meta.rate, [4.0]);
        assert_eq!(meta.rate_cycles, 2);
        assert_eq!(meta.orientation_offset, [1.0, 2.0, 3.0]);
        assert_eq!(meta.component, "butterflyWings");
        assert_eq!(meta.death_component, "");
        assert_eq!(meta.align_mode, 2);
        assert_eq!(meta.random_walks[1].loop_type, 1);
        assert_eq!(meta.attractor_origin, [1.0; 3]);
        assert_eq!(meta.tractor_reset_speed, 9.0);
    }

    #[test]
    fn reads_sequence_elements_in_order() {
        let row = Row::default()
            .u32(2)
            .le(2, 0.0)
            .text("first")
            .le(2, 1.5)
            .text("second")
            .u32(3);
        let Component::Sequence(sequence) = read(4, 1, row) else {
            panic!("kind")
        };
        assert_eq!(sequence.flags, 3);
        assert_eq!(sequence.elements[1].effect, "second");
        assert_eq!(sequence.elements[1].time_range, [1.5, 1.5]);
    }

    #[test]
    fn reads_small_component_kinds() {
        let decal = Row::default()
            .u32(1)
            .u64(0xDD)
            .u8(1)
            .u32(2)
            .u8(3)
            .f(4.0)
            .curve(0.0)
            .curve(1.0)
            .curve(1.0)
            .colors(1.0)
            .curve(1.0)
            .fs(4, 0.0)
            .le(2, 0.5)
            .u64(5)
            .u8(6);
        let Component::Decal(decal) = read(3, 2, decal) else {
            panic!("decal")
        };
        assert_eq!(
            (decal.texture, decal.unknown, decal.trailing),
            (0xDD, (1, 2, 3), 6)
        );

        let sound = Row::default().u32(1).u64(0x7C).fs(3, 1.0);
        assert!(matches!(read(5, 1, sound), Component::Sound(s) if s.sound_id == 0x7C));

        let shake = Row::default()
            .f(1.0)
            .f(0.5)
            .curve(1.0)
            .curve(2.0)
            .f(1.0)
            .u8(4)
            .f(3.0);
        assert!(
            matches!(read(6, 1, shake), Component::Shake(s) if s.base_table == 4 && s.falloff == 3.0)
        );

        let mut camera = Row::default().u32(1).u16(2).f(3.0);
        for value in 0..7 {
            camera = camera.curve(value as f32);
        }
        let Component::Camera(camera) = read(7, 1, camera.u64(8).u16(9)) else {
            panic!("camera")
        };
        assert_eq!(
            (camera.far_clip[0], camera.camera, camera.cubemap),
            (6.0, 8, 9)
        );

        let model = Row::default()
            .u32(1)
            .u64(0xEE)
            .f(1.0)
            .le(3, 1.0)
            .f(1.0)
            .u32(1)
            .le(2, 1.0)
            .curve(0.5)
            .f(0.0)
            .f(1.0)
            .u8(3)
            .u8(4)
            .u64(0xFF)
            .u8(5);
        let Component::Model(model) = read(8, 1, model) else {
            panic!("model")
        };
        assert_eq!(model.animations[0].mode, 4);
        assert_eq!(
            (model.model, model.material, model.override_set),
            (0xEE, 0xFF, 5)
        );

        let game = Row::default()
            .u32(1)
            .u32(2)
            .u32(3)
            .u32(4)
            .u32(5)
            .u32(6)
            .text("msg")
            .f(7.0);
        assert!(
            matches!(read(11, 1, game), Component::Game(g) if g.data == [3, 4, 5, 6] && g.text == "msg")
        );
    }

    #[test]
    fn reads_screen_filters_and_parameters() {
        let row = Row::default()
            .u8(1)
            .u32(2)
            .colors(1.0)
            .curve(1.0)
            .curve(1.0)
            .fs(4, 0.0)
            .u64(0x55)
            .u32(1)
            .u8(1)
            .u8(2)
            .u64(3)
            .u32(2)
            .u8(4)
            .u8(5)
            .u32(1)
            .u32(1)
            .u32(256)
            .curve(1.0)
            .u32(1)
            .le(3, 1.0)
            .u32(1)
            .le(2, 1.0)
            .u32(1)
            .u32(0x99);
        let Component::Screen(screen) = read(9, 1, row) else {
            panic!("kind")
        };
        assert_eq!(screen.filters[0].parameters, [4, 5]);
        assert_eq!(screen.temporary_buffers, [[1, 256]]);
        assert_eq!(screen.resource_parameters, [0x99]);
    }

    #[test]
    fn reads_drawn_component_kinds() {
        let fast = Row::default()
            .u32(1)
            .emit(false)
            .curve(1.0)
            .f(1.0)
            .u16(2)
            .f(1.0)
            .curve(1.0)
            .colors(1.0)
            .curve(1.0)
            .draw(0x11)
            .u8(1)
            .le(3, 0.0)
            .fs(3, 0.0)
            .le(3, 0.0)
            .f(0.5);
        let Component::FastParticle(fast) = read(12, 1, fast) else {
            panic!("fast")
        };
        assert_eq!(
            (fast.emit.torus_width, fast.draw.primary, fast.drag),
            (None, 0x11, 0.5)
        );

        let distribute = Row::default()
            .u32(1)
            .u32(10)
            .text("leaf")
            .u32(0)
            .u8(2)
            .f(3.0)
            .u16(0)
            .f(1.0)
            .le(12, 0.0)
            .curve(1.0)
            .f(0.0)
            .curve(0.0)
            .curve(0.0)
            .curve(0.0)
            .fs(6, 0.0)
            .colors(1.0)
            .le(3, 0.0)
            .curve(1.0)
            .f(0.0)
            .u32(1)
            .surface()
            .u64(1)
            .u64(2)
            .u64(3)
            .le(2, 0.0)
            .draw(0x22)
            .u8(4)
            .u32(5);
        let Component::Distribute(distribute) = read(13, 1, distribute) else {
            panic!("distribute")
        };
        assert_eq!(
            (distribute.density, distribute.component.as_str()),
            (10, "leaf")
        );
        assert_eq!((distribute.draw.primary, distribute.message), (0x22, 5));

        let mut ribbon = Row::default()
            .u32(1)
            .le(2, 1.0)
            .curve(1.0)
            .curve(1.0)
            .fs(3, 0.0);
        for color in [true, false, true, false, true, false, false, false] {
            ribbon = if color {
                ribbon.colors(1.0)
            } else {
                ribbon.curve(1.0)
            };
        }
        let ribbon = ribbon
            .u32(8)
            .f(0.5)
            .draw(0x33)
            .u32(1)
            .fs(2, 0.0)
            .f(2.0)
            .le(3, 0.0)
            .fs(2, 0.0)
            .u64(1)
            .u64(2)
            .f(3.0);
        let Component::Ribbon(ribbon) = read(14, 2, ribbon) else {
            panic!("ribbon")
        };
        assert_eq!((ribbon.segment_count, ribbon.uv_repeat), (8, 2.0));
        assert_eq!((ribbon.force_map, ribbon.map_repulse_strength), (2, 3.0));

        let sprite = Row::default()
            .u32(1)
            .u32(2)
            .u32(3)
            .f(4.0)
            .u16(5)
            .curve(1.0)
            .colors(1.0)
            .curve(1.0)
            .fs(4, 0.5)
            .le(3, -2.)
            .le(3, 3.)
            .fs(15, 0.25)
            .draw(0x44)
            .u8(6);
        let Component::Sprite(sprite) = read(15, 2, sprite) else {
            panic!("sprite")
        };
        assert_eq!(
            (sprite.words, sprite.short, sprite.trailing),
            ([2, 3], 5, 6)
        );
        assert_eq!(sprite.scalars, [0.5; 4]);
        assert_eq!(sprite.vectors, [[-2.; 3], [3.; 3]]);
        assert_eq!(sprite.parameters, [0.25; 15]);
    }

    #[test]
    fn rejects_unknown_sections() {
        assert_eq!(
            read_component(10, 1, &[]),
            Err(Error::Unsupported("component section"))
        );
    }
}
