//! State edges and executable JAZZ decision nodes.

use super::*;

const STATE_TYPE: u32 = 0x02ee_dafe;
const PARAMETER_TYPE: u32 = 0x02ee_db46;
const STOP_TYPE: u32 = 0x0344_d438;
const NEXT_TYPE: u32 = 0x02ee_ebdc;
const PROP_TYPE: u32 = 0x02ee_ebdd;
const ACTOR_OPERATION_TYPE: u32 = 0x02ee_ebde;
const SELECT_TYPE: u32 = 0x02ee_db92;
const RANDOM_TYPE: u32 = 0x02ee_db70;
const SENTINEL: u32 = 0xdead_beef;
const NAMED_CLIP: u32 = 0x02d5_df12;

/// A clip can be fixed at authoring time or named by the current driver.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipSource {
    /// An explicit animation resource.
    Key(Tgi),
    /// A name with brace-delimited driver parameters.
    Template(String),
}

/// One authored replacement for a target of a CLIP chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlotAssignment {
    /// Zero-based chain ordinal.
    pub chain: u16,
    /// Additional word paired with the ordinal, preserved verbatim.
    pub reserved: u16,
    /// Ordinal within that chain, independent of the target's control index.
    pub target: u32,
    /// Hash of the target actor's name.
    pub actor: u32,
    /// Hash of the target slot's name.
    pub slot: u32,
}

/// Slot overrides applied before the clip's targets are evaluated.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayBindings {
    /// Materialized targets, in authored order.
    pub assignments: Vec<SlotAssignment>,
    /// Target actor and parameter naming the suffix to append to a slot.
    pub suffixes: Vec<(u32, u32)>,
}

impl PlayBindings {
    fn parse(data: &mut Reader<'_>) -> Result<Self, rcol::Error> {
        let count = data.count()?;
        data.skip(12)?;
        if count > data.remaining().len() / 16 {
            return Err(rcol::Error::Truncated("JAZZ slot assignments"));
        }
        let mut assignments = Vec::with_capacity(count);
        for _ in 0..count {
            assignments.push(SlotAssignment {
                chain: u16::from_le_bytes(data.array()?),
                reserved: u16::from_le_bytes(data.array()?),
                target: data.word()?,
                actor: data.word()?,
                slot: data.word()?,
            });
        }
        let count = data.count()?;
        if count > data.remaining().len() / 8 {
            return Err(rcol::Error::Truncated("JAZZ slot suffixes"));
        }
        let mut suffixes = Vec::with_capacity(count);
        for _ in 0..count {
            suffixes.push((data.word()?, data.word()?));
        }
        Ok(Self {
            assignments,
            suffixes,
        })
    }

    /// True when playback needs no per-target overrides.
    pub fn is_empty(&self) -> bool {
        self.assignments.is_empty() && self.suffixes.is_empty()
    }
}

/// Directed links and local decision nodes of a single state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct State {
    /// Authored state flags.
    pub flags: u32,
    /// State names in authored transition order.
    pub successors: Vec<u32>,
    /// Overlay level, with six denoting inheritance.
    pub overlay: u32,
    /// Decision references in execution order.
    pub roots: Vec<u32>,
    /// Local decision references resolved to operations.
    pub nodes: BTreeMap<u32, Action>,
}

/// The operation selected by a decision node.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    /// Select the actor's next state.
    Next(u32),
    /// Bind a native prop before running the linked actions.
    Prop {
        /// Target role. A null reference only forwards links.
        actor: Option<u32>,
        /// Name of the parameter overriding the resource key.
        parameter: Option<u32>,
        /// Authored resource, before applying the prop type alias.
        resource: Tgi,
        /// Outgoing decision references.
        links: Vec<u32>,
    },
    /// Apply the mirror setting before the linked actions run.
    Mirror {
        /// Actor name hash.
        actor: u32,
        /// True when subsequent clips should be mirrored.
        enabled: bool,
        /// Actions in execution order.
        links: Vec<u32>,
    },
    /// Run the nodes for a parameter value.
    Select {
        /// Hash of the parameter name.
        parameter: u32,
        /// Values and their outgoing references, in authored order.
        cases: Vec<(u32, Vec<u32>)>,
    },
    /// Select a weighted branch. The weight is stored as raw float bits.
    Random {
        /// Authored random selection flags.
        flags: u32,
        /// Weights and their outgoing references.
        choices: Vec<(u32, Vec<u32>)>,
    },
    /// Start a clip, or stop a track when the clip is absent.
    Animate {
        /// Explicit actor name hash, or the actor entering this state.
        actor: Option<u32>,
        /// Source of the clip to play.
        clip: Option<ClipSource>,
        /// Optional bone weights for this layer.
        mask: Option<Tgi>,
        /// Target and slot overrides for the clip.
        bindings: PlayBindings,
        /// Playback flags.
        flags: u32,
        /// Requested animation priority.
        priority: u32,
        /// Speed as raw float bits.
        speed: u32,
        /// Additional decisions to select during the same state entry.
        links: Vec<u32>,
    },
}

