//! Selected particle effects from the installed Swarm binary.

use std::{
    collections::{HashMap, HashSet},
    ops::Deref,
};

use oh_dbpf::Tgi;
use thiserror::Error;

mod components;

pub use components::*;

/// Primary Swarm binary resource used by the PC installation.
pub const RESOURCE_KEY: Tgi = Tgi {
    type_id: 0xea51_18b0,
    group: 0x0051_185b,
    instance: 0xae18_59fa_de0a_9056,
};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("truncated Swarm data at {0}")]
    Truncated(usize),
    #[error("unsupported Swarm {0} version or record")]
    Unsupported(&'static str),
    #[error("invalid Swarm {0}")]
    Invalid(&'static str),
}

/// One authored visual effect and its referenced Swarm records.
#[derive(Debug, PartialEq)]
pub struct ParticleEffect {
    pub flags: u32,
    pub seed: u32,
    /// The least and the greatest size on the screen. Zero without the flag.
    pub screen_size_range: [f32; 2],
    pub lod_distances: Vec<f32>,
    pub extended_lod_weights: [f32; 3],
    /// Direct particle instances of the root visual, for particle-only consumers.
    pub components: Vec<ParticleComponent>,
    /// Root commands in authored order, including sound and child visuals.
    pub commands: Vec<VisualCommand>,
    /// Graph-wide emitter rows, addressed by `CommandTarget::Particle`.
    pub emitters: Vec<ParticleRecord>,
    /// Graph-wide sounds, addressed by `CommandTarget::Sound`.
    pub sounds: Vec<SoundEffect>,
    /// Graph-wide child visuals, addressed by `CommandTarget::Visual`.
    pub subvisuals: Vec<VisualNode>,
    /// Graph-wide metaparticle records, addressed by `CommandTarget::Metaparticle`.
    pub metaparticles: Vec<Metaparticle>,
    /// Graph-wide sequence records, addressed by `CommandTarget::Sequence`.
    pub sequences: Vec<Sequence>,
    /// Model instances attached to the visual transform, independent of emitters.
    pub models: Vec<Model>,
    /// Trail descriptors referenced by this visual and its nested commands.
    pub ribbons: Vec<Ribbon>,
    /// Kind 15 strips between the source and a separately positioned target.
    pub beams: Vec<Sprite>,
    /// Kind 3 pictures on the ground of a lot.
    pub decals: Vec<Decal>,
}

/// An authored instance of a particle emitter.
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleComponent {
    pub emitter: usize,
    pub placement: ComponentPlacement,
}

impl Deref for ParticleComponent {
    type Target = ComponentPlacement;

    fn deref(&self) -> &Self::Target {
        &self.placement
    }
}

/// Local transform and selection controls shared by all visual command kinds.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentPlacement {
    pub flags: u32,
    pub transform_flags: u16,
    pub scale: f32,
    pub orientation: [[f32; 3]; 3],
    pub position: [f32; 3],
    pub lod: [u8; 2],
    /// For each LOD, the emit, size and alpha multipliers.
    pub lod_scales: Vec<[f32; 3]>,
    pub emit_scale: [f32; 2],
    pub size_scale: [f32; 2],
    pub alpha_scale: [f32; 2],
    pub app_flags: u32,
    pub app_flags_mask: u32,
    pub selection_group: u16,
    pub selection_chance: u16,
    pub time_scale: f32,
    pub options: [u8; 2],
}

/// One command in a visual's authored order.
#[derive(Debug, PartialEq)]
pub struct VisualCommand {
    pub placement: ComponentPlacement,
    pub target: CommandTarget,
}

/// The table and graph-wide index referenced by a visual command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandTarget {
    Particle(usize),
    Sound(usize),
    Visual(usize),
    Metaparticle(usize),
    Sequence(usize),
    Model(usize),
    Ribbon(usize),
    Beam(usize),
    Decal(usize),
}

/// A complete child visual with independent LOD and clock inputs.
#[derive(Debug, PartialEq)]
pub struct VisualNode {
    pub flags: u32,
    pub seed: u32,
    /// The least and the greatest size on the screen. Zero without the flag.
    pub screen_size_range: [f32; 2],
    pub lod_distances: Vec<f32>,
    pub extended_lod_weights: [f32; 3],
    pub commands: Vec<VisualCommand>,
}

