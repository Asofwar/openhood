//! Schedule driver mutations while the world is borrowed. Run script
//! delegates only after releasing it, including for synchronous notifications.

#[cfg(native_stubs)]
use super::component_queries::{playback::find_clip, SavedComponents, RUNS_IN_REALTIME};
use super::{live_driver, record_unimplemented, Reader, READERS, SACS_ENTER_STATE};
use crate::route_search::scoring::NativeRandom;
#[cfg(native_stubs)]
use crate::saved_sacs::TrackChange;
use crate::saved_sacs::{
    Bridge, ClipAction, ClipEvent, EnterRelease, Frame, Listener, Refusal, SavedDriver,
};
use oh_dbpf::Tgi;
#[cfg(native_stubs)]
use oh_world::native_objects::effect::EffectCommand;

#[cfg(any(native_stubs, test))]
pub(crate) mod acquire;
#[cfg(native_stubs)]
pub(crate) mod cas_reset;
#[cfg(native_stubs)]
mod clip_links;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod clips;
#[cfg_attr(native_stubs, allow(unsafe_code))]
pub(crate) mod composite;
#[cfg(native_stubs)]
pub(crate) mod long_wait;
#[cfg(native_stubs)]
pub(super) mod props;
pub(super) mod release;
#[cfg(native_stubs)]
pub(crate) mod strings;

#[cfg(native_stubs)]
pub(super) use clip_links::{retire_clip_effects, retire_gait_effects, ClipEffect};

const REQUEST: &str = "SACS_RequestStateImpl";

/// Read once: track changes are committed every frame.
pub(crate) fn query_trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("OPENHOOD_QUERY_TRACE").is_some())
}
const ENSURE_ANIMATION: u32 = 0x200;

pub(crate) fn default_priority(handle: u32) -> u32 {
    super::with_driver(handle, |driver| driver.default_priority()).unwrap_or((-3_i32) as u32)
}

#[cfg(native_stubs)]
pub(crate) fn set_text(handle: u32, name: u32, value: Option<Vec<u16>>) {
    if super::with_driver(handle, |driver| {
        driver.set_param_text(name, value.as_deref())
    })
    .is_some_and(|result| result.is_err())
    {
        record_unimplemented("SACS_SetParamStringImpl");
    }
}

#[cfg(native_stubs)]
pub(crate) fn can_pause(handle: u32, actor: u32) -> i8 {
    i8::from(super::with_driver(handle, |d| d.can_pause(actor)).unwrap_or(false))
}

#[cfg(native_stubs)]
pub(crate) fn pause(handle: u32, actor: u32, pause: bool) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(d) = open_driver(reader, handle) else {
        return 0;
    };
    let accepted = d.set_paused(actor, pause);
    if !pause && (d.needs_update() || d.pending_entry().is_some() && !d.entry_suspended()) {
        schedule(reader, handle);
    }
    i8::from(accepted)
}

pub(super) fn random_stream() -> NativeRandom {
    #[cfg(native_stubs)]
    let seed = crate::random::configured_seed().unwrap_or_else(crate::random::clock_seed);
    #[cfg(not(native_stubs))]
    let seed = 1;
    NativeRandom::new(seed)
}

fn unsupported(reader: &mut Reader, entry: &'static str) {
    let count = reader.unimplemented.entry(entry).or_default();
    *count = count.saturating_add(1);
}

/// The call a refusal is counted for. An update pass also finishes work
/// that earlier requests queued, so it knows the driver but no request.
#[derive(Clone, Copy)]
pub(super) struct Origin {
    path: &'static str,
    /// The step of the call that refused, empty for the call itself.
    step: &'static str,
    graph: Option<Tgi>,
    handle: u32,
    actor: u32,
    state: u32,
    flags: u32,
}

impl Origin {
    pub(super) fn new(reader: &mut Reader, path: &'static str, handle: u32) -> Self {
        let graph = driver(reader, handle).map(|driver| driver.graph_key());
        Self::detached(path, handle, graph)
    }

