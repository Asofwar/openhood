//! Window identity for the headless managed bootstrap.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};

const MAIN_WINDOW: u32 = 1;
const WINDOW_CLASS: u32 = 0x4ec1_b8d8;
const LAYOUT_TYPE: u32 = 0x025c_95b6;

/// The window flags property, `0xEEC1B000`, at `+0x70` in the window
/// property table (`0x114E580`).
const FLAGS_PROPERTY: u32 = 0xeec1_b000;
/// The window id property, `0xEEC1B001`, at `+0x38` (`0x114E558`).
const ID_PROPERTY: u32 = 0xeec1_b001;
/// The children property, `0xEEC1B00B`: the list at `+0x210`, written by
/// `0x5145A0`.
const CHILDREN_PROPERTY: u32 = 0xeec1_b00b;
/// The custom control id of a layout proxy window (`+0x254` in
/// `Sims3CustomWindow`, descriptor `0x100E288`).
const CUSTOM_CONTROL_ID_PROPERTY: u32 = 0x03aa_2000;
/// Flags the window constructor (`0x515C80`) stores at `+0x70`.
const NEW_WINDOW_FLAGS: u32 = 0x2003;
/// A child with this flag stays ahead of children added after it.
const LEADING_CHILD: u32 = 0x40;
/// Layout classes that answer interface `0x3F29FC8` and keep their custom
/// control id as a property: `Sims3CustomWindow`, `Sims3CustomButton` and
/// `Sims3CustomDialog`. Their load hook, slot 6 (`0x782B30`, `0x782B60`,
/// `0x782B90`), posts the custom control load event.
const CUSTOM_PROXY_CLASSES: [u32; 3] = [0x03aa_4128, 0x03aa_4138, 0x03aa_4148];
/// `UIManager.CustomControlPreLoad` and `CustomControlLoad`, which the
/// script registers on the main window.
const PRELOAD_EVENT: u32 = 0x0369_97e5;
const LOAD_EVENT: u32 = 0x0369_97e6;
/// Messages the window manager sends while it attaches a window
/// (`0x50D9F0`): area change before the children, then attach and `0xE`.
const AREA_CHANGE_MESSAGE: u32 = 0xf;
const ATTACH_MESSAGE: u32 = 0x10;
const ATTACHED_FOLLOW_UP_MESSAGE: u32 = 0xe;

/// `UIManager_InitUIHierarchyImpl` (`0x77A130`): parent id (0 for the main
/// window), child id and whether the child gets flag `0x40`, in call order.
const UI_HIERARCHY: [(u32, u32, bool); 19] = [
    (0, 0x0372_D500, false),
    (0x0372_D500, 0x0372_D50C, false),
    (0x0372_D500, 0x0372_D511, false),
    (0x0372_D500, 0x0372_D502, false),
    (0x0372_D502, 0x0372_D503, false),
    (0x0372_D500, 0x0372_D50D, false),
    (0x0372_D502, 0x0372_D50B, true),
    (0x0372_D500, 0x0372_D50E, false),
    (0x0372_D500, 0x0372_D504, false),
    (0x0372_D500, 0x0372_D505, false),
    (0x0372_D500, 0x0372_D506, false),
    (0x0372_D500, 0x0372_D50A, false),
    (0x0372_D500, 0x0372_D50F, false),
    (0x0372_D500, 0x0372_D510, false),
    (0x0372_D500, 0x0372_D512, false),
    (0x0372_D500, 0x0372_D507, false),
    (0x0372_D500, 0x0372_D508, false),
    (0x0372_D500, 0x0372_D501, false),
    (0x0372_D501, 0x0372_D509, true),
];

static WINDOWS: LazyLock<Mutex<WindowRegistry>> =
    LazyLock::new(|| Mutex::new(WindowRegistry::new()));

/// `UIManager.ProcessEventCallback` without its float, result and text
/// arguments, which TS3W passes as zero, false and null for these events.
type ScriptEventSink = extern "system" fn(u32, u32, u32, u32, i32, i32, i32) -> i32;

static SCRIPT_EVENTS: OnceLock<ScriptEventSink> = OnceLock::new();

/// Roots the managed bridge that forwards window events to
/// `Sims3.UI.UIManager.ProcessEventCallback`. TS3W posts these events only
/// while its script UI object (`0x11D6988`) exists; the headless host
/// posts them once the bridge is rooted.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_enable_events(sink: Option<ScriptEventSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SCRIPT_EVENTS.set(sink).is_ok()))
}

/// One call of `0x7801E0`: the window whose script receives the event, the
/// event type, the source and destination windows and the first argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UiEvent {
    window: u32,
    kind: u32,
    source: u32,
    destination: u32,
    argument: i32,
}

fn send_to_script(event: UiEvent) {
    if let Some(sink) = SCRIPT_EVENTS.get() {
        sink(
            event.window,
            event.kind,
            event.source,
            event.destination,
            event.argument,
            0,
            0,
        );
    }
}