/// One v1 Swarm audio command record, including its authored playback flags.
#[derive(Debug, PartialEq)]
pub struct SoundEffect {
    pub flags: u32,
    pub sound_id: u64,
    pub location_update_delta: f32,
    pub play_time: f32,
    pub volume: f32,
}

/// Authored emission and appearance parameters.
#[derive(Debug, PartialEq)]
pub struct ParticleEmitter {
    pub flags: u32,
    pub lifetime: [f32; 2],
    pub preroll: f32,
    pub emit_delay: [f32; 2],
    pub emit_retrigger: [f32; 2],
    pub emit_direction: [[f32; 3]; 2],
    pub emit_speed: [f32; 2],
    pub emit_volume: [[f32; 3]; 2],
    pub emit_torus_width: f32,
    pub rate: Vec<f32>,
    pub rate_period: f32,
    pub rate_cycles: u16,
    pub rate_speed_scale: f32,
    pub size: Vec<f32>,
    pub size_variation: f32,
    pub aspect: Vec<f32>,
    pub aspect_variation: f32,
    pub rotation_variation: f32,
    pub rotation_offset: f32,
    pub rotation: Vec<f32>,
    pub alpha: Vec<f32>,
    pub alpha_variation: f32,
    pub color: Vec<[f32; 3]>,
    pub color_variation: [f32; 3],
    pub draw: ParticleDraw,
    pub physics_type: u8,
    pub override_set: u8,
    pub texture_tiles: [u8; 2],
    pub align_mode: u8,
    pub frame_speed: f32,
    pub first_frame: u8,
    pub frame_count: u8,
    pub frame_random: u8,
    pub directional_force: [f32; 3],
    pub wind: f32,
    pub gravity: f32,
    pub radial_force: f32,
    pub radial_force_location: [f32; 3],
    pub drag: f32,
    pub velocity_stretch: f32,
    pub screw_rate: f32,
}

/// Swarm draw reference. Both resource instances retain their on-disk values.
#[derive(Debug, PartialEq)]
pub struct ParticleDraw {
    pub primary: u64,
    pub secondary: u64,
    pub format: u8,
    pub mode: u8,
    pub mode_word: Option<u32>,
    pub mode_byte: Option<u8>,
    pub flags: u16,
    pub buffer: u8,
    pub layer: i16,
    pub sort_offset: f32,
}

/// The rows of a Swarm library and the names of its visuals.
///
/// All directory and row boundaries come from the binary. Reading them once
/// serves any number of visuals.
pub struct Library<'a> {
    particles: Vec<&'a [u8]>,
    sounds: Vec<&'a [u8]>,
    metaparticles: Vec<&'a [u8]>,
    sequences: Vec<&'a [u8]>,
    models: Vec<&'a [u8]>,
    ribbons: Vec<&'a [u8]>,
    beams: Vec<&'a [u8]>,
    decals: Vec<&'a [u8]>,
    visuals: Vec<&'a [u8]>,
    names: Vec<(&'a [u8], u32)>,
}

/// Looks up a named visual and resolves particle, sound and child visual commands.
///
/// Unsupported component types in the selected visual return an error.
pub fn particle_effect(input: &[u8], name: &str) -> Result<Option<ParticleEffect>, Error> {
    Library::read(input)?.effect(name)
}