    /// For a driver that has already left the reader, or for several.
    pub(super) fn detached(path: &'static str, handle: u32, graph: Option<Tgi>) -> Self {
        Self {
            path,
            step: "",
            graph,
            handle,
            actor: 0,
            state: 0,
            flags: 0,
        }
    }

    fn request(mut self, actor: u32, state: u32, flags: u32) -> Self {
        (self.actor, self.state, self.flags) = (actor, state, flags);
        self
    }

    /// The same call at one of its steps; the call path is kept.
    pub(super) fn step(mut self, step: &'static str) -> Self {
        self.step = step;
        self
    }
}

/// One line per refusal: the entry point it is counted under, the code
/// path, the driver and the request of the call, then the failing check.
fn fail_line(entry: &str, origin: &Origin, detail: std::fmt::Arguments<'_>) -> String {
    trace_line("SACS_FAIL", entry, origin, detail)
}

/// A `Prop` node whose definition no mounted package has. The node creates
/// nothing and the pass goes on, so this is a notice and counts nothing.
#[cfg(any(native_stubs, test))]
pub(super) fn absent_prop_line(origin: &Origin, key: Tgi) -> String {
    trace_line(
        "SACS_PROP_ABSENT",
        REQUEST,
        origin,
        format_args!(
            "resource={:08X}:{:08X}:{:016X}",
            key.type_id, key.group, key.instance
        ),
    )
}

/// `SetActor` with an object: either the role was left alone, or an owned
/// role gave up `displaced` for an object whose components are not known.
#[cfg(any(native_stubs, test))]
pub(super) fn set_actor_line(
    origin: &Origin,
    role: u32,
    object: u64,
    displaced: Option<u64>,
    check: &str,
) -> String {
    let outcome = match displaced {
        Some(old) => format!("displaced={old:016X}"),
        None => "role=kept".to_owned(),
    };
    trace_line(
        "SACS_SET_ACTOR",
        "SetActor",
        origin,
        format_args!("actor={role:08X} object={object:016X} {outcome} check={check}"),
    )
}

#[cfg(native_stubs)]
pub(super) fn trace_set_actor(
    origin: &Origin,
    role: u32,
    object: u64,
    displaced: Option<u64>,
    check: &str,
) {
    if query_trace() {
        eprintln!("{}", set_actor_line(origin, role, object, displaced, check));
    }
}

/// The approximation of an interrupted pass: entering a state takes back
/// the prop a `Prop` node created on the actor's role.
#[cfg(any(native_stubs, test))]
pub(super) fn enter_release_line(origin: &Origin, release: &EnterRelease) -> String {
    trace_line(
        "SACS_ENTER_RELEASE",
        SACS_ENTER_STATE,
        origin,
        format_args!(
            "actor={:08X} object={:016X} state={:08X} check=interrupted_pass_approximated",
            release.actor, release.object, release.state
        ),
    )
}

#[cfg(native_stubs)]
fn trace_enter_releases(frame: &mut Frame, origin: &Origin) {
    for release in frame.enter_releases.drain(..) {
        if query_trace() {
            eprintln!("{}", enter_release_line(origin, &release));
        }
    }
}

fn trace_line(tag: &str, entry: &str, origin: &Origin, detail: std::fmt::Arguments<'_>) -> String {
    let graph = origin.graph.map_or_else(
        || "none".to_owned(),
        |key| {
            format!(
                "{:08X}:{:08X}:{:016X}",
                key.type_id, key.group, key.instance
            )
        },
    );
    let dot = if origin.step.is_empty() { "" } else { "." };
    format!(
        "{tag} entry={entry} path={}{dot}{} graph={graph} handle={:08X} req_actor={:08X} \
         req_state={:08X} req_flags={:08X} {detail}",
        origin.path, origin.step, origin.handle, origin.actor, origin.state, origin.flags
    )
}

/// Counts the refusal and names it when `OPENHOOD_QUERY_TRACE` is set.
#[cfg(native_stubs)]
pub(super) fn refuse(
    reader: &mut Reader,
    entry: &'static str,
    origin: &Origin,
    detail: std::fmt::Arguments<'_>,
) {
    if query_trace() {
        eprintln!("{}", fail_line(entry, origin, detail));
    }
    unsupported(reader, entry);
}

