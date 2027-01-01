use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_audio::ObjectSounds;
use oh_formats::swarm::{
    CommandTarget, ComponentPlacement, ParticleEffect, VisualCommand, VisualNode,
};
use oh_world::particles::{ParticleDrawable, ParticlePose, ParticleRandom};

use super::{beam, decal, emitter, meta, model, ribbon, sequence};
use crate::object_audio::{prepare_swarm_sound, PreparedSwarmSound, SwarmSoundInstance};

/// What a visual graph needs from the scene that owns it.
pub(super) trait Host {
    /// The named visual, or `None` when the library has no such name.
    fn effect(&mut self, name: &str) -> Result<Option<Arc<LoadedParticleEffect>>>;
    /// Marks a named visual as checked; `false` if it already was or is being checked.
    fn begin_check(&mut self, name: &str) -> bool;
    /// Forgets a check that failed so the error is reported again.
    fn fail_check(&mut self, name: &str);
    /// What the named visual lacks, once its graph was built.
    fn gaps(&self, name: &str) -> Option<&Gaps>;
    /// Remembers what a named visual lacks and reports it once per name.
    fn note_gaps(&mut self, name: &str, gaps: &Gaps);
    /// The ends of named visuals that were read before.
    fn ends(&mut self) -> &mut NamedEnds;
    /// Lot at a world point. Zero denotes open world.
    fn lot_at(&self, position: [f32; 3]) -> Result<u64>;
    fn building(&mut self, lot: u64) -> Result<Option<Arc<super::surface::Building>>>;
    /// Height of the ground, with its snow, on the storey of a world point.
    fn snow_ground(&self, position: [f32; 3]) -> Result<f32>;
    /// Height of the sea, a pond or the bare terrain at a world point.
    fn water_height(&self, position: [f32; 3]) -> Result<f32>;
    /// Height of the ground floor of a lot or of the terrain at a world point.
    fn terrain_height(&self, position: [f32; 3]) -> Result<f32>;
}

/// When named visuals end, by lowercase name and graphics quality.
pub(super) type NamedEnds = std::collections::HashMap<(String, Option<u8>), Option<f32>>;

/// What a visual lacks because the runtime cannot reproduce some of its parts.
/// The other parts still play.
#[derive(Clone, Debug, Default)]
pub(super) struct Gaps {
    /// The parts left out of this visual, each with the reason.
    pub(super) parts: Vec<String>,
    /// Whether something that is drawn is missing, here or in a named visual.
    pub(super) picture: bool,
    /// The part whose end the whole visual would wait for, if the data do not
    /// tell it. Nobody knows then when the complete visual ends.
    pub(super) end: Option<String>,
    /// Whether the rest never ends without a stop because of a part that was
    /// left out, and no data tells when it would have ended.
    pub(super) stuck: bool,
}

impl Gaps {
    /// Why a visual that nobody can stop must not start.
    pub(super) fn missing_end(&self) -> Option<String> {
        let part = self.end.as_ref().or(self.parts.first());
        self.stuck.then(|| {
            format!(
                "nobody could stop it and its end depends on a part that was left out: {}",
                part.map_or("", String::as_str)
            )
        })
    }
}

/// Resolves a visual started by name. An empty or unknown name
/// gives no visual, as in TS3W. Each name's graph is built once up front so a
/// visual the runtime cannot reproduce fails when its parent starts.
pub(super) fn resolve(
    host: &mut dyn Host,
    name: &str,
) -> Result<Option<Arc<LoadedParticleEffect>>> {
    if name.is_empty() {
        return Ok(None);
    }
    let Some(source) = host.effect(name)? else {
        return Ok(None);
    };
    if host.begin_check(name) {
        match Graph::new(source.clone(), host) {
            Ok(graph) => host.note_gaps(name, &graph.gaps),
            Err(error) => {
                host.fail_check(name);
                return Err(error.context(format!("Swarm visual {name}")));
            }
        }
    }
    Ok(Some(source))
}

/// Like `resolve`, for a visual that runs until it ends by itself. One that
/// would never do so is refused.
pub(super) fn resolve_ownerless(
    host: &mut dyn Host,
    name: &str,
) -> Result<Option<Arc<LoadedParticleEffect>>> {
    let source = resolve(host, name)?;
    if let Some(reason) = host.gaps(name).and_then(Gaps::missing_end) {
        anyhow::bail!("Swarm visual {name}: {reason}");
    }
    Ok(source)
}

pub(super) const IDENTITY: ParticlePose = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];

#[derive(Clone, Copy)]
pub(super) struct View {
    pub(super) eye: [f32; 3],
    pub(super) forward: [f32; 3],
}

enum Child {
    Particles(Box<emitter::Emitter>),
    Sound {
        prepared: Box<PreparedSwarmSound>,
        voice: Option<SwarmSoundInstance>,
    },
    Meta(Box<meta::Meta>),
    Model(Box<model::Instance>),
    Ribbon(Box<ribbon::Trail>),
    Beam(Box<beam::Beam>),
    Decal(Box<decal::Decal>),
    Sequence(Box<sequence::Sequence>),
}

/// One visual of the graph: the root or a nested one. TS3W ends a visual that
/// is not persistent once none of its components is active, and an ended
/// visual does not react to LOD changes. A nested visual runs again when the
/// LOD of its parent selects it again.
struct Scope {
    parent: Option<usize>,
    /// The LOD gates of the visuals around this one.
    gates: Vec<Gate>,
    persistent: bool,
    /// Whether the visual that holds this one waits for it to end.
    counts: bool,
    selected: bool,
    /// Its components start hard when the first LOD selects them.
    hard: bool,
    running: bool,
    /// Stopped softly by the LOD of the visual that holds it. It still ends
    /// with a hard stop once no counted component is active.
    winding: bool,
    /// When the last left-out part that it waits for would have ended.
    limit: Option<f32>,
    /// What is left of the limit in this run. Until then the visual goes on.
    left: Option<f32>,
    /// Every part it waits for was left out, so the limit ends it.
    cut: bool,
    /// Whether the roll of its selection group took it.
    chosen: bool,
    flags: u32,
    /// Its place in the visual that holds it, from that visual's `root`.
    place: ParticlePose,
    /// The size multiplier of its LOD band when it was last selected.
    size: f32,
    /// The transform that the places of its components start from.
    root: ParticlePose,
    /// The moving frame that everything in the visual lives in.
    space: ParticlePose,
}

impl Scope {
    /// Whether the visual still waits for a part that was left out.
    fn waits(&self) -> bool {
        self.running && !self.winding && self.left.is_some_and(|left| left > 0.)
    }
}

struct Occurrence {
    /// Index of the visual that holds this component.
    scope: usize,
    /// Whether that visual waits for this component to finish.
    counts: bool,
    /// Its place in the whole graph, before any visual turns.
    parent: ParticlePose,
    /// Its place from the `root` of the visual that holds it.
    place: ParticlePose,
    force_hard_stop: bool,
    gates: Vec<Gate>,
    selected: bool,
    /// Whether the roll of its selection group took it.
    chosen: bool,
    /// The LOD multipliers of the last selected frame.
    scales: [f32; 3],
    /// The time scale of the placement.
    speed: f32,
    /// The emitter that continues this emitter's dead particles.
    link: Option<usize>,
    /// Whether it ends without a stop.
    ends: bool,
    /// The emitter that would continue into this one was left out.
    orphan: bool,
    /// When that emitter would have released this one.
    release: Option<f32>,
    /// What is left until the release in this run.
    release_left: Option<f32>,
    /// When the last particle it would have received is dead at the latest.
    drained: Option<f32>,
    /// Descriptor alternatives in a state group, including state zero.
    states: Vec<CommandTarget>,
    accepts_parameters: bool,
    child: Child,
}

/// LOD bounds that the effect manager supplies to a visual whose own list is
/// empty. TS3W Steam 1.67.2 fills this list once when it builds the manager
/// and no later write to it is known: level 1 below 100, level 2 from 100 on.
const MANAGER_LOD_DISTANCES: [f32; 3] = [0., 100., 200.];

/// The LOD bounds a visual uses: its own list, or the effect manager's table
/// when the list is empty (the butterflies).
fn lod_distances(own: &[f32]) -> &[f32] {
    if own.is_empty() {
        &MANAGER_LOD_DISTANCES
    } else {
        own
    }
}

/// What the LOD of a visual is measured by.
#[derive(Clone)]
struct Bounds {
    distances: Arc<[f32]>,
    /// Weights of a visual whose place in the view counts too: one for a
    /// place behind the camera and one for the distance.
    view: Option<[f32; 2]>,
}

impl Bounds {
    fn root(effect: &ParticleEffect) -> Result<Self> {
        Self::new(
            effect.flags,
            &effect.lod_distances,
            effect.extended_lod_weights,
        )
    }

    fn nested(node: &VisualNode) -> Result<Self> {
        Self::new(node.flags, &node.lod_distances, node.extended_lod_weights)
    }

    fn new(flags: u32, distances: &[f32], [behind, turned, far]: [f32; 3]) -> Result<Self> {
        let view = if flags & VIEW_LOD == 0 {
            None
        } else {
            ensure!(turned == 0., "unsupported visual LOD by its own direction");
            ensure!(
                behind.is_finite() && far.is_finite(),
                "invalid visual LOD weights"
            );
            Some([behind, far])
        };
        Ok(Self {
            distances: checked_distances(distances)?.into(),
            view,
        })
    }

    /// The value that the bounds divide into levels.
    fn measure(&self, origin: [f32; 3], view: View) -> f32 {
        let away: [f32; 3] = std::array::from_fn(|i| origin[i] - view.eye[i]);
        let distance = away.iter().map(|x| x * x).sum::<f32>().sqrt();
        let Some([behind, far]) = self.view else {
            return distance;
        };
        let depth = away
            .iter()
            .zip(view.forward)
            .map(|(a, b)| a * b)
            .sum::<f32>();
        behind * 0.5 * (1. - depth / (distance + 1e-6)) + far * distance
    }
}

#[derive(Clone)]
struct Gate {
    parent: ParticlePose,
    bounds: Bounds,
    range: [u8; 2],
    scales: Vec<[f32; 3]>,
    /// Parameter 257 supplies the two endpoints of the active distance band.
    band: Option<[[f32; 3]; 2]>,
}

impl Gate {
    fn sample(&self, owner: ParticlePose, view: View) -> Option<[f32; 3]> {
        let origin = compose(owner, self.parent).map(|row| row[3]);
        let distance = self.bounds.measure(origin, view);
        let distances = &self.bounds.distances;
        let last = distances.len().saturating_sub(1);
        let mut lod = 1;
        while lod < last && distance >= distances[lod] {
            lod += 1
        }
        let [lo, hi] = self.range.map(usize::from);
        if !(lo..hi).contains(&lod) {
            return None;
        }
        let weight =
            ((distance - distances[lod - 1]) / (distances[lod] - distances[lod - 1])).clamp(0., 1.);
        let [a, b] = match self.band {
            Some(band) => band,
            None => match self.scales.as_slice() {
                [] => return Some([1.; 3]),
                [one] => return Some(*one),
                table => [table[lod - lo], table[lod - lo + 1]],
            },
        };
        Some(std::array::from_fn(|i| a[i] + weight * (b[i] - a[i])))
    }
}

/// What a selection group decides about.
#[derive(Clone, Copy)]
enum Member {
    Occurrence(usize),
    Scope(usize),
    /// The row that a metaparticle with states begins with.
    FirstState(usize, usize),
    /// Nothing: a component without a group always starts, and one that was
    /// left out only takes its part of the roll.
    Nothing,
}

/// One command of a visual that has selection groups, in authored order.
struct Choice {
    /// The visual that holds the command.
    scope: usize,
    gate: Gate,
    group: u16,
    chance: u16,
    member: Member,
    /// Whether the LOD had already reached it at the last update.
    reached: bool,
}

/// The walk over the commands of one visual. The first command of a group
/// draws the roll, and the command that brings the sum of the chances up to it
/// is taken. The rest of the group then needs a sum of [`Roll::CERTAIN`].
#[derive(Default)]
struct Roll {
    group: u16,
    sum: u32,
    target: u32,
}

impl Roll {
    const CERTAIN: u32 = 0x1_0000;

    fn takes(&mut self, group: u16, chance: u16, random: &mut ParticleRandom) -> bool {
        let fresh = group != self.group;
        self.group = group;
        if group == 0 {
            return true;
        }
        if fresh {
            self.sum = 0;
            self.target = (random.unit() * f64::from(Self::CERTAIN)) as u32;
        }
        self.sum += u32::from(chance);
        let taken = self.sum >= self.target;
        if taken {
            self.target = Self::CERTAIN;
        }
        taken
    }
}

/// The native child array is traversed in authored order. A referenced visual
/// is an occurrence, so two references never share a particle clock or a voice.
pub(super) struct Graph {
    source: Arc<LoadedParticleEffect>,
    occurrences: Vec<Occurrence>,
    /// The root visual first; a nested visual follows the one that holds it.
    scopes: Vec<Scope>,
    /// The commands of the visuals that have selection groups.
    choices: Vec<Choice>,
    started: bool,
    /// Stopped softly while its last components wind down.
    stopping: bool,
    /// The root ended by its end check, not by a hard stop.
    finished: bool,
    quality: Option<u8>,
    /// Colour and alpha multipliers set by a parent metaparticle (parameters 6 and 5).
    tint: [f32; 4],
    pub(super) gaps: Gaps,
}

/// The last emitter of a chain that the next linked one continues.
struct ChainEnd {
    /// `None` if that emitter was left out.
    held: Option<usize>,
    /// When it releases the next one, if the data tell.
    release: Option<f32>,
    /// Whether the data tell that for certain.
    exact: bool,
}

/// The alternatives of one state group while its commands are read.
enum StateGroup {
    /// The occurrence that holds them.
    Held(usize),
    /// One of them cannot be reproduced, so the group was left out.
    LeftOut,
}

/// The symmetric size padding of the draw bounds does not change their centre.
pub(super) fn bounds_center(mut points: impl Iterator<Item = [f32; 3]>) -> Option<[f32; 3]> {
    let first = points.next()?;
    let mut lo = first;
    let mut hi = first;
    for p in points {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    Some(std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5))
}

impl Graph {
    pub(super) fn new(source: Arc<LoadedParticleEffect>, host: &mut dyn Host) -> Result<Self> {
        Self::build(source, host, true)
    }

    /// Another graph of a visual that was resolved by name before. What it
    /// lacks is known by that name and is not described again.
    pub(super) fn again(source: Arc<LoadedParticleEffect>, host: &mut dyn Host) -> Result<Self> {
        Self::build(source, host, false)
    }

    fn build(
        source: Arc<LoadedParticleEffect>,
        host: &mut dyn Host,
        describe: bool,
    ) -> Result<Self> {
        let effect = source.effect.clone();
        let mut result = Self {
            source,
            occurrences: Vec::new(),
            scopes: vec![Scope {
                parent: None,
                gates: Vec::new(),
                persistent: effect.flags & PERSISTENT != 0,
                counts: true,
                selected: false,
                hard: false,
                running: false,
                winding: false,
                limit: None,
                left: None,
                cut: false,
                chosen: true,
                flags: effect.flags,
                place: IDENTITY,
                size: 1.,
                root: IDENTITY,
                space: IDENTITY,
            }],
            choices: Vec::new(),
            started: false,
            stopping: false,
            finished: false,
            quality: crate::object_audio::player_quality(b"visualeffects")
                .and_then(|q| u8::try_from(q).ok()),
            tint: [1.; 4],
            gaps: Gaps::default(),
        };
        let mut left_out = Vec::new();
        result.append(
            host,
            &effect,
            &effect.commands,
            0,
            [IDENTITY; 2],
            effect.flags & ALWAYS_HARD_STOP != 0,
            &[],
            Bounds::root(&effect)?,
            result.accepts_parameters(),
            &mut left_out,
        )?;
        if result.occurrences.is_empty() && !left_out.is_empty() {
            return Err(left_out.swap_remove(0).error);
        }
        if describe {
            result.note_left_out(&left_out);
        }
        result.settle_ends(&left_out);
        Ok(result)
    }

    fn note_left_out(&mut self, left_out: &[LeftOut]) {
        for part in left_out {
            let reason = format!("{:#}", part.error);
            self.gaps.picture |= part.drawn;
            if (part.counts || part.linked) && !part.exact && self.root_waits_for(part.scope) {
                self.gaps.end.get_or_insert_with(|| reason.clone());
            }
            self.gaps.parts.push(reason);
        }
    }