struct Window {
    id: u32,
    flags: u32,
    class: u32,
    /// `UIManager_GetCustomControlIDImpl` (`0x77A660`).
    custom: u32,
    /// Created by a factory that the script registered for this class id
    /// (`0x7E3BF0`, window class `0x7E3020`).
    factory: bool,
    /// `+0x254` of a factory window: its attach handler ran before.
    loaded: bool,
    attached: bool,
    children: Vec<u32>,
    /// Event types of the script window procedure (`0x742460`).
    events: BTreeSet<u32>,
    /// Script properties of a factory window (`+0x258`): property id to
    /// value type and the getter and setter delegates (`0x7E2FB0`).
    custom_properties: BTreeMap<u32, CustomProperty>,
}

/// One entry of a factory window's script property table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CustomProperty {
    kind: u16,
    get: usize,
    set: usize,
}

impl Window {
    fn new(class: u32) -> Self {
        Self {
            id: 0,
            flags: NEW_WINDOW_FLAGS,
            class,
            custom: 0,
            factory: false,
            loaded: false,
            attached: false,
            children: Vec::new(),
            events: BTreeSet::new(),
            custom_properties: BTreeMap::new(),
        }
    }
}

struct WindowRegistry {
    next: u32,
    layouts: BTreeMap<u32, BTreeMap<i32, u32>>,
    windows: BTreeMap<u32, Window>,
    /// Class ids registered by `UIManager_RegisterCustomControlFactoryImpl`.
    factories: BTreeSet<u32>,
}

impl WindowRegistry {
    fn new() -> Self {
        let mut main = Window::new(WINDOW_CLASS);
        main.flags = 0;
        main.attached = true;
        Self {
            next: MAIN_WINDOW + 1,
            layouts: BTreeMap::new(),
            windows: BTreeMap::from([(MAIN_WINDOW, main)]),
            factories: BTreeSet::new(),
        }
    }

    fn allocate(&mut self) -> Option<u32> {
        let handle = self.next;
        self.next = handle.checked_add(1)?;
        Some(handle)
    }

    /// `0x514FA0` inserts ahead of the first child without flag 0x40.
    fn insert_child(&mut self, parent: u32, child: u32) -> Option<()> {
        let siblings = &self.windows.get(&parent)?.children;
        let position = siblings
            .iter()
            .position(|sibling| {
                self.windows
                    .get(sibling)
                    .map_or(true, |window| window.flags & LEADING_CHILD == 0)
            })
            .unwrap_or(siblings.len());
        self.windows
            .get_mut(&parent)?
            .children
            .insert(position, child);
        Some(())
    }

    /// `0x779FD0`: finds the parent (the main window for id 0, otherwise a
    /// recursive search from it), creates a window with the parent's area,
    /// gives it the id and flags `0x10`, `0x40` when asked, and `0x4000`.
    fn add_native(&mut self, parent_id: u32, id: u32, leading: bool) -> Option<u32> {
        let parent = if parent_id == 0 {
            MAIN_WINDOW
        } else {
            self.child(MAIN_WINDOW, parent_id, true)?
        };
        let attached = self.windows.get(&parent)?.attached;
        let handle = self.allocate()?;
        let mut window = Window::new(WINDOW_CLASS);
        window.id = id;
        window.flags |= 0x10 | 0x4000 | if leading { LEADING_CHILD } else { 0 };
        window.attached = attached;
        self.windows.insert(handle, window);
        self.insert_child(parent, handle)?;
        Some(handle)
    }

