//! Saved SACS driver state and its JAZZ definition references.

use std::collections::{BTreeMap, BTreeSet};

use oh_dbpf::Tgi;
use thiserror::Error;

use crate::rcol::{self, reader::Reader, Target};

/// Persistence type selected by the native object reader for a SACS driver.
pub const DRIVER_TYPE: u32 = 0x2860_B6D5;
/// Resource type of the JAZZ state machine definition.
pub const GRAPH_TYPE: u32 = 0x02D5_DF13;
const DECISION_GRAPH_TYPE: u32 = 0x02EE_DB18;
const PLAY_NODE_TYPE: u32 = 0x02EE_DB5F;
const ACTOR_DEFINITION_TYPE: u32 = 0x02EE_DB2F;
/// State flag of a state an actor may be placed in directly.
const ENTRY_STATE: u32 = 0x2;

/// A driver recovered from the native payload directory.
#[derive(Debug, Eq, PartialEq)]
pub struct Driver {
    /// Exact installed JAZZ graph key.
    pub graph: Tgi,
    /// Reserved word preceding the driver option region.
    pub header_reserved: u32,
    /// First word in the driver option region, also used as the driver priority.
    pub priority: Option<i32>,
    /// Further option words present in the driver header.
    pub extra_options: Vec<u32>,
    /// Saved actor bindings and animation state in file order.
    pub actors: Vec<Actor>,
    /// Driver actor selector. Zero means no saved selector.
    pub selected_actor: u32,
    /// Reserved bytes between the selector and the parameter counts.
    pub parameter_flags: [u8; 2],
    /// Numeric parameter name and raw value pairs.
    pub parameters: Vec<(u32, u32)>,
    /// Text parameter name and UTF-16 code unit pairs, without lossy conversion.
    pub text_parameters: Vec<(u32, Vec<u16>)>,
}

/// One actor and its saved execution data.
#[derive(Debug, Eq, PartialEq)]
pub struct Actor {
    /// Actor name hash in the JAZZ definition.
    pub name: u32,
    /// Actor record's initial version word.
    pub version: u16,
    /// Object identifier bound to the actor. Zero means unbound.
    pub object: u64,
    /// Further option words in this actor header.
    pub extra_options: Vec<u32>,
    /// Three extension bytes discarded by the supported reader.
    pub extension: Option<[u8; 3]>,
    /// Six graph state hashes in the order used by the saved actor.
    pub states: [u32; 6],
    /// Actor word stored after the first five state hashes.
    pub flags: u32,
    /// Actor word following the final state hash.
    pub control: u32,
    /// Queued state hashes and their values.
    pub queued_states: Vec<(u32, u32)>,
    /// Saved intermediate driver-backed state operations.
    pub operations: Vec<DriverOperation>,
    /// Additional saved actor animation data.
    pub track: Track,
}

/// An actor operation carrying a reference to another native driver.
#[derive(Debug, Eq, PartialEq)]
pub struct DriverOperation {
    /// Saved state identifier.
    pub state: u32,
    /// Second saved operation word.
    pub value: u32,
    /// Signed native payload ordinal. Minus one denotes no reference.
    pub driver: i32,
}

/// Saved actor animation data and its layers.
#[derive(Debug, Eq, PartialEq)]
pub struct Track {
    /// Flags stored outside the layer array.
    pub flags: [u8; 2],
    /// Track option words discarded by the supported reader.
    pub options: Vec<u32>,
    /// Saved layers.
    pub layers: Vec<Layer>,
    /// Scalar word following the final layer.
    pub counter: u32,
}

/// One saved animation layer.
#[derive(Debug, Eq, PartialEq)]
pub struct Layer {
    /// 64-bit layer identifier.
    pub id: u64,
    /// 32-bit word following the identifier.
    pub value: u32,
    /// Saved flag byte and two reserved bytes.
    pub flags: [u8; 3],
    /// Actor hashes and their saved binding values.
    pub bindings: Vec<(u32, u32)>,
}

