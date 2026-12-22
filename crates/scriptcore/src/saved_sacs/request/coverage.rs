//! Offline survey of every installed JAZZ graph.
//!
//! Each decision node of each state runs alone through the ordinary
//! executor, so a row names the same check a live `SACS_FAIL` line would.
//! Alone, with a new driver and live objects, a node cannot show:
//! - `entry.*`: a deferred entry does not walk the decision graph;
//! - `plan.revisit_limit`: the links between nodes are cut;
//! - `Rand.no_choice` caused by the history, which is empty here;
//! - `track.*`: no controller takes the track change;
//! - `Prop.create` past the catalog parts: staging, registration and the
//!   scene entry, or a prop named by a text parameter;
//! - the clip of a template: scripts set its text, so `Play.template` only
//!   counts such nodes and says nothing about their clips.
//!
//! A request without a path to its target stops without any refusal. The
//! second survey looks for those.
//!
//! The survey prints resource keys, hashes and counters, never contents:
//! `R49` one finding, `R49G` a graph, `R49K` a clip of a graph, `R49C` totals.

use super::*;
use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    objd,
    save_native::sacs::{self, ClipSource},
    types,
};
use std::collections::HashMap;

const X: u32 = 0x050c_5d67;
const AGE: [u32; 2] = [0x1dc8_5dfc, 0x7c3e_1811];
const SPECIES: [u32; 2] = [0xc141_335b, 0x22e3_79c2];
/// Adult, child, toddler.
const AGES: [u32; 3] = [0xa413_5ff7, 0xfff7_5a95, 0x9f42_02b7];
/// Human, dog, little dog, cat, horse, deer, raccoon.
const KINDS: [u32; 7] = [
    0xe7b5_16cc,
    0x2095_3c2d,
    0x94bf_68a1,
    0x3a97_a3bb,
    0xe5c4_4e60,
    0x75d5_b2b9,
    0x06f9_3328,
];
const PROP_ALIAS: u32 = 0x139f_7591;
const ENTRY: u32 = 2;
/// Hash of the case name `default`.
const DEFAULT_CASE: u32 = 0x2ea8_fb98;

fn installed(vfs: &oh_vfs::Vfs, key: Tgi) -> Option<Tgi> {
    crate::manager_key::candidates(key).find(|key| vfs.get(key).is_some())
}

fn read(vfs: &oh_vfs::Vfs, key: Tgi) -> Result<Vec<u8>> {
    let entry = vfs.get(&key).context("absent")?;
    Ok(vfs.read(&entry)?.into_owned())
}

/// Every role holds a live object; props are looked up and assembled up to
/// the point where a world is needed.
struct Survey<'a> {
    vfs: &'a oh_vfs::Vfs,
    prop: Option<String>,
}

impl props::Scene for Survey<'_> {
    fn live(&self, _: u64) -> bool {
        true
    }
    fn has_clip(&self, key: Tgi) -> bool {
        crate::object_factory::clip_exists(key).unwrap_or(true)
    }
    fn random(&mut self) -> f64 {
        0.5
    }
    fn create_prop(&mut self, _: u64, mut key: Tgi, _: Option<&str>) -> props::PropOutcome {
        if key.type_id == PROP_ALIAS {
            key.type_id = types::OBJK;
        }
        let built = if key.type_id != types::OBJK {
            Err(anyhow::anyhow!("unsupported prop resource type"))
        } else if let Some(found) = installed(self.vfs, key) {
            read(self.vfs, found).and_then(|data| {
                anyhow::ensure!(
                    !objd::objk_has_component(&data, 0x2270_6efa)?,
                    "Sim prop requires an outfit"
                );
                crate::object_factory::catalog_parts(&data, false, false, None).map(drop)
            })
        } else {
            self.prop = Some(format!("Prop.absent\t{key}"));
            return props::PropOutcome::Absent;
        };
        match built {
            Ok(()) => props::PropOutcome::Created(9_999),
            Err(error) => {
                self.prop = Some(format!("Prop.cause\t{key} {error:#}"));
                props::PropOutcome::Refused
            }
        }
    }
    fn retire_prop(&mut self, _: u64) {}
}