/// A scene receiver that never took the entry of a surviving object is
/// counted at the frame boundary under the native that created the object.
/// A JAZZ prop is named with the call that created it.
#[cfg(any(native_stubs, test))]
pub(super) fn scene_entry_line(entry: &str, guid: u64, prop: Option<&Origin>) -> String {
    let detail = format!("object={guid:016X} check=entry_not_delivered");
    match prop {
        Some(origin) => fail_line(entry, &origin.step("scene_entry"), format_args!("{detail}")),
        None => format!("SCENE_ENTRY_FAIL entry={entry} path=scene_entry {detail}"),
    }
}

fn refuse_steps(reader: &mut Reader, entry: &'static str, origin: &Origin, steps: &[Refusal]) {
    if query_trace() {
        for step in steps {
            eprintln!("{}", fail_line(entry, origin, format_args!("{step}")));
        }
    }
    unsupported(reader, entry);
}

fn schedule(reader: &mut Reader, handle: u32) {
    if !reader.pending_sacs_entries.contains(&handle) {
        reader.pending_sacs_entries.push(handle);
    }
}

/// Puts a restored driver on the frame list if it has work of its own.
pub(super) fn schedule_restored(reader: &mut Reader, handle: u32) {
    if driver(reader, handle).is_some_and(|item| item.needs_update()) {
        schedule(reader, handle);
    }
}

pub(super) fn commit(reader: &mut Reader, frame: &mut Frame, origin: &Origin) {
    #[cfg(native_stubs)]
    trace_enter_releases(frame, origin);
    #[cfg(native_stubs)]
    props::retire(reader, frame.retired_props.drain(..), origin);
    #[cfg(not(native_stubs))]
    let _ = origin;
    for bridge in frame.release.drain(..) {
        let (handle, actor) = match bridge {
            Bridge::Live(handle, actor) => (handle, actor),
            Bridge::Saved(ordinal, actor) => {
                let Some((&handle, _)) = reader
                    .object_handles
                    .iter()
                    .find(|(_, value)| **value == ordinal)
                else {
                    continue;
                };
                (handle, actor)
            }
        };
        if driver(reader, handle).is_some_and(|driver| driver.resume_bridge(actor)) {
            schedule(reader, handle);
        }
    }
    #[cfg(native_stubs)]
    let listener = match reader.object_handles.get(&origin.handle) {
        Some(&ordinal) => Listener::Saved(ordinal),
        None => Listener::Live(origin.handle),
    };
    #[cfg(native_stubs)]
    for change in frame.changes.drain(..) {
        let object = match change {
            TrackChange::StopAll { object }
            | TrackChange::Stop { object, .. }
            | TrackChange::StopClip { object, .. }
            | TrackChange::Play { object, .. } => object,
        };
        frame.changed.insert(object);
        // The reset of a role also stops the effect the role may name, with
        // a soft transition.
        if matches!(change, TrackChange::StopAll { .. }) && reader.world.effect(object).is_some() {
            let stop = EffectCommand::Stop { transition: 0 };
            super::swarm::transition_in(reader, object, stop);
        }
        // Written out only for a refusal: the names of a clip are long.
        let trace = query_trace().then(|| change.clone());
        let applied = match reader.components.get_mut(&object) {
            Some(components) => {
                let applied = components.apply_sacs(change, listener);
                // The original starts and stops clips before it reports
                // the state, so these come before the events of this pass.
                let fired = components.take_clip_events(object);
                let events = fired.into_iter().map(|event| (frame.committed, event));
                frame.clip_events.extend(events);
                applied
            }
            None => Err("no_components"),
        };
        if let Err(check) = applied {
            if reader.world.handle_for_guid(object).is_some() {
                // An object known to have no Animation never gets here: its
                // Play node is skipped. The line names the refusing check.
                let known = reader.components.contains_key(&object);
                let change = trace.map_or_else(String::new, |change| format!("{change:?}"));
                refuse(
                    reader,
                    REQUEST,
                    &origin.step("track"),
                    format_args!(
                        "object={object:016X} components={known} check={check} change={change}"
                    ),
                );
            }
        }
    }
    #[cfg(native_stubs)]
    {
        frame.committed = frame.events.len();
    }
}

