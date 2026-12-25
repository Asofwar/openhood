//! The main window and the transparent tool layer share an input dispatcher.
//! A script registers its own window as the destination of a named map.
use super::*;

mod table;
#[cfg(test)]
pub(super) use table::parse as parse_test_map;
pub(super) use table::Binding;

const TRIGGER_TYPES: [u32; 2] = [0xf0ff_5598, 0x11c2_58c0];
const TRIGGER_DOWN: u32 = 24;
const TRIGGER_UP: u32 = 25;

/// Stands for the owner of the maps that the build and buy tools bring along.
/// No window has this handle.
pub(super) const TOOL: u32 = 0;
const TOOL_PRIORITY: i32 = 10_000;

struct Hook {
    owner: u32,
    priority: i32,
    modal: bool,
    bindings: Vec<Binding>,
}

#[derive(Default)]
pub(super) struct Manager {
    next: u32,
    hooks: BTreeMap<u32, Hook>,
    // Ascending priority, then activation order. Dispatch walks backwards.
    active: Vec<u32>,
    // Release follows the binding selected on press, even if a modifier changed.
    held: BTreeMap<i32, Held>,
    /// The hooks of the maps that a tool has used so far, by map name.
    tools: BTreeMap<&'static str, u32>,
}

struct Held {
    hook: u32,
    trigger: i32,
    modifiers: i32,
}

impl Manager {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    fn allocate(&mut self) -> u32 {
        let mut id = self.next.max(1);
        while self.hooks.contains_key(&id) {
            id = id.checked_add(1).unwrap_or(1);
        }
        self.next = id.wrapping_add(1);
        id
    }

    fn lookup(&self, code: i32, modifiers: i32) -> Option<(u32, i32)> {
        for &id in self.active.iter().rev() {
            let hook = &self.hooks[&id];
            if let Some(binding) = hook.bindings.iter().find(|b| b.matches(code, modifiers)) {
                return Some((id, binding.trigger));
            }
            if hook.modal {
                break;
            }
        }
        None
    }

    fn activate(&mut self, id: u32, enable: bool) -> bool {
        let Some(hook) = self.hooks.get(&id) else {
            return false;
        };
        let active = self.active.iter().position(|&other| other == id);
        match (enable, active) {
            (true, None) => {
                let index = self
                    .active
                    .partition_point(|other| self.hooks[other].priority <= hook.priority);
                self.active.insert(index, id);
                // A higher-priority registration can replace a held action.
                let stale: Vec<_> = self
                    .held
                    .iter()
                    .filter_map(|(&code, old)| {
                        (self.lookup(code, old.modifiers) != Some((old.hook, old.trigger)))
                            .then_some(code)
                    })
                    .collect();
                for code in stale {
                    self.held.remove(&code);
                }
            }
            (false, Some(index)) => {
                self.active.remove(index);
                self.held.retain(|_, key| key.hook != id);
            }
            _ => {}
        }
        true
    }

    pub(super) fn add_tool_map(&mut self, name: &'static str, bindings: Vec<Binding>) {
        let id = self.allocate();
        self.hooks.insert(
            id,
            Hook {
                owner: TOOL,
                priority: TOOL_PRIORITY,
                modal: false,
                bindings,
            },
        );
        self.tools.insert(name, id);
    }

    /// Leaves only the named map of a tool active.
    fn use_tool_map(&mut self, name: Option<&str>) {
        for (map, id) in self.tools.clone() {
            self.activate(id, name == Some(map));
        }
    }

    pub(super) fn focus(&mut self, owner: u32, gained: bool) {
        let ids: Vec<_> = self
            .hooks
            .iter()
            .filter_map(|(&id, hook)| (hook.owner == owner).then_some(id))
            .collect();
        for id in ids {
            self.activate(id, gained);
        }
    }

    pub(super) fn forget(&mut self, owner: u32) {
        self.hooks.retain(|_, hook| hook.owner != owner);
        self.active.retain(|id| self.hooks.contains_key(id));
        self.held
            .retain(|_, key| self.hooks.contains_key(&key.hook));
    }

    pub(super) fn cancel(&mut self, mouse: bool) {
        self.held.retain(|&key, _| (key >= 1000) != mouse);
    }

    pub(super) fn target(&self, code: i32, modifiers: i32) -> Option<u32> {
        let (id, _) = self.lookup(code, modifiers)?;
        Some(self.hooks.get(&id)?.owner)
    }

    pub(super) fn event(
        &mut self,
        code: i32,
        modifiers: i32,
        down: bool,
        value: f32,
    ) -> Option<UiEvent> {
        let (id, trigger) = if down {
            let action = self.lookup(code, modifiers)?;
            if code < 1100 {
                if self.held.contains_key(&code) || self.held.len() >= 32 {
                    return None;
                }
                self.held.insert(
                    code,
                    Held {
                        hook: action.0,
                        trigger: action.1,
                        modifiers,
                    },
                );
            }
            action
        } else {
            let held = self.held.remove(&code)?;
            (held.hook, held.trigger)
        };
        let owner = self.hooks.get(&id)?.owner;
        let kind = if down { TRIGGER_DOWN } else { TRIGGER_UP };
        Some(UiEvent {
            second: trigger,
            third: code,
            area: [value, 0., 0., 0.],
            ..window_event(owner, kind, i32::from(code >= 1000))
        })
    }
}

fn instance(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    })
}

pub(crate) fn add_trigger_hook(
    handle: u32,
    name: &str,
    mode: i32,
    priority: i32,
    modal: bool,
) -> Option<u32> {
    if !lock(&WINDOWS).windows.contains_key(&handle) {
        return Some(0);
    }
    // Resolve the installed table without holding the window lock.
    let bindings = installed_map(name)?;
    register(&mut lock(&WINDOWS), handle, mode, priority, modal, bindings)
}