impl<'a> Library<'a> {
    pub fn read(input: &'a [u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(input);
        if reader.u16()? != 2 {
            return Err(Error::Unsupported("binary"));
        }
        let mut particles = Vec::new();
        let mut sounds = Vec::new();
        let mut metaparticles = Vec::new();
        let mut sequences = Vec::new();
        let mut models = Vec::new();
        let mut ribbons = Vec::new();
        let mut beams = Vec::new();
        let mut decals = Vec::new();
        let mut particle_version = None;
        let mut sound_version = None;
        loop {
            let kind = reader.u16()?;
            if kind == u16::MAX {
                break;
            }
            let version = reader.u16()?;
            let count = reader.count()?;
            if kind == 1 {
                if particle_version.replace(version).is_some() {
                    return Err(Error::Invalid("duplicate particle section"));
                }
                if version != 5 {
                    return Err(Error::Unsupported("particle"));
                }
            }
            if kind == 5 {
                if sound_version.replace(version).is_some() {
                    return Err(Error::Invalid("duplicate sound section"));
                }
                if version != 1 {
                    return Err(Error::Unsupported("sound"));
                }
            }
            if (kind == 2 || kind == 4) && version != 1 {
                return Err(Error::Unsupported("metaparticle or sequence"));
            }
            for _ in 0..count {
                let start = reader.offset;
                skip_effect_row(&mut reader, kind, version)?;
                if kind == 1 {
                    particles.push(&input[start..reader.offset]);
                }
                if kind == 5 {
                    sounds.push(&input[start..reader.offset]);
                }
                if kind == 2 {
                    metaparticles.push(&input[start..reader.offset]);
                }
                if kind == 4 {
                    sequences.push(&input[start..reader.offset]);
                }
                if kind == 8 {
                    models.push(&input[start..reader.offset]);
                }
                if kind == 14 {
                    ribbons.push(&input[start..reader.offset]);
                }
                if kind == 15 {
                    beams.push(&input[start..reader.offset]);
                }
                if kind == 3 {
                    decals.push(&input[start..reader.offset]);
                }
            }
        }
        skip_resources(&mut reader)?;

        let visual_version = reader.u16()?;
        if visual_version != 2 {
            return Err(Error::Unsupported("visual"));
        }
        let visuals = visual_rows(&mut reader)?;
        let mut names = Vec::new();
        loop {
            let index = reader.u32()?;
            if index == u32::MAX {
                break;
            }
            names.push((reader.string()?, index));
        }
        if reader.offset != input.len() {
            return Err(Error::Invalid("bytes after name table"));
        }
        Ok(Self {
            particles,
            sounds,
            metaparticles,
            sequences,
            models,
            ribbons,
            beams,
            decals,
            visuals,
            names,
        })
    }

    /// The name of every visual, in the order of the name table.
    pub fn names(&self) -> impl Iterator<Item = std::borrow::Cow<'a, str>> + '_ {
        self.names
            .iter()
            .map(|(name, _)| String::from_utf8_lossy(name))
    }

    /// The visual with this name, compared without regard to ASCII case.
    pub fn effect(&self, name: &str) -> Result<Option<ParticleEffect>, Error> {
        let mut found = self
            .names
            .iter()
            .filter(|(entry, _)| entry.eq_ignore_ascii_case(name.as_bytes()));
        let Some((_, index)) = found.next() else {
            return Ok(None);
        };
        if found.next().is_some() {
            return Err(Error::Invalid("duplicate visual name"));
        }
        VisualGraphReader {
            particles: &self.particles,
            sound_rows: &self.sounds,
            visual_rows: &self.visuals,
            meta_rows: &self.metaparticles,
            sequence_rows: &self.sequences,
            model_rows: &self.models,
            ribbon_rows: &self.ribbons,
            beam_rows: &self.beams,
            decal_rows: &self.decals,
            emitters: Vec::new(),
            sounds: Vec::new(),
            subvisuals: Vec::new(),
            metaparticles: Vec::new(),
            sequences: Vec::new(),
            models: Vec::new(),
            ribbons: Vec::new(),
            beams: Vec::new(),
            decals: Vec::new(),
            particle_indices: HashMap::new(),
            sound_indices: HashMap::new(),
            meta_indices: HashMap::new(),
            sequence_indices: HashMap::new(),
            model_indices: HashMap::new(),
            ribbon_indices: HashMap::new(),
            beam_indices: HashMap::new(),
            decal_indices: HashMap::new(),
            visual_indices: HashMap::new(),
            visiting: HashSet::new(),
        }
        .read(*index as usize)
        .map(Some)
    }
}