    /// `0x514100`: children in list order; a recursive search descends into
    /// each child before trying the next one.
    fn child(&self, handle: u32, id: u32, recursive: bool) -> Option<u32> {
        for &child in &self.windows.get(&handle)?.children {
            if self
                .windows
                .get(&child)
                .is_some_and(|window| window.id == id)
            {
                return Some(child);
            }
            if recursive {
                if let Some(found) = self.child(child, id, true) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// The layout reader (`0x54BA10`) creates the object for its class id:
    /// a factory window when the script registered one for it.
    fn create(&mut self, class: u32) -> Option<(u32, bool)> {
        let handle = self.allocate()?;
        let mut window = Window::new(class);
        window.factory = self.factories.contains(&class);
        if window.factory {
            // `0x7E2900`: a factory window's custom control id is its class.
            window.custom = class;
        }
        let factory = window.factory;
        self.windows.insert(handle, window);
        Some((handle, factory))
    }

    fn register_delegates(&mut self, handle: u32, property: u32, entry: CustomProperty) {
        if let Some(window) = self.windows.get_mut(&handle).filter(|w| w.factory) {
            window.custom_properties.entry(property).or_insert(entry);
        }
    }

    fn set_layout_property(&mut self, handle: u32, property: u32, value: u32) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        match property {
            ID_PROPERTY => window.id = value,
            FLAGS_PROPERTY => window.flags = value,
            CUSTOM_CONTROL_ID_PROPERTY if CUSTOM_PROXY_CLASSES.contains(&window.class) => {
                window.custom = value;
            }
            _ => {}
        }
    }

    fn add_layout(&mut self, exports: BTreeMap<i32, u32>) -> Option<u32> {
        let layout = self.allocate()?;
        self.layouts.insert(layout, exports);
        Some(layout)
    }

    fn exported_window(&self, layout: u32, export_id: i32) -> Option<u32> {
        self.layouts.get(&layout)?.get(&export_id).copied()
    }

    fn proxy(&self, handle: u32) -> bool {
        self.windows
            .get(&handle)
            .is_some_and(|window| CUSTOM_PROXY_CLASSES.contains(&window.class))
    }

    fn registered(&self, handle: u32, kind: u32) -> bool {
        self.windows
            .get(&handle)
            .is_some_and(|window| window.events.contains(&kind))
    }
}

/// Script handlers run while no lock is held: they call back into the
/// window natives.
fn lock(windows: &Mutex<WindowRegistry>) -> MutexGuard<'_, WindowRegistry> {
    windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_event(kind: u32, source: u32) -> UiEvent {
    UiEvent {
        window: MAIN_WINDOW,
        kind,
        source,
        destination: 0,
        argument: 0,
    }
}

fn window_event(handle: u32, kind: u32, argument: i32) -> UiEvent {
    UiEvent {
        window: handle,
        kind,
        source: handle,
        destination: handle,
        argument,
    }
}

/// `0x514FA0`: links the child, attaches it when the parent is attached and
/// then runs the child's load hook (slot 6), which for a layout proxy posts
/// the custom control load event to the main window's script.
fn add_child(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), parent: u32, child: u32) {
    let attach_child = {
        let mut registry = lock(windows);
        if registry.insert_child(parent, child).is_none() {
            return;
        }
        registry
            .windows
            .get(&parent)
            .is_some_and(|window| window.attached)
    };
    if attach_child {
        attach(windows, events, child);
    }
    if lock(windows).proxy(child) {
        events(load_event(LOAD_EVENT, child));
    }
}

/// `0x50D9F0`: marks the window attached, sends area change, attaches the
/// children, then sends attach and message `0xE` (argument -1). A factory
/// window's own attach handler (`0x7E3C30`) posts its load event, preceded
/// by the preload event when it ran before. The script window procedure
/// (`0x742110`) forwards a message to the script when the window
/// registered its type. The children are taken as they stand when the
/// window's own messages start.
fn attach(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), handle: u32) {
    let (children, area_change) = {
        let mut registry = lock(windows);
        let Some(window) = registry.windows.get_mut(&handle) else {
            return;
        };
        window.attached = true;
        (
            window.children.clone(),
            window.events.contains(&AREA_CHANGE_MESSAGE),
        )
    };
    if area_change {
        // `0x7801E0` passes the window area with this message, which the
        // headless host does not lay out.
        crate::saved_native_reader::record_unimplemented("UIManager_RegisterEventImpl");
    }
    for child in children {
        attach(windows, events, child);
    }
    let factory_load = {
        let mut registry = lock(windows);
        match registry.windows.get_mut(&handle) {
            Some(window) if window.factory => {
                let reloaded = window.loaded;
                window.loaded = true;
                Some(reloaded)
            }
            _ => None,
        }
    };
    if let Some(reloaded) = factory_load {
        if reloaded {
            events(load_event(PRELOAD_EVENT, handle));
        }
        events(load_event(LOAD_EVENT, handle));
    }
    if lock(windows).registered(handle, ATTACH_MESSAGE) {
        events(window_event(handle, ATTACH_MESSAGE, 0));
    }
    if lock(windows).registered(handle, ATTACHED_FOLLOW_UP_MESSAGE) {
        events(window_event(handle, ATTACHED_FOLLOW_UP_MESSAGE, -1));
    }
}

/// One step of the layout reader (`0x54BA10`, `0x54B290`) in document order.
#[derive(Debug, PartialEq, Eq)]
enum LayoutStep {
    Create {
        node: usize,
        class: u32,
    },
    Property {
        node: usize,
        property: u32,
        value: u32,
    },
    /// The children property (`0x5145A0`) once its list is read.
    Children {
        parent: usize,
        children: Vec<usize>,
    },
}

#[derive(Debug, Default)]
struct LayoutGraph {
    steps: Vec<LayoutStep>,
    nodes: usize,
    /// Objects directly under the graph, in document order.
    top: Vec<usize>,
    exports: BTreeMap<i32, usize>,
}

enum Frame {
    Graph,
    Window(usize),
    Children { parent: usize, children: Vec<usize> },
    Skip,
}

fn attribute(tag: &BytesStart<'_>, name: &[u8]) -> Result<Option<Vec<u8>>> {
    for attribute in tag.attributes() {
        let attribute = attribute?;
        if attribute.key.as_ref() == name {
            return Ok(Some(attribute.value.into_owned()));
        }
    }
    Ok(None)
}