fn links(node: &Action) -> Vec<u32> {
    match node {
        Action::Next(_) => Vec::new(),
        Action::Prop { links, .. }
        | Action::Mirror { links, .. }
        | Action::Animate { links, .. } => links.clone(),
        Action::Select { cases, .. } | Action::Random { choices: cases, .. } => {
            cases.iter().flat_map(|(_, l)| l).copied().collect()
        }
    }
}

/// The node without its continuations.
fn alone(node: &Action) -> Action {
    let mut node = node.clone();
    match &mut node {
        Action::Next(_) => {}
        Action::Prop { links, .. }
        | Action::Mirror { links, .. }
        | Action::Animate { links, .. } => links.clear(),
        Action::Select { cases, .. } | Action::Random { choices: cases, .. } => {
            cases.iter_mut().for_each(|(_, links)| links.clear());
        }
    }
    node
}

fn closure(start: impl IntoIterator<Item = u32>, next: impl Fn(u32) -> Vec<u32>) -> BTreeSet<u32> {
    let mut queue = start.into_iter().collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if seen.insert(id) {
            queue.extend(next(id));
        }
    }
    seen
}

/// Reads one clip the way a started track does.
fn clip_fault(
    vfs: &oh_vfs::Vfs,
    key: Tgi,
    seen: &mut HashMap<Tgi, Option<String>>,
) -> Option<String> {
    seen.entry(key)
        .or_insert_with(|| {
            let data = installed(vfs, key)
                .context("absent")
                .and_then(|found| read(vfs, found));
            match data.and_then(|data| Ok(oh_formats::clip::parse(&data).map(drop)?)) {
                Ok(()) => None,
                Err(error) => Some(format!("{error:#}")),
            }
        })
        .clone()
}

/// Graphs, states and the number of nodes behind one check.
type Count = (BTreeSet<u64>, BTreeSet<(u64, u32)>, usize);

struct Row<'a> {
    graph: Tgi,
    state: u32,
    node: u32,
    reachable: bool,
    counts: &'a mut BTreeMap<String, Count>,
}

impl Row<'_> {
    fn put(&mut self, check: &str, detail: impl std::fmt::Display) {
        println!(
            "R49\t{check}\t{:016X}\t{:08X}\t{:08X}\t{}\t{detail}",
            self.graph.instance,
            self.state,
            self.node,
            u8::from(self.reachable)
        );
        let slot = self.counts.entry(check.to_owned()).or_default();
        slot.0.insert(self.graph.instance);
        slot.1.insert((self.graph.instance, self.state));
        slot.2 += 1;
    }
}

/// Age and species of `x` and of `y`. Zero stands for an undeclared parameter.
type Pair = [(u32, u32); 2];