/// Reads the visual rows and the index of their identifiers after them.
fn visual_rows<'a>(reader: &mut Reader<'a>) -> Result<Vec<&'a [u8]>, Error> {
    let input = reader.data;
    let mut visuals = Vec::new();
    for _ in 0..reader.count()? {
        let start = reader.offset;
        reader.skip(25)?;
        reader.list(4)?;
        reader.skip(16)?;
        let components = reader.count()?;
        for _ in 0..components {
            reader.skip(61)?;
            reader.list(12)?;
            reader.skip(46)?;
        }
        visuals.push(&input[start..reader.offset]);
    }
    while reader.u32()? != u32::MAX {
        reader.skip(8)?;
    }
    Ok(visuals)
}

fn skip_effect_row(reader: &mut Reader<'_>, kind: u16, version: u16) -> Result<(), Error> {
    match (kind, version) {
        (1, 5) => {
            reader.skip(92)?;
            reader.list(4)?;
            reader.skip(10)?;
            reader.list(4)?;
            reader.skip(4)?;
            reader.list(4)?;
            reader.skip(12)?;
            reader.list(4)?;
            reader.list(4)?;
            reader.skip(4)?;
            reader.list(12)?;
            reader.skip(12)?;
            skip_draw(reader, version)?;
            reader.skip(60)?;
            skip_environment(reader)?;
            skip_random_walk(reader)?;
            reader.skip(12)?;
            skip_attractor(reader)?;
            reader.list(28)?;
            reader.skip(12)?;
            reader.list(12)?;
            reader.skip(9)
        }
        (2, 1) => {
            reader.skip(96)?;
            reader.list(4)?;
            reader.skip(8)?;
            reader.list(4)?;
            reader.skip(4)?;
            for _ in 0..3 {
                reader.list(4)?;
            }
            reader.skip(24)?;
            reader.list(12)?;
            reader.skip(12)?;
            reader.list(4)?;
            reader.skip(4)?;
            reader.string()?;
            reader.string()?;
            reader.skip(57)?;
            skip_environment(reader)?;
            skip_random_walk(reader)?;
            skip_random_walk(reader)?;
            reader.skip(36)?;
            skip_attractor(reader)?;
            reader.list(28)?;
            reader.skip(4)
        }
        (3, 2) => {
            reader.skip(22)?;
            for width in [4, 4, 4, 12, 4] {
                reader.list(width)?;
            }
            reader.skip(33)
        }
        (4, 1) => {
            reader.records(|reader| {
                reader.skip(8)?;
                reader.string()?;
                Ok(())
            })?;
            reader.skip(4)
        }
        (5, 1) => reader.skip(24),
        (6, 1) => {
            reader.skip(8)?;
            reader.list(4)?;
            reader.list(4)?;
            reader.skip(9)
        }
        (7, 1) => {
            reader.skip(10)?;
            for _ in 0..7 {
                reader.list(4)?;
            }
            reader.skip(10)
        }
        (8, 1) => {
            reader.skip(32)?;
            reader.records(|reader| {
                reader.skip(8)?;
                reader.list(4)?;
                reader.skip(10)
            })?;
            reader.skip(9)
        }
        (9, 1) => {
            reader.skip(5)?;
            for width in [12, 4, 4] {
                reader.list(width)?;
            }
            reader.skip(24)?;
            reader.records(|reader| {
                reader.skip(10)?;
                reader.list(1)
            })?;
            for width in [8, 4, 12, 8, 4] {
                reader.list(width)?;
            }
            Ok(())
        }
        (0x0b, 1) => {
            reader.skip(24)?;
            reader.string()?;
            reader.skip(4)
        }
        (0x0c, 1) => {
            reader.skip(88)?;
            reader.list(4)?;
            reader.skip(10)?;
            for width in [4, 12, 4] {
                reader.list(width)?;
            }
            skip_draw(reader, version)?;
            reader.skip(41)
        }
        (0x0d, 1) => {
            reader.skip(8)?;
            reader.string()?;
            reader.skip(63)?;
            reader.list(4)?;
            reader.skip(4)?;
            for _ in 0..3 {
                reader.list(4)?;
            }
            reader.skip(24)?;
            reader.list(12)?;
            reader.skip(12)?;
            reader.list(4)?;
            reader.skip(4)?;
            reader.records(skip_surface)?;
            reader.skip(32)?;
            skip_draw(reader, version)?;
            reader.skip(5)
        }
        (0x0e, 2) => {
            reader.skip(12)?;
            reader.list(4)?;
            reader.list(4)?;
            reader.skip(12)?;
            for width in [12, 4, 12, 4, 12, 4, 4, 4] {
                reader.list(width)?;
            }
            reader.skip(8)?;
            skip_draw(reader, version)?;
            reader.skip(56)
        }
        (0x0f, 2) => {
            reader.skip(18)?;
            for width in [4, 12, 4] {
                reader.list(width)?;
            }
            reader.skip(100)?;
            skip_draw(reader, version)?;
            reader.skip(1)
        }
        _ => Err(Error::Unsupported("component section")),
    }
}