/// Reads a layout graph. Windows are the objects directly under the graph
/// and the objects in a children property; other objects (drawables,
/// layouts, effects) belong to properties the headless host does not use.
fn parse_layout(bytes: &[u8]) -> Result<LayoutGraph> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut reader = Reader::from_reader(bytes);
    let mut graph = LayoutGraph::default();
    let mut frames: Vec<Frame> = Vec::new();
    let mut found_graph = false;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                let open = matches!(event, Event::Start(_));
                let object = tag.name().as_ref() == b"object";
                let frame = match frames.last_mut() {
                    None => {
                        ensure!(
                            !found_graph && tag.name().as_ref() == b"graph",
                            "expected one layout graph"
                        );
                        ensure!(
                            attribute(tag, b"class")?.as_deref() == Some(b"Layout".as_slice())
                                && attribute(tag, b"type")?.as_deref()
                                    == Some(b"Layout".as_slice()),
                            "expected a layout graph"
                        );
                        found_graph = true;
                        Frame::Graph
                    }
                    Some(Frame::Graph) if object => {
                        let node = window_object(&mut graph, tag)?;
                        graph.top.push(node);
                        Frame::Window(node)
                    }
                    Some(Frame::Children { children, .. }) if object => {
                        let node = window_object(&mut graph, tag)?;
                        children.push(node);
                        Frame::Window(node)
                    }
                    Some(Frame::Window(node)) if tag.name().as_ref() == b"prop" => {
                        window_property(&mut graph, *node, tag, open)?
                    }
                    Some(_) => Frame::Skip,
                };
                if open {
                    frames.push(frame);
                }
            }
            Event::End(_) => match frames.pop() {
                Some(Frame::Children { parent, children }) => {
                    graph.steps.push(LayoutStep::Children { parent, children });
                }
                Some(_) => {}
                None => bail!("unexpected layout closing tag"),
            },
            Event::DocType(_) => bail!("unexpected layout document type"),
            Event::Eof => {
                ensure!(found_graph && frames.is_empty(), "incomplete layout graph");
                return Ok(graph);
            }
            _ => {}
        }
    }
}

fn window_property(
    graph: &mut LayoutGraph,
    node: usize,
    tag: &BytesStart<'_>,
    open: bool,
) -> Result<Frame> {
    // Editor notes carry the name `Comment` as their id; like every
    // property the headless host does not use, they are skipped.
    let Some(property) = attribute(tag, b"propid")?.as_deref().and_then(number) else {
        return Ok(Frame::Skip);
    };
    if property == CHILDREN_PROPERTY {
        if !open {
            graph.steps.push(LayoutStep::Children {
                parent: node,
                children: Vec::new(),
            });
        }
        return Ok(Frame::Children {
            parent: node,
            children: Vec::new(),
        });
    }
    if matches!(
        property,
        ID_PROPERTY | FLAGS_PROPERTY | CUSTOM_CONTROL_ID_PROPERTY
    ) {
        ensure!(
            attribute(tag, b"type")?.as_deref() == Some(b"uint32".as_slice()),
            "unexpected window property type"
        );
        let value = attribute(tag, b"value")?
            .as_deref()
            .and_then(number)
            .context("unreadable window property")?;
        graph.steps.push(LayoutStep::Property {
            node,
            property,
            value,
        });
    }
    Ok(Frame::Skip)
}

/// `0x54BA10`: creates the object and, for a nonzero `id` outside
/// `-0x10000..=-0x8001`, exports it; a later object replaces an earlier
/// one with the same id (`0x54B6E0`).
fn window_object(graph: &mut LayoutGraph, tag: &BytesStart<'_>) -> Result<usize> {
    let class = attribute(tag, b"clsid")?
        .as_deref()
        .and_then(number)
        .context("layout object without a class id")?;
    let node = graph.nodes;
    graph.nodes += 1;
    graph.steps.push(LayoutStep::Create { node, class });
    if let Some(id) = attribute(tag, b"id")? {
        let id = number(&id).context("unreadable layout object id")?;
        if id != 0 && id.wrapping_add(0x10000) > 0x7fff {
            graph.exports.insert(id as i32, node);
        }
    }
    Ok(node)
}