fn references(data: &mut Reader<'_>) -> Result<Vec<u32>, rcol::Error> {
    let count = data.count()?;
    if count > data.remaining().len() / 4 {
        return Err(rcol::Error::Truncated("JAZZ references"));
    }
    (0..count).map(|_| data.word()).collect()
}

fn name(graph: &rcol::Rcol<'_>, link: u32, kind: u32, tag: &[u8; 4]) -> Result<u32, rcol::Error> {
    let index =
        chunk_of(graph, link, kind).ok_or(rcol::Error::Invalid("JAZZ declaration reference"))?;
    let mut data = Reader::tagged(graph.chunks[index].data, tag, "JAZZ declaration")?;
    let version = if kind == STATE_TYPE { 0x101 } else { 0x100 };
    if data.word()? != version {
        return Err(rcol::Error::Invalid("JAZZ declaration version"));
    }
    data.word()
}

fn sentinel(data: &mut Reader<'_>) -> Result<(), rcol::Error> {
    if data.word()? != SENTINEL {
        return Err(rcol::Error::Invalid("JAZZ node boundary"));
    }
    Ok(())
}

fn clip_source(
    data: &mut Reader<'_>,
) -> Result<(ClipSource, Option<Tgi>, PlayBindings), rcol::Error> {
    let key = data.itg()?;
    let mask = data.itg()?;
    let mask = match mask.type_id {
        0 => None,
        crate::types::TRACK_MASK => Some(mask),
        _ => return Err(rcol::Error::Invalid("JAZZ clip mask")),
    };
    let bindings = PlayBindings::parse(data)?;
    sentinel(data)?;
    data.skip(16)?;
    let count = data.count()?;
    let source = if key.type_id == 0 && key.instance as u32 == NAMED_CLIP {
        if (key.instance >> 32) as u32 != crate::types::CLIP || key.group != 0 || count == 0 {
            return Err(rcol::Error::Invalid("JAZZ named clip"));
        }
        let bytes = count
            .checked_mul(2)
            .ok_or(rcol::Error::Truncated("JAZZ clip name"))?;
        let units = data
            .take(bytes)?
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        // Nonempty strings carry a terminator and end on a word boundary.
        if units.contains(&0) || data.take(4 - bytes % 4)?[..2] != [0, 0] {
            return Err(rcol::Error::Invalid("JAZZ clip name terminator"));
        }
        ClipSource::Template(
            String::from_utf16(&units).map_err(|_| rcol::Error::Invalid("JAZZ clip name"))?,
        )
    } else {
        if count != 0 || key.type_id != crate::types::CLIP {
            return Err(rcol::Error::Invalid("JAZZ fixed clip"));
        }
        ClipSource::Key(key)
    };
    if data.word()? != 0 {
        return Err(rcol::Error::Invalid("JAZZ secondary clip name"));
    }
    sentinel(data)?;
    Ok((source, mask, bindings))
}