fn skip_draw(reader: &mut Reader<'_>, version: u16) -> Result<(), Error> {
    reader.skip(9)?;
    let mode = reader.u8()?;
    reader.skip(
        16 + usize::from(version >= 6)
            + 4 * usize::from(mode & 0x80 != 0)
            + usize::from(mode & 0x40 != 0),
    )
}

fn skip_environment(reader: &mut Reader<'_>) -> Result<(), Error> {
    reader.list(28)?;
    reader.skip(4)?;
    reader.list(12)?;
    reader.list(4)?;
    reader.records(skip_surface)?;
    reader.skip(60)
}

fn skip_surface(reader: &mut Reader<'_>) -> Result<(), Error> {
    reader.skip(32)?;
    reader.string()?;
    reader.string()?;
    reader.list(12)
}

fn skip_random_walk(reader: &mut Reader<'_>) -> Result<(), Error> {
    reader.skip(28)?;
    reader.list(4)?;
    reader.skip(1)
}

fn skip_attractor(reader: &mut Reader<'_>) -> Result<(), Error> {
    reader.list(4)?;
    reader.skip(8)
}

fn skip_resources(reader: &mut Reader<'_>) -> Result<(), Error> {
    loop {
        let kind = reader.u16()?;
        if kind == u16::MAX {
            return Ok(());
        }
        let version = reader.u16()?;
        let count = reader.count()?;
        for _ in 0..count {
            match (kind, version) {
                (0, 0) => reader.skip(135)?,
                (1, 0) => {
                    reader.skip(16)?;
                    reader.records(|reader| {
                        reader.skip(8)?;
                        match reader.u8()? {
                            0 | 1 => reader.skip(4),
                            2 => reader.skip(1),
                            3 | 4 => reader.list(4),
                            5 => reader.list(1),
                            6 => reader.skip(8),
                            _ => Err(Error::Unsupported("material property")),
                        }
                    })?;
                }
                _ => return Err(Error::Unsupported("resource section")),
            }
        }
    }
}

struct VisualGraphReader<'a> {
    particles: &'a [&'a [u8]],
    sound_rows: &'a [&'a [u8]],
    visual_rows: &'a [&'a [u8]],
    meta_rows: &'a [&'a [u8]],
    sequence_rows: &'a [&'a [u8]],
    model_rows: &'a [&'a [u8]],
    ribbon_rows: &'a [&'a [u8]],
    beam_rows: &'a [&'a [u8]],
    decal_rows: &'a [&'a [u8]],
    emitters: Vec<ParticleRecord>,
    sounds: Vec<SoundEffect>,
    subvisuals: Vec<VisualNode>,
    metaparticles: Vec<Metaparticle>,
    sequences: Vec<Sequence>,
    models: Vec<Model>,
    ribbons: Vec<Ribbon>,
    beams: Vec<Sprite>,
    decals: Vec<Decal>,
    particle_indices: HashMap<usize, usize>,
    sound_indices: HashMap<usize, usize>,
    meta_indices: HashMap<usize, usize>,
    sequence_indices: HashMap<usize, usize>,
    model_indices: HashMap<usize, usize>,
    ribbon_indices: HashMap<usize, usize>,
    beam_indices: HashMap<usize, usize>,
    decal_indices: HashMap<usize, usize>,
    visual_indices: HashMap<usize, usize>,
    visiting: HashSet<usize>,
}