/// The driver a clip reports to.
fn listening_driver(reader: &mut Reader, listener: Listener) -> Option<&mut SavedDriver> {
    match listener {
        Listener::Live(handle) => driver(reader, handle),
        Listener::Saved(ordinal) => match reader.payloads.get_mut(ordinal) {
            Some(Some(super::SavedPayload::Driver(driver))) => Some(&mut **driver),
            _ => None,
        },
        Listener::Gait => None,
    }
}

/// Passes the script event of a clip through the filters of its driver.
fn heard_clip_event(
    reader: &mut Reader,
    listener: Listener,
    id: u32,
) -> Option<crate::saved_event_queues::Event> {
    let event = listening_driver(reader, listener).and_then(|driver| driver.clip_event(id));
    if query_trace() {
        let heard = event.is_some();
        eprintln!("SACS_CLIP_EVENT driver={listener:X?} id={id} heard={heard}");
    }
    event
}

/// Turns the waiting script events of the drivers that are `leaving` into
/// events of the frame, and their roles into objects. Such a driver is gone
/// when the frame is delivered.
#[cfg(native_stubs)]
fn settle_clip_events(
    reader: &mut Reader,
    frame: &mut Frame,
    leaving: impl Fn(&mut Reader, Listener) -> bool,
) {
    let mut added = 0;
    for (older, event) in std::mem::take(&mut frame.clip_events) {
        let at = older + added;
        match event.action {
            ClipAction::Script { listener, id } if leaving(reader, listener) => {
                if let Some(event) = heard_clip_event(reader, listener, id) {
                    frame.events.insert(at, event);
                    added += 1;
                }
            }
            // A driver whose clips still need its roles stays for them.
            ClipAction::Role { listener, action }
                if leaving(reader, listener)
                    && !listening_driver(reader, listener).is_some_and(|d| d.roles_in_use()) =>
            {
                if let Some(action) = clip_links::resolve(reader, event.object, listener, action) {
                    frame.clip_events.push((at, ClipEvent { action, ..event }));
                }
            }
            _ => frame.clip_events.push((at, event)),
        }
    }
    frame.committed += added;
}

/// Carries out one event of a clip. A script event reads the filters only
/// now, because the handler of an earlier event can change them, the driver
/// or the world.
pub(super) fn deliver_clip_event(clip_event: ClipEvent) {
    #[cfg(native_stubs)]
    let mut sound = None;
    let event = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        match clip_event.action {
            ClipAction::Script { listener, id } => heard_clip_event(reader, listener, id),
            #[cfg(native_stubs)]
            ClipAction::Show(shown) => {
                show_object(reader, clip_event.object, shown);
                None
            }
            #[cfg(native_stubs)]
            action => {
                sound = clip_links::carry_out(reader, clip_event.object, action);
                None
            }
            // Only a mounted world plays clips.
            #[cfg(not(native_stubs))]
            _ => None,
        }
    };
    #[cfg(native_stubs)]
    if let Some(sound) = sound {
        clip_links::play(clip_event.object, &sound);
    }
    if event.is_some_and(|event| !event.dispatch()) {
        record_unimplemented("EventQueue_OnNativeEvent");
    }
}

/// The visibility event of a clip. It opens or closes the gate that scripts
/// reach through `World_ObjectSetHiddenFlags`, without a fade, and leaves the
/// footprint alone.
#[cfg(native_stubs)]
fn show_object(reader: &mut Reader, object: u64, shown: bool) {
    if query_trace() {
        eprintln!("CLIP_EVENT_SHOW object={object:016X} shown={shown}");
    }
    let components = reader.components.get(&object);
    if components
        .and_then(SavedComponents::animation_flags)
        .is_some_and(|flags| flags & RUNS_IN_REALTIME != 0)
    {
        // Objects of the interface only change the model in the scene.
        reader.world.show_scene_model(object, shown);
        return;
    }
    let is_sim = components.is_some_and(SavedComponents::is_sim);
    if reader.world.set_object_visible(object, shown) {
        reader.touch(object);
    }
    if is_sim && !shown {
        super::scene_media::detach_in(reader, object, false);
    }
}