/// Every pair the graph can be told about.
fn pairs(graph: &GraphDefinitions) -> Vec<Pair> {
    let values = |name: u32, all: &[u32]| {
        if graph.parameters.contains_key(&name) {
            all.to_vec()
        } else {
            vec![0]
        }
    };
    let role = |index: usize| {
        let ages = values(AGE[index], &AGES);
        values(SPECIES[index], &KINDS)
            .into_iter()
            .flat_map(|kind| ages.iter().map(move |&age| (age, kind)).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    let y = role(1);
    role(0)
        .into_iter()
        .flat_map(|x| y.iter().map(move |&y| [x, y]).collect::<Vec<_>>())
        .collect()
}

/// Nodes a pair can reach: a case on its age or species is followed alone.
fn reachable_nodes(state: &State, pair: Option<Pair>) -> BTreeSet<u32> {
    let known = |parameter: u32| {
        let pair = pair?;
        (0..2).find_map(|i| match parameter {
            p if p == AGE[i] => Some(pair[i].0),
            p if p == SPECIES[i] => Some(pair[i].1),
            _ => None,
        })
    };
    closure(state.roots.iter().copied(), |id| {
        match state.nodes.get(&id) {
            Some(Action::Select { parameter, cases }) if known(*parameter).is_some() => cases
                .iter()
                .find(|(value, _)| Some(*value) == known(*parameter))
                .map(|(_, links)| links.clone())
                .unwrap_or_default(),
            Some(node) => links(node),
            None => Vec::new(),
        }
    })
}

/// What one fixed `Play` node finds for the pairs that reach it.
#[derive(Default)]
struct Plays {
    found: BTreeSet<Tgi>,
    kinds: BTreeSet<[u32; 2]>,
    diagnostic: BTreeSet<[u32; 2]>,
    /// The clip an animation request without a clip plays.
    default: BTreeSet<[u32; 2]>,
    refused: BTreeSet<[u32; 2]>,
}

#[test]
#[ignore = "walks every installed JAZZ graph through the player mount"]
fn installed_graphs_list_every_construct_the_executor_refuses() -> Result<()> {
    let vfs = crate::resources::player_vfs()?;
    let mut counts = BTreeMap::new();
    let mut clips = HashMap::new();
    let mut exists = HashMap::new();
    // Clips by name without the age code kept in the two top bytes.
    let mut names = HashMap::<u64, Vec<Tgi>>::new();
    for clip in vfs.iter_type(types::CLIP) {
        let key = clip.tgi();
        names.entry(key.instance << 16).or_default().push(key);
    }
    let missing = crate::clip_ids::clip_instance_from_name("a_missingAnimation_demo")
        .context("diagnostic clip name")?;
    let (mut graphs, mut states, mut nodes, mut live_states) = (0, 0, 0, 0);
    for entry in vfs.iter_type(sacs::GRAPH_TYPE) {
        let key = entry.tgi();
        graphs += 1;
        let graph = match sacs::parse_graph_definitions(&vfs.read(&entry)?) {
            Ok(graph) => Arc::new(graph),
            Err(error) => {
                Row {
                    graph: key,
                    state: 0,
                    node: 0,
                    reachable: true,
                    counts: &mut counts,
                }
                .put("graph.unread", error);
                continue;
            }
        };
        println!(
            "R49G\t{:016X}\t{:08X}\t{:08X}",
            key.instance, key.group, graph.name
        );
        let entries = graph
            .transitions
            .iter()
            .filter(|(_, state)| state.flags & ENTRY != 0)
            .map(|(&name, _)| name);
        let reached = closure(entries, |name| {
            let Some(state) = graph.transitions.get(&name) else {
                return Vec::new();
            };
            let next = state.nodes.values().filter_map(|node| match node {
                Action::Next(next) => Some(*next),
                _ => None,
            });
            state.successors.iter().copied().chain(next).collect()
        });
        // The usual requester is `x`; a graph without it is entered by any role.
        let owner = if graph.actors.contains(&X) {
            X
        } else {
            graph.actors.first().copied().unwrap_or(X)
        };
        let pairs = pairs(&graph);
        let mut plays = BTreeMap::<(u32, u32), Plays>::new();
        for (&name, state) in &graph.transitions {
            for &pair in &pairs {
                for id in reachable_nodes(state, Some(pair)) {
                    let Some(Action::Animate {
                        actor,
                        clip: Some(clip @ ClipSource::Key(base)),
                        flags,
                        ..
                    }) = state.nodes.get(&id)
                    else {
                        continue;
                    };
                    let mut driver = SavedDriver::new_runtime(key, Arc::clone(&graph), -2);
                    driver.set_actor(owner, 1);
                    driver.set_actor(0x050c_5d66, 2);
                    for (index, (age, species)) in pair.into_iter().enumerate() {
                        for (name, value) in [(AGE[index], age), (SPECIES[index], species)] {
                            if value != 0 {
                                driver.set_param(name, value);
                            }
                        }
                    }
                    let play = plays.entry((name, id)).or_default();
                    let kinds = pair.map(|(_, kind)| kind);
                    let actor = actor.unwrap_or(owner);
                    match driver.resolve_clip(owner, actor, *flags, clip, |key| {
                        *exists
                            .entry(*key)
                            .or_insert_with(|| installed(vfs, *key).is_some())
                    }) {
                        Ok(key) if key.instance << 16 != missing << 16 => {
                            play.found.insert(key);
                            play.kinds.insert(kinds);
                        }
                        // Diagnostic variants of a ready key keep its group.
                        Ok(key) if key.group != base.group => {
                            play.default.insert(kinds);
                        }
                        Ok(_) => {
                            play.diagnostic.insert(kinds);
                        }
                        Err(_) => {
                            play.refused.insert(kinds);
                        }
                    }
                }
            }
        }
        // A pair of species none of the graph's clips fit is never sent here.
        let supported = plays
            .values()
            .flat_map(|play| play.kinds.iter().copied())
            .collect::<BTreeSet<_>>();
        for &name in &graph.states {
            states += 1;
            let reachable = reached.contains(&name);
            live_states += usize::from(reachable);
            let mut row = Row {
                graph: key,
                state: name,
                node: 0,
                reachable,
                counts: &mut counts,
            };
            let Some(state) = graph.transitions.get(&name) else {
                row.put(&Check::StateGraph.to_string(), "");
                continue;
            };
            for id in reachable_nodes(state, None) {
                nodes += 1;
                row.node = id;
                let node = state.nodes.get(&id).context("checked decision link")?;
                let mut driver = SavedDriver::new_runtime(key, Arc::clone(&graph), -2);
                for (index, &actor) in graph.actors.iter().enumerate() {
                    driver.set_actor(actor, 1 + index as u64);
                }
                if matches!(node, Action::Prop { .. }) {
                    driver.bindings.clear();
                }
                let single = State {
                    flags: state.flags,
                    successors: Vec::new(),
                    overlay: state.overlay,
                    roots: vec![id],
                    nodes: [(id, alone(node))].into(),
                };
                let mut scene = Survey { vfs, prop: None };
                if let Err((_, check)) =
                    driver.decide_in(owner, &single, &mut Vec::new(), &mut scene)
                {
                    let check = check.to_string();
                    let (name, detail) = check.split_once(' ').unwrap_or((&check, ""));
                    row.put(name, detail);
                }
                if let Some((name, detail)) = scene.prop.as_deref().and_then(|p| p.split_once('\t'))
                {
                    row.put(name, detail);
                }
                match node {
                    Action::Random { flags, choices } => {
                        if flags & !1 != 0 {
                            row.put("Rand.unknown_flags", format_args!("{flags:08X}"));
                        } else if *flags != 0 {
                            row.put("Rand.flag_1", choices.len());
                        }
                    }
                    Action::Select { parameter, cases } => {
                        if cases.iter().any(|(value, _)| *value == DEFAULT_CASE) {
                            row.put("SoPn.default_case", format_args!("{parameter:08X}"));
                        }
                    }
                    Action::Animate { clip, mask, .. } => {
                        if let Some(mask) = mask.filter(|&mask| installed(vfs, mask).is_none()) {
                            row.put("Play.mask_absent", mask);
                        }
                        if let Some(ClipSource::Template(template)) = clip {
                            let slots = template.matches('{').count();
                            row.put("Play.template", format_args!("slots={slots}"));
                        }
                        let Some((ClipSource::Key(base), play)) =
                            clip.as_ref().zip(plays.get(&(name, id)))
                        else {
                            continue;
                        };
                        if play.found.is_empty() {
                            let others = names.get(&(base.instance << 16)).map_or(0, Vec::len);
                            row.put(
                                "Play.clip_absent_for_every_role",
                                format_args!("{base} other_ages_or_groups={others}"),
                            );
                        }
                        for (check, kinds) in [
                            ("Play.clip_and_missing_animation_absent", &play.refused),
                            ("Play.diagnostic_animation", &play.diagnostic),
                            ("Play.default_clip", &play.default),
                        ] {
                            let kinds = kinds.intersection(&supported).collect::<Vec<_>>();
                            if !kinds.is_empty() {
                                row.put(check, format_args!("{base} {kinds:08X?}"));
                            }
                        }
                        for &key in &play.found {
                            println!("R49K\t{:016X}\t{:016X}", row.graph.instance, key.instance);
                            if let Some(error) = clip_fault(vfs, key, &mut clips) {
                                row.put("track.clip_unreadable", format_args!("{key} {error}"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    for (check, (graphs, states, nodes)) in &counts {
        println!("R49C\t{check}\t{}\t{}\t{nodes}", graphs.len(), states.len());
    }
    println!("R49T\tgraphs={graphs} states={states} reachable_states={live_states} nodes={nodes}");
    anyhow::ensure!(nodes != 0, "the install has no JAZZ nodes");
    Ok(())
}

/// The first step of the search that let no public state be crossed.
fn without_public_states(graph: &GraphDefinitions, from: u32, target: u32) -> Option<u32> {
    path_step(graph, from, target, 0, |flags| flags & PUBLIC != 0)
}

/// Rows: `R58P` a graph and its requests from an entry state to a public one
/// that have a path only through a public state, `R58N` those without any
/// path, `R58L` a loop that enters itself again for want of a way back, `R58S`
/// a loop that would stop, `R58R` a state inside a round that only an explicit
/// state leads back from, `R58C` the totals.
#[test]
#[ignore = "reads every installed JAZZ graph through the player mount"]
fn installed_graphs_list_the_requests_that_cross_a_public_state() -> Result<()> {
    let vfs = crate::resources::player_vfs()?;
    let mut counts = BTreeMap::<&str, usize>::new();
    for entry in vfs.iter_type(sacs::GRAPH_TYPE) {
        let Ok(graph) = sacs::parse_graph_definitions(&vfs.read(&entry)?) else {
            continue;
        };
        *counts.entry("graphs").or_default() += 1;
        let with = |flag: u32| {
            let states = graph.transitions.iter();
            states
                .filter(move |(_, state)| state.flags & flag != 0)
                .map(|(&name, _)| name)
        };
        let (mut opened, mut closed) = (Vec::new(), Vec::new());
        for from in with(ENTRY) {
            for target in with(PUBLIC).filter(|&target| target != from) {
                *counts.entry("requests").or_default() += 1;
                let now = next_edge(&graph, from, target, Way::ToTarget);
                match (without_public_states(&graph, from, target), now) {
                    (None, Some(_)) => opened.push(format!("{from:08X}>{target:08X}")),
                    (_, None) => closed.push(format!("{from:08X}>{target:08X}")),
                    (Some(old), Some(new)) if old != new => {
                        *counts.entry("other_step").or_default() += 1;
                    }
                    _ => *counts.entry("same_step").or_default() += 1,
                }
            }
        }
        for (row, found) in [("R58P", &opened), ("R58N", &closed)] {
            if !found.is_empty() {
                *counts.entry(row).or_default() += found.len();
                *counts
                    .entry(if row == "R58P" {
                        "graphs_P"
                    } else {
                        "graphs_N"
                    })
                    .or_default() += 1;
                println!(
                    "{row}\t{:016X}\t{:08X}\t{}\t{}",
                    entry.tgi().instance,
                    graph.name,
                    found.len(),
                    found.join(" ")
                );
            }
        }
        for home in with(LOOP) {
            let round = closure([home], |at| {
                let states = graph.transitions.get(&at).into_iter();
                states
                    .flat_map(|state| state.successors.iter().copied())
                    .filter(|next| graph.transitions[next].flags & PUBLIC == 0)
                    .collect()
            });
            *counts.entry("loops").or_default() += 1;
            let barred = |flags| flags & (PUBLIC | EXPLICIT) != 0;
            let row = if path_step(&graph, home, home, 0, barred).is_some() {
                None
            } else if next_edge(&graph, home, home, Way::ToLoop) == Some(home) {
                Some("R58L")
            } else {
                Some("R58S")
            };
            if let Some(row) = row {
                *counts.entry(row).or_default() += 1;
                println!("{row}\t{:016X}\t{home:08X}", entry.tgi().instance);
            }
            for at in round.into_iter().filter(|&at| at != home) {
                let strict = next_edge(&graph, at, home, Way::ToLoop);
                if strict.is_none() && next_edge(&graph, at, home, Way::ToTarget).is_some() {
                    *counts.entry("R58R").or_default() += 1;
                    println!("R58R\t{:016X}\t{home:08X}\t{at:08X}", entry.tgi().instance);
                }
            }
        }
    }
    println!("R58C\t{counts:?}");
    anyhow::ensure!(counts.contains_key("graphs"), "no installed graphs");
    Ok(())
}

/// An actor is on its way into a loop or inside its round when a script asks
/// for a state elsewhere. Every selection is drawn at random and clips take no
/// time, so only the choice of the next state counts.
///
/// Rows: `R58T` a loop, the state the actor starts in and the targets with
/// a path that no run reached, `R58U` those that only some runs reached,
/// `R58V` the totals. Starts with no way back into the loop are only counted.
#[test]
#[ignore = "reads every installed JAZZ graph through the player mount"]
fn installed_loops_let_go_of_an_actor_with_a_target_elsewhere() -> Result<()> {
    const RUNS: u64 = 12;
    let vfs = crate::resources::player_vfs()?;
    let mut counts = BTreeMap::<&str, usize>::new();
    for entry in vfs.iter_type(sacs::GRAPH_TYPE) {
        let Ok(mut graph) = sacs::parse_graph_definitions(&vfs.read(&entry)?) else {
            continue;
        };
        for node in graph
            .transitions
            .values_mut()
            .flat_map(|state| state.nodes.values_mut())
        {
            let branches = match node {
                Action::Next(_) | Action::Random { .. } => continue,
                Action::Select { cases, .. } => {
                    cases.iter().map(|(_, links)| links.clone()).collect()
                }
                Action::Prop { links, .. }
                | Action::Mirror { links, .. }
                | Action::Animate { links, .. } => vec![links.clone()],
            };
            let even = |links| (1f32.to_bits(), links);
            *node = Action::Random {
                flags: 0,
                choices: branches.into_iter().map(even).collect(),
            };
        }
        let graph = Arc::new(graph);
        let states = |flag: u32| {
            let states = graph.transitions.iter();
            states.filter(move |(_, state)| state.flags & flag != 0)
        };
        let Some(&role) = graph.actors.first() else {
            *counts.entry("graphs_without_roles").or_default() += 1;
            continue;
        };
        for (&home, _) in states(LOOP) {
            let round = closure([home], |at| {
                let states = graph.transitions.get(&at).into_iter();
                states
                    .flat_map(|state| state.successors.iter().copied())
                    .filter(|next| graph.transitions[next].flags & (PUBLIC | EXPLICIT) == 0)
                    .collect()
            });
            for &start in &round {
                let mut rows = BTreeMap::<&str, Vec<String>>::new();
                let place = if start == home { "home" } else { "inside" };
                for (&target, _) in states(PUBLIC).filter(|&(&target, _)| target != home) {
                    if next_edge(&graph, home, target, Way::ToTarget) == Some(home) {
                        continue;
                    }
                    if start != home && next_edge(&graph, start, home, Way::ToLoop).is_none() {
                        // Without a way out either the original drops the
                        // target, and so does OpenHood.
                        let out = next_edge(&graph, start, target, Way::OutOf(home));
                        *counts
                            .entry(match out {
                                Some(_) => "no_way_back",
                                None => "no_way_back_or_out",
                            })
                            .or_default() += 1;
                        continue;
                    }
                    *counts.entry(place).or_default() += 1;
                    let reached = (0..RUNS)
                        .filter(|&run| {
                            arrives(entry.tgi(), &graph, role, [start, home, target], run)
                        })
                        .count() as u64;
                    let row = match reached {
                        0 => "R58T",
                        RUNS => continue,
                        _ => "R58U",
                    };
                    rows.entry(row).or_default().push(format!("{target:08X}"));
                }
                for (row, targets) in rows {
                    *counts
                        .entry(match (row, place) {
                            ("R58T", "home") => "home_never",
                            ("R58T", _) => "inside_never",
                            (_, "home") => "home_sometimes",
                            _ => "inside_sometimes",
                        })
                        .or_default() += targets.len();
                    println!(
                        "{row}\t{:016X}\t{home:08X}\t{start:08X}\t{}\t{}",
                        entry.tgi().instance,
                        targets.len(),
                        targets.join(" ")
                    );
                }
            }
        }
    }
    println!("R58V\t{counts:?}");
    anyhow::ensure!(counts.contains_key("home"), "no installed graphs");
    anyhow::ensure!(
        !counts.contains_key("home_never") && !counts.contains_key("inside_never"),
        "a loop keeps an actor for ever"
    );
    Ok(())
}

/// The states in which roles gather, and how a graph gets into and out of
/// them. A group that steps from a shared state straight into another join
/// state would wait for itself.
#[test]
#[ignore = "reads every installed JAZZ graph through the player mount"]
fn installed_join_states_are_not_entered_by_a_group() -> Result<()> {
    let vfs = crate::resources::player_vfs()?;
    let mut counts = BTreeMap::<&str, usize>::new();
    for entry in vfs.iter_type(sacs::GRAPH_TYPE) {
        let Ok(graph) = sacs::parse_graph_definitions(&vfs.read(&entry)?) else {
            continue;
        };
        let flags = |state: &u32| graph.transitions.get(state).map_or(0, |s| s.flags);
        for (&at, state) in &graph.transitions {
            let mut count = |what, amount| *counts.entry(what).or_default() += amount;
            if state.flags & JOIN != 0 {
                count("join", 1);
                count("join_with_nodes", usize::from(!state.nodes.is_empty()));
                count(
                    "join_with_other_flags",
                    usize::from(state.flags & 0x7f != 0),
                );
                let shared = |next: &&u32| flags(next) & SYNC != 0;
                count(
                    "join_to_shared",
                    state.successors.iter().filter(shared).count(),
                );
            }
            for next in state
                .successors
                .iter()
                .filter(|next| flags(next) & JOIN != 0)
            {
                if state.flags & (SYNC | JOIN) != 0 {
                    count("group_to_join", 1);
                    println!("R58J\t{:016X}\t{at:08X}\t{next:08X}", entry.tgi().instance);
                }
            }
        }
    }
    println!("R58K\t{counts:?}");
    Ok(())
}

/// Whether an actor in `start` of the loop `home` gets to `target`. In `home`
/// itself it has just been sent there, and the request waits behind that.
fn arrives(
    key: Tgi,
    graph: &Arc<sacs::GraphDefinitions>,
    role: u32,
    [start, home, target]: [u32; 3],
    run: u64,
) -> bool {
    const STEPS: u32 = 120;
    let mut driver = SavedDriver::new_runtime(key, graph.clone(), -2);
    let mut out = Frame::default();
    driver.set_actor(role, 801);
    let mut playback = driver.take_playback(role);
    (playback.current, playback.returning) = (start, home);
    if start == home {
        playback.pending = home;
        playback.destination = Some(Request {
            state: home,
            flags: NORMAL,
        });
    } else {
        playback.loop_state = home;
    }
    playback.dirty = true;
    driver.actors.insert(role, playback);
    assert_eq!(driver.request(role, target, NORMAL, &mut out), 0);
    let mut seed = run * 0x9E37_79B9 + 1;
    let mut random = || {
        seed = seed
            .wrapping_mul(0x5851_F42D_4C95_7F2D)
            .wrapping_add(0x1405_7B7E);
        (seed >> 33) as f64 / f64::from(1u32 << 31)
    };
    (0..STEPS).any(|_| {
        driver.advance(&mut out, |_| true, &mut random) && driver.actors[&role].current == target
    })
}