    /// Lets the visuals that lost parts they wait for end when these would have.
    fn settle_ends(&mut self, left_out: &[LeftOut]) {
        // When the last left-out part of each visual would have ended. The
        // inner `None` means that the data do not tell.
        let mut lost: Vec<Option<Option<f32>>> = vec![None; self.scopes.len()];
        let later = |slot: &mut Option<Option<f32>>, end: Option<f32>| {
            *slot = Some(match *slot {
                Some(known) => known.zip(end).map(|(a, b)| a.max(b)),
                None => end,
            });
        };
        for part in left_out.iter().filter(|part| part.counts) {
            later(&mut lost[part.scope], part.end);
        }
        for orphan in self.occurrences.iter().filter(|o| o.orphan && o.counts) {
            later(&mut lost[orphan.scope], orphan.drained);
        }
        // A nested visual follows the one that holds it.
        for scope in (0..self.scopes.len()).rev() {
            let Some(end) = lost[scope] else { continue };
            if self.scopes[scope].persistent {
                continue;
            }
            let Scope { parent, counts, .. } = self.scopes[scope];
            if let (Some(parent), true, true) = (parent, counts, self.is_empty(scope)) {
                // Nothing of it is left, so it is a left-out part itself.
                self.scopes[scope].counts = false;
                later(&mut lost[parent], end);
                continue;
            }
            self.scopes[scope].limit = end;
            if self.keep_for_optional_parts(scope) {
                self.scopes[scope].cut = true;
                self.gaps.stuck |= end.is_none()
                    && !self.ends(scope)
                    && parent.map_or(true, |parent| self.outlives(parent, counts));
            }
        }
        self.gaps.stuck |= self
            .occurrences
            .iter()
            .any(|o| o.orphan && !o.ends && self.outlives(o.scope, o.counts));
    }

    /// Whether nothing of this visual or of the ones inside it is left.
    fn is_empty(&self, scope: usize) -> bool {
        !self
            .occurrences
            .iter()
            .any(|o| self.is_within(o.scope, scope))
    }

    /// Whether the visual ends without a stop.
    fn ends(&self, scope: usize) -> bool {
        self.scopes[scope].cut && self.scopes[scope].limit.is_some()
            || !self.scopes[scope].persistent
                && self
                    .occurrences
                    .iter()
                    .all(|o| o.scope != scope || !o.counts || o.ends)
                && (scope + 1..self.scopes.len()).all(|nested| {
                    let inner = &self.scopes[nested];
                    inner.parent != Some(scope) || !inner.counts || self.ends(nested)
                })
    }

    /// Whether no visual around a member of this one ends before it and cuts it.
    fn outlives(&self, scope: usize, counts: bool) -> bool {
        let holder = &self.scopes[scope];
        (counts || holder.persistent)
            && holder
                .parent
                .map_or(true, |parent| self.outlives(parent, holder.counts))
    }

    /// Whether the end of the root waits for the parts of this visual.
    fn root_waits_for(&self, scope: usize) -> bool {
        std::iter::successors(Some(scope), |&scope| self.scopes[scope].parent)
            .all(|scope| self.scopes[scope].counts)
    }

    /// A visual that lost every part it waits for would cut the optional ones
    /// in its first frame. They keep it running instead. Returns whether this
    /// was such a visual.
    fn keep_for_optional_parts(&mut self, scope: usize) -> bool {
        let waits = self
            .occurrences
            .iter()
            .any(|o| o.scope == scope && o.counts)
            || self
                .scopes
                .iter()
                .any(|s| s.parent == Some(scope) && s.counts);
        if waits {
            return false;
        }
        for occurrence in &mut self.occurrences {
            occurrence.counts |= occurrence.scope == scope;
        }
        for nested in scope + 1..self.scopes.len() {
            // An empty one was left out and holds nothing.
            if self.scopes[nested].parent == Some(scope) && !self.is_empty(nested) {
                self.scopes[nested].counts = true;
            }
        }
        true
    }

    /// A visual that waits for a named one inherits what that one lacks.
    fn inherit_gaps(&mut self, host: &dyn Host, names: &[&str], waits: bool) {
        for name in names {
            let Some(gaps) = host.gaps(name) else {
                continue;
            };
            self.gaps.picture |= gaps.picture;
            if let Some(reason) = gaps.end.as_ref().filter(|_| waits) {
                self.gaps
                    .end
                    .get_or_insert_with(|| format!("Swarm visual {name}: {reason}"));
            }
        }
    }