/// Declared actors, parameters and states in a JAZZ graph.
#[derive(Debug, Eq, PartialEq)]
pub struct GraphDefinitions {
    /// Hash of the state machine name.
    pub name: u32,
    /// Actor name hashes.
    pub actors: BTreeSet<u32>,
    /// Parameter names and raw default values.
    pub parameters: BTreeMap<u32, u32>,
    /// Graph state name hashes.
    pub states: BTreeSet<u32>,
    /// States whose internal decision graph declares no operations or roots.
    pub empty_states: BTreeSet<u32>,
    /// Entry states whose decision graph only starts independent clips,
    /// with those clips in root order.
    pub play_states: BTreeMap<u32, Vec<PlayNode>>,
}

/// A decision graph node that starts one clip on one actor and has no successors.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayNode {
    /// The `CLIP` resource.
    pub clip: Tgi,
    /// Name hash of the actor the clip plays on.
    pub actor: u32,
    /// Authored playback flags, kept as stored.
    pub flags: u32,
}

/// What a state's decision graph is known to do.
enum Decision {
    Empty,
    Plays(Vec<PlayNode>),
    Unknown,
}

/// Invalid saved native driver or JAZZ declaration.
#[derive(Debug, Error)]
pub enum Error {
    /// A region falls outside the payload or an RCOL graph reference is invalid.
    #[error(transparent)]
    Read(#[from] rcol::Error),
    /// A saved driver has a different type, graph key or envelope version.
    #[error("unsupported saved SACS driver header")]
    DriverHeader,
    /// A decoded driver has bytes after its final string.
    #[error("trailing bytes after saved SACS driver")]
    DriverTail,
    /// A state machine chunk does not have the supported definition layout.
    #[error("invalid JAZZ {0} definition")]
    Graph(&'static str),
}

/// Reads a driver's saved state without resolving resources or opening any services.
pub fn parse_driver(payload: super::NativePayload<'_>) -> Result<Driver, Error> {
    if payload.type_id != DRIVER_TYPE {
        return Err(Error::DriverHeader);
    }
    let mut data = Reader::new(payload.bytes, "saved SACS driver");
    let graph = Tgi {
        type_id: data.word()?,
        group: data.word()?,
        instance: u64::from_le_bytes(data.array()?),
    };
    if graph.type_id != GRAPH_TYPE || u16::from_le_bytes(data.array()?) != 0 {
        return Err(Error::DriverHeader);
    }
    let [options, actor_count] = data.array()?;
    let header_reserved = data.word()?;
    let priority = (options != 0)
        .then(|| data.word().map(|word| word as i32))
        .transpose()?;
    let extra_options = words(&mut data, options.saturating_sub(1))?;
    let actors = (0..actor_count)
        .map(|_| parse_actor(&mut data))
        .collect::<Result<_, _>>()?;

    let selected_actor = data.word()?;
    let parameter_flags = data.array()?;
    let [numeric_count, text_count] = data.array()?;
    let parameters = pairs(&mut data, numeric_count)?;
    let text_parameters = (0..text_count)
        .map(|_| {
            let name = data.word()?;
            let count = data.count()?;
            let units = data
                .take(
                    count
                        .checked_mul(2)
                        .ok_or(rcol::Error::Truncated("SACS text parameter"))?,
                )?
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                .collect();
            Ok::<_, rcol::Error>((name, units))
        })
        .collect::<Result<_, _>>()?;
    if !data.remaining().is_empty() {
        return Err(Error::DriverTail);
    }
    Ok(Driver {
        graph,
        header_reserved,
        priority,
        extra_options,
        actors,
        selected_actor,
        parameter_flags,
        parameters,
        text_parameters,
    })
}

fn parse_actor(data: &mut Reader<'_>) -> Result<Actor, rcol::Error> {
    let name = data.word()?;
    let version = u16::from_le_bytes(data.array()?);
    let [options, queue_count] = data.array()?;
    let object = u64::from_le_bytes(data.array()?);
    let (operation_count, extension) = if options == 0 {
        (0, None)
    } else {
        (data.array::<1>()?[0], Some(data.array()?))
    };
    let extra_options = words(data, options.saturating_sub(1))?;
    let s0 = data.word()?;
    let s1 = data.word()?;
    let s2 = data.word()?;
    let s3 = data.word()?;
    let s4 = data.word()?;
    let flags = data.word()?;
    let s5 = data.word()?;
    let control = data.word()?;
    let queued_states = pairs(data, queue_count)?;
    let operations = (0..operation_count)
        .map(|_| {
            let state = data.word()?;
            let value = data.word()?;
            let driver = data.word()? as i32;
            if driver < -1 {
                return Err(rcol::Error::Invalid("SACS nested driver ordinal"));
            }
            Ok(DriverOperation {
                state,
                value,
                driver,
            })
        })
        .collect::<Result<_, rcol::Error>>()?;
    let [track_options, flag0, flag1, layer_count] = data.array()?;
    let track_options = words(data, track_options)?;
    let layers = (0..layer_count)
        .map(|_| {
            let id = u64::from_le_bytes(data.array()?);
            let value = data.word()?;
            let [flag0, flag1, flag2, count] = data.array()?;
            Ok(Layer {
                id,
                value,
                flags: [flag0, flag1, flag2],
                bindings: (0..count)
                    .map(|_| {
                        let value = data.word()?;
                        let actor = data.word()?;
                        Ok((actor, value))
                    })
                    .collect::<Result<_, rcol::Error>>()?,
            })
        })
        .collect::<Result<_, rcol::Error>>()?;
    let track = Track {
        flags: [flag0, flag1],
        options: track_options,
        layers,
        counter: data.word()?,
    };
    Ok(Actor {
        name,
        version,
        object,
        extra_options,
        extension,
        states: [s0, s1, s2, s3, s4, s5],
        flags,
        control,
        queued_states,
        operations,
        track,
    })
}

fn words(data: &mut Reader<'_>, count: u8) -> Result<Vec<u32>, rcol::Error> {
    (0..count).map(|_| data.word()).collect()
}

fn pairs(data: &mut Reader<'_>, count: u8) -> Result<Vec<(u32, u32)>, rcol::Error> {
    (0..count)
        .map(|_| Ok((data.word()?, data.word()?)))
        .collect()
}

/// Reads definitions declared by the JAZZ state machine root and recognizes empty decision graphs.
pub fn parse_graph_definitions(bytes: &[u8]) -> Result<GraphDefinitions, Error> {
    let graph = rcol::parse(bytes)?;
    let root = graph
        .chunks
        .first()
        .filter(|chunk| chunk.tgi.type_id == GRAPH_TYPE)
        .ok_or(Error::Graph("S_SM"))?;
    let mut root = Reader::tagged(root.data, b"S_SM", "JAZZ root")?;
    if root.word()? != 0x202 {
        return Err(Error::Graph("S_SM version"));
    }
    let name = root.word()?;
    let actors = definition_rows(&graph, &mut root, b"S_AD", 0x100, |_| Ok(()))?
        .into_keys()
        .collect();
    let parameters = definition_rows(&graph, &mut root, b"S_PD", 0x100, |chunk| chunk.word())?;
    let state_rows = definition_rows(&graph, &mut root, b"S_St", 0x101, |chunk| {
        Ok(decision_graph(&graph, chunk).unwrap_or((0, Decision::Unknown)))
    })?;
    let empty_states = state_rows
        .iter()
        .filter_map(|(&name, (_, decision))| matches!(decision, Decision::Empty).then_some(name))
        .collect();
    let play_states = state_rows
        .iter()
        .filter_map(|(&name, (flags, decision))| match decision {
            Decision::Plays(nodes) if flags & ENTRY_STATE != 0 => Some((name, nodes.clone())),
            _ => None,
        })
        .collect();
    let states = state_rows.into_keys().collect();
    let animation_count = root.count()?;
    root.skip_items(animation_count, 12)?;
    if root.word()? != 0xdead_beef {
        return Err(Error::Graph("S_SM animation directory"));
    }
    root.skip_items(7, 4)?;
    if !root.remaining().is_empty() {
        return Err(Error::Graph("S_SM trailing bytes"));
    }
    Ok(GraphDefinitions {
        name,
        actors,
        parameters,
        states,
        empty_states,
        play_states,
    })
}

fn decision_graph(
    graph: &rcol::Rcol<'_>,
    state: &mut Reader<'_>,
) -> Result<(u32, Decision), rcol::Error> {
    let flags = state.word()?;
    let link = state.word()?;
    let successors = state.count()?;
    state.skip_items(successors, 4)?;
    state.skip(4)?; // The state ends with one word after the successor list.
    if !state.remaining().is_empty() {
        return Ok((flags, Decision::Unknown));
    }
    let Some(index) = chunk_of(graph, link, DECISION_GRAPH_TYPE) else {
        return Ok((flags, Decision::Unknown));
    };
    let mut decision = Reader::tagged(graph.chunks[index].data, b"S_DG", "JAZZ decision graph")?;
    if decision.word()? != 0x101 || decision.word()? != 0 {
        return Ok((flags, Decision::Unknown));
    }
    let count = decision.count()?;
    let nodes = (0..count)
        .map(|_| decision.word())
        .collect::<Result<Vec<_>, _>>()?;
    let count = decision.count()?;
    let roots = (0..count)
        .map(|_| decision.word())
        .collect::<Result<Vec<_>, _>>()?;
    if decision.word()? != 0xdead_beef || !decision.remaining().is_empty() {
        return Ok((flags, Decision::Unknown));
    }
    if nodes.is_empty() && roots.is_empty() {
        return Ok((flags, Decision::Empty));
    }
    // Only a graph whose every node is a root without successors runs
    // without decisions: each root starts its clip.
    let mut sorted = nodes.clone();
    sorted.sort_unstable();
    let mut sorted_roots = roots.clone();
    sorted_roots.sort_unstable();
    sorted_roots.dedup();
    if sorted != sorted_roots || sorted.windows(2).any(|w| w[0] == w[1]) {
        return Ok((flags, Decision::Unknown));
    }
    let mut plays = Vec::with_capacity(roots.len());
    for root in roots {
        match play_node(graph, root)? {
            Some(node) => plays.push(node),
            None => return Ok((flags, Decision::Unknown)),
        }
    }
    Ok((flags, Decision::Plays(plays)))
}

fn chunk_of(graph: &rcol::Rcol<'_>, reference: u32, type_id: u32) -> Option<usize> {
    let Some(Target::Chunk(index)) = graph.resolve(reference) else {
        return None;
    };
    (graph.chunks[index].tgi.type_id == type_id).then_some(index)
}

/// The layout of a play node without successors, as every installed one
/// of this version is stored.
fn play_node(graph: &rcol::Rcol<'_>, reference: u32) -> Result<Option<PlayNode>, rcol::Error> {
    let Some(index) = chunk_of(graph, reference, PLAY_NODE_TYPE) else {
        return Ok(None);
    };
    let mut node = Reader::tagged(graph.chunks[index].data, b"Play", "JAZZ play node")?;
    if node.word()? != 0x105 {
        return Ok(None);
    }
    let clip = node.itg()?;
    node.skip(16)?; // Optional companion resource key.
    node.skip(20)?;
    let first_end = node.word()?;
    node.skip(24)?;
    let second_end = node.word()?;
    let flags = node.word()?;
    node.skip(24)?; // Timing and blend values.
    let actor = node.word()?;
    node.skip(28)?; // Priority and layer values.
    let third_end = node.word()?;
    let successors = node.count()?;
    if [first_end, second_end, third_end] != [0xdead_beef; 3]
        || successors != 0
        || node.remaining() != b"/DGN"
    {
        return Ok(None);
    }
    let Some(actor) = chunk_of(graph, actor, ACTOR_DEFINITION_TYPE) else {
        return Ok(None);
    };
    let mut definition = Reader::tagged(graph.chunks[actor].data, b"S_AD", "JAZZ actor")?;
    if definition.word()? != 0x100 {
        return Ok(None);
    }
    Ok(Some(PlayNode {
        clip,
        actor: definition.word()?,
        flags,
    }))
}

fn definition_rows<T>(
    graph: &rcol::Rcol<'_>,
    root: &mut Reader<'_>,
    tag: &[u8; 4],
    version: u32,
    mut read_value: impl FnMut(&mut Reader<'_>) -> Result<T, rcol::Error>,
) -> Result<BTreeMap<u32, T>, Error> {
    let count = root.count()?;
    let mut definitions = BTreeMap::new();
    for _ in 0..count {
        let reference = root.word()?;
        let Some(Target::Chunk(index)) = graph.resolve(reference) else {
            return Err(Error::Graph("chunk reference"));
        };
        let mut chunk = Reader::tagged(graph.chunks[index].data, tag, "JAZZ definition")?;
        if chunk.word()? != version {
            return Err(Error::Graph("chunk version"));
        }
        let name = chunk.word()?;
        let value = read_value(&mut chunk)?;
        if definitions.insert(name, value).is_some() {
            return Err(Error::Graph("duplicate name"));
        }
    }
    Ok(definitions)
}