fn action(graph: &rcol::Rcol<'_>, link: u32) -> Result<Action, rcol::Error> {
    let Some(Target::Chunk(index)) = graph.resolve(link) else {
        return Err(rcol::Error::Invalid("JAZZ action link"));
    };
    let chunk = &graph.chunks[index];
    let mut data = Reader::new(chunk.data, "JAZZ action");
    let tag = data.array::<4>()?;
    let version = data.word()?;
    let result = match (chunk.tgi.type_id, &tag, version) {
        (NEXT_TYPE, b"SNSN", 0x101) => {
            Action::Next(name(graph, data.word()?, STATE_TYPE, b"S_St")?)
        }
        (PROP_TYPE, b"Prop", 0x100) => {
            let actor = match data.word()? {
                0 => None,
                link => Some(name(graph, link, ACTOR_DEFINITION_TYPE, b"S_AD")?),
            };
            let parameter = match data.word()? {
                0 => None,
                link => Some(name(graph, link, PARAMETER_TYPE, b"S_PD")?),
            };
            let resource = data.itg()?;
            data.skip(16)?;
            Action::Prop {
                actor,
                parameter,
                resource,
                links: references(&mut data)?,
            }
        }
        (ACTOR_OPERATION_TYPE, b"AcOp", 0x100) => {
            let actor = name(graph, data.word()?, ACTOR_DEFINITION_TYPE, b"S_AD")?;
            if data.word()? != 1 {
                return Err(rcol::Error::Invalid("JAZZ actor operation"));
            }
            let enabled = data.word()? != 0;
            data.skip(12)?;
            Action::Mirror {
                actor,
                enabled,
                links: references(&mut data)?,
            }
        }
        (SELECT_TYPE, b"SoPn", 0x101) | (RANDOM_TYPE, b"Rand", 0x101) => {
            let parameter = if chunk.tgi.type_id == SELECT_TYPE {
                Some(name(graph, data.word()?, PARAMETER_TYPE, b"S_PD")?)
            } else {
                None
            };
            let count = data.count()?;
            let mut choices = Vec::new();
            for _ in 0..count {
                choices.push((data.word()?, references(&mut data)?));
            }
            sentinel(&mut data)?;
            match parameter {
                Some(parameter) => Action::Select {
                    parameter,
                    cases: choices,
                },
                None => Action::Random {
                    flags: data.word()?,
                    choices,
                },
            }
        }
        (PLAY_NODE_TYPE, b"Play", 0x105) | (STOP_TYPE, b"Stop", 0x104) => {
            let (clip, mask, bindings) = if chunk.tgi.type_id == PLAY_NODE_TYPE {
                let (clip, mask, bindings) = clip_source(&mut data)?;
                (Some(clip), mask, bindings)
            } else {
                (None, None, PlayBindings::default())
            };
            let flags = data.word()?;
            let priority = data.word()?;
            data.skip(16)?;
            let speed = data.word()?;
            let actor = match data.word()? {
                0 => None,
                link => Some(name(graph, link, ACTOR_DEFINITION_TYPE, b"S_AD")?),
            };
            data.skip(28)?;
            sentinel(&mut data)?;
            Action::Animate {
                actor,
                clip,
                mask,
                bindings,
                flags,
                priority,
                speed,
                links: references(&mut data)?,
            }
        }
        _ => return Err(rcol::Error::Invalid("JAZZ action")),
    };
    if data.remaining() != b"/DGN" {
        return Err(rcol::Error::Invalid("JAZZ action end"));
    }
    Ok(result)
}

impl State {
    pub(super) fn parse(
        graph: &rcol::Rcol<'_>,
        state: &mut Reader<'_>,
    ) -> Result<Self, rcol::Error> {
        let flags = state.word()?;
        let link = state.word()?;
        let successors = references(state)?
            .into_iter()
            .map(|reference| name(graph, reference, STATE_TYPE, b"S_St"))
            .collect::<Result<_, _>>()?;
        let overlay = state.word()?;
        if !state.remaining().is_empty() {
            return Err(rcol::Error::Invalid("JAZZ state end"));
        }
        let index = chunk_of(graph, link, DECISION_GRAPH_TYPE)
            .ok_or(rcol::Error::Invalid("JAZZ state decision graph"))?;
        let mut data = Reader::tagged(graph.chunks[index].data, b"S_DG", "JAZZ decision graph")?;
        if data.word()? != 0x101 || data.word()? != 0 {
            return Err(rcol::Error::Invalid("JAZZ decision header"));
        }
        let mut nodes = BTreeMap::new();
        for reference in references(&mut data)? {
            if nodes.insert(reference, action(graph, reference)?).is_some() {
                return Err(rcol::Error::Invalid("JAZZ duplicate action"));
            }
        }
        let roots = references(&mut data)?;
        sentinel(&mut data)?;
        let mut seen = BTreeSet::new();
        if !data.remaining().is_empty()
            || roots
                .iter()
                .any(|root| !nodes.contains_key(root) || !seen.insert(root))
        {
            return Err(rcol::Error::Invalid("JAZZ decision roots"));
        }
        for node in nodes.values() {
            let invalid = match node {
                Action::Select { cases, .. } | Action::Random { choices: cases, .. } => cases
                    .iter()
                    .flat_map(|(_, links)| links)
                    .any(|id| !nodes.contains_key(id)),
                Action::Mirror { links, .. }
                | Action::Animate { links, .. }
                | Action::Prop { links, .. } => links.iter().any(|id| !nodes.contains_key(id)),
                _ => false,
            };
            if invalid {
                return Err(rcol::Error::Invalid("JAZZ decision links"));
            }
        }
        Ok(Self {
            flags,
            successors,
            overlay,
            roots,
            nodes,
        })
    }

    pub(super) fn entry_clips(&self) -> Option<Vec<PlayNode>> {
        if self.flags & ENTRY_STATE == 0
            || self.roots.is_empty()
            || self.roots.len() != self.nodes.len()
        {
            return None;
        }
        self.roots
            .iter()
            .map(|root| match self.nodes[root] {
                Action::Animate {
                    actor,
                    clip: Some(ClipSource::Key(clip)),
                    mask: None,
                    ref bindings,
                    flags,
                    ref links,
                    ..
                } if links.is_empty() && bindings.is_empty() => {
                    Some(PlayNode { actor, clip, flags })
                }
                _ => None,
            })
            .collect()
    }
}