    /// Takes back the occurrence that was added last.
    fn take_back(&mut self, index: usize) {
        self.occurrences.truncate(index);
        for occurrence in &mut self.occurrences {
            if occurrence.link == Some(index) {
                occurrence.link = None;
                if let Child::Particles(source) = &mut occurrence.child {
                    source.set_linked(false);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn append(
        &mut self,
        host: &mut dyn Host,
        effect: &Arc<ParticleEffect>,
        commands: &[VisualCommand],
        scope: usize,
        // Where the visual is in the whole graph and from its `root`.
        [parent, base]: [ParticlePose; 2],
        force_hard_stop: bool,
        parents: &[Gate],
        bounds: Bounds,
        accepts_parameters: bool,
        left_out: &mut Vec<LeftOut>,
    ) -> Result<()> {
        // The emitter whose deaths the next linked emitter receives.
        let mut chain: Option<ChainEnd> = None;
        // The metaparticle that the next command may continue, by command and place.
        let mut last_meta: Option<(usize, usize)> = None;
        let mut state_group: Option<StateGroup> = None;
        let chooses = commands.iter().any(|c| c.placement.selection_group != 0);
        for (index, command) in commands.iter().enumerate() {
            let placement = &command.placement;
            let [min, max] = placement.options;
            match self.quality {
                Some(quality) if !(min..=max).contains(&quality) => continue,
                None if min > 1 || max < 3 => anyhow::bail!("unresolved Swarm graphics quality"),
                _ => {}
            }
            let own_gate = Gate {
                parent,
                bounds: bounds.clone(),
                range: placement.lod,
                scales: placement.lod_scales.clone(),
                band: None,
            };
            let choice = self.choices.len();
            if chooses {
                self.choices.push(Choice {
                    scope,
                    gate: own_gate.clone(),
                    group: placement.selection_group,
                    chance: placement.selection_chance,
                    member: Member::Nothing,
                    reached: false,
                });
            }
            let state = placement.flags & STATE != 0;
            let last = placement.flags & LAST_STATE != 0;
            // The end of an emitter chain follows from its other members.
            let linked = matches!(command.target, CommandTarget::Particle(_))
                && placement.flags & emitter::LINK != 0;
            let counts = placement.flags & PLACEMENT_OPTIONAL == 0;
            let quality = self.quality;
            let own_end = placed_lifespan(effect, command, quality);
            let mut leave_out = |counts, (end, exact), error| {
                left_out.push(LeftOut {
                    scope,
                    counts,
                    linked,
                    end,
                    exact,
                    drawn: !matches!(command.target, CommandTarget::Sound(_)),
                    error,
                })
            };
            if state {
                match state_group {
                    Some(StateGroup::Held(first)) => {
                        let slots = &mut self.occurrences[first].states;
                        let added = check_state(effect, slots, command);
                        if added.is_ok() {
                            match command.target {
                                CommandTarget::Metaparticle(row)
                                    if placement.selection_group != 0 =>
                                {
                                    self.choices[choice].member = Member::FirstState(first, row);
                                }
                                target => slots.push(target),
                            }
                        }
                        // What the state starts by name is checked with it.
                        let added = added.and_then(|()| {
                            let names = named_visuals(effect, command.target);
                            let is_meta = matches!(command.target, CommandTarget::Metaparticle(_));
                            for (index, name) in names.iter().enumerate() {
                                // A living metaparticle stops its own visual.
                                if index == 0 && is_meta {
                                    resolve(host, name)?;
                                } else {
                                    resolve_ownerless(host, name)?;
                                }
                            }
                            let waits =
                                self.occurrences[first].counts && self.root_waits_for(scope);
                            self.inherit_gaps(&*host, &names, waits);
                            let ends = lifespan(effect, command.target, quality).is_some();
                            self.occurrences[first].ends &= ends;
                            Ok(())
                        });
                        state_group = (!last).then_some(StateGroup::Held(first));
                        if let Err(error) = added {
                            let counts = self.occurrences[first].counts;
                            self.take_back(first);
                            let release = linked.then_some(None);
                            let end =
                                Ends::new(host, quality).left_out(effect, commands, index, release);
                            leave_out(counts, end, error);
                            // The release passed through the whole group.
                            chain = (linked && placement.flags & emitter::LINK_END == 0).then_some(
                                ChainEnd {
                                    held: None,
                                    release: None,
                                    exact: false,
                                },
                            );
                            state_group = (!last).then_some(StateGroup::LeftOut);
                        }
                        continue;
                    }
                    Some(StateGroup::LeftOut) => {
                        if last {
                            state_group = None;
                        }
                        continue;
                    }
                    None => {}
                }
            }
            state_group = None;
            let receives = accepts_parameters && placement.flags & 32 == 0;
            if !matches!(command.target, CommandTarget::Particle(_)) {
                chain = None;
            }
            let mut gates = parents.to_vec();
            gates.push(own_gate);
            let frame = compose(parent, local_frame(placement));
            let place = compose(base, local_frame(placement));
            if let CommandTarget::Visual(visual) = command.target {
                let node = match nested_visual(effect, visual, placement) {
                    Ok(node) => node,
                    Err(error) => {
                        let end = Ends::new(host, quality).left_out(effect, commands, index, None);
                        leave_out(
                            counts,
                            end,
                            error.context(format!("nested Swarm visual {visual}")),
                        );
                        continue;
                    }
                };
                let nested = self.scopes.len();
                self.scopes.push(Scope {
                    parent: Some(scope),
                    gates: gates.clone(),
                    persistent: node.flags & PERSISTENT != 0,
                    counts,
                    selected: false,
                    hard: false,
                    running: false,
                    winding: false,
                    limit: None,
                    left: None,
                    cut: false,
                    chosen: placement.selection_group == 0,
                    flags: node.flags,
                    place,
                    size: 1.,
                    root: IDENTITY,
                    space: IDENTITY,
                });
                if placement.selection_group != 0 {
                    self.choices[choice].member = Member::Scope(nested);
                }
                self.append(
                    host,
                    effect,
                    &node.commands,
                    nested,
                    [
                        frame,
                        if has_own_root(node.flags) {
                            IDENTITY
                        } else {
                            place
                        },
                    ],
                    force_hard_stop || node.flags & 0x40 != 0,
                    &gates,
                    Bounds::nested(node)?,
                    receives && node.flags & (1 << 8) == 0,
                    left_out,
                )?;
                continue;
            }
            let release = match command.target {
                CommandTarget::Particle(index) if linked => chain_release(
                    own_end,
                    &effect.emitters[index],
                    placement.time_scale,
                    chain.as_ref(),
                ),
                _ => None,
            };
            let certain = !state
                && plain_timing(command)
                && chain.as_ref().map_or(true, |before| before.exact);
            let passes_on = linked && hands_over(command);
            let alone = if state {
                check_state_placement(command).and_then(|()| check_selected_states(commands, index))
            } else {
                check_link(effect, commands, index)
            };
            let mut child = match alone.and_then(|()| build_child(host, effect, command)) {
                Ok(child) => child,
                Err(error) => {
                    let release_end = linked.then_some(release);
                    let (end, exact) =
                        Ends::new(host, quality).left_out(effect, commands, index, release_end);
                    let end = (end, exact && certain);
                    leave_out(counts, end, error);
                    chain = passes_on.then_some(ChainEnd {
                        held: None,
                        release,
                        exact: certain,
                    });
                    state_group = (state && !last).then_some(StateGroup::LeftOut);
                    continue;
                }
            };
            let this = self.occurrences.len();
            let upstream = chain.take().filter(|_| linked);
            let received = upstream.is_some();
            let (orphan, released) = match &upstream {
                Some(ChainEnd {
                    held: None,
                    release,
                    ..
                }) => (true, *release),
                _ => (false, None),
            };
            if let Some(previous) = upstream.and_then(|before| before.held) {
                let source = &mut self.occurrences[previous];
                source.link = Some(this);
                if let Child::Particles(source) = &mut source.child {
                    source.set_linked(true);
                }
            }
            chain = passes_on.then_some(ChainEnd {
                held: Some(this),
                release,
                exact: certain,
            });
            let is_meta = matches!(child, Child::Meta(_)) && placement.flags & emitter::LINK != 0;
            let source = last_meta
                .take()
                .filter(|&(at, _)| is_meta && at + 1 == index);
            if let Some((_, source)) = source {
                let source = &mut self.occurrences[source];
                source.link = Some(this);
                if let Child::Meta(source) = &mut source.child {
                    source.linked = true;
                }
            }
            last_meta = (is_meta && hands_over(command)).then_some((index, this));
            match &mut child {
                Child::Particles(next) => next.receiver = received,
                Child::Meta(next) => next.receiver = source.is_some(),
                _ => {}
            }
            let ends = match &child {
                Child::Sound { prepared, .. } => prepared.ends(),
                _ => match source {
                    Some((_, source)) => self.occurrences[source].ends,
                    None => own_end.is_some() || release.is_some(),
                },
            };
            if state && !last {
                state_group = Some(StateGroup::Held(this));
            }
            self.occurrences.push(Occurrence {
                scope,
                counts,
                parent: frame,
                place,
                force_hard_stop,
                gates,
                selected: false,
                chosen: placement.selection_group == 0,
                scales: [1.; 3],
                speed: placement.time_scale,
                link: None,
                ends,
                orphan,
                release: released,
                release_left: None,
                drained: release.filter(|_| orphan),
                states: if state {
                    vec![command.target]
                } else {
                    Vec::new()
                },
                accepts_parameters: receives,
                child,
            });
            if placement.selection_group != 0 {
                self.choices[choice].member = match command.target {
                    CommandTarget::Metaparticle(row) if state => Member::FirstState(this, row),
                    _ => Member::Occurrence(this),
                };
            }
            let waits = counts && self.root_waits_for(scope);
            self.inherit_gaps(&*host, &named_visuals(effect, command.target), waits);
        }
        Ok(())
    }

    pub(super) fn start(
        &mut self,
        mixer: &mut ObjectSounds,
        pose: Option<ParticlePose>,
        rng: &mut ParticleRandom,
    ) -> Result<()> {
        self.start_with(false, mixer, pose, rng)
    }

    /// A hard start shows the visual as if it had been running for a while:
    /// parts with a limited number of cycles are over and do not start.
    pub(super) fn start_with(
        &mut self,
        hard: bool,
        mixer: &mut ObjectSounds,
        pose: Option<ParticlePose>,
        rng: &mut ParticleRandom,
    ) -> Result<()> {
        // Only the first LOD selection of a visual takes the transition over.
        let first = self.occurrences.iter().all(|o| !o.selected);
        // A start rolls again, so what the last roll took has to go.
        for choice in &mut self.choices {
            choice.reached = false;
            if let Member::Occurrence(index) = choice.member {
                let occurrence = &mut self.occurrences[index];
                if std::mem::take(&mut occurrence.selected) {
                    occurrence.stop(false, mixer);
                }
            }
        }
        if let Err(error) = self
            .occurrences
            .iter_mut()
            .filter(|o| o.selected)
            .try_for_each(|o| o.start(hard, mixer, pose, rng))
        {
            self.stop(true, mixer);
            return Err(error);
        }
        for scope in &mut self.scopes {
            scope.selected = false;
        }
        // No gate selects the root. It runs even if a stop precedes the first update.
        self.scopes[0].selected = true;
        self.scopes[0].running = true;
        self.scopes[0].left = self.scopes[0].limit;
        self.scopes[0].hard = hard && first;
        self.stopping = false;
        self.started = true;
        Ok(())
    }

    pub(super) fn stop(&mut self, hard: bool, mixer: &mut ObjectSounds) {
        let hard = hard || self.source.effect.flags & ALWAYS_HARD_STOP != 0;
        self.stopping = !hard && (self.started || self.stopping);
        self.started = false;
        for index in 0..self.occurrences.len() {
            self.occurrences[index].stop(hard, mixer);
            self.drop_passed(index, mixer);
        }
    }

    /// Moves particles an emitter passed on, and its wind-down, to the
    /// emitter it is linked to.
    fn pass_on(
        &mut self,
        index: usize,
        heir: Option<(&mut ParticleRandom, &mut dyn Host)>,
        mixer: &mut ObjectSounds,
    ) -> Result<()> {
        let Some(target) = self.occurrences[index].link else {
            return Ok(());
        };
        if let Child::Meta(source) = &mut self.occurrences[index].child {
            let handoff = std::mem::take(&mut source.handoff);
            let release = std::mem::take(&mut source.release_link);
            let hard = source.hard_start;
            if let Child::Meta(next) = &mut self.occurrences[target].child {
                if let Some((rng, host)) = heir {
                    next.receive(handoff, hard, rng, mixer, host)?;
                }
                if release {
                    next.stop(false, mixer);
                }
            }
            return Ok(());
        }
        let (handoff, release) = match &mut self.occurrences[index].child {
            Child::Particles(source) => (
                std::mem::take(&mut source.handoff),
                std::mem::take(&mut source.release_link),
            ),
            _ => return Ok(()),
        };
        if let Child::Particles(next) = &mut self.occurrences[target].child {
            match heir {
                Some((rng, _)) => next.receive(handoff, rng),
                // A hard stop only passes on particles that already lived
                // out their lives; a receiver stopped with it drops them.
                None => drop(handoff),
            }
            if release {
                next.stop(false);
            }
        }
        Ok(())
    }

    /// Passes on the wind-down alone, for a stop outside an update.
    fn drop_passed(&mut self, index: usize, mixer: &mut ObjectSounds) {
        // Only a visual that starts can fail, and none starts here.
        let _ = self.pass_on(index, None, mixer);
    }

    pub(super) fn accepts_parameters(&self) -> bool {
        self.source.effect.flags & (1 << 8) == 0
    }

    pub(super) fn float_parameter(&mut self, id: i32, values: &[f32]) {
        for occurrence in &mut self.occurrences {
            if !occurrence.accepts_parameters {
                continue;
            }
            if id == 257 {
                if !matches!(occurrence.child, Child::Sound { .. } | Child::Sequence(_)) {
                    if let (Some(gate), &[a, b, c, d, e, f, ..]) =
                        (occurrence.gates.last_mut(), values)
                    {
                        gate.band = Some([[a, b, c], [d, e, f]]);
                    }
                }
                continue;
            }
            match &mut occurrence.child {
                Child::Particles(e) => e.floats(id, values),
                Child::Meta(m) => m.floats(id, values),
                Child::Model(model) => model.floats(id, values),
                Child::Ribbon(trail) => trail.floats(id, values),
                Child::Beam(beam) => beam.floats(id, values),
                Child::Decal(decal) => decal.floats(id, values),
                Child::Sound { .. } | Child::Sequence(_) => {}
            }
        }
    }

    pub(super) fn integer_parameter(&mut self, id: i32, values: &[i32]) {
        for occurrence in &mut self.occurrences {
            if !occurrence.accepts_parameters {
                continue;
            }
            if id == 3 {
                let Some(state) = values
                    .first()
                    .and_then(|v| usize::try_from(*v).ok())
                    .and_then(|v| occurrence.states.get(v))
                else {
                    continue;
                };
                let hard = values.get(1).is_some_and(|v| *v != 0);
                match (&mut occurrence.child, state) {
                    (Child::Particles(e), CommandTarget::Particle(index)) => e.set_state(*index),
                    (Child::Meta(m), CommandTarget::Metaparticle(index)) => {
                        m.set_state(*index, hard)
                    }
                    _ => {}
                }
            } else {
                match &mut occurrence.child {
                    Child::Particles(e) => e.integers(id, values),
                    Child::Meta(m) => m.integers(id, values),
                    Child::Model(model) => model.integers(id, values),
                    _ => {}
                }
            }
        }
    }

    /// Whether any occurrence still emits, plays or shows something.
    pub(super) fn is_live(&self) -> bool {
        self.occurrences.iter().any(|o| o.child.is_active())
            || self.started && self.scopes.iter().any(Scope::waits)
    }

    /// Live particles of each emitter occurrence, in authored order.
    #[cfg(test)]
    pub(super) fn particle_counts(&self) -> Vec<usize> {
        self.occurrences
            .iter()
            .filter_map(|o| match &o.child {
                Child::Particles(emitter) => Some(emitter.len()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn set_tint(&mut self, tint: [f32; 4]) {
        self.tint = tint;
    }

    #[cfg(test)]
    pub(super) fn tint(&self) -> [f32; 4] {
        self.tint
    }

    /// The target follows the same hierarchy of visual placements as the
    /// primary endpoint. Only beams read this additional transform.
    pub(super) fn set_target(&mut self, frame: ParticlePose) {
        for occurrence in &mut self.occurrences {
            if let Child::Beam(beam) = &mut occurrence.child {
                beam.set_target(compose(frame, occurrence.parent).map(|row| row[3]));
            }
        }
    }

    pub(super) fn advance(
        &mut self,
        seconds: f32,
        pose: ParticlePose,
        view: View,
        random: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        self.advance_in(seconds, [IDENTITY, pose], view, random, mixer, host)
    }

    /// Advances a visual at `own` in the moving frame `outer` that the
    /// contents of its holder live in.
    pub(super) fn advance_in(
        &mut self,
        seconds: f32,
        [outer, own]: [ParticlePose; 2],
        view: View,
        random: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let pose = if outer == IDENTITY {
            own
        } else {
            compose(outer, own)
        };
        if self.started {
            self.select_scopes(pose, view, random);
        }
        for index in 0..self.scopes.len() {
            self.place_scope(index, [outer, own], view);
        }
        for left in self.scopes.iter_mut().filter_map(|s| s.left.as_mut()) {
            *left -= seconds;
        }
        for index in 0..self.occurrences.len() {
            let occurrence = &mut self.occurrences[index];
            // The bands around a nested visual zoom it and do not reach its
            // contents as multipliers.
            let scales = occurrence
                .gates
                .iter()
                .try_fold([1.; 3], |_, gate| gate.sample(pose, view));
            let holder = &self.scopes[occurrence.scope];
            let (space, root) = (holder.space, holder.root);
            let scales = scales.filter(|_| holder.running && occurrence.chosen);
            if self.started {
                match (scales, occurrence.selected) {
                    (Some(_), false) => occurrence.start(holder.hard, mixer, Some(pose), random)?,
                    (None, true) => occurrence.stop(false, mixer),
                    _ => {}
                }
                occurrence.selected = scales.is_some();
            }
            if let Some(scales) = scales {
                occurrence.scales = scales;
            }
            let local = compose(root, occurrence.place);
            // Particles, metaparticles and trails live in the frame of their
            // visual, which is the world unless the visual is rigid. Only
            // what is still to be born follows the owner there.
            let frame = meta::Frame {
                pose: space,
                local: from_swarm(local),
                lod: occurrence.scales,
            };
            let world = if space == IDENTITY {
                local
            } else {
                compose(space, local)
            };
            if let Some(left) = &mut occurrence.release_left {
                *left -= seconds;
                if *left <= 0. {
                    occurrence.release_left = None;
                    if let Child::Particles(emitter) = &mut occurrence.child {
                        emitter.stop(false);
                    }
                }
            }
            let seconds = seconds * occurrence.speed;
            match &mut occurrence.child {
                Child::Particles(emitter) => {
                    emitter.advance(seconds, &frame, view, random, mixer, host)?;
                }
                Child::Sound { voice, .. } => {
                    if let Some(instance) = voice {
                        if instance.is_active(mixer) {
                            instance.update(mixer, seconds, world.map(|row| row[3]));
                        } else {
                            *voice = None;
                        }
                    }
                }
                Child::Meta(meta) => {
                    meta.advance(seconds, &frame, view, random, mixer, host)?;
                }
                Child::Ribbon(trail) => {
                    trail.advance(seconds, space, local, view, occurrence.scales);
                }
                Child::Sequence(sequence) => {
                    sequence.advance(seconds, [space, local], view, random, mixer, host)?;
                }
                Child::Model(model) => model.advance(world, occurrence.scales),
                Child::Decal(decal) => {
                    decal.advance(
                        seconds,
                        compose(space, root),
                        occurrence.place,
                        occurrence.scales,
                    );
                }
                Child::Beam(beam) => beam.advance(
                    seconds,
                    compose(space, root),
                    occurrence.place,
                    view,
                    occurrence.scales,
                    random,
                ),
            }
            self.pass_on(index, Some((random, host)), mixer)?;
        }
        if self.started {
            for scope in &mut self.scopes {
                scope.hard = false;
            }
        }
        if self.is_running() {
            self.end_finished(mixer);
        }
        Ok(())
    }

    /// Runs every visual that its parent's LOD has just selected.
    fn select_scopes(&mut self, pose: ParticlePose, view: View, random: &mut ParticleRandom) {
        for index in 0..self.scopes.len() {
            let parent = self.scopes[index].parent;
            let selected = parent.map_or(true, |parent| self.scopes[parent].running)
                && self.scopes[index].chosen
                && self.scopes[index]
                    .gates
                    .iter()
                    .all(|gate| gate.sample(pose, view).is_some());
            let hard = parent.map(|parent| self.scopes[parent].hard);
            let scope = &mut self.scopes[index];
            if let Some(hard) = hard.filter(|_| selected && !scope.selected) {
                scope.hard = hard;
            }
            // A start forgets the selection but not what ran before it.
            if selected != scope.selected || !selected && scope.running {
                scope.winding = !selected && scope.running;
                scope.running = selected;
                scope.left = scope.limit.filter(|_| selected);
            }
            scope.selected = selected;
            if selected {
                let band = scope.gates.last().and_then(|g| g.sample(pose, view));
                scope.size = band.map_or(1., |[_, size, _]| size);
            }
            self.choose(index, pose, view, random);
        }
    }

    /// Finds the frame that the contents of a visual live in. The size of the
    /// LOD band scales a nested visual about its own origin, together with
    /// everything that lives in it. The flags of the visual then decide
    /// whether it takes the axes of its owner, whether its contents move with
    /// it, and whether it turns to the camera.
    fn place_scope(&mut self, index: usize, [outer, own]: [ParticlePose; 2], view: View) {
        let scope = &self.scopes[index];
        let (mut space, mut root) = match scope.parent {
            Some(parent) => (self.scopes[parent].space, self.scopes[parent].root),
            None => (outer, own),
        };
        let (flags, size) = (scope.flags, scope.size);
        let mut source = compose(root, scope.place);
        if flags & WORLD_AXES != 0 {
            space = without_turn(&space);
            source = without_turn(&source);
            root = source;
        }
        let origin = source.map(|row| row[3]);
        if size != 1. {
            space = compose(
                space,
                std::array::from_fn(|row| {
                    std::array::from_fn(|column| match column {
                        3 => origin[row] * (1. - size),
                        _ if column == row => size,
                        _ => 0.,
                    })
                }),
            );
        }
        let origin = meta::transform_point(&space, origin);
        if flags & RIGID != 0 {
            space = compose(space, source);
            root = IDENTITY;
        }
        if flags & FACE_CAMERA == FACE_CAMERA {
            space = compose(facing(origin, view), space);
        }
        let scope = &mut self.scopes[index];
        (scope.space, scope.root) = (space, root);
    }

    /// Rolls for the commands of a visual that the LOD has just reached.
    fn choose(
        &mut self,
        scope: usize,
        pose: ParticlePose,
        view: View,
        random: &mut ParticleRandom,
    ) {
        let running = self.scopes[scope].running;
        let mut roll = Roll::default();
        for choice in self.choices.iter_mut().filter(|c| c.scope == scope) {
            let reached = running && choice.gate.sample(pose, view).is_some();
            let before = std::mem::replace(&mut choice.reached, reached);
            if before || !reached {
                continue;
            }
            let chosen = roll.takes(choice.group, choice.chance, random);
            match choice.member {
                Member::Occurrence(index) => self.occurrences[index].chosen = chosen,
                Member::Scope(index) => self.scopes[index].chosen = chosen,
                // One of the first states is always taken.
                Member::FirstState(index, row) if chosen => {
                    let occurrence = &mut self.occurrences[index];
                    occurrence.chosen = true;
                    occurrence.states[0] = CommandTarget::Metaparticle(row);
                    if let Child::Meta(meta) = &mut occurrence.child {
                        meta.begin_with(row);
                    }
                }
                Member::FirstState(..) => {}
                Member::Nothing => {}
            }
        }
    }

    /// Ends the visuals whose components have all finished, innermost first.
    fn end_finished(&mut self, mixer: &mut ObjectSounds) {
        // Whether a visual still has something that keeps it running.
        let mut busy = vec![false; self.scopes.len()];
        for occurrence in &self.occurrences {
            busy[occurrence.scope] |= occurrence.counts && occurrence.child.is_active();
        }
        for index in (0..self.scopes.len()).rev() {
            let scope = &mut self.scopes[index];
            // After a soft stop the visual ends even if it is persistent.
            let ends = scope.winding || scope.running && (self.stopping || !scope.persistent);
            busy[index] |= self.started && scope.waits();
            let over = scope.cut && scope.left.is_some_and(|left| left <= 0.);
            if ends && (over || !busy[index]) {
                scope.running = false;
                scope.winding = false;
                for member in 0..self.occurrences.len() {
                    if self.is_within(self.occurrences[member].scope, index) {
                        self.occurrences[member].selected = false;
                        self.occurrences[member].stop(true, mixer);
                        self.drop_passed(member, mixer);
                    }
                }
            }
            let scope = &self.scopes[index];
            if let Some(parent) = scope.parent {
                busy[parent] |= scope.counts && (scope.running || scope.winding);
            }
        }
        self.started &= self.scopes[0].running;
        self.stopping &= self.scopes[0].running;
        self.finished = !self.scopes[0].running;
    }

    /// Which clock moves the visual. Its nested visuals share it.
    pub(super) fn follows_real_time(&self) -> bool {
        self.source.effect.flags & (GAME_TIME | REAL_TIME) == REAL_TIME
    }

    /// Whether the visual was started and not stopped since.
    pub(super) fn is_started(&self) -> bool {
        self.started
    }

    /// Whether the visual was started and has neither ended nor been stopped hard.
    pub(super) fn is_running(&self) -> bool {
        self.started || self.stopping
    }

    /// Whether the visual ended by itself since the last call. A soft stop only
    /// lets it end; a hard one ends it silently, as in TS3W.
    pub(super) fn take_finished(&mut self) -> bool {
        std::mem::take(&mut self.finished)
    }

    fn is_within(&self, scope: usize, outer: usize) -> bool {
        std::iter::successors(Some(scope), |&scope| self.scopes[scope].parent)
            .any(|scope| scope == outer)
    }

    /// Visits every sprite of this graph and the visuals it started, each
    /// with the source that holds its texture.
    pub(super) fn visit<'a>(
        &'a self,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        let tint: [f32; 4] = std::array::from_fn(|i| tint[i] * self.tint[i]);
        for occurrence in &self.occurrences {
            let visit = &mut |source: &'a Arc<LoadedParticleEffect>,
                              mut particle: ParticleDrawable<'a>| {
                if !occurrence.accepts_parameters {
                    particle.override_set = None;
                }
                visit(source, particle);
            };
            match &occurrence.child {
                Child::Particles(emitter) => emitter.visit(&self.source, tint, visit),
                Child::Sound { .. } => {}
                Child::Meta(meta) => meta.visit(tint, visit),
                Child::Model(model) => model.visit(&self.source, tint, visit),
                Child::Ribbon(trail) => trail.visit(&self.source, tint, visit),
                Child::Beam(beam) => beam.visit(&self.source, tint, visit),
                Child::Decal(decal) => decal.visit(&self.source, visit),
                Child::Sequence(sequence) => sequence.visit(tint, visit),
            }
        }
    }
}

impl Child {
    fn is_active(&self) -> bool {
        match self {
            Self::Particles(emitter) => emitter.is_active(),
            Self::Sound { voice, .. } => voice.is_some(),
            Self::Meta(meta) => meta.is_active(),
            Self::Model(model) => model.is_active(),
            Self::Ribbon(trail) => trail.is_active(),
            Self::Beam(beam) => beam.is_active(),
            Self::Decal(decal) => decal.is_active(),
            Self::Sequence(sequence) => sequence.is_active(),
        }
    }
}

impl Occurrence {
    fn start(
        &mut self,
        hard: bool,
        mixer: &mut ObjectSounds,
        pose: Option<ParticlePose>,
        rng: &mut ParticleRandom,
    ) -> Result<()> {
        self.release_left = self.release;
        match &mut self.child {
            Child::Particles(emitter) if hard => emitter.start_hard(rng),
            Child::Particles(emitter) => emitter.start(rng),
            Child::Meta(meta) if hard => meta.start_hard(rng),
            Child::Meta(meta) => meta.start(rng),
            Child::Model(model) => model.start(),
            Child::Ribbon(trail) => trail.start(rng),
            Child::Beam(beam) if hard => beam.start_hard(),
            Child::Beam(beam) => beam.start(),
            Child::Decal(decal) => decal.start(),
            Child::Sequence(sequence) => sequence.start(hard),
            Child::Sound { prepared, voice } if voice.is_none() => {
                let world = compose(pose.context("unresolved Swarm sound pose")?, self.parent);
                *voice = Some(
                    prepared
                        .start(mixer, world.map(|row| row[3]))
                        .context("cannot start Swarm sound voice")?,
                );
            }
            Child::Sound { .. } => {}
        }
        Ok(())
    }

    fn stop(&mut self, hard: bool, mixer: &mut ObjectSounds) {
        let mode = hard || self.force_hard_stop;
        match &mut self.child {
            Child::Particles(emitter) => {
                emitter.stop(mode);
                if mode {
                    emitter.stop_lingering(mixer);
                }
            }
            Child::Sound { voice, .. } => {
                if let Some(live) = voice.take() {
                    live.stop(mixer, mode);
                }
            }
            Child::Meta(meta) => meta.stop(mode, mixer),
            Child::Model(model) => model.stop(),
            Child::Ribbon(trail) => trail.stop(),
            Child::Beam(beam) => beam.stop(mode),
            Child::Decal(decal) => decal.stop(),
            Child::Sequence(sequence) => sequence.stop(mode, mixer),
        }
    }
}

/// A part of a visual that the runtime cannot reproduce.
struct LeftOut {
    /// The visual that would hold it.
    scope: usize,
    /// Whether that visual would wait for it to end.
    counts: bool,
    /// Whether it belongs to an emitter chain, whose end follows from all.
    linked: bool,
    /// When it would have ended at the latest, if the data tell.
    end: Option<f32>,
    /// Whether that counts all it would have shown.
    exact: bool,
    drawn: bool,
    error: anyhow::Error,
}

/// Whether a graph with this quality builds a component.
fn shown(quality: Option<u8>, placement: &ComponentPlacement) -> bool {
    let [min, max] = placement.options;
    quality.map_or(true, |quality| (min..=max).contains(&quality))
}

/// Reads how long visuals last together with the ones that they start by name.
struct Ends<'a> {
    host: &'a mut dyn Host,
    quality: Option<u8>,
    /// The names being read. One that starts itself has no known end.
    names: Vec<String>,
}

impl<'a> Ends<'a> {
    fn new(host: &'a mut dyn Host, quality: Option<u8>) -> Self {
        Self {
            host,
            quality,
            names: Vec::new(),
        }
    }

    /// When nothing of a component is left at the latest after its start.
    /// `None` also if its placement can change that in a way that is unknown.
    fn component(&mut self, effect: &ParticleEffect, command: &VisualCommand) -> Option<f32> {
        if !plain_timing(command) || command.placement.flags & (STATE | emitter::LINK) != 0 {
            return None;
        }
        let target = command.target;
        if let CommandTarget::Visual(index) = target {
            let node = effect.subvisuals.get(index)?;
            return self.visual(effect, node.flags, &node.commands);
        }
        let end = placed_lifespan(effect, command, self.quality)?;
        Some(end + self.aftermath(effect, target)?)
    }

    /// How long the visuals that a component starts by name go on after its
    /// own [`lifespan`].
    fn aftermath(&mut self, effect: &ParticleEffect, target: CommandTarget) -> Option<f32> {
        match target {
            CommandTarget::Metaparticle(index) => {
                let row = effect.metaparticles.get(index)?;
                let child = self.named(&row.component)? - row.emit.lifetime[1];
                let death = self.named(&row.death_component)?;
                Some(self.surfaces(&row.environment)?.max(child).max(death))
            }
            CommandTarget::Particle(index) => {
                self.surfaces(&effect.emitters.get(index)?.environment)
            }
            CommandTarget::Ribbon(_)
            | CommandTarget::Beam(_)
            | CommandTarget::Decal(_)
            | CommandTarget::Sound(_) => Some(0.),
            CommandTarget::Visual(_) | CommandTarget::Model(_) | CommandTarget::Sequence(_) => None,
        }
    }

    fn surfaces(&mut self, environment: &oh_formats::swarm::Environment) -> Option<f32> {
        environment.surfaces.iter().try_fold(0_f32, |end, surface| {
            Some(end.max(self.named(&surface.death_effect)?))
        })
    }

    fn named(&mut self, name: &str) -> Option<f32> {
        let name = name.to_ascii_lowercase();
        if name.is_empty() {
            return Some(0.);
        }
        if self.names.contains(&name) {
            return None;
        }
        let key = (name.clone(), self.quality);
        if let Some(end) = self.host.ends().get(&key) {
            return *end;
        }
        // A name that the library does not have shows nothing.
        let Some(source) = self.host.effect(&name).ok()? else {
            return Some(0.);
        };
        self.names.push(name);
        let effect = &source.effect;
        let end = self.visual(effect, effect.flags, &effect.commands);
        self.names.pop();
        self.host.ends().insert(key, end);
        end
    }

    fn visual(
        &mut self,
        effect: &ParticleEffect,
        flags: u32,
        commands: &[VisualCommand],
    ) -> Option<f32> {
        if flags & PERSISTENT != 0 {
            return None;
        }
        commands
            .iter()
            .filter(|c| c.placement.flags & PLACEMENT_OPTIONAL == 0)
            .filter(|c| shown(self.quality, &c.placement))
            .collect::<Vec<_>>()
            .into_iter()
            .try_fold(0_f32, |end, command| {
                Some(end.max(self.component(effect, command)?))
            })
    }

    /// When a left-out command would have ended and whether the data tell
    /// that for all it shows. `release` is the end of a chained emitter.
    fn left_out(
        &mut self,
        effect: &ParticleEffect,
        commands: &[VisualCommand],
        index: usize,
        release: Option<Option<f32>>,
    ) -> (Option<f32>, bool) {
        let command = &commands[index];
        let own = match release {
            Some(release) => release,
            None => placed_lifespan(effect, command, self.quality),
        };
        if command.placement.flags & STATE != 0 && release.is_none() {
            // The group shows its first state until a script switches it, so
            // every state has a say, but none is certain.
            let quality = self.quality;
            let end = state_group(commands, index)
                .iter()
                .filter(|state| shown(quality, &state.placement))
                .try_fold(0_f32, |end, state| {
                    let own = placed_lifespan(effect, state, self.quality)?;
                    let more = self.aftermath(effect, state.target).unwrap_or(0.);
                    Some(end.max(own + more))
                });
            return (end, false);
        }
        let all = match release {
            Some(release) => release
                .zip(self.aftermath(effect, command.target))
                .map(|(end, more)| end + more),
            None => self.component(effect, command),
        };
        (
            all.or(own),
            all.is_some() && command.placement.flags & STATE == 0,
        )
    }
}

/// Whether the placement lets a component run for the time in its row, or for
/// that time over the time scale.
fn plain_timing(command: &VisualCommand) -> bool {
    const KNOWN: u32 =
        PLACEMENT_OPTIONAL | emitter::LINK | emitter::LINK_END | STATE | LAST_STATE | (1 << 5);
    let placement = &command.placement;
    let scale = placement.time_scale;
    let chained = placement.flags & emitter::LINK != 0
        && matches!(command.target, CommandTarget::Metaparticle(_));
    placement.flags & !KNOWN == 0
        && !chained
        && placement.app_flags_mask == 0
        && placement.selection_group == 0
        && (scale == 1. || scale > 0. && !matches!(command.target, CommandTarget::Visual(_)))
}

/// The commands of the state group around one of its members.
fn state_group(commands: &[VisualCommand], index: usize) -> &[VisualCommand] {
    let flags = |i: usize| commands[i].placement.flags;
    let mut first = index;
    while first > 0 && flags(first - 1) & (STATE | LAST_STATE) == STATE {
        first -= 1;
    }
    let mut last = index;
    while last + 1 < commands.len() && flags(last) & LAST_STATE == 0 && flags(last + 1) & STATE != 0
    {
        last += 1;
    }
    &commands[first..=last]
}

/// The [`lifespan`] of a component at the time scale of its placement.
fn placed_lifespan(
    effect: &ParticleEffect,
    command: &VisualCommand,
    quality: Option<u8>,
) -> Option<f32> {
    let end = lifespan(effect, command.target, quality)? / command.placement.time_scale;
    (end.is_finite() && end >= 0.).then_some(end)
}

/// When a component ends at the latest after its start, or `None` if only a
/// stop ends it or its data do not tell. The time comes from its row alone and
/// ignores what the visuals it started still show.
fn lifespan(effect: &ParticleEffect, target: CommandTarget, quality: Option<u8>) -> Option<f32> {
    let end = match target {
        CommandTarget::Particle(i) => emitter::lifespan(effect.emitters.get(i)?)?,
        CommandTarget::Metaparticle(i) => meta::lifespan(effect.metaparticles.get(i)?)?,
        CommandTarget::Ribbon(i) => ribbon::lifespan(effect.ribbons.get(i)?)?,
        CommandTarget::Beam(i) => beam::lifespan(effect.beams.get(i)?)?,
        CommandTarget::Decal(i) => decal::lifespan(effect.decals.get(i)?)?,
        CommandTarget::Sequence(i) => sequence::lifespan(effect.sequences.get(i)?)?,
        CommandTarget::Sound(i) => {
            Some(effect.sounds.get(i)?.play_time).filter(|&seconds| seconds > 0.)?
        }
        CommandTarget::Model(_) => return None,
        CommandTarget::Visual(i) => {
            let node = effect.subvisuals.get(i)?;
            if node.flags & PERSISTENT != 0 {
                return None;
            }
            let mut end = 0_f32;
            for command in &node.commands {
                if shown(quality, &command.placement)
                    && command.placement.flags & PLACEMENT_OPTIONAL == 0
                {
                    end = end.max(placed_lifespan(effect, command, quality)?);
                }
            }
            end
        }
    };
    (end.is_finite() && end >= 0.).then_some(end)
}

/// When a linked emitter releases the next one at the latest: after its own
/// particles and those that the emitter before it handed over.
fn chain_release(
    own: Option<f32>,
    row: &oh_formats::swarm::ParticleRecord,
    time_scale: f32,
    before: Option<&ChainEnd>,
) -> Option<f32> {
    let Some(before) = before else { return own };
    let received = before.release? + row.lifetime[1] / time_scale;
    let end = own.map_or(received, |own| own.max(received));
    end.is_finite().then_some(end)
}

fn checked_distances(own: &[f32]) -> Result<&[f32]> {
    let distances = lod_distances(own);
    ensure!(
        distances.len() != 1
            && distances.iter().all(|v| v.is_finite())
            && distances.windows(2).all(|pair| pair[0] < pair[1]),
        "unsupported visual LOD thresholds"
    );
    Ok(distances)
}

/// Whether the component passes its particles on to a linked one after it.
fn hands_over(command: &VisualCommand) -> bool {
    command.placement.flags & (emitter::LINK | emitter::LINK_END) == emitter::LINK
}

/// Checks the whole chain of a metaparticle: its members are metaparticles
/// that carry one visual, and each of them can be reproduced.
fn check_link(effect: &ParticleEffect, commands: &[VisualCommand], index: usize) -> Result<()> {
    let linked = |i: usize| {
        let command = commands.get(i)?;
        (command.placement.flags & emitter::LINK != 0).then_some(command)
    };
    if !matches!(commands[index].target, CommandTarget::Metaparticle(_)) || linked(index).is_none()
    {
        return Ok(());
    }
    let mut first = index;
    while first > 0 && linked(first - 1).is_some_and(hands_over) {
        first -= 1;
    }
    for command in (first..).map_while(linked) {
        let CommandTarget::Metaparticle(row) = command.target else {
            anyhow::bail!("unsupported chain of metaparticles and other components");
        };
        let row = &effect.metaparticles[row];
        meta::validate(row, &command.placement).context("chain of metaparticles")?;
        if !hands_over(command) {
            break;
        }
    }
    Ok(())
}

fn check_lod_scales(placement: &ComponentPlacement) -> Result<()> {
    let width = usize::from(placement.lod[1].saturating_sub(placement.lod[0]));
    ensure!(
        placement.lod_scales.len() <= 1 || placement.lod_scales.len() > width,
        "incomplete Swarm LOD scales"
    );
    Ok(())
}

/// A roll takes whole components, never one link of a chain.
fn check_selection(placement: &ComponentPlacement) -> Result<()> {
    const JOINED: u32 = emitter::LINK | emitter::LINK_END;
    ensure!(
        placement.selection_group == 0 || placement.flags & JOINED == 0,
        "unsupported Swarm selection of a linked emitter"
    );
    Ok(())
}

/// A roll over states picks the one that a metaparticle begins with. The
/// states without a selection group follow it.
fn check_selected_states(commands: &[VisualCommand], index: usize) -> Result<()> {
    let states = state_group(commands, index);
    let chosen = |command: &&VisualCommand| command.placement.selection_group != 0;
    if !states.iter().any(|command| chosen(&command)) {
        return Ok(());
    }
    let count = states.iter().take_while(chosen).count();
    let (first, rest) = states.split_at(count);
    let place = |command: &VisualCommand| ComponentPlacement {
        selection_chance: 0,
        ..command.placement.clone()
    };
    let sum: u32 = first
        .iter()
        .map(|command| u32::from(command.placement.selection_chance))
        .sum();
    ensure!(
        sum == u32::from(u16::MAX)
            && !rest.iter().any(|command| chosen(&command))
            && first.iter().all(|command| {
                matches!(command.target, CommandTarget::Metaparticle(_))
                    && place(command) == place(&first[0])
            }),
        "unsupported Swarm selection of a state"
    );
    Ok(())
}

/// The states of a group share one component, which has one time scale and one
/// place in a chain.
fn check_state_placement(command: &VisualCommand) -> Result<()> {
    let placement = &command.placement;
    ensure!(
        placement.time_scale == 1.,
        "unsupported time scale of a Swarm state"
    );
    ensure!(
        placement.flags & emitter::LINK == 0
            || !matches!(command.target, CommandTarget::Metaparticle(_)),
        "unsupported chain of metaparticles"
    );
    Ok(())
}

/// Checks a further alternative of the state group that `slots` belongs to.
fn check_state(
    effect: &ParticleEffect,
    slots: &[CommandTarget],
    command: &VisualCommand,
) -> Result<()> {
    ensure!(
        slots.first().map(std::mem::discriminant) == Some(std::mem::discriminant(&command.target)),
        "mixed command types in a Swarm state group"
    );
    check_state_placement(command)?;
    check_selection(&command.placement)?;
    match command.target {
        CommandTarget::Particle(i) => emitter::validate(&effect.emitters[i], &command.placement)
            .with_context(|| format!("Swarm particle emitter {i}")),
        CommandTarget::Metaparticle(i) => {
            meta::validate(&effect.metaparticles[i], &command.placement)
                .with_context(|| format!("Swarm metaparticle {i}"))
        }
        _ => Ok(()),
    }
}

fn nested_visual<'a>(
    effect: &'a ParticleEffect,
    index: usize,
    placement: &ComponentPlacement,
) -> Result<&'a VisualNode> {
    check_lod_scales(placement)?;
    ensure_plain_placement(placement)?;
    let node = effect
        .subvisuals
        .get(index)
        .context("invalid nested visual reference")?;
    ensure!(node.seed == 0, "unsupported nested visual random seed");
    Bounds::nested(node)?;
    Ok(node)
}

/// Builds any component but a nested visual.
fn build_child(
    host: &mut dyn Host,
    effect: &Arc<ParticleEffect>,
    command: &VisualCommand,
) -> Result<Child> {
    let placement = &command.placement;
    check_lod_scales(placement)?;
    check_selection(placement)?;
    let speed = placement.time_scale;
    ensure!(
        speed.is_finite() && speed > 0.,
        "invalid Swarm time scale {speed}"
    );
    Ok(match command.target {
        CommandTarget::Particle(index) => Child::Particles(Box::new(
            emitter::Emitter::new(effect.clone(), index, placement, host)
                .with_context(|| format!("Swarm particle emitter {index}"))?,
        )),
        CommandTarget::Visual(_) => anyhow::bail!("a nested visual is no component"),
        CommandTarget::Sound(index) => Child::Sound {
            prepared: Box::new(
                prepared_sound(effect, index, placement)
                    .with_context(|| format!("Swarm sound {index}"))?,
            ),
            voice: None,
        },
        CommandTarget::Metaparticle(index) => Child::Meta(Box::new(
            meta::Meta::new(effect.clone(), index, placement, host)
                .with_context(|| format!("Swarm metaparticle {index}"))?,
        )),
        CommandTarget::Model(index) => Child::Model(Box::new(
            model::Instance::new(&effect.models[index], placement)
                .with_context(|| format!("Swarm model {index}"))?,
        )),
        CommandTarget::Ribbon(index) => Child::Ribbon(Box::new(
            ribbon::Trail::new(effect.clone(), index, placement)
                .with_context(|| format!("Swarm ribbon {index}"))?,
        )),
        CommandTarget::Beam(index) => Child::Beam(Box::new(
            beam::Beam::new(effect.clone(), index, placement)
                .with_context(|| format!("Swarm beam {index}"))?,
        )),
        CommandTarget::Decal(index) => Child::Decal(Box::new(
            decal::Decal::new(effect.clone(), index, placement)
                .with_context(|| format!("Swarm decal {index}"))?,
        )),
        CommandTarget::Sequence(index) => {
            ensure!(
                placement.flags == 0 && placement.app_flags_mask == 0 && placement.time_scale == 1.,
                "unsupported sequence placement modifiers"
            );
            Child::Sequence(Box::new(
                sequence::Sequence::new(effect.clone(), index, host)
                    .with_context(|| format!("Swarm sequence {index}"))?,
            ))
        }
    })
}

fn prepared_sound(
    effect: &ParticleEffect,
    index: usize,
    placement: &ComponentPlacement,
) -> Result<PreparedSwarmSound> {
    ensure_plain_placement(placement)?;
    ensure!(
        placement.selection_group == 0 && placement.lod_scales.iter().all(|v| *v == [1.; 3]),
        "unsupported sound placement modifiers"
    );
    let sound = effect
        .sounds
        .get(index)
        .context("invalid sound reference")?;
    ensure!(
        sound.play_time == 0. && sound.volume == 0.,
        "unsupported Swarm sound timing or volume"
    );
    prepare_swarm_sound(
        crate::resources::player_vfs()?,
        sound.sound_id,
        sound.location_update_delta,
        format!(
            "event={:016X}: left out Swarm sound {index}",
            sound.sound_id
        ),
    )
}

/// The visuals a component starts by name, that of a living metaparticle first.
fn named_visuals(effect: &ParticleEffect, target: CommandTarget) -> Vec<&str> {
    match target {
        CommandTarget::Particle(index) => effect.emitters[index]
            .environment
            .surfaces
            .iter()
            .map(|s| s.death_effect.as_str())
            .collect(),
        CommandTarget::Metaparticle(index) => {
            let row = &effect.metaparticles[index];
            [row.component.as_str(), row.death_component.as_str()]
                .into_iter()
                .chain(
                    row.environment
                        .surfaces
                        .iter()
                        .map(|s| s.death_effect.as_str()),
                )
                .collect()
        }
        CommandTarget::Sequence(index) => effect.sequences[index]
            .elements
            .iter()
            .map(|e| e.effect.as_str())
            .collect(),
        _ => Vec::new(),
    }
}

/// Placement flag: the component does not keep its visual running. Only the
/// end check of the visual that holds it reads this bit.
const PLACEMENT_OPTIONAL: u32 = 1;
/// Placement flags: the component is one state of a group, and the last one.
const STATE: u32 = 1 << 3;
const LAST_STATE: u32 = 1 << 4;
/// Visual flag: the LOD of the visual depends on its place in the view.
const VIEW_LOD: u32 = 1 << 20;
/// Visual flag: the visual keeps running after its last component finished.
const PERSISTENT: u32 = 1 << 5;
/// Visual flag: every stop is a hard one.
const ALWAYS_HARD_STOP: u32 = 1 << 6;
/// Visual flags: the visual turns about its origin until its X axis points at
/// the camera. TS3W does something else with the first bit alone.
const FACE_CAMERA: u32 = 1 | 1 << 1;
/// Visual flag: what the visual has emitted moves, turns and scales with it.
const RIGID: u32 = 1 << 7;
/// Visual flag: the visual keeps the place and scale of its owner, not its turn.
const WORLD_AXES: u32 = 1 << 11;
/// Visual flags: the clock of the visual. Without either it follows the game.
const GAME_TIME: u32 = 1 << 13;
const REAL_TIME: u32 = 1 << 14;

/// Whether the places of the components of a visual start from its own frame
/// and not from that of the visual that holds it.
fn has_own_root(flags: u32) -> bool {
    flags & (RIGID | WORLD_AXES) != 0
}

/// The transform with its place and scale only.
fn without_turn(m: &ParticlePose) -> ParticlePose {
    let (_, scale) = meta::split(m);
    std::array::from_fn(|row| {
        std::array::from_fn(|column| match column {
            3 => m[row][3],
            _ if column == row => scale,
            _ => 0.,
        })
    })
}

/// The turn about `origin` that points the Swarm X axis at the camera. The Y
/// axis goes to the right of the picture and the Z axis to its top.
fn facing(origin: [f32; 3], view: View) -> ParticlePose {
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let unit = |v: [f32; 3]| {
        let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        (length > 0.).then(|| v.map(|x| x / length))
    };
    let swarm = |[x, y, z]: [f32; 3]| [-x, z, y];
    let Some(toward) = unit(swarm(std::array::from_fn(|i| view.eye[i] - origin[i]))) else {
        return IDENTITY;
    };
    // The camera never rolls, so its forward axis gives its up axis.
    let [x, y, z] = swarm(view.forward);
    let up = unit([-z * x, -z * y, 1. - z * z]).unwrap_or([0., 0., 1.]);
    let (side, top) = match unit(cross(up, toward)) {
        Some(side) => (side, cross(toward, side)),
        None => ([1., 0., 0.], [0., 1., 0.]),
    };
    let mut turn = from_swarm(std::array::from_fn(|i| [toward[i], side[i], top[i], 0.]));
    let moved = meta::transform_point(&turn, origin);
    for (row, (old, new)) in turn.iter_mut().zip(origin.iter().zip(moved)) {
        row[3] = old - new;
    }
    turn
}

fn ensure_plain_placement(p: &ComponentPlacement) -> Result<()> {
    ensure!(
        p.flags & !(PLACEMENT_OPTIONAL | 32) == 0
            && p.app_flags_mask == 0
            && p.time_scale == 1.
            && p.emit_scale == [1.; 2]
            && p.alpha_scale == [1.; 2]
            && p.size_scale == [1.; 2],
        "unsupported nested visual or sound modifiers"
    );
    Ok(())
}

// Change Swarm basis (-x,z,y) on both sides of a nested transform. Leaf particle
// evaluation performs the final change of basis for points once.
fn local_frame(p: &ComponentPlacement) -> ParticlePose {
    from_swarm(std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            if column == 3 {
                p.position[row]
            } else {
                p.orientation[column][row] * p.scale
            }
        })
    }))
}