/// The named table of the packages, `Some(None)` without one.
fn installed_map(name: &str) -> Option<Option<Vec<Binding>>> {
    let instance = instance(name);
    for type_id in TRIGGER_TYPES {
        let key = Tgi {
            type_id,
            group: 0,
            instance,
        };
        if let Some(bytes) = crate::resources::installed_bytes(key).ok()? {
            return Some(Some(table::parse(&bytes)));
        }
    }
    Some(None)
}

/// Puts the key map of the tool in use over the maps of the scripts.
pub(super) fn follow_tool(windows: &Mutex<WindowRegistry>, map: Option<&'static str>) {
    if let Some(name) = map {
        if !lock(windows).triggers.tools.contains_key(name) {
            let bindings = installed_map(name).flatten().unwrap_or_default();
            lock(windows).triggers.add_tool_map(name, bindings);
        }
    }
    lock(windows).triggers.use_tool_map(map);
}

pub(super) fn register(
    registry: &mut WindowRegistry,
    owner: u32,
    mode: i32,
    priority: i32,
    modal: bool,
    bindings: Option<Vec<Binding>>,
) -> Option<u32> {
    let window = registry.windows.get_mut(&owner)?;
    let id = registry.triggers.allocate();
    let Some(bindings) = bindings else {
        return Some(0);
    };
    registry.triggers.hooks.insert(
        id,
        Hook {
            owner,
            priority,
            modal,
            bindings,
        },
    );
    for keys in [false, true] {
        let procedure = LayoutProc::Hook { keys };
        if (!keys || mode == 1) && !window.layouts.contains(&procedure) {
            window.insert_procedure(procedure);
        }
    }
    if mode == 0 || mode == 1 && registry.input.focused(2) == Some(owner) {
        registry.triggers.activate(id, true);
    }
    Some(id)
}

pub(crate) fn activate_trigger_hook(id: u32, active: bool) -> bool {
    lock(&WINDOWS).triggers.activate(id, active)
}

pub(crate) fn remove_trigger_hook(id: u32) -> bool {
    remove_with(&mut lock(&WINDOWS), id)
}

pub(super) fn remove_with(registry: &mut WindowRegistry, id: u32) -> bool {
    registry.triggers.activate(id, false);
    let Some(hook) = registry.triggers.hooks.remove(&id) else {
        return false;
    };
    if let Some(window) = registry.windows.get_mut(&hook.owner) {
        window.remove_trigger_procedures();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_hooks_take_ids_in_turn_and_install_shared_procedures() {
        let mut registry = WindowRegistry::new();
        let (dialog, _) = registry.create(WINDOW_CLASS).unwrap();
        let add = |registry: &mut WindowRegistry, handle, name: &str, mode| {
            let exists = matches!(
                instance(name),
                0x7854_907e_233e_15a9 | 0x27a7_2f76_9021_3201
            );
            register(registry, handle, mode, 0, false, exists.then(Vec::new))
        };
        assert_eq!(
            add(&mut registry, MAIN_WINDOW, "script_gameflow", 0),
            Some(1)
        );
        assert_eq!(add(&mut registry, dialog, "OKCancelDialog", 0), Some(2));
        assert_eq!(add(&mut registry, dialog, "OKCancelDialog", 2), Some(3));
        assert_eq!(add(&mut registry, dialog, "missing", 0), Some(0));
        assert_eq!(add(&mut registry, dialog, "okcanceldialog", 2), Some(5));
        assert_eq!(add(&mut registry, dialog, "OKCancelDialog", 1), Some(6));
        assert_eq!(add(&mut registry, 0xdead, "OKCancelDialog", 0), None);
        assert_eq!(
            registry.windows[&dialog].layouts,
            vec![
                LayoutProc::Hook { keys: true },
                LayoutProc::Hook { keys: false }
            ]
        );
        assert_eq!(registry.triggers.active, [1, 2]);
        assert_eq!(registry.triggers.hooks[&2].owner, dialog);
        assert!(registry.triggers.activate(3, true));
        assert_eq!(registry.triggers.active, [1, 2, 3]);
        assert!(!registry.triggers.activate(4, true));
        assert!(remove_with(&mut registry, 2));
        assert!(!remove_with(&mut registry, 2));
        assert!(registry.windows[&dialog].layouts.is_empty());
        assert_eq!(add(&mut registry, dialog, "OKCancelDialog", 0), Some(7));
    }

    #[test]
    fn a_modal_map_blocks_lower_priority_entries_and_release_keeps_the_original_binding() {
        let mut r = WindowRegistry::new();
        let bindings = table::parse(
            b"#define action 0xAB\ncontrol A = action\n?shift mouse_button_right = 0x12",
        );
        register(&mut r, MAIN_WINDOW, 0, 10, false, Some(bindings)).unwrap();
        let high = register(&mut r, MAIN_WINDOW, 0, 11, true, Some(Vec::new())).unwrap();
        assert!(r.triggers.event(65, 2, true, 1.).is_none());
        r.triggers.activate(high, false);
        let first = r.triggers.event(65, 2, true, 1.).unwrap();
        let last = r.triggers.event(65, 0, false, 0.).unwrap();
        assert_eq!(
            (first.kind, first.argument, first.second, first.third),
            (24, 0, 0xab, 65)
        );
        assert_eq!((last.kind, last.second, last.area[0]), (25, 0xab, 0.));
        let mouse = r.triggers.event(1002, 33, true, 1.).unwrap();
        assert_eq!((mouse.argument, mouse.second), (1, 0x12));
        r.triggers.cancel(true);
        assert!(r.triggers.event(1002, 0, false, 0.).is_none());
    }
}