pub(super) fn deliver(frame: Frame) {
    #[cfg(native_stubs)]
    for guid in frame.changed {
        if !super::component_queries::playback::dispatch_finished(guid) {
            if query_trace() {
                eprintln!(
                    "SACS_FAIL entry=Animation_SetPMAAnimationFinishedCallback object={guid:016X} \
                     check=finished_callback"
                );
            }
            record_unimplemented("Animation_SetPMAAnimationFinishedCallback");
        }
    }
    let mut fired = frame.clip_events.into_iter().peekable();
    for (index, event) in frame.events.into_iter().enumerate() {
        while let Some((_, event)) = fired.next_if(|&(older, _)| older <= index) {
            deliver_clip_event(event);
        }
        if !event.dispatch() {
            record_unimplemented("EventQueue_OnNativeEvent");
        }
    }
    fired.for_each(|(_, event)| deliver_clip_event(event));
}

/// The driver behind a handle a script still holds.
fn open_driver(reader: &mut Reader, handle: u32) -> Option<&mut SavedDriver> {
    if reader.closed_drivers.contains(&handle) {
        return None;
    }
    driver(reader, handle)
}

fn driver(reader: &mut Reader, handle: u32) -> Option<&mut SavedDriver> {
    live_driver(
        &mut reader.runtime_drivers,
        &reader.object_handles,
        &mut reader.payloads,
        handle,
    )
}

pub(crate) fn enter_sacs_state(handle: u32, actor: u32, state: u32) {
    let mut frame = Frame::default();
    {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        if reader.closed_drivers.contains(&handle) {
            return;
        }
        let origin = Origin::new(reader, "enter", handle).request(actor, state, 0);
        let world = &reader.world;
        // A newly created model has no restored pose. Its entry has to drive
        // the Animation controller through the graph's Play nodes.
        #[cfg(native_stubs)]
        let animated_model = reader
            .runtime_driver_hosts
            .get(&handle)
            .filter(|guid| reader.dynamic.contains_key(guid))
            .and_then(|guid| reader.components.get(guid))
            .is_some_and(|c| !c.is_sim() && c.has_animation_component());
        #[cfg(not(native_stubs))]
        let animated_model = false;
        let Some(driver) = live_driver(
            &mut reader.runtime_drivers,
            &reader.object_handles,
            &mut reader.payloads,
            handle,
        ) else {
            return;
        };
        if !animated_model
            && !driver.needs_update()
            && driver
                .queue_initial_enter(actor, state, |guid| world.handle_for_guid(guid).is_some())
                .is_some()
        {
            schedule(reader, handle);
        } else {
            match driver.enter(actor, state, &mut frame) {
                Ok(()) => {
                    if driver.needs_update() {
                        schedule(reader, handle);
                    }
                }
                Err(step) => refuse_steps(reader, SACS_ENTER_STATE, &origin, &[step]),
            }
            commit(reader, &mut frame, &origin);
        }
    }
    deliver(frame);
}