fn number(value: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(value).ok()?;
    match text.strip_prefix("0x") {
        Some(digits) => u32::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Builds the windows of a read layout as TS3W does. Each object is created
/// in document order; a factory window posts the preload event from its
/// constructor (`0x7E3020`). A children list is linked in reverse through
/// `0x514FA0`, which leaves it in document order. The layout then posts the
/// load event for its top proxy windows (`0x7E92A0`) and adds each top
/// window to the parent (`0x54A530`).
fn build_layout(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    graph: &LayoutGraph,
    parent: Option<u32>,
) -> Option<u32> {
    let mut handles = vec![0u32; graph.nodes];
    for step in &graph.steps {
        match step {
            LayoutStep::Create { node, class } => {
                let (handle, factory) = lock(windows).create(*class)?;
                handles[*node] = handle;
                if factory {
                    events(load_event(PRELOAD_EVENT, handle));
                }
            }
            LayoutStep::Property {
                node,
                property,
                value,
            } => lock(windows).set_layout_property(handles[*node], *property, *value),
            LayoutStep::Children { parent, children } => {
                for child in children.iter().rev() {
                    add_child(windows, events, handles[*parent], handles[*child]);
                }
            }
        }
    }
    let exports = graph
        .exports
        .iter()
        .map(|(&id, &node)| (id, handles[node]))
        .collect();
    let layout = lock(windows).add_layout(exports)?;
    for &node in &graph.top {
        if lock(windows).proxy(handles[node]) {
            events(load_event(LOAD_EVENT, handles[node]));
        }
    }
    if let Some(parent) = parent {
        for &node in &graph.top {
            add_child(windows, events, parent, handles[node]);
        }
    }
    Some(layout)
}

pub(crate) fn main_window() -> u32 {
    MAIN_WINDOW
}

/// `UIManager_GetClassIDImpl` (`0x77A5C0`): the class of the window, which
/// for a factory window is its custom control id (`0x7E2900`).
pub(crate) fn class_id(handle: u32) -> u32 {
    lock(&WINDOWS)
        .windows
        .get(&handle)
        .map_or(0, |window| window.class)
}

/// `UIManager_GetCustomControlIDImpl` (`0x77A660`): the id of a factory
/// window or the custom control id property of a layout proxy; 0 for an
/// invalid handle or a standard window.
pub(crate) fn custom_control_id(handle: u32) -> u32 {
    lock(&WINDOWS)
        .windows
        .get(&handle)
        .map_or(0, |window| window.custom)
}

/// `UIManager_DestroyWindowImpl` (`0x779430`) releases the reference that a
/// handle lookup (`GetMainWindowImpl` `0x779540`, `GetChildByIDImpl`
/// `0x77A7D0`) added before returning the handle. The window itself stays
/// held by its parent, so nothing a script can observe changes.
pub(crate) fn destroy_window(_handle: u32) {}

/// `UIManager_InitUIHierarchyImpl` (`0x77A130`) runs only while the UI
/// main window exists, which the headless host always has. It builds the
/// top UI window `0x0372D500` and its layers in TS3W's order. No script
/// window procedure exists yet, so attaching them sends nothing to script.
pub(crate) fn init_ui_hierarchy() {
    let mut windows = lock(&WINDOWS);
    for (parent, id, leading) in UI_HIERARCHY {
        windows.add_native(parent, id, leading);
    }
}

/// `UIManager_GetChildByIDImpl` (`0x77A7D0`) searches the children with
/// `0x514100` and returns 0 for a handle without a live window. TS3W's
/// native UI host also gives the main window children that no script call
/// creates, among them the scene window (`0x034B248B`). The headless host
/// creates none of them: this is an OpenHood decision.
pub(crate) fn child_by_id(handle: u32, id: u32, recursive: bool) -> u32 {
    lock(&WINDOWS).child(handle, id, recursive).unwrap_or(0)
}

/// `UIManager_IsWindowAttachedImpl` (`0x77AA20`): whether the window is in
/// the window manager's tree.
pub(crate) fn is_window_attached(handle: u32) -> bool {
    lock(&WINDOWS)
        .windows
        .get(&handle)
        .is_some_and(|window| window.attached)
}

/// `UIManager_RegisterCustomControlFactoryImpl` (`0x7793C0`) registers
/// (`0x7E29B0`) or removes (`0x7E2820`) the factory for a class id.
pub(crate) fn register_custom_control_factory(class: u32, register: bool) {
    let mut windows = lock(&WINDOWS);
    if register {
        windows.factories.insert(class);
    } else {
        windows.factories.remove(&class);
    }
}

/// `UIManager_RegisterCustomControlDelegatesImpl` (`0x77A2A0`): only a
/// factory window answers the custom control interface (`0x7E28E0`,
/// `0x56BB768`); it keeps the first registration of each property
/// (`0x7E2FB0`). Any other handle is ignored. No headless code calls the
/// delegates: TS3W calls them only from the layout and renderer.
pub(crate) fn register_custom_control_delegates(
    handle: u32,
    property: u32,
    kind: u16,
    get: *mut core::ffi::c_void,
    set: *mut core::ffi::c_void,
) {
    let entry = CustomProperty {
        kind,
        get: get as usize,
        set: set as usize,
    };
    lock(&WINDOWS).register_delegates(handle, property, entry);
}

/// `UIManager_RegisterEventImpl` (`0x77B150` -> `0x742460`) adds the type
/// to the window's script window procedure. Installing that procedure on an
/// attached window sends it an attach message (`0x515900`), which reaches
/// no script handler: the script adds the handler after this call returns.
pub(crate) fn register_event(handle: u32, kind: u32) {
    if let Some(window) = lock(&WINDOWS).windows.get_mut(&handle) {
        window.events.insert(kind);
    }
}

/// `UIManager_DeRegisterEventImpl` (`0x77B1A0`).
pub(crate) fn deregister_event(handle: u32, kind: u32) {
    if let Some(window) = lock(&WINDOWS).windows.get_mut(&handle) {
        window.events.remove(&kind);
    }
}

/// `UIManager_GetUInt32PropertyImpl` (`0x77B3C0`) for the flags and id of
/// a window. Other properties and the main window are not modelled and
/// give `None`.
pub(crate) fn uint32_property(handle: u32, property: u32) -> Option<u32> {
    if handle == MAIN_WINDOW {
        return None;
    }
    let windows = lock(&WINDOWS);
    let window = windows.windows.get(&handle)?;
    match property {
        FLAGS_PROPERTY => Some(window.flags),
        ID_PROPERTY => Some(window.id),
        _ => None,
    }
}

/// `UIManager_SetUInt32PropertyImpl` (`0x77D570`) sets the flags of a
/// window bit by bit through `0x5147D0`. Its side effects reach the
/// renderer and layout only, which the headless host does not have.
/// Returns false when the window or property is not modelled.
pub(crate) fn set_uint32_property(handle: u32, property: u32, value: u32) -> bool {
    if property != FLAGS_PROPERTY || handle == MAIN_WINDOW {
        return false;
    }
    let mut windows = lock(&WINDOWS);
    let Some(window) = windows.windows.get_mut(&handle) else {
        return false;
    };
    window.flags = value;
    true
}

/// The headless host has no pointer device. Its cursor rests at the screen
/// origin, which no displayed window covers, so `UIManager_GetWindowFromPointImpl`
/// finds no window there. TS3W reads both from its input and window manager
/// (`0x77ADB0`, `0x779650`).
pub(crate) const HEADLESS_CURSOR: [f32; 2] = [0.0, 0.0];

/// # Safety
///
/// A non-null `out` must be writable for two `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn cursor_position(out: *mut core::ffi::c_void) {
    if !out.is_null() {
        unsafe { out.cast::<[f32; 2]>().write_unaligned(HEADLESS_CURSOR) };
    }
}

pub(crate) fn window_from_point(_point: *mut core::ffi::c_void) -> u32 {
    0
}

fn installed_layout(instance: u64, group: u32, type_id: u32) -> Option<LayoutGraph> {
    if type_id != LAYOUT_TYPE {
        return None;
    }
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let bytes = crate::resources::installed_bytes(key).ok()??;
    parse_layout(&bytes).ok()
}

fn load_layout(instance: u64, group: u32, type_id: u32, parent: Option<u32>) -> u32 {
    let Some(graph) = installed_layout(instance, group, type_id) else {
        return 0;
    };
    build_layout(&WINDOWS, &send_to_script, &graph, parent).unwrap_or(0)
}

/// `UIManager_LoadLayoutImpl` (`0x782BC0`) reads the layout into a new
/// layout object (`0x7E7C30`) without a parent window, then runs the load
/// hook (slot 6) of each top window that answers interface `0x3F29FC8`.
/// The windows stay detached until the script adds them.
pub(crate) fn load_layout_detached(instance: u64, group: u32, type_id: u32) -> u32 {
    load_layout(instance, group, type_id, None)
}

/// `UIManager_LoadLayoutAndAddToWindowByIDImpl` (`0x77A440`) finds the
/// parent with a recursive id search from the main window and returns 0
/// before reading anything when there is none.
pub(crate) fn load_layout_by_id(instance: u64, group: u32, type_id: u32, parent_id: u32) -> u32 {
    let Some(parent) = lock(&WINDOWS).child(MAIN_WINDOW, parent_id, true) else {
        return 0;
    };
    load_layout(instance, group, type_id, Some(parent))
}

/// `UIManager_LoadLayoutAndAddToWindowImpl` (`0x77A300`) adds the layout
/// to the window with the given handle and returns 0 without one.
pub(crate) fn load_layout_into(instance: u64, group: u32, type_id: u32, parent: u32) -> u32 {
    if !lock(&WINDOWS).windows.contains_key(&parent) {
        return 0;
    }
    load_layout(instance, group, type_id, Some(parent))
}

/// `UIManager_GetWindowByExportIDImpl` (`0x77F500`): the object the
/// layout exported under the id.
pub(crate) fn exported_window(layout: u32, export_id: i32) -> u32 {
    lock(&WINDOWS)
        .exported_window(layout, export_id)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn only_the_main_handle_has_a_window_class_before_loading() {
        assert_eq!(class_id(main_window()), WINDOW_CLASS);
        assert_eq!(class_id(0), 0);
        assert_eq!(class_id(u32::MAX), 0);
        assert!(is_window_attached(main_window()));
        assert!(!is_window_attached(0));
    }

    #[test]
    #[allow(unsafe_code)]
    fn the_headless_pointer_rests_outside_every_window() {
        let mut cursor = [1.0_f32, 2.0];
        unsafe { cursor_position(cursor.as_mut_ptr().cast()) };
        assert_eq!(cursor, HEADLESS_CURSOR);
        assert_eq!(window_from_point(cursor.as_mut_ptr().cast()), 0);
        assert_eq!(custom_control_id(0), 0);
        assert_eq!(custom_control_id(main_window()), 0);
        destroy_window(0);
        destroy_window(main_window());
    }

    #[test]
    fn the_headless_main_window_has_no_scene_window() {
        assert_eq!(child_by_id(main_window(), 0x034B_248B, false), 0);
        for id in [0x034B_248B, 0x0372_D500] {
            assert_eq!(child_by_id(0, id, false), 0);
            assert_eq!(child_by_id(u32::MAX, id, true), 0);
        }
    }

    #[test]
    fn factory_windows_keep_the_first_delegates_of_each_property() {
        let mut windows = WindowRegistry::new();
        windows.factories.insert(0x0aa0_0001);
        let (factory, _) = windows.create(0x0aa0_0001).unwrap();
        let (plain, _) = windows.create(0x0aa0_0002).unwrap();
        let entry = |kind, get, set| CustomProperty { kind, get, set };
        windows.register_delegates(factory, 7, entry(3, 16, 32));
        windows.register_delegates(factory, 7, entry(4, 48, 64));
        windows.register_delegates(factory, 8, entry(1, 80, 96));
        windows.register_delegates(plain, 7, entry(3, 16, 32));
        windows.register_delegates(u32::MAX, 7, entry(3, 16, 32));
        // An unknown handle is ignored as TS3W ignores it.
        register_custom_control_delegates(
            u32::MAX,
            7,
            3,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        let table = &windows.windows[&factory].custom_properties;
        assert_eq!(
            table[&7],
            CustomProperty {
                kind: 3,
                get: 16,
                set: 32
            }
        );
        assert_eq!(table[&8].kind, 1);
        assert!(windows.windows[&plain].custom_properties.is_empty());
    }

    fn hierarchy() -> WindowRegistry {
        let mut windows = WindowRegistry::new();
        for (parent, id, leading) in UI_HIERARCHY {
            assert!(windows.add_native(parent, id, leading).is_some(), "{id:#x}");
        }
        windows
    }

    #[test]
    fn the_ui_hierarchy_hangs_its_layers_under_the_top_window() {
        let windows = hierarchy();
        let top = windows.child(MAIN_WINDOW, 0x0372_D500, false).unwrap();
        assert_eq!(windows.windows[&MAIN_WINDOW].children, [top]);
        let map_tags = windows.child(top, 0x0372_D50C, false).unwrap();
        assert_eq!(windows.child(MAIN_WINDOW, 0x0372_D50C, false), None);
        assert_eq!(
            windows.child(MAIN_WINDOW, 0x0372_D50C, true),
            Some(map_tags)
        );
        let pair = windows.child(top, 0x0372_D502, false).unwrap();
        assert_eq!(windows.child(top, 0x0372_D50B, false), None);
        let ids = |handle: u32| -> Vec<u32> {
            windows.windows[&handle]
                .children
                .iter()
                .map(|child| windows.windows[child].id)
                .collect()
        };
        // Each new child goes ahead of the first child without flag 0x40.
        assert_eq!(ids(pair), [0x0372_D50B, 0x0372_D503]);
        assert_eq!(
            ids(top),
            [
                0x0372_D501,
                0x0372_D508,
                0x0372_D507,
                0x0372_D512,
                0x0372_D510,
                0x0372_D50F,
                0x0372_D50A,
                0x0372_D506,
                0x0372_D505,
                0x0372_D504,
                0x0372_D50E,
                0x0372_D50D,
                0x0372_D502,
                0x0372_D511,
                0x0372_D50C,
            ]
        );
        assert_eq!(windows.windows[&map_tags].flags, 0x6013);
        assert!(windows.windows[&map_tags].attached);
        let leading = windows.child(top, 0x0372_D509, true).unwrap();
        assert_eq!(windows.windows[&leading].flags, 0x6053);
    }

    #[test]
    fn a_layer_under_a_missing_parent_is_not_created() {
        let mut windows = WindowRegistry::new();
        assert_eq!(windows.add_native(0x0372_D500, 0x0372_D50C, false), None);
        assert!(windows.windows[&MAIN_WINDOW].children.is_empty());
    }

    const LAYOUT: &[u8] = b"\xef\xbb\xbf<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <graph class=\"Layout\" type=\"Layout\">\
          <object cls=\"Sims3CustomWindow\" clsid=\"0x03aa4128\" id=\"0x00000001\">\
            <prop name=\"Area\" propid=\"0xeec1b005\" type=\"rect\" value=\"0,0,1,1\" />\
            <prop name=\"Comment\" propid=\"Comment\" type=\"string\" value=\"note\" />\
            <prop name=\"Children\" propid=\"0xeec1b00b\" type=\"object\">\
              <object cls=\"TabControl\" clsid=\"0xabe1d879\" id=\"0x00000002\">\
                <prop name=\"ControlID\" propid=\"0xeec1b001\" type=\"uint32\" value=\"0x00000010\" />\
                <prop name=\"FillDrawable\" propid=\"0xeec1b007\" type=\"object\">\
                  <object cls=\"StdDrawable\" clsid=\"0xb03c196f\" />\
                </prop>\
              </object>\
              <object cls=\"Sims3CustomWindow\" clsid=\"0x03aa4128\">\
                <prop name=\"WindowFlags\" propid=\"0xeec1b000\" type=\"uint32\" value=\"0x00000013\" />\
                <prop name=\"CustomControlID\" propid=\"0x03aa2000\" type=\"uint32\" value=\"0x47e97a4d\" />\
                <prop name=\"Children\" propid=\"0xeec1b00b\" type=\"object\" />\
              </object>\
            </prop>\
            <prop name=\"CustomControlID\" propid=\"0x03aa2000\" type=\"uint32\" value=\"0x6c70e821\" />\
          </object>\
          <object cls=\"Window\" clsid=\"0x4ec1b8d8\" id=\"0x00000002\" />\
        </graph>";

    #[test]
    fn a_layout_reads_its_windows_in_document_order() -> Result<()> {
        let graph = parse_layout(LAYOUT)?;
        assert_eq!(graph.nodes, 4);
        assert_eq!(graph.top, [0, 3]);
        assert_eq!(
            graph.steps,
            [
                LayoutStep::Create {
                    node: 0,
                    class: 0x03aa_4128
                },
                LayoutStep::Create {
                    node: 1,
                    class: 0xabe1_d879
                },
                LayoutStep::Property {
                    node: 1,
                    property: ID_PROPERTY,
                    value: 0x10
                },
                LayoutStep::Create {
                    node: 2,
                    class: 0x03aa_4128
                },
                LayoutStep::Property {
                    node: 2,
                    property: FLAGS_PROPERTY,
                    value: 0x13
                },
                LayoutStep::Property {
                    node: 2,
                    property: CUSTOM_CONTROL_ID_PROPERTY,
                    value: 0x47e9_7a4d
                },
                LayoutStep::Children {
                    parent: 2,
                    children: vec![]
                },
                LayoutStep::Children {
                    parent: 0,
                    children: vec![1, 2]
                },
                LayoutStep::Property {
                    node: 0,
                    property: CUSTOM_CONTROL_ID_PROPERTY,
                    value: 0x6c70_e821
                },
                LayoutStep::Create {
                    node: 3,
                    class: WINDOW_CLASS
                },
            ]
        );
        // A later object replaces an earlier one with the same export id.
        assert_eq!(graph.exports, BTreeMap::from([(1, 0), (2, 3)]));
        assert!(parse_layout(b"<graph class=\"Layout\" type=\"Layout\">").is_err());
        assert!(parse_layout(b"<graph class=\"Other\" type=\"Layout\"/>").is_err());
        Ok(())
    }

    #[test]
    fn a_layout_posts_custom_control_events_as_ts3w_does() -> Result<()> {
        let mut registry = hierarchy();
        registry.factories.insert(0xabe1_d879);
        let layer = registry.child(MAIN_WINDOW, 0x0372_D50D, true).unwrap();
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| {
            posted.borrow_mut().push(event);
            // `OnCustomControlLoad` adds an attach handler to the proxy.
            if event.kind == LOAD_EVENT {
                lock(&windows)
                    .windows
                    .get_mut(&event.source)
                    .unwrap()
                    .events
                    .insert(ATTACH_MESSAGE);
            }
        };
        let graph = parse_layout(LAYOUT)?;
        let layout = build_layout(&windows, &events, &graph, Some(layer)).unwrap();
        let (proxy, tab, inner, plain) = (21, 22, 23, 24);
        assert_eq!(layout, 25);
        let load = |kind, source| load_event(kind, source);
        let attach = |handle| window_event(handle, ATTACH_MESSAGE, 0);
        assert_eq!(
            *posted.borrow(),
            [
                load(PRELOAD_EVENT, tab),
                load(LOAD_EVENT, inner),
                load(LOAD_EVENT, proxy),
                load(LOAD_EVENT, tab),
                attach(tab),
                attach(inner),
                attach(proxy),
                load(LOAD_EVENT, proxy),
            ]
        );
        let registry = lock(&windows);
        assert_eq!(registry.windows[&proxy].children, [tab, inner]);
        assert_eq!(registry.windows[&layer].children, [plain, proxy]);
        assert_eq!(registry.windows[&proxy].custom, 0x6c70_e821);
        assert_eq!(registry.windows[&inner].custom, 0x47e9_7a4d);
        assert_eq!(registry.windows[&tab].custom, 0xabe1_d879);
        assert_eq!(registry.windows[&tab].class, 0xabe1_d879);
        assert_eq!(registry.windows[&plain].custom, 0);
        assert_eq!(registry.child(MAIN_WINDOW, 0x10, true), Some(tab));
        assert!([proxy, tab, inner, plain]
            .iter()
            .all(|handle| registry.windows[handle].attached));
        assert_eq!(registry.exported_window(layout, 1), Some(proxy));
        assert_eq!(registry.exported_window(layout, 2), Some(plain));
        assert_eq!(registry.exported_window(layout, 3), None);
        Ok(())
    }

    #[test]
    fn a_factory_window_attached_again_posts_preload_first() {
        let mut registry = WindowRegistry::new();
        registry.factories.insert(0xabe1_d879);
        let (tab, factory) = registry.create(0xabe1_d879).unwrap();
        assert!(factory);
        registry.windows.get_mut(&tab).unwrap().loaded = true;
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        attach(&windows, &|event| posted.borrow_mut().push(event), tab);
        assert_eq!(
            *posted.borrow(),
            [load_event(PRELOAD_EVENT, tab), load_event(LOAD_EVENT, tab)]
        );
    }
}