impl VisualGraphReader<'_> {
    fn read(mut self, index: usize) -> Result<ParticleEffect, Error> {
        let root = self.read_node(index)?;
        let components = root
            .commands
            .iter()
            .filter_map(|command| {
                if let CommandTarget::Particle(emitter) = command.target {
                    Some(ParticleComponent {
                        emitter,
                        placement: command.placement.clone(),
                    })
                } else {
                    None
                }
            })
            .collect();

        Ok(ParticleEffect {
            flags: root.flags,
            seed: root.seed,
            screen_size_range: root.screen_size_range,
            lod_distances: root.lod_distances,
            extended_lod_weights: root.extended_lod_weights,
            components,
            commands: root.commands,
            emitters: self.emitters,
            sounds: self.sounds,
            subvisuals: self.subvisuals,
            metaparticles: self.metaparticles,
            sequences: self.sequences,
            models: self.models,
            ribbons: self.ribbons,
            beams: self.beams,
            decals: self.decals,
        })
    }

    fn read_node(&mut self, index: usize) -> Result<VisualNode, Error> {
        // Independent of row count, limit recursion for malformed inputs.
        if self.visiting.len() == 128 {
            return Err(Error::Unsupported("visual nesting depth"));
        }
        if !self.visiting.insert(index) {
            return Err(Error::Invalid("recursive visual index"));
        }
        let data = self
            .visual_rows
            .get(index)
            .ok_or(Error::Invalid("visual index"))?;
        let mut reader = Reader::new(data);
        let flags = reader.u32()?;
        reader.skip(8)?;
        let screen_size_range = reader.floats_le()?;
        reader.skip(5)?;
        let lod_distances = reader.values(4, Reader::float)?;
        let extended_lod_weights = reader.floats_le()?;
        let seed = reader.u32()?;
        let count = reader.count()?;
        let mut commands = Vec::new();
        for _ in 0..count {
            let kind = reader.u8()?;
            let flags = reader.u32()?;
            let transform_flags = reader.u16()?;
            let scale = reader.float()?;
            let orientation = [
                reader.floats_le()?,
                reader.floats_le()?,
                reader.floats_le()?,
            ];
            let position = reader.floats_le()?;
            let lod = reader.bytes()?;
            let lod_scales = reader.values(12, Reader::floats)?;
            let emit_scale = reader.floats()?;
            let size_scale = reader.floats()?;
            let alpha_scale = reader.floats()?;
            let app_flags = reader.u32()?;
            let app_flags_mask = reader.u32()?;
            let selection_group = reader.u16()?;
            let selection_chance = reader.u16()?;
            let time_scale = reader.float()?;
            let target_index = reader.count()?;
            let options = reader.bytes()?;
            let target = self.target(kind, target_index)?;
            commands.push(VisualCommand {
                placement: ComponentPlacement {
                    flags,
                    transform_flags,
                    scale,
                    orientation,
                    position,
                    lod,
                    lod_scales,
                    emit_scale,
                    size_scale,
                    alpha_scale,
                    app_flags,
                    app_flags_mask,
                    selection_group,
                    selection_chance,
                    time_scale,
                    options,
                },
                target,
            });
        }
        self.visiting.remove(&index);
        Ok(VisualNode {
            flags,
            seed,
            screen_size_range,
            lod_distances,
            extended_lod_weights,
            commands,
        })
    }

    fn target(&mut self, kind: u8, index: usize) -> Result<CommandTarget, Error> {
        use std::collections::hash_map::Entry;

        match kind {
            0 => {
                if let Some(&id) = self.visual_indices.get(&index) {
                    return Ok(CommandTarget::Visual(id));
                }
                let child = self.read_node(index)?;
                let id = self.subvisuals.len();
                self.subvisuals.push(child);
                self.visual_indices.insert(index, id);
                Ok(CommandTarget::Visual(id))
            }
            1 => {
                let id = match self.particle_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .particles
                            .get(index)
                            .ok_or(Error::Invalid("particle index"))?;
                        let id = self.emitters.len();
                        self.emitters.push(read_particle(data)?);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Particle(id))
            }
            5 => {
                let id = match self.sound_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .sound_rows
                            .get(index)
                            .ok_or(Error::Invalid("sound index"))?;
                        let mut reader = Reader::new(data);
                        let id = self.sounds.len();
                        self.sounds.push(SoundEffect {
                            flags: reader.u32()?,
                            sound_id: reader.u64()?,
                            location_update_delta: reader.float()?,
                            play_time: reader.float()?,
                            volume: reader.float()?,
                        });
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Sound(id))
            }
            2 => {
                let id = match self.meta_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .meta_rows
                            .get(index)
                            .ok_or(Error::Invalid("metaparticle index"))?;
                        let Component::Metaparticle(row) = read_component(2, 1, data)? else {
                            return Err(Error::Invalid("metaparticle row"));
                        };
                        let id = self.metaparticles.len();
                        self.metaparticles.push(*row);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Metaparticle(id))
            }
            4 => {
                let id = match self.sequence_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .sequence_rows
                            .get(index)
                            .ok_or(Error::Invalid("sequence index"))?;
                        let Component::Sequence(row) = read_component(4, 1, data)? else {
                            return Err(Error::Invalid("sequence row"));
                        };
                        let id = self.sequences.len();
                        self.sequences.push(row);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Sequence(id))
            }
            8 => {
                let id = match self.model_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .model_rows
                            .get(index)
                            .ok_or(Error::Invalid("model index"))?;
                        let Component::Model(row) = read_component(8, 1, data)? else {
                            return Err(Error::Invalid("model row"));
                        };
                        let id = self.models.len();
                        self.models.push(row);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Model(id))
            }
            14 => {
                let id = match self.ribbon_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .ribbon_rows
                            .get(index)
                            .ok_or(Error::Invalid("ribbon index"))?;
                        let Component::Ribbon(row) = read_component(14, 2, data)? else {
                            return Err(Error::Invalid("ribbon row"));
                        };
                        let id = self.ribbons.len();
                        self.ribbons.push(*row);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Ribbon(id))
            }
            15 => {
                let id = match self.beam_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .beam_rows
                            .get(index)
                            .ok_or(Error::Invalid("beam index"))?;
                        let Component::Sprite(row) = read_component(15, 2, data)? else {
                            return Err(Error::Invalid("beam row"));
                        };
                        let id = self.beams.len();
                        self.beams.push(*row);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Beam(id))
            }
            3 => {
                let id = match self.decal_indices.entry(index) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let data = self
                            .decal_rows
                            .get(index)
                            .ok_or(Error::Invalid("decal index"))?;
                        let Component::Decal(row) = read_component(3, 2, data)? else {
                            return Err(Error::Invalid("decal row"));
                        };
                        let id = self.decals.len();
                        self.decals.push(row);
                        *entry.insert(id)
                    }
                };
                Ok(CommandTarget::Decal(id))
            }
            // `swarm::components` reads these rows, nothing runs them yet.
            6 => Err(Error::Unsupported("camera shake component of the visual")),
            7 => Err(Error::Unsupported("camera component of the visual")),
            9 => Err(Error::Unsupported("screen filter component of the visual")),
            11 => Err(Error::Unsupported("game component of the visual")),
            12 => Err(Error::Unsupported("fast particle component of the visual")),
            13 => Err(Error::Unsupported("distribute component of the visual")),
            _ => Err(Error::Unsupported("selected visual component")),
        }
    }
}