pub(crate) fn request_state(
    handle: u32,
    actor: u32,
    state: u32,
    flags: u32,
    _timeout: u32,
    bridge: u32,
    bridge_actor: u32,
) -> i32 {
    let mut frame = Frame::default();
    let result = {
        let Ok(mut readers) = READERS.lock() else {
            return -2;
        };
        let Some(reader) = readers.active.as_mut() else {
            return -2;
        };
        // Managed code applies timeout checks to heartbeat events. Only a
        // resolved bridge creates a state-arrival callback at this boundary.
        if bridge_actor != 0 && open_driver(reader, bridge).is_some() {
            frame.bridge = Some((bridge, bridge_actor));
        }
        let origin = Origin::new(reader, "request", handle).request(actor, state, flags);
        let Some(item) = open_driver(reader, handle) else {
            return -2;
        };
        let result = item.request(actor, state, flags, &mut frame);
        #[cfg(native_stubs)]
        if query_trace() && item.silent_wait(result, actor, state, flags, &frame) {
            let graph = item.definition().0;
            eprintln!(
                "SACS_SILENT_WAIT graph={:08X}:{:08X}:{:016X} actor={actor:08X} state={state:08X} flags={flags:08X}",
                graph.type_id, graph.group, graph.instance
            );
        }
        let scheduled = item.needs_update();
        if scheduled && flags & ENSURE_ANIMATION != 0 {
            advance_now(reader, handle, &mut frame, &origin.step("advance"));
        } else if scheduled {
            schedule(reader, handle);
        }
        commit(reader, &mut frame, &origin);
        result
    };
    deliver(frame);
    result
}

fn advance_now(reader: &mut Reader, handle: u32, frame: &mut Frame, origin: &Origin) {
    reader
        .pending_sacs_entries
        .retain(|previous| *previous != handle);
    advance_driver(reader, handle, frame, origin, true);
}

/// Components enumerate their existing drivers in acquisition order.
#[cfg(native_stubs)]
pub(super) fn first_driver(reader: &Reader, guid: u64, key: oh_dbpf::Tgi) -> Option<u32> {
    for &index in reader.sacs_drivers.get(&guid).into_iter().flatten() {
        let Ok(index) = usize::try_from(index) else {
            continue;
        };
        if let Some(Some(super::SavedPayload::Driver(item))) = reader.payloads.get(index) {
            if item.definition().0 == key {
                return reader
                    .object_handles
                    .iter()
                    .find_map(|(&handle, &slot)| (slot == index).then_some(handle));
            }
        }
    }
    // Runtime slots are allocated in order. Priority is not part of the key.
    // A closed driver that only waits for its clips has left the component.
    reader
        .runtime_driver_hosts
        .iter()
        .filter_map(|(&handle, &host)| {
            let driver = reader.runtime_drivers.get(&handle)?;
            let listed = !reader.closed_drivers.contains(&handle) || !driver.is_idle();
            (host == guid && listed && driver.definition().0 == key).then_some(handle)
        })
        .min()
}

/// A private head scene requests the first matching graph's already queued
/// pose even on a paused frame. It never enters or requests a state itself.
#[cfg(native_stubs)]
pub(super) fn ensure_animation(reader: &mut Reader, handle: u32) -> Frame {
    let mut frame = Frame::default();
    if reader.pending_sacs_entries.contains(&handle)
        || driver(reader, handle).is_some_and(|item| item.needs_update())
    {
        let origin = Origin::new(reader, "ensure_animation", handle);
        advance_now(reader, handle, &mut frame, &origin);
        commit(reader, &mut frame, &origin);
    }
    frame
}

/// Puts every driver of the save in the first live update, as the original
/// does while it loads them. Scripts have attached their queues and filters
/// again by then. The diagnostic that resumes single saved stacks before
/// the clock starts does not call this.
#[cfg(native_stubs)]
pub(crate) fn resume_saved_sacs() {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let super::Readers {
        active,
        last_object_slot,
        ..
    } = &mut *readers;
    let Some(reader) = active.as_mut() else {
        return;
    };
    if std::mem::replace(&mut reader.saved_sacs_resumed, true) {
        return;
    }
    // Saved drivers were in the list before any call of a script.
    let queued = std::mem::take(&mut reader.pending_sacs_entries);
    super::component_queries::playback::resume(reader);
    let mut resumed = std::collections::BTreeSet::new();
    for ordinal in 0..reader.saved_payload_count {
        let Some(Some(super::SavedPayload::Driver(driver))) = reader.payloads.get_mut(ordinal)
        else {
            continue;
        };
        let components = &mut reader.components;
        driver.resume_restored(&mut |clip| find_clip(components, ordinal, clip));
        let moves = driver.needs_update();
        // One that only waits needs a handle too, or it would miss the answer.
        if !moves && driver.is_idle() {
            continue;
        }
        let graph = driver.graph_key();
        if let Some(handle) = release::saved_driver_handle(reader, last_object_slot, ordinal) {
            if moves {
                resumed.insert(ordinal);
                schedule(reader, handle);
            }
        } else if query_trace() {
            eprintln!(
                "SACS_UNHELD_DRIVER graph={:08X}:{:08X}:{:016X} ordinal={ordinal}",
                graph.type_id, graph.group, graph.instance
            );
        }
    }
    for handle in queued {
        let ordinal = reader.object_handles.get(&handle);
        if !ordinal.is_some_and(|ordinal| resumed.contains(ordinal)) {
            schedule(reader, handle);
        }
    }
}