/// Conjugates an affine transform by the Swarm basis change (-x,z,y). The
/// change is its own inverse, so the same map converts in both directions.
pub(super) fn from_swarm(m: ParticlePose) -> ParticlePose {
    let axis = [0, 2, 1];
    let sign = [-1., 1., 1.];
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            if column == 3 {
                sign[row] * m[axis[row]][3]
            } else {
                sign[row] * sign[column] * m[axis[row]][axis[column]]
            }
        })
    })
}

pub(in crate::saved_native_reader) fn compose(a: ParticlePose, b: ParticlePose) -> ParticlePose {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let value = (0..3).map(|k| a[row][k] * b[k][column]).sum::<f32>();
            if column == 3 {
                value + a[row][3]
            } else {
                value
            }
        })
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    /// Named visuals for synthetic graphs and an optional building.
    #[derive(Default)]
    pub(in super::super) struct TestHost {
        pub(in super::super) effects: HashMap<String, Arc<LoadedParticleEffect>>,
        checked: HashSet<String>,
        gaps: HashMap<String, Gaps>,
        ends: NamedEnds,
        pub(in super::super) lot: Option<Arc<super::super::surface::Building>>,
        /// Ground as a height at the origin and slopes along world X and Z.
        pub(in super::super) ground: Option<[f32; 3]>,
        /// Loads names missing from `effects` from the installed library.
        installed: bool,
    }

    impl Host for TestHost {
        fn effect(&mut self, name: &str) -> Result<Option<Arc<LoadedParticleEffect>>> {
            if let Some(effect) = self.effects.get(name) {
                return Ok(Some(effect.clone()));
            }
            if !self.installed {
                return Ok(None);
            }
            let loaded =
                oh_assets::swarm::load_particle_effect(crate::resources::player_vfs()?, name)?
                    .map(Arc::new);
            if let Some(effect) = &loaded {
                self.effects.insert(name.to_owned(), effect.clone());
            }
            Ok(loaded)
        }
        fn begin_check(&mut self, name: &str) -> bool {
            self.checked.insert(name.to_owned())
        }
        fn fail_check(&mut self, name: &str) {
            self.checked.remove(name);
        }
        fn gaps(&self, name: &str) -> Option<&Gaps> {
            self.gaps.get(name)
        }
        fn note_gaps(&mut self, name: &str, gaps: &Gaps) {
            self.gaps.insert(name.to_owned(), gaps.clone());
        }
        fn ends(&mut self) -> &mut NamedEnds {
            &mut self.ends
        }
        fn lot_at(&self, _: [f32; 3]) -> Result<u64> {
            Ok(u64::from(self.lot.is_some()))
        }
        fn building(&mut self, _: u64) -> Result<Option<Arc<super::super::surface::Building>>> {
            Ok(self.lot.clone())
        }
        fn snow_ground(&self, [x, _, z]: [f32; 3]) -> Result<f32> {
            let [height, along_x, along_z] = self.ground.context("no ground")?;
            Ok(height + along_x * x + along_z * z)
        }
        fn water_height(&self, position: [f32; 3]) -> Result<f32> {
            self.snow_ground(position)
        }
        fn terrain_height(&self, position: [f32; 3]) -> Result<f32> {
            self.snow_ground(position)
        }
    }

    /// The texture instance of every sprite the graph would draw.
    pub(in super::super) fn drawables(graph: &Graph) -> Vec<u64> {
        let mut out = Vec::new();
        graph.visit([1.; 4], &mut |_, d| out.push(d.texture.instance));
        out
    }

    #[test]
    #[ignore = "requires the installed Ambitions Swarm library and audio"]
    fn installed_shower_draws_the_flying_child_then_the_surface_visual() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let source = host.effect("ep2meteorShower")?.context("shower graph")?;
        let row = source.effect.metaparticles.first().context("projectiles")?;
        let surface = row
            .environment
            .surfaces
            .first()
            .context("landing surface")?;
        let flying = host.effect(&row.component)?.context("flying visual")?;
        let impact = host
            .effect(&surface.death_effect)?
            .context("surface visual")?;
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let view = View {
            eye: [0., 1., -5.],
            forward: [0., 0., 1.],
        };
        let mut first_flight = None;
        let mut first_impact = None;
        for frame in 0..900 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
            graph.visit([1.; 4], &mut |owner, _| {
                if Arc::ptr_eq(owner, &flying) {
                    first_flight.get_or_insert(frame);
                }
                if Arc::ptr_eq(owner, &impact) {
                    first_impact.get_or_insert(frame);
                }
            });
            if first_impact.is_some() {
                break;
            }
        }
        let launch = first_flight.context("flight never drew")?;
        let hit = first_impact.context("landing never drew")?;
        println!("Swarm at 30 Hz, first flight {launch}, first impact {hit}");
        assert!(launch < hit);
        graph.stop(true, &mut mixer);
        assert!(drawables(&graph).is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed Ambitions Swarm library and audio"]
    fn installed_meteor_shower_drops_one_rock_and_ends() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let source = host.effect("ep2meteorShower")?.context("shower graph")?;
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let view = View {
            eye: [0., 1., -5.],
            forward: [0., 0., 1.],
        };
        let mut audio = [[0.; 2]; 1600];
        let mut flying = 0;
        let mut launches = Vec::new();
        for frame in 0..30 * 120 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
            mixer.render(&mut audio);
            let rocks = graph
                .occurrences
                .iter()
                .map(|o| match &o.child {
                    Child::Meta(meta) => meta.rocks(),
                    _ => 0,
                })
                .sum::<usize>();
            if rocks > flying {
                launches.push(frame);
            }
            flying = rocks;
            if !graph.is_live() {
                break;
            }
        }
        assert_eq!(launches.len(), 1, "{launches:?}");
        assert!(!graph.is_live());
        Ok(())
    }

    fn from(eye: [f32; 3]) -> View {
        View {
            eye,
            forward: [0., 0., 1.],
        }
    }

    fn bounds(distances: &[f32]) -> Bounds {
        Bounds::new(0, distances, [0.; 3]).unwrap()
    }

    #[test]
    fn a_visual_behind_the_camera_counts_as_a_farther_one() -> Result<()> {
        // The bounds of the fireworks: the origin is 100 ahead, abeam, behind.
        let gate = Gate {
            parent: IDENTITY,
            bounds: Bounds::new(VIEW_LOD, &[0., 150., 250., 400.], [200., 0., 1.])?,
            range: [1, 4],
            scales: [0., 1., 2., 3.].map(|x| [x; 3]).to_vec(),
            band: None,
        };
        let at = |eye| gate.sample(IDENTITY, from(eye)).map(|s| s[0]);
        for (eye, expected) in [
            ([0., 0., -100.], 100. / 150.),
            ([100., 0., 0.], 1.5),
            ([0., 0., 100.], 2. + 50. / 150.),
        ] {
            let scale = at(eye).context("a level")?;
            assert!((scale - expected).abs() < 1e-4, "{eye:?}: {scale}");
        }
        assert!(Bounds::new(VIEW_LOD, &[0., 1.], [0., 1., 1.]).is_err());
        Ok(())
    }

    #[test]
    fn lod_end_is_exclusive_and_scales_interpolate_inside_each_distance_band() {
        let gate = Gate {
            parent: IDENTITY,
            bounds: bounds(&[10., 40., 120., 200.]),
            range: [1, 3],
            scales: vec![[1.; 3], [0.5, 1., 1.5], [0., 1., 2.]],
            band: None,
        };
        assert_eq!(
            gate.sample(IDENTITY, from([25., 0., 0.])),
            Some([0.75, 1., 1.25])
        );
        assert_eq!(
            gate.sample(IDENTITY, from([40., 0., 0.])),
            Some([0.5, 1., 1.5])
        );
        assert_eq!(gate.sample(IDENTITY, from([120., 0., 0.])), None);
    }

    #[test]
    fn a_visual_without_own_bounds_uses_the_manager_table() {
        assert_eq!(lod_distances(&[]), [0., 100., 200.]);
        assert_eq!(lod_distances(&[10., 40.]), [10., 40.]);
        let gate = Gate {
            parent: IDENTITY,
            bounds: bounds(&[]),
            range: [1, 2],
            scales: vec![[1.; 3], [0.; 3]],
            band: None,
        };
        assert_eq!(gate.sample(IDENTITY, from([50., 0., 0.])), Some([0.5; 3]));
        assert!(gate.sample(IDENTITY, from([99.9, 0., 0.])).is_some());
        assert_eq!(gate.sample(IDENTITY, from([100., 0., 0.])), None);
        let far = Gate {
            range: [2, 3],
            scales: vec![[2.; 3]],
            ..gate
        };
        assert_eq!(far.sample(IDENTITY, from([100., 0., 0.])), Some([2.; 3]));
        assert_eq!(far.sample(IDENTITY, from([5000., 0., 0.])), Some([2.; 3]));
        assert_eq!(far.sample(IDENTITY, from([10., 0., 0.])), None);
    }

    /// Exercise each branch independently, including the sounds and the
    /// visuals spawned by the impact's own metaparticles.
    fn meteor_child(impact: bool) -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let shower = host.effect("ep2meteorShower")?.context("meteor shower")?;
        let flight = shower.effect.metaparticles.first().context("meteor path")?;
        let name = if impact {
            &flight
                .environment
                .surfaces
                .iter()
                .find(|s| !s.death_effect.is_empty())
                .context("impact visual")?
                .death_effect
        } else {
            &flight.component
        };
        let source = resolve(&mut host, name)?.context("missing meteor child")?;
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(31);
        let mut pose = IDENTITY;
        let view = View {
            eye: [0., 1., -5.],
            forward: [0., 0., 1.],
        };
        graph.start(&mut mixer, Some(pose), &mut random)?;
        let mut visible = HashSet::new();
        let mut flight_alpha = false;
        let mut audio = [[0.; 2]; 800];
        let mut heard = false;
        for _ in 0..300 {
            if !impact {
                pose[1][3] -= 1. / 60.;
            }
            graph.advance(1. / 60., pose, view, &mut random, &mut mixer, &mut host)?;
            graph.visit([1.; 4], &mut |source, d| {
                assert!(d
                    .position
                    .into_iter()
                    .chain(d.rgba)
                    .chain(d.size)
                    .chain(d.uv.into_iter().flatten())
                    .chain([d.rotation])
                    .all(f32::is_finite));
                assert!(d.model.is_none() && d.ribbon.is_none());
                let texture = &source.textures[&d.draw.primary];
                assert_eq!(texture.key.type_id, oh_formats::types::DDS);
                assert_eq!(texture.key.group, 0);
                if d.rgba[3] > 0. && d.size.into_iter().all(|v| v > 0.) {
                    visible.insert(Arc::as_ptr(source));
                    flight_alpha |= d.draw.mode == 0xc0 && d.draw.layer == 2;
                }
            });
            audio.fill([0.; 2]);
            mixer.render(&mut audio);
            assert!(audio.iter().flatten().all(|sample| sample.is_finite()));
            heard |= audio.iter().flatten().any(|&v| v != 0.);
        }
        assert!(heard, "no audio from {name}");
        if !impact {
            assert!(flight_alpha, "missing second-layer flight sprites");
        }
        assert!(host.checked.contains(name));
        for child in &host.checked {
            let source = &host.effects[child];
            assert!(
                visible.contains(&Arc::as_ptr(source)),
                "no sprites from {child}"
            );
            for particle in &source.effect.metaparticles {
                assert!(host.checked.contains(&particle.component));
            }
        }
        graph.stop(true, &mut mixer);
        assert!(drawables(&graph).is_empty());
        audio.fill([0.; 2]);
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed Island Paradise Swarm library"]
    fn installed_ocean_fish_and_bubbles_of_a_diver_are_drawn_over_the_sea_floor() -> Result<()> {
        for name in [
            "ep10fishanchovyocean",
            "ep10fishangelfishocean",
            "ep10ScubaBubbles",
        ] {
            let mut host = TestHost {
                installed: true,
                ground: Some([-2., 0.1, 0.]),
                ..TestHost::default()
            };
            let source = resolve(&mut host, name)?.context("Island Paradise effect")?;
            let mut graph = Graph::new(source, &mut host)?;
            let mut random = ParticleRandom::new(31);
            let mut mixer = ObjectSounds::default();
            graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
            let view = View {
                eye: [0., 1., -8.],
                forward: [0., 0., 1.],
            };
            let mut seen = 0;
            for _ in 0..1200 {
                graph.advance(1. / 60., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
                graph.visit([1.; 4], &mut |_, drawable| {
                    assert!(drawable.position.iter().all(|v| v.is_finite()));
                    seen += 1;
                });
            }
            assert!(seen > 0, "{name} draws nothing");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed Ambitions Swarm library and sound"]
    fn installed_meteor_flight_visual() -> Result<()> {
        meteor_child(false)
    }

    #[test]
    #[ignore = "requires the installed Ambitions Swarm library and sound"]
    fn installed_meteor_impact_visual() -> Result<()> {
        meteor_child(true)
    }

    #[test]
    #[ignore = "requires the installed Pets Swarm library"]
    fn installed_metaparticle_starts_three_independent_sprite_and_trail_graphs() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let source = resolve(&mut host, "ep5fleas_buff")?.context("Pets effect")?;
        let mut random = ParticleRandom::new(31);
        let mut mixer = ObjectSounds::default();
        let mut graphs = Vec::new();
        for _ in 0..3 {
            let mut graph = Graph::new(source.clone(), &mut host)?;
            graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
            graphs.push(graph);
        }
        let view = View {
            eye: [0., 1., -2.],
            forward: [0., 0., 1.],
        };
        let mut seen = [[false; 2]; 3];
        for _ in 0..300 {
            for (graph, visible) in graphs.iter_mut().zip(&mut seen) {
                graph.advance(1. / 60., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
                graph.visit([1.; 4], &mut |source, drawable| {
                    assert!(source.textures.contains_key(&drawable.draw.primary));
                    if let Some(quad) = drawable.ribbon {
                        assert!(quad.corners.iter().flatten().all(|v| v.is_finite()));
                        visible[1] |= quad.corners[0] != quad.corners[1]
                            && quad.colors.iter().any(|rgba| rgba[3] > 0.);
                    } else {
                        visible[0] = true;
                    }
                });
            }
        }
        assert_eq!(seen, [[true; 2]; 3]);
        for graph in &mut graphs {
            graph.stop(true, &mut mixer);
            assert!(drawables(graph).is_empty());
        }
        Ok(())
    }

    /// The parts of a balloon over a Sim that looks away from the camera, as
    /// override set, place to the camera, to the right and up, and size.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the Steam Swarm library"]
    fn installed_thought_balloon_leads_up_from_the_head_to_its_picture() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..Default::default()
        };
        let source = host
            .effect("thoughtBalloonThumbnailNeutralFx")?
            .context("missing balloon")?;
        let (mut random, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        let mut graph = Graph::new(source, &mut host)?;
        let head = [[-1., 0., 0., 2.], [0., 1., 0., 1.7], [0., 0., -1., 5.]];
        let view = View {
            eye: [2., 1.7, 15.],
            forward: [0., 0., -1.],
        };
        graph.start(&mut mixer, Some(head), &mut random)?;
        for _ in 0..60 {
            graph.advance(1. / 30., head, view, &mut random, &mut mixer, &mut host)?;
        }
        let mut parts = Vec::new();
        graph.visit([1.; 4], &mut |_, p| {
            let [x, y, z] = p.position;
            parts.push((p.override_set, [z - 5., x - 2., y - 1.7], p.size[0]));
        });
        parts.sort_by(|a, b| a.1[2].total_cmp(&b.1[2]).then(a.1[0].total_cmp(&b.1[0])));
        let [first, second, bubble, picture] = parts[..] else {
            anyhow::bail!("not four parts: {parts:?}");
        };
        assert_eq!(picture.0, Some(2));
        assert!(first.2 < second.2 && second.2 < 0.5 * bubble.2, "{parts:?}");
        assert!((0.4..0.6).contains(&(picture.2 / bubble.2)), "{parts:?}");
        // The dots stay below the picture, which lies on the bubble.
        let bottom = picture.1[2] - 0.5 * picture.2;
        assert!(second.1[2] + 0.5 * second.2 < bottom, "{parts:?}");
        assert!(picture.1[0] > bubble.1[0], "{parts:?}");
        for axis in 1..3 {
            assert!((picture.1[axis] - bubble.1[axis]).abs() < 0.1 * bubble.2);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed Seasons Swarm library"]
    fn installed_lightning_is_drawn_completely() -> Result<()> {
        for name in [
            "ep8LightningArc",
            "ep8LightningMetaVertHit",
            "ep8LightningMetaVertHit2",
            "ep8LightningMetaVertHit3",
            "ep8LightningMetaVertHit4",
            "ep8LightningHit",
            "ep8Lightning",
        ] {
            let mut host = TestHost {
                installed: true,
                ..TestHost::default()
            };
            let source = resolve(&mut host, &name.to_ascii_lowercase())?.context(name)?;
            let mut graph = Graph::new(source, &mut host)?;
            assert_eq!(graph.gaps.parts, Vec::<String>::new(), "{name}");
            let mut random = ParticleRandom::new(31);
            let mut mixer = ObjectSounds::default();
            graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
            let view = View {
                eye: [0., 1., -20.],
                forward: [0., 0., 1.],
            };
            let mut strips = 0;
            let mut sprites = 0;
            for _ in 0..60 {
                graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
                graph.visit([1.; 4], &mut |_, drawable| match drawable.ribbon {
                    Some(quad) => {
                        assert!(quad.corners.iter().flatten().all(|v| v.is_finite()));
                        strips += 1;
                    }
                    None => sprites += 1,
                });
            }
            assert!(sprites > 0, "{name}");
            let is_strip = !name.contains("MetaVert");
            assert!(!is_strip || strips > 0, "{name}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed Seasons and Island Paradise Swarm library and sound"]
    fn installed_waterfall_starts_children_on_scene_update_and_stops_its_own_voice() -> Result<()> {
        let source = oh_assets::swarm::load_particle_effect(
            crate::resources::player_vfs()?,
            "ep10PoolWaterfallModern",
        )?
        .context("waterfall effect")?;
        let mut host = TestHost::default();
        let mut graph = Graph::new(Arc::new(source), &mut host)?;
        assert_eq!(graph.occurrences.len(), 11);
        assert!(matches!(graph.occurrences[0].child, Child::Sound { .. }));
        // The first emitter of the nested visual: its own placement
        // (-0.55, -0.085, 0.225) after the visual's (0, 0.7712, -0.0939).
        let nested = graph.occurrences[3].parent;
        assert!((nested[0][3] - 0.55).abs() < 0.0001);
        assert!((nested[1][3] - 0.1311).abs() < 0.0001);
        assert!((nested[2][3] - 0.6862).abs() < 0.0001);
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let mut audio = [[0.; 2]; 1024];
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        for _ in 0..60 {
            graph.advance(
                1. / 60.,
                IDENTITY,
                View {
                    eye: [0.; 3],
                    forward: [0., 0., 1.],
                },
                &mut random,
                &mut mixer,
                &mut host,
            )?;
        }
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().any(|&v| v != 0.));
        {
            let particles = drawables(&graph);
            assert!(!particles.is_empty());
            assert!(particles.iter().all(|&t| t == 0x258d44d0573757ff));
        }
        graph.stop(true, &mut mixer);
        audio.fill([0.; 2]);
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        assert!(drawables(&graph).is_empty());
        for (distance, expected_sound, expected_nested) in
            [(41., false, true), (151., false, false)]
        {
            // Use a fresh instance so a sound released at a previous LOD
            // cannot contribute to this frame.
            let mut instance = Graph::new(graph.source.clone(), &mut host)?;
            instance.start(&mut mixer, Some(IDENTITY), &mut random)?;
            instance.advance(
                1. / 60.,
                IDENTITY,
                View {
                    eye: [distance, 0., 0.],
                    forward: [-1., 0., 0.],
                },
                &mut random,
                &mut mixer,
                &mut host,
            )?;
            assert_eq!(instance.occurrences[0].selected, expected_sound);
            assert_eq!(instance.occurrences[3].selected, expected_nested);
            instance.stop(true, &mut mixer);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed base game Swarm library and audio"]
    fn installed_free_beetles() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let source = host.effect("beetleLightFree")?.context("beetle effect")?;
        let row = source.effect.metaparticles.first().context("beetles")?;
        let floor = row.environment.surfaces.first().context("floor")?;
        assert_eq!(floor.id, super::super::surface::LEVEL_FLOOR_SURFACE);
        assert_eq!(floor.flags, 0);
        assert_eq!(floor.points.len(), 1);
        let beetle = host.effect(&row.component)?.context("beetle visual")?;
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let view = View {
            eye: [0., 1., -5.],
            forward: [0., 0., 1.],
        };
        let mut model = None;
        let mut pick_mask = None;
        let mut previous = None;
        let mut moved = false;
        let mut sounded = false;
        for _ in 0..1200 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
            sounded |= graph
                .occurrences
                .iter()
                .any(|o| matches!(o.child, Child::Sound { voice: Some(_), .. }));
            let mut position = None;
            graph.visit([1.; 4], &mut |owner, draw| {
                assert!(Arc::ptr_eq(owner, &beetle));
                if let Some(matrix) = draw.model {
                    assert!(matrix.iter().flatten().all(|v| v.is_finite()));
                    model = Some(draw.texture);
                    position.get_or_insert(draw.position);
                } else if draw.rgba[3] > 0. {
                    assert_eq!(draw.draw.flags, 0x80);
                    pick_mask = Some(draw.texture);
                }
            });
            moved |= previous.is_some() && position.is_some() && previous != position;
            previous = position;
        }
        assert!(sounded);
        assert!(moved);
        let vfs = crate::resources::player_vfs()?;
        for key in [
            model.context("missing beetle model")?,
            pick_mask.context("missing pick mask")?,
        ] {
            assert!(vfs.get(&key).is_some(), "{key:?}");
        }
        graph.stop(false, &mut mixer);
        for _ in 0..1200 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
        }
        assert!(!graph.is_live());
        assert!(drawables(&graph).is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed base game Swarm library"]
    fn installed_butterflies_fly_as_child_visuals_of_one_metaparticle() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let source = host
            .effect("butterflyMonarchFree")?
            .context("butterfly effect")?;
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let view = View {
            eye: [0., 1., -5.],
            forward: [0., 0., 1.],
        };
        let mut seen = 0;
        for _ in 0..1200 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
            seen = seen.max(drawables(&graph).len());
        }
        // A quarter of a birth per second over forty seconds, each a
        // butterfly of four sprites that lives fifteen seconds.
        assert!(seen >= 4, "{seen}");
        graph.stop(false, &mut mixer);
        for _ in 0..600 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
        }
        assert!(!graph.is_live());
        assert!(drawables(&graph).is_empty());
        Ok(())
    }

    const NEAR: f32 = 50.;
    const FAR: f32 = 150.;

    /// Two one-second cycles of particles that live half a second.
    fn burst(flags: u32, lod_end: u8) -> VisualCommand {
        let mut placement = super::super::meta::tests::placement();
        placement.flags = flags;
        placement.lod = [1, lod_end];
        placement.options = [1, 3];
        VisualCommand {
            placement,
            target: CommandTarget::Metaparticle(0),
        }
    }

    fn started(flags: u32, commands: Vec<VisualCommand>, subvisuals: Vec<VisualNode>) -> Stage {
        let mut host = TestHost::default();
        host.effects
            .insert("child".into(), super::super::meta::tests::empty_visual());
        let row = |cycles| {
            let mut row = super::super::meta::tests::row(0, "child");
            row.rate_cycles = cycles;
            row
        };
        let sequence = || oh_formats::swarm::Sequence {
            elements: vec![oh_formats::swarm::SequenceElement {
                time_range: [1.; 2],
                effect: "child".into(),
            }],
            flags: 1,
        };
        let mut effect = super::super::meta::tests::effect_with(
            vec![row(2), row(0)],
            vec![sequence(), sequence()],
        );
        effect.flags = flags;
        effect.lod_distances = vec![0., 100., 200.];
        effect.commands = commands;
        effect.subvisuals = subvisuals;
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        let mut stage = Stage {
            graph: Graph::new(source, &mut host).unwrap(),
            host,
            mixer: ObjectSounds::default(),
            random: ParticleRandom::new(1),
        };
        stage
            .graph
            .start(&mut stage.mixer, Some(IDENTITY), &mut stage.random)
            .unwrap();
        stage
    }

    struct Stage {
        graph: Graph,
        host: TestHost,
        mixer: ObjectSounds,
        random: ParticleRandom,
    }

    impl Stage {
        fn restart(&mut self) {
            self.graph
                .start(&mut self.mixer, Some(IDENTITY), &mut self.random)
                .unwrap();
        }

        /// One update of a tenth of a second.
        fn step(&mut self, distance: f32) {
            let view = View {
                eye: [distance, 0., 0.],
                forward: [-1., 0., 0.],
            };
            self.graph
                .advance(
                    0.1,
                    IDENTITY,
                    view,
                    &mut self.random,
                    &mut self.mixer,
                    &mut self.host,
                )
                .unwrap();
        }

        /// Advances with the eye at one distance and reports whether anything
        /// was active after the first update and after the last one.
        fn watch(&mut self, distance: f32, seconds: u32) -> [bool; 2] {
            let view = View {
                eye: [distance, 0., 0.],
                forward: [-1., 0., 0.],
            };
            let live: Vec<bool> = (0..seconds * 10)
                .map(|_| {
                    self.graph
                        .advance(
                            0.1,
                            IDENTITY,
                            view,
                            &mut self.random,
                            &mut self.mixer,
                            &mut self.host,
                        )
                        .unwrap();
                    self.graph.is_live()
                })
                .collect();
            [live[0], live[live.len() - 1]]
        }
    }

    #[test]
    fn a_finished_visual_does_not_restart_when_the_view_returns() {
        let mut stage = started(0, vec![burst(0, 2)], Vec::new());
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        assert_eq!(stage.watch(FAR, 1), [false, false]);
        assert_eq!(stage.watch(NEAR, 1), [false, false]);
    }

    #[test]
    fn a_finished_visual_can_be_started_again_by_its_owner() {
        let mut stage = started(0, vec![burst(0, 2)], Vec::new());
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        stage
            .graph
            .start(&mut stage.mixer, Some(IDENTITY), &mut stage.random)
            .unwrap();
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
    }

    #[test]
    fn a_persistent_visual_starts_its_components_again_when_the_view_returns() {
        let mut stage = started(PERSISTENT, vec![burst(0, 2)], Vec::new());
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        assert_eq!(stage.watch(FAR, 1), [false, false]);
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
    }

    fn nested(own_end: u8, parent_end: u8) -> Stage {
        let mut place = burst(0, parent_end);
        place.target = CommandTarget::Visual(0);
        let node = VisualNode {
            flags: 0,
            seed: 0,
            lod_distances: vec![0., 100., 200.],
            extended_lod_weights: [0.; 3],
            screen_size_range: [0.; 2],
            commands: vec![burst(0, own_end)],
        };
        started(PERSISTENT, vec![place], vec![node])
    }

    #[test]
    fn a_finished_nested_visual_restarts_only_with_its_parents_lod() {
        let mut own = nested(2, 3);
        assert_eq!(own.watch(NEAR, 5), [true, false]);
        assert_eq!(own.watch(FAR, 1), [false, false]);
        assert_eq!(own.watch(NEAR, 1), [false, false]);
        let mut parent = nested(3, 2);
        assert_eq!(parent.watch(NEAR, 5), [true, false]);
        assert_eq!(parent.watch(FAR, 1), [false, false]);
        assert_eq!(parent.watch(NEAR, 1), [true, true]);
    }

    /// Two visuals inside a persistent one. The inner one does not count for
    /// the outer one, which has nothing else.
    fn optional_only(outer_end: u8) -> Stage {
        let place = |flags, end, visual| {
            let mut place = burst(flags, end);
            place.target = CommandTarget::Visual(visual);
            place
        };
        let node = |flags, command| VisualNode {
            flags,
            seed: 0,
            lod_distances: vec![0., 100., 200.],
            extended_lod_weights: [0.; 3],
            screen_size_range: [0.; 2],
            commands: vec![command],
        };
        started(
            PERSISTENT,
            vec![place(0, outer_end, 0)],
            vec![
                node(PERSISTENT, place(PLACEMENT_OPTIONAL, 3, 1)),
                node(0, burst(0, 3)),
            ],
        )
    }

    #[test]
    fn a_soft_stop_cuts_components_that_do_not_count() {
        let mut stage = optional_only(3);
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        stage.graph.stop(false, &mut stage.mixer);
        assert_eq!(stage.watch(NEAR, 1), [false, false]);
        // A counted component still winds down on its own.
        let mut stage = nested(3, 3);
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        stage.graph.stop(false, &mut stage.mixer);
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
    }

    #[test]
    fn a_nested_visual_dropped_by_its_parents_lod_cuts_them_too() {
        let mut stage = optional_only(2);
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        assert_eq!(stage.watch(FAR, 1), [false, false]);
    }

    /// A root that is not persistent holds a persistent visual that only
    /// runs near the view.
    fn persistent_child() -> Stage {
        let mut place = burst(0, 2);
        place.target = CommandTarget::Visual(0);
        let node = VisualNode {
            flags: PERSISTENT,
            seed: 0,
            lod_distances: vec![0., 100., 200.],
            extended_lod_weights: [0.; 3],
            screen_size_range: [0.; 2],
            commands: vec![burst(0, 3)],
        };
        started(0, vec![place], vec![node])
    }

    #[test]
    fn a_start_out_of_reach_forgets_the_nested_visual_that_ran_before() {
        for hard in [true, false] {
            let mut stage = persistent_child();
            assert_eq!(stage.watch(NEAR, 1), [true, true]);
            stage.graph.stop(hard, &mut stage.mixer);
            stage.restart();
            // Nothing runs out here, so the root ends and stays ended.
            assert!(!stage.watch(FAR, 5)[1]);
            assert!(!stage.graph.started, "hard: {hard}");
            assert_eq!(stage.watch(NEAR, 1), [false, false]);
        }
    }

    #[test]
    fn a_nested_visual_selected_again_while_it_winds_down_keeps_running() {
        let mut stage = persistent_child();
        stage.graph.scopes[0].persistent = true;
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        assert!(stage.watch(FAR, 1)[0], "its particles still fade");
        let mut stage = persistent_child();
        stage.graph.scopes[0].persistent = true;
        stage.watch(NEAR, 1);
        stage.step(FAR);
        assert!(stage.graph.scopes[1].winding);
        stage.step(NEAR);
        let nested = &stage.graph.scopes[1];
        assert!(nested.running && !nested.winding);
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
    }

    #[test]
    fn a_start_during_a_soft_stop_plays_the_visual_again() {
        let mut stage = started(0, vec![burst(0, 2)], Vec::new());
        stage.watch(NEAR, 1);
        stage.graph.stop(false, &mut stage.mixer);
        stage.step(NEAR);
        assert!(stage.graph.stopping);
        stage.restart();
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        // The new play still ends by itself.
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        assert!(!stage.graph.started && !stage.graph.stopping);
    }

    /// The clock of a component runs at the time scale of its placement: the
    /// burst that ends after four updates takes two at double speed.
    #[test]
    fn a_time_scale_drives_the_clock_of_any_component() {
        let updates = |scale: f32| {
            let mut command = burst(0, 3);
            command.placement.time_scale = scale;
            let mut stage = started(0, vec![command], vec![]);
            (1..100)
                .find(|_| {
                    stage.step(NEAR);
                    !stage.graph.is_live()
                })
                .unwrap_or(100)
        };
        let plain = updates(1.);
        assert!(updates(2.) < plain && updates(0.5) > plain, "{plain}");
    }

    #[test]
    fn a_metaparticle_linked_to_nobody_plays_alone() {
        use emitter::{LINK, LINK_END};
        let mut row = super::super::meta::tests::row(0, "child");
        row.flags = 0;
        let mut effect = super::super::meta::tests::effect_with(vec![row], Vec::new());
        effect.emitters = vec![];
        let check = |flags: &[u32]| {
            let commands: Vec<_> = flags.iter().map(|&flags| burst(flags, 3)).collect();
            (0..commands.len()).all(|index| check_link(&effect, &commands, index).is_ok())
        };
        assert!(check(&[LINK, 0]) && check(&[LINK | LINK_END, LINK]) && check(&[LINK, LINK]));
        let mut commands = vec![burst(LINK, 3), burst(LINK | LINK_END, 3)];
        commands[1].target = CommandTarget::Ribbon(0);
        assert!(check_link(&effect, &commands, 0).is_err());
    }

    /// The first metaparticle passes its visuals on when they have lived out; the second bears none and winds down after the first.
    #[test]
    fn linked_metaparticles_pass_on_their_visuals() -> Result<()> {
        use emitter::{LINK, LINK_END};
        let chain = vec![burst(LINK, 3), burst(LINK | LINK_END, 3)];
        let mut stage = started(0, chain, vec![]);
        let mut seen = Vec::new();
        for _ in 0..40 {
            stage.step(NEAR);
            let held = |index: usize| match &stage.graph.occurrences[index].child {
                Child::Meta(meta) => meta.rocks(),
                _ => 0,
            };
            seen.push([held(0), held(1)]);
        }
        // The second one would bear its first visual together with the first one.
        let first = |index: usize| seen.iter().position(|held| held[index] > 0);
        assert!(first(0) < first(1) && first(1).is_some(), "{seen:?}");
        assert!(!stage.graph.is_live(), "{seen:?}");
        Ok(())
    }

    #[test]
    fn a_component_with_placement_bit_zero_does_not_keep_its_visual() {
        for (flags, last) in [(PLACEMENT_OPTIONAL, false), (0, true)] {
            let mut place = burst(flags, 3);
            place.target = CommandTarget::Visual(0);
            let mut endless = burst(0, 3);
            endless.target = CommandTarget::Metaparticle(1);
            let node = VisualNode {
                flags: PERSISTENT,
                seed: 0,
                lod_distances: vec![0., 100., 200.],
                extended_lod_weights: [0.; 3],
                screen_size_range: [0.; 2],
                commands: vec![endless],
            };
            let mut stage = started(0, vec![place, burst(0, 3)], vec![node]);
            assert_eq!(stage.watch(NEAR, 5), [true, last], "{flags}");
        }
    }

    #[test]
    fn placement_bit_zero_is_accepted_on_a_nested_visual_or_sound() {
        let mut placement = super::super::meta::tests::placement();
        placement.flags = PLACEMENT_OPTIONAL;
        assert!(ensure_plain_placement(&placement).is_ok());
        // Bit five suppresses the forwarding of parameters independently of transforms.
        placement.flags = 1 << 5;
        assert!(ensure_plain_placement(&placement).is_ok());
        for flags in [1 << 1, 1 << 3] {
            placement.flags = flags;
            assert!(ensure_plain_placement(&placement).is_err(), "{flags:#x}");
        }
        placement.flags = PLACEMENT_OPTIONAL;
        placement.time_scale = 2.;
        assert!(ensure_plain_placement(&placement).is_err());
    }

    /// The groups of the lightning: the chances of each kind of component sum
    /// up to 65535, and both kinds share one group.
    fn grouped(chances: &[u16]) -> Vec<VisualCommand> {
        chances
            .iter()
            .map(|&chance| {
                let mut command = burst(0, 2);
                command.placement.selection_group = 1;
                command.placement.selection_chance = chance;
                command
            })
            .collect()
    }

    fn active(stage: &Stage) -> Vec<usize> {
        let occurrences = stage.graph.occurrences.iter().enumerate();
        occurrences
            .filter(|(_, o)| o.child.is_active())
            .map(|(index, _)| index)
            .collect()
    }

    #[test]
    fn a_selection_group_starts_one_component_and_all_past_a_full_sum() {
        const QUARTERS: [u16; 4] = [16384, 16384, 16384, 16383];
        let mut firsts = std::collections::BTreeSet::new();
        for seed in 1..60 {
            let chances = [QUARTERS, QUARTERS].concat();
            let mut stage = started(0, grouped(&chances), Vec::new());
            stage.random = ParticleRandom::new(seed);
            stage.step(NEAR);
            let shown = active(&stage);
            let (first, rest) = shown.split_first().unwrap();
            firsts.insert(*first);
            assert_eq!(rest, [4, 5, 6, 7], "{seed}");
        }
        assert_eq!(firsts.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    /// The roll picks the row that the metaparticle begins with; the states
    /// without a group follow and keep their numbers.
    #[test]
    fn a_roll_over_states_picks_the_first_one() -> Result<()> {
        let group = |chance: u16| {
            let mut commands = grouped(&[32768, chance, 0]);
            for command in &mut commands {
                command.placement.flags |= STATE;
            }
            commands[1].target = CommandTarget::Metaparticle(1);
            commands[2].placement.selection_group = 0;
            commands
        };
        assert!(check_selected_states(&group(32767), 0).is_ok());
        assert!(check_selected_states(&group(32766), 0).is_err());
        let mut seen = std::collections::BTreeSet::new();
        for seed in 1..40 {
            let mut stage = started(0, group(32767), Vec::new());
            stage.random = ParticleRandom::new(seed);
            stage.step(NEAR);
            assert_eq!(active(&stage), [0], "{seed}");
            let [CommandTarget::Metaparticle(first), _] = stage.graph.occurrences[0].states[..]
            else {
                anyhow::bail!("not two states");
            };
            seen.insert(first);
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 1]);
        Ok(())
    }

    /// The roll does not ask for the kind of a component.
    #[test]
    fn a_roll_takes_one_of_several_sequences() {
        let mut commands = grouped(&[32768, 32767]);
        for (index, command) in commands.iter_mut().enumerate() {
            command.target = CommandTarget::Sequence(index);
            command.placement.flags = 0;
        }
        let mut stage = started(0, commands, Vec::new());
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..40 {
            stage.restart();
            stage.step(NEAR);
            let shown = active(&stage);
            assert_eq!(shown.len(), 1);
            seen.extend(shown);
            stage.graph.stop(true, &mut stage.mixer);
        }
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn a_selection_is_rolled_when_the_lod_reaches_it() {
        let mut stage = started(0, grouped(&[32768, 32767]), Vec::new());
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..40 {
            stage.restart();
            stage.step(NEAR);
            let shown = active(&stage);
            assert_eq!(shown.len(), 1);
            stage.step(NEAR);
            assert_eq!(active(&stage), shown);
            seen.extend(shown);
            stage.graph.stop(true, &mut stage.mixer);
        }
        assert_eq!(seen.len(), 2);
        stage.restart();
        stage.step(FAR);
        assert!(active(&stage).is_empty());
    }

    #[test]
    fn a_nested_visual_that_the_roll_left_out_stays_silent() {
        let mut nested = grouped(&[0, 0]);
        for (index, command) in nested.iter_mut().enumerate() {
            command.target = CommandTarget::Visual(index);
        }
        nested[1].placement.selection_chance = u16::MAX;
        let node = |row| {
            let mut inner = burst(0, 2);
            inner.target = CommandTarget::Metaparticle(row);
            VisualNode {
                flags: 0,
                seed: 0,
                lod_distances: vec![0., 100., 200.],
                extended_lod_weights: [0.; 3],
                screen_size_range: [0.; 2],
                commands: vec![inner],
            }
        };
        let mut stage = started(0, nested, vec![node(0), node(1)]);
        stage.step(NEAR);
        assert_eq!(active(&stage), [1]);
    }

    /// A burst this runtime cannot reproduce: row 1 of `mixed`.
    fn broken(flags: u32) -> VisualCommand {
        let mut command = burst(flags, 3);
        command.target = CommandTarget::Metaparticle(1);
        command
    }

    fn child_visual(flags: u32, visual: usize) -> VisualCommand {
        let mut command = burst(flags, 3);
        command.target = CommandTarget::Visual(visual);
        command
    }

    fn node(flags: u32, commands: Vec<VisualCommand>) -> VisualNode {
        VisualNode {
            flags,
            seed: 0,
            lod_distances: vec![0., 100., 200.],
            extended_lod_weights: [0.; 3],
            screen_size_range: [0.; 2],
            commands,
        }
    }

    fn metaparticle(flags: u32, row: usize) -> VisualCommand {
        let mut command = burst(flags, 3);
        command.target = CommandTarget::Metaparticle(row);
        command
    }

    const ENDLESS: usize = 2;
    const BROKEN_ENDLESS: usize = 3;
    /// The nested visual that `mixed` adds after at most two others. Only nested
    /// visuals and models may be optional.
    const ENDLESS_VISUAL: usize = 2;
    /// Starts a visual that lacks a part.
    const WITH_HALF: usize = 4;

    /// A visual of whole bursts (row 0) and broken ones (row 1), both over
    /// after 2.5 seconds, and of rows that never end.
    fn mixed(
        commands: Vec<VisualCommand>,
        mut subvisuals: Vec<VisualNode>,
    ) -> LoadedParticleEffect {
        subvisuals.resize_with(ENDLESS_VISUAL.max(subvisuals.len()), || node(0, Vec::new()));
        subvisuals.push(node(0, vec![metaparticle(0, ENDLESS)]));
        let row = |gravity, rate_cycles, component| {
            let mut row = super::super::meta::tests::row(0, component);
            row.gravity = gravity;
            row.rate_cycles = rate_cycles;
            row
        };
        let rows = vec![
            row(0., 2, "child"),
            row(1., 2, "child"),
            row(0., 0, "child"),
            row(1., 0, "child"),
            row(0., 2, "half"),
        ];
        let mut effect = super::super::meta::tests::effect_with(rows, Vec::new());
        effect.lod_distances = vec![0., 100., 200.];
        effect.commands = commands;
        effect.subvisuals = subvisuals;
        LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        }
    }

    /// Visuals whose end depends on a part that was left out: `limited` knows
    /// when that part would have ended, `stuck` does not.
    pub(in super::super) fn endless_visuals() -> [(&'static str, Arc<LoadedParticleEffect>); 2] {
        [("limited", 1), ("stuck", BROKEN_ENDLESS)].map(|(name, lost)| {
            let commands = vec![
                metaparticle(0, lost),
                child_visual(PLACEMENT_OPTIONAL, ENDLESS_VISUAL),
            ];
            (name, Arc::new(mixed(commands, Vec::new())))
        })
    }

    fn mixed_stage(commands: Vec<VisualCommand>, subvisuals: Vec<VisualNode>) -> Result<Stage> {
        let mut host = TestHost::default();
        host.effects
            .insert("child".into(), super::super::meta::tests::empty_visual());
        let half = mixed(
            vec![burst(0, 3), metaparticle(0, BROKEN_ENDLESS)],
            Vec::new(),
        );
        host.effects.insert("half".into(), Arc::new(half));
        let mut stage = Stage {
            graph: Graph::new(Arc::new(mixed(commands, subvisuals)), &mut host)?,
            host,
            mixer: ObjectSounds::default(),
            random: ParticleRandom::new(1),
        };
        stage.restart();
        Ok(stage)
    }

    #[test]
    fn a_part_the_runtime_cannot_reproduce_is_left_out_and_the_rest_plays() -> Result<()> {
        let mut stage = mixed_stage(vec![broken(0), burst(0, 3)], Vec::new())?;
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        let gaps = &stage.graph.gaps;
        assert!(gaps.picture);
        let [part] = gaps.parts.as_slice() else {
            panic!("{gaps:?}");
        };
        assert!(part.contains("Swarm metaparticle 1: unsupported"), "{part}");
        assert!(gaps.end.is_none(), "its data tell its end");
        Ok(())
    }

    #[test]
    fn a_visual_without_a_single_part_left_stays_a_failure() {
        for commands in [vec![broken(0), broken(0)], vec![child_visual(0, 0)]] {
            let error = mixed_stage(commands, vec![node(0, vec![broken(0)])])
                .err()
                .unwrap();
            assert!(format!("{error:#}").starts_with("Swarm metaparticle 1: unsupported"));
        }
    }

    #[test]
    fn only_a_part_the_root_waits_for_decides_its_end() -> Result<()> {
        for (flags, waits) in [(0, true), (PLACEMENT_OPTIONAL, false)] {
            let stage = mixed_stage(
                vec![burst(0, 3), child_visual(flags, 0)],
                vec![node(0, vec![burst(0, 3), metaparticle(0, BROKEN_ENDLESS)])],
            )?;
            assert_eq!(stage.graph.gaps.end.is_some(), waits, "{flags}");
            assert_eq!(stage.graph.gaps.parts.len(), 1);
        }
        Ok(())
    }

    /// A burst row. Gravity makes it one that cannot be reproduced.
    fn timed_row(
        gravity: f32,
        period: f32,
        cycles: u16,
        lifetime: f32,
    ) -> oh_formats::swarm::ParticleRecord {
        let mut row = super::super::emitter::tests::row(1);
        row.emitter.gravity = gravity;
        row.emitter.rate = vec![1.];
        (row.emitter.rate_period, row.emitter.rate_cycles) = (period, cycles);
        row.emitter.lifetime = [lifetime; 2];
        row
    }

    /// A burst of half a second, and one of four that cannot be reproduced:
    /// two cycles of three seconds and particles of one.
    pub(in super::super) fn half_known_visual() -> Arc<LoadedParticleEffect> {
        let mut effect = super::super::meta::tests::effect_with(Vec::new(), Vec::new());
        effect.lod_distances = vec![0., 100., 200.];
        effect.emitters = vec![timed_row(0., 1., 1, 0.5), timed_row(1., 3., 2, 1.)];
        effect.commands = Vec::from([0, 1].map(|index| {
            let mut command = burst(0, 3);
            command.target = CommandTarget::Particle(index);
            command
        }));
        Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        })
    }

    #[test]
    fn a_visual_ends_when_its_left_out_part_would() -> Result<()> {
        let mut host = TestHost::default();
        let graph = Graph::new(half_known_visual(), &mut host)?;
        assert_eq!((graph.gaps.parts.len(), &graph.gaps.end), (1, &None));
        let mut stage = Stage {
            graph,
            host,
            mixer: ObjectSounds::default(),
            random: ParticleRandom::new(1),
        };
        for _ in 0..2 {
            stage.restart();
            assert_eq!(stage.watch(NEAR, 1), [true, true]);
            assert_eq!(stage.graph.particle_counts(), [0]);
            assert_eq!(stage.watch(NEAR, 2), [true, true]);
            assert!(!stage.graph.take_finished());
            assert_eq!(stage.watch(NEAR, 2), [true, false]);
            assert!(stage.graph.take_finished());
        }
        // A stop does not wait for what was never there.
        stage.restart();
        stage.watch(NEAR, 1);
        stage.graph.stop(false, &mut stage.mixer);
        assert_eq!(stage.watch(NEAR, 1), [false, false]);
        assert!(stage.graph.take_finished());
        Ok(())
    }

    /// A half-second burst and a left-out nested visual with `commands` of the
    /// emitters 1, of four seconds, and 2, of three.
    fn nested_end(
        change: impl FnOnce(&mut VisualCommand),
        commands: Vec<VisualCommand>,
    ) -> Result<(Option<f32>, bool)> {
        let mut effect = super::super::meta::tests::effect_with(Vec::new(), Vec::new());
        effect.lod_distances = vec![0., 100., 200.];
        effect.emitters = vec![
            timed_row(0., 1., 1, 0.5),
            timed_row(1., 3., 2, 1.),
            timed_row(1., 3., 1, 3.),
        ];
        let mut nested = child_visual(0, 0);
        change(&mut nested);
        effect.commands = vec![emit(0, 0), nested];
        // Its random seed is what costs the visual, not its time.
        effect.subvisuals = vec![node(0, commands)];
        effect.subvisuals[0].seed = 1;
        let source = LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        };
        let graph = Graph::new(Arc::new(source), &mut TestHost::default())?;
        Ok((graph.scopes[0].limit, graph.gaps.end.is_none()))
    }

    fn emit(flags: u32, row: usize) -> VisualCommand {
        let mut command = burst(flags, 3);
        command.target = CommandTarget::Particle(row);
        command
    }

    /// The end of a left-out part is certain only if its placement and those
    /// inside it do not change the time in a way that is unknown.
    #[test]
    fn a_placement_that_changes_the_time_makes_the_end_uncertain() -> Result<()> {
        use emitter::{LINK, LINK_END};
        assert_eq!(nested_end(|_| (), vec![emit(0, 1)])?, (Some(4.), true));
        let slow = |command: &mut VisualCommand| command.placement.time_scale = 0.5;
        assert_eq!(nested_end(slow, vec![emit(0, 1)])?, (Some(8.), false));
        let mut inner = emit(0, 1);
        slow(&mut inner);
        assert_eq!(nested_end(|_| (), vec![inner])?, (Some(8.), true));
        let chosen = |command: &mut VisualCommand| command.placement.selection_group = 1;
        assert!(!nested_end(chosen, vec![emit(0, 1)])?.1);
        // The second one also gets the particles of the first.
        let chain = vec![emit(LINK, 1), emit(LINK | LINK_END, 2)];
        assert!(!nested_end(|_| (), chain)?.1);
        let group = vec![emit(STATE, 1), emit(STATE | LAST_STATE, 2)];
        assert!(!nested_end(|_| (), group)?.1);
        Ok(())
    }

    #[test]
    fn a_hard_stop_does_not_wait_for_a_left_out_part() -> Result<()> {
        let mut host = TestHost::default();
        let mut stage = Stage {
            graph: Graph::new(half_known_visual(), &mut host)?,
            host,
            mixer: ObjectSounds::default(),
            random: ParticleRandom::new(1),
        };
        stage.restart();
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        stage.graph.stop(true, &mut stage.mixer);
        assert!(!stage.graph.is_live());
        Ok(())
    }

    /// What a left-out metaparticle would have started goes on after it, and
    /// each state of a left-out group could be the one that shows.
    #[test]
    fn the_end_of_a_left_out_part_counts_its_visuals_and_all_states() -> Result<()> {
        const LAST: u32 = LAST_STATE;
        // Rows of 2.5 seconds, `half_known_visual` takes four.
        let end = |component: &str, death: &str, commands: Vec<VisualCommand>| -> Result<_> {
            let mut host = TestHost::default();
            host.effects
                .insert("child".into(), super::super::meta::tests::empty_visual());
            host.effects.insert("four".into(), half_known_visual());
            let row = |gravity, cycles, component: &str, death: &str| {
                let mut row = super::super::meta::tests::row(0, component);
                (row.gravity, row.rate_cycles) = (gravity, cycles);
                row.death_component = death.into();
                row
            };
            let rows = vec![
                row(0., 9, "child", ""),
                row(1., 2, component, death),
                row(0., 0, "child", ""),
            ];
            let mut effect = super::super::meta::tests::effect_with(rows, Vec::new());
            effect.lod_distances = vec![0., 100., 200.];
            effect.commands = commands;
            effect.commands.push(child_visual(PLACEMENT_OPTIONAL, 0));
            effect.subvisuals = vec![node(0, vec![burst(0, 3)])];
            let source = LoadedParticleEffect {
                effect: Arc::new(effect),
                textures: Default::default(),
            };
            let graph = Graph::new(Arc::new(source), &mut host)?;
            Ok((graph.scopes[0].limit, graph.gaps.end.is_none()))
        };
        let single = || vec![broken(0)];
        assert_eq!(end("child", "", single())?, (Some(2.5), true));
        // The visual of a particle starts with it, half a second before its end.
        assert_eq!(end("four", "", single())?, (Some(6.), true));
        assert_eq!(end("child", "four", single())?, (Some(6.5), true));
        let group = vec![burst(STATE, 3), broken(STATE | LAST)];
        assert_eq!(end("child", "", group)?, (Some(9.5), false));
        let group = vec![broken(STATE), metaparticle(STATE | LAST, 2)];
        assert_eq!(end("child", "", group)?, (None, false));
        Ok(())
    }

    /// The left-out part would have ended the visual and cut the optional one.
    #[test]
    fn an_endless_optional_part_ends_when_the_left_out_one_would() -> Result<()> {
        let parts = || vec![broken(0), child_visual(PLACEMENT_OPTIONAL, ENDLESS_VISUAL)];
        for (commands, nodes) in [
            (parts(), Vec::new()),
            (vec![child_visual(0, 0)], vec![node(0, parts())]),
        ] {
            let mut stage = mixed_stage(commands, nodes)?;
            assert!(!stage.graph.gaps.stuck);
            for _ in 0..2 {
                assert_eq!(stage.watch(NEAR, 2), [true, true]);
                assert_eq!(stage.watch(NEAR, 1), [true, false]);
                stage.restart();
            }
        }
        Ok(())
    }

    #[test]
    fn a_visual_whose_end_is_lost_runs_until_its_owner_stops_it() -> Result<()> {
        let parts = || {
            vec![
                metaparticle(0, BROKEN_ENDLESS),
                child_visual(PLACEMENT_OPTIONAL, ENDLESS_VISUAL),
            ]
        };
        for (commands, nodes) in [
            (parts(), Vec::new()),
            (vec![child_visual(0, 0)], vec![node(0, parts())]),
        ] {
            let mut stage = mixed_stage(commands, nodes)?;
            let reason = stage.graph.gaps.missing_end().context("stuck")?;
            assert!(reason.contains("Swarm metaparticle 3"), "{reason}");
            assert_eq!(stage.watch(NEAR, 20), [true, true]);
            stage.graph.stop(false, &mut stage.mixer);
            assert_eq!(stage.watch(NEAR, 2), [true, false]);
        }
        // Here the visual around it ends and cuts it.
        let mut stage = mixed_stage(
            vec![burst(0, 3), child_visual(PLACEMENT_OPTIONAL, 0)],
            vec![node(0, parts())],
        )?;
        assert!(!stage.graph.gaps.stuck);
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        Ok(())
    }

    #[test]
    fn an_emptied_nested_visual_does_not_cut_the_optional_parts() -> Result<()> {
        let mut stage = mixed_stage(
            vec![child_visual(0, 0), child_visual(PLACEMENT_OPTIONAL, 2)],
            vec![
                node(0, vec![child_visual(0, 1)]),
                node(0, vec![broken(0)]),
                node(0, vec![burst(0, 3)]),
            ],
        )?;
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        Ok(())
    }

    #[test]
    fn a_later_state_passes_on_the_gaps_of_its_visuals() -> Result<()> {
        const LAST: u32 = LAST_STATE;
        let stage = mixed_stage(
            vec![burst(STATE, 3), metaparticle(STATE | LAST, WITH_HALF)],
            Vec::new(),
        )?;
        assert_eq!(stage.graph.occurrences[0].states.len(), 2);
        assert!(stage.graph.gaps.picture);
        let end = stage.graph.gaps.end.as_ref().context("end")?;
        assert!(end.starts_with("Swarm visual half"), "{end}");
        Ok(())
    }

    /// Here the sound is the only part the visual waits for.
    #[test]
    fn a_missing_sound_never_costs_the_picture() -> Result<()> {
        let mut sound = burst(0, 3);
        sound.target = CommandTarget::Sound(9);
        let mut stage = mixed_stage(
            vec![sound, child_visual(PLACEMENT_OPTIONAL, 0)],
            vec![node(0, vec![burst(0, 3)])],
        )?;
        assert_eq!(stage.watch(NEAR, 1), [true, true]);
        assert!(!stage.graph.gaps.picture);
        assert!(stage.graph.gaps.end.is_some());
        assert_eq!(stage.watch(NEAR, 5), [true, false]);
        Ok(())
    }

    #[test]
    fn a_state_group_with_a_broken_state_is_left_out_whole() -> Result<()> {
        const LAST: u32 = LAST_STATE;
        for group in [
            [burst(STATE, 3), broken(STATE), burst(STATE | LAST, 3)],
            [broken(STATE), burst(STATE, 3), burst(STATE | LAST, 3)],
            [burst(STATE, 3), burst(STATE, 3), broken(STATE | LAST)],
        ] {
            let mut commands = Vec::from(group);
            commands.push(burst(0, 3));
            let stage = mixed_stage(commands, Vec::new())?;
            assert_eq!(stage.graph.occurrences.len(), 1);
            assert!(stage.graph.occurrences[0].states.is_empty());
            assert_eq!(stage.graph.gaps.parts.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn a_visual_inherits_the_gaps_of_the_ones_it_starts_by_name() -> Result<()> {
        let mut host = TestHost::default();
        let child = mixed(
            vec![burst(0, 3), metaparticle(0, BROKEN_ENDLESS)],
            Vec::new(),
        );
        host.effects
            .insert("child".into(), super::super::meta::tests::empty_visual());
        host.effects.insert("half".into(), Arc::new(child));
        let mut effect = super::super::meta::tests::effect_with(
            vec![super::super::meta::tests::row(0, "half")],
            Vec::new(),
        );
        effect.commands = vec![burst(0, 3)];
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        // The second build finds the named visual checked already.
        for _ in 0..2 {
            let gaps = Graph::new(source.clone(), &mut host)?.gaps;
            assert!(gaps.parts.is_empty() && gaps.picture);
            let end = gaps.end.context("end")?;
            assert!(
                end.starts_with("Swarm visual half: Swarm metaparticle 3"),
                "{end}"
            );
        }
        Ok(())
    }

    /// Whether the states of a group in the visual end at different times.
    fn has_uneven_group(effect: &ParticleEffect) -> bool {
        let nodes = effect.subvisuals.iter().map(|node| &node.commands);
        std::iter::once(&effect.commands)
            .chain(nodes)
            .any(|commands| {
                (0..commands.len())
                    .filter(|&i| commands[i].placement.flags & STATE != 0)
                    .any(|i| {
                        let mut ends = state_group(commands, i)
                            .iter()
                            .map(|state| lifespan(effect, state.target, None));
                        let first = ends.next();
                        ends.any(|end| Some(end) != first)
                    })
            })
    }

    /// Effects of the installed library without their images: complete, with
    /// parts left out, or not playable at all, and what costs them the parts.
    #[test]
    #[ignore = "surveys the installed Swarm library"]
    fn installed_effects_by_what_they_lack() -> Result<()> {
        use std::collections::BTreeMap;
        struct Library<'a> {
            rows: oh_formats::swarm::Library<'a>,
            inner: TestHost,
        }
        impl Host for Library<'_> {
            fn effect(&mut self, name: &str) -> Result<Option<Arc<LoadedParticleEffect>>> {
                let name = name.to_ascii_lowercase();
                if let Some(effect) = self.inner.effects.get(&name) {
                    return Ok(Some(effect.clone()));
                }
                let Some(effect) = self.rows.effect(&name)? else {
                    return Ok(None);
                };
                let effect = Arc::new(LoadedParticleEffect {
                    effect: Arc::new(effect),
                    textures: Default::default(),
                });
                self.inner.effects.insert(name, effect.clone());
                Ok(Some(effect))
            }
            fn begin_check(&mut self, name: &str) -> bool {
                self.inner.begin_check(&name.to_ascii_lowercase())
            }
            fn fail_check(&mut self, name: &str) {
                self.inner.fail_check(&name.to_ascii_lowercase());
            }
            fn gaps(&self, name: &str) -> Option<&Gaps> {
                self.inner.gaps.get(&name.to_ascii_lowercase())
            }
            fn note_gaps(&mut self, name: &str, gaps: &Gaps) {
                self.inner.note_gaps(&name.to_ascii_lowercase(), gaps);
            }
            fn ends(&mut self) -> &mut NamedEnds {
                self.inner.ends()
            }
            fn lot_at(&self, position: [f32; 3]) -> Result<u64> {
                self.inner.lot_at(position)
            }
            fn building(
                &mut self,
                lot: u64,
            ) -> Result<Option<Arc<super::super::surface::Building>>> {
                self.inner.building(lot)
            }
            fn snow_ground(&self, position: [f32; 3]) -> Result<f32> {
                self.inner.snow_ground(position)
            }
            fn water_height(&self, position: [f32; 3]) -> Result<f32> {
                self.inner.water_height(position)
            }
            fn terrain_height(&self, position: [f32; 3]) -> Result<f32> {
                self.inner.terrain_height(position)
            }
        }
        let vfs = crate::resources::player_vfs()?;
        let key = oh_formats::swarm::RESOURCE_KEY;
        let bytes = vfs.read(&vfs.get(&key).context("Swarm library")?)?;
        let rows = oh_formats::swarm::Library::read(&bytes)?;
        let names: Vec<_> = rows.names().map(|name| name.into_owned()).collect();
        let mut host = Library {
            rows,
            inner: TestHost::default(),
        };
        // The number that starts the row or the hash that ends it is no cause.
        let cause = |text: &str| {
            text.split(|c: char| c.is_ascii_digit())
                .collect::<Vec<_>>()
                .join("#")
        };
        let mut totals = BTreeMap::<&str, usize>::new();
        let mut causes = BTreeMap::<String, usize>::new();
        for name in &names {
            let mut grouped = false;
            let built = match host.effect(name) {
                Ok(Some(source)) => {
                    grouped = has_uneven_group(&source.effect);
                    Graph::new(source, &mut host)
                }
                Ok(None) => anyhow::bail!("{name} is listed but not found"),
                Err(error) => Err(error),
            };
            let (class, parts) = match built {
                Err(error) => ("missing", vec![format!("{error:#}")]),
                Ok(graph) => {
                    let limited = graph.scopes.iter().any(|s| s.cut && s.limit.is_some())
                        || graph.occurrences.iter().any(|o| o.release.is_some());
                    let gaps = graph.gaps;
                    let class = match (gaps.picture, gaps.parts.is_empty() && gaps.end.is_none()) {
                        (true, _) => "incomplete",
                        (false, false) => "without a sound",
                        (false, true) => "complete",
                    };
                    if gaps.end.is_some() {
                        *totals.entry("with an unknown end").or_default() += 1;
                    }
                    if gaps.stuck {
                        *totals.entry("without any end").or_default() += 1;
                        println!("STUCK {name}");
                    } else if limited {
                        *totals.entry("ended by the data").or_default() += 1;
                        println!("LIMITED {name}");
                    }
                    (class, gaps.parts)
                }
            };
            *totals.entry(class).or_default() += 1;
            for part in &parts {
                *causes.entry(cause(part)).or_default() += 1;
            }
            if class != "complete" {
                if grouped {
                    *totals
                        .entry("lacking parts, with states of different length")
                        .or_default() += 1;
                }
                println!("EFFECT {class}\t{name}\t{}", parts.join("; "));
            }
        }
        println!("TOTAL {} effects: {totals:?}", names.len());
        for (cause, count) in &causes {
            println!("CAUSE {count}\t{cause}");
        }
        assert!(totals["complete"] > totals["missing"]);
        Ok(())
    }
}