fn read_particle(data: &[u8]) -> Result<ParticleRecord, Error> {
    match read_component(1, 5, data)? {
        Component::Particle(row) => Ok(*row),
        _ => Err(Error::Invalid("particle row")),
    }
}

/// Reads the emitter fields at the start of a kind 1 row.
fn read_particle_head(reader: &mut Reader<'_>) -> Result<ParticleEmitter, Error> {
    Ok(ParticleEmitter {
        flags: reader.u32()?,
        lifetime: reader.floats_le()?,
        preroll: reader.float()?,
        emit_delay: reader.floats_le()?,
        emit_retrigger: reader.floats_le()?,
        emit_direction: [reader.floats_le()?, reader.floats_le()?],
        emit_speed: reader.floats_le()?,
        emit_volume: [reader.floats_le()?, reader.floats_le()?],
        emit_torus_width: reader.float()?,
        rate: reader.values(4, Reader::float)?,
        rate_period: reader.float()?,
        rate_cycles: reader.u16()?,
        rate_speed_scale: reader.float()?,
        size: reader.values(4, Reader::float)?,
        size_variation: reader.float()?,
        aspect: reader.values(4, Reader::float)?,
        aspect_variation: reader.float()?,
        rotation_variation: reader.float()?,
        rotation_offset: reader.float()?,
        rotation: reader.values(4, Reader::float)?,
        alpha: reader.values(4, Reader::float)?,
        alpha_variation: reader.float()?,
        color: reader.values(12, Reader::floats_le)?,
        color_variation: reader.floats_le()?,
        draw: read_draw(reader)?,
        physics_type: reader.u8()?,
        override_set: reader.u8()?,
        texture_tiles: reader.bytes()?,
        align_mode: reader.u8()?,
        frame_speed: reader.float()?,
        first_frame: reader.u8()?,
        frame_count: reader.u8()?,
        frame_random: reader.u8()?,
        directional_force: reader.floats_le()?,
        wind: reader.float()?,
        gravity: reader.float()?,
        radial_force: reader.float()?,
        radial_force_location: reader.floats_le()?,
        drag: reader.float()?,
        velocity_stretch: reader.float()?,
        screw_rate: reader.float()?,
    })
}