pub(crate) fn update_sacs() -> usize {
    let mut frame = Frame::default();
    let mut applied = 0;
    {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 0;
        };
        for handle in std::mem::take(&mut reader.pending_sacs_entries) {
            let origin = Origin::new(reader, "update", handle);
            if advance_driver(reader, handle, &mut frame, &origin, false) {
                applied += 1;
            }
            commit(reader, &mut frame, &origin);
        }
        #[cfg(native_stubs)]
        settle_clip_events(reader, &mut frame, release::retires);
        release::retire_idle(reader);
    }
    deliver(frame);
    applied
}

/// `direct` marks a pass made inside a native call instead of the frame pass.
fn advance_driver(
    reader: &mut Reader,
    handle: u32,
    frame: &mut Frame,
    origin: &Origin,
    direct: bool,
) -> bool {
    // While this driver is executing, a Prop may add components to the
    // same world. Keep the reader lock and return the driver to its slot
    // before delivering callbacks or advancing another handle.
    if let Some(mut driver) = reader.runtime_drivers.remove(&handle) {
        let ok = run_driver(reader, handle, frame, &mut driver, origin, direct);
        reader.runtime_drivers.insert(handle, driver);
        return ok;
    }
    let Some(&ordinal) = reader.object_handles.get(&handle) else {
        return false;
    };
    let Some(payload @ Some(super::SavedPayload::Driver(_))) = reader.payloads.get_mut(ordinal)
    else {
        return false;
    };
    let Some(super::SavedPayload::Driver(mut driver)) = payload.take() else {
        unreachable!()
    };
    let ok = run_driver(reader, handle, frame, &mut driver, origin, direct);
    reader.payloads[ordinal] = Some(super::SavedPayload::Driver(driver));
    ok
}

fn run_driver(
    reader: &mut Reader,
    handle: u32,
    frame: &mut Frame,
    driver: &mut SavedDriver,
    origin: &Origin,
    direct: bool,
) -> bool {
    let world = &reader.world;
    let live = |guid| world.handle_for_guid(guid).is_some();
    let ready = driver.needs_update();
    if !ready && (driver.entry_suspended() || driver.apply_initial_enter(live)) {
        return true;
    }
    driver.promote_entry();
    // A call since the last frame can take the work away: a wait on a bridge,
    // a pause, a reset, a replaced role. The original visits such a driver
    // too and finds nothing to do.
    if !driver.needs_update() {
        return true;
    }
    // The manager retries a driver while it asks for another immediate
    // update. Unconsumed work goes back on the next frame.
    #[cfg(native_stubs)]
    let advanced = driver.run_pass(frame, &mut props::DriverScene { reader, origin }, direct);
    #[cfg(not(native_stubs))]
    let advanced = driver.run_pass(frame, &mut (live, || reader.sacs_random.unit()), direct);
    // A refused role is out of the schedule, the others go on.
    if driver.needs_update() {
        schedule(reader, handle);
    }
    if let Err(steps) = advanced {
        refuse_steps(reader, REQUEST, origin, &steps);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_line_names_the_entry_path_driver_and_request() {
        let origin = Origin {
            path: "update",
            step: "",
            graph: Some(Tgi {
                type_id: 0x02d5_df13,
                group: 0,
                instance: 0xe9a2_077e_d456_29ff,
            }),
            handle: 0x2000_0047,
            actor: 0,
            state: 0,
            flags: 0,
        };
        assert_eq!(
            fail_line(REQUEST, &origin, format_args!("check=state")),
            "SACS_FAIL entry=SACS_RequestStateImpl path=update \
             graph=02D5DF13:00000000:E9A2077ED45629FF handle=20000047 req_actor=00000000 \
             req_state=00000000 req_flags=00000000 check=state"
        );
        let request = Origin {
            graph: None,
            ..origin
        }
        .request(0x050c_5d67, 0xc7ca_73ea, 0x1c0)
        .step("advance");
        assert_eq!(
            fail_line(SACS_ENTER_STATE, &request, format_args!("x")),
            format!(
                "SACS_FAIL entry={SACS_ENTER_STATE} path=update.advance graph=none \
                 handle=20000047 req_actor=050C5D67 req_state=C7CA73EA req_flags=000001C0 x"
            )
        );
    }

    #[test]
    fn an_absent_prop_notice_names_the_call_and_the_requested_key() {
        let origin = Origin::detached("update", 7, None).step("create_prop");
        let key = Tgi {
            type_id: 0x02dc_343f,
            group: 0x0100_0000,
            instance: 0xf_4fc1,
        };
        assert_eq!(
            absent_prop_line(&origin, key),
            "SACS_PROP_ABSENT entry=SACS_RequestStateImpl path=update.create_prop graph=none \
             handle=00000007 req_actor=00000000 req_state=00000000 req_flags=00000000 \
             resource=02DC343F:01000000:00000000000F4FC1"
        );
    }

    #[test]
    fn role_notices_name_the_role_the_objects_and_the_check() {
        let origin = Origin::detached("set_actor", 7, None);
        assert_eq!(
            set_actor_line(&origin, 0x17, 0x900, None, "animation_without_rig"),
            "SACS_SET_ACTOR entry=SetActor path=set_actor graph=none handle=00000007 \
             req_actor=00000000 req_state=00000000 req_flags=00000000 actor=00000017 \
             object=0000000000000900 role=kept check=animation_without_rig"
        );
        assert_eq!(
            set_actor_line(
                &origin,
                0x17,
                0x900,
                Some(0x801),
                "animation_component_not_known"
            ),
            "SACS_SET_ACTOR entry=SetActor path=set_actor graph=none handle=00000007 \
             req_actor=00000000 req_state=00000000 req_flags=00000000 actor=00000017 \
             object=0000000000000900 displaced=0000000000000801 \
             check=animation_component_not_known"
        );
        let release = EnterRelease {
            actor: 0x16,
            object: 0x801,
            state: 5,
        };
        assert_eq!(
            enter_release_line(&Origin::detached("enter", 7, None), &release),
            format!(
                "SACS_ENTER_RELEASE entry={SACS_ENTER_STATE} path=enter graph=none \
                 handle=00000007 req_actor=00000000 req_state=00000000 req_flags=00000000 \
                 actor=00000016 object=0000000000000801 state=00000005 \
                 check=interrupted_pass_approximated"
            )
        );
    }

    #[test]
    fn an_undelivered_scene_entry_names_the_call_that_created_a_jazz_prop() {
        let origin = Origin::detached("update", 7, None).step("create_prop");
        assert_eq!(
            scene_entry_line(REQUEST, 0xf000_0000_0000_6e10, Some(&origin)),
            "SACS_FAIL entry=SACS_RequestStateImpl path=update.scene_entry graph=none \
             handle=00000007 req_actor=00000000 req_state=00000000 req_flags=00000000 \
             object=F000000000006E10 check=entry_not_delivered"
        );
        assert_eq!(
            scene_entry_line("Other", 1, None),
            "SCENE_ENTRY_FAIL entry=Other path=scene_entry object=0000000000000001 \
             check=entry_not_delivered"
        );
    }
}