fn read_draw(reader: &mut Reader<'_>) -> Result<ParticleDraw, Error> {
    let primary = reader.u64()?;
    let format = reader.u8()?;
    let mode = reader.u8()?;
    let mode_word = (mode & 0x80 != 0).then(|| reader.u32()).transpose()?;
    let mode_byte = (mode & 0x40 != 0).then(|| reader.u8()).transpose()?;
    Ok(ParticleDraw {
        primary,
        format,
        mode,
        mode_word,
        mode_byte,
        flags: u16::from(reader.u8()?),
        buffer: reader.u8()?,
        layer: reader.u16()? as i16,
        sort_offset: reader.float()?,
        secondary: reader.u64()?,
    })
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(Error::Truncated(self.offset))?;
        let bytes = self
            .data
            .get(self.offset..end)
            .ok_or(Error::Truncated(self.offset))?;
        self.offset = end;
        Ok(bytes)
    }

    fn skip(&mut self, len: usize) -> Result<(), Error> {
        self.take(len).map(|_| ())
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?
            .try_into()
            .map_err(|_| Error::Truncated(self.offset))
    }

    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.bytes::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, Error> {
        self.bytes().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        self.bytes().map(u32::from_be_bytes)
    }

    fn u64(&mut self) -> Result<u64, Error> {
        self.bytes().map(u64::from_be_bytes)
    }

    fn count(&mut self) -> Result<usize, Error> {
        Ok(self.u32()? as usize)
    }

    fn float(&mut self) -> Result<f32, Error> {
        finite(self.u32()?)
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = self.float()?;
        }
        Ok(values)
    }

    fn floats_le<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = finite(u32::from_le_bytes(self.bytes()?))?;
        }
        Ok(values)
    }

    fn string(&mut self) -> Result<&'a [u8], Error> {
        let len = self.data[self.offset..]
            .iter()
            .position(|&byte| byte == 0)
            .ok_or(Error::Truncated(self.offset))?;
        self.take(len + 1).map(|bytes| &bytes[..len])
    }

    fn list(&mut self, width: usize) -> Result<(), Error> {
        let count = self.count()?;
        self.skip(
            count
                .checked_mul(width)
                .ok_or(Error::Invalid("list size"))?,
        )
    }

    fn records(
        &mut self,
        mut decode: impl FnMut(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let count = self.count()?;
        for _ in 0..count {
            decode(self)?;
        }
        Ok(())
    }

    fn values<T>(
        &mut self,
        width: usize,
        mut decode: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let count = self.count()?;
        if count > (self.data.len() - self.offset) / width {
            return Err(Error::Truncated(self.offset));
        }
        (0..count).map(|_| decode(self)).collect()
    }
}

fn finite(bits: u32) -> Result<f32, Error> {
    let value = f32::from_bits(bits);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid("particle value"))
    }
}
