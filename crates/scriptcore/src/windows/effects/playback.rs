//! Window messages start effects. Only running effects need a frame clock.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum Command {
    Trigger(bool),
    Reset(bool),
}

fn initial_state(trigger: u32, window: &Window) -> bool {
    let state = window.state_word().unwrap_or(window.draw_state);
    match trigger {
        0 => window.flags & 1 != 0,
        1 => window.flags & 1 == 0,
        2 => window.flags & 2 != 0,
        3 => window.flags & 2 == 0,
        // The headless window tree has neither pointer nor keyboard focus.
        7..=9 => true,
        10 => state & 4 != 0,
        11 => state & 4 == 0,
        _ => false,
    }
}

pub(super) fn mixed_color([from, to]: [u32; 2], t: f32) -> u32 {
    let from = from.to_le_bytes();
    let to = to.to_le_bytes();
    u32::from_le_bytes(std::array::from_fn(|i| {
        let delta = f32::from(to[i]) - f32::from(from[i]);
        from[i].wrapping_add((delta * t) as i32 as u8)
    }))
}

pub(super) fn glow_object(object: &mut DrawableObject) -> Option<&mut DrawableObject> {
    match object.class {
        0xb03c_196f => Some(object),
        0xb03c_197f => object
            .children
            .iter_mut()
            .take(16)
            .rev()
            .filter_map(Option::as_deref_mut)
            .find(|child| child.class == 0xb03c_196f),
        _ => None,
    }
}

impl WindowRegistry {
    fn apply_sample(&mut self, id: EffectId, previous: f32) {
        let effect = &self.effects.objects[&id];
        let Some(handle) = effect.owner else { return };
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        let t = effect.run.value;
        match effect.fields.target {
            Target::Fade([from, to]) => {
                let old = window
                    .properties
                    .get(&SHADE_COLOR_PROPERTY)
                    .and_then(PropertyValue::word)
                    .unwrap_or(u32::MAX);
                let alpha = f64::from(from) + (f64::from(to) - f64::from(from)) * f64::from(t);
                let color = old & 0x00ff_ffff | ((alpha * 255.0) as i64 as u32) << 24;
                if old == color {
                    return;
                }
                window
                    .properties
                    .insert(SHADE_COLOR_PROPERTY, PropertyValue::Unsigned(color));
            }
            Target::Modulate(pair) => {
                let color = mixed_color(pair, t);
                let old = window
                    .properties
                    .get(&SHADE_COLOR_PROPERTY)
                    .and_then(PropertyValue::word)
                    .unwrap_or(u32::MAX);
                if color == old {
                    return;
                }
                window
                    .properties
                    .insert(SHADE_COLOR_PROPERTY, PropertyValue::Unsigned(color));
            }
            Target::Glow(pair) => {
                let Some(PropertyValue::Drawable(object)) =
                    window.properties.get_mut(&DRAWABLE_PROPERTY)
                else {
                    return;
                };
                let Some(glow) = glow_object(object) else {
                    return;
                };
                let color = mixed_color(pair, t);
                if glow.glow == Some(color) {
                    return;
                }
                glow.glow = Some(color);
            }
            Target::Grow(_) => {
                if previous == t {
                    return;
                }
                self.effects.changes.resize.insert(handle);
            }
            Target::Controller => return,
            _ => {}
        }
        self.invalidate(handle);
    }

    fn group_members(&self, root: u32, group: u32) -> Vec<EffectId> {
        let mut members = Vec::new();
        let mut queue = vec![root];
        while let Some(handle) = queue.pop() {
            let Some(window) = self.windows.get(&handle) else {
                continue;
            };
            members.extend(window.effect_ids().filter(|id| {
                let fields = &self.effects.objects[id].fields;
                fields.group == group && !matches!(fields.class, CONTROLLER | STATIC_ROTATE)
            }));
            queue.extend(window.children.iter().rev());
        }
        members
    }

    fn controller(&self, window: u32, group: u32) -> Option<EffectId> {
        let mut current = Some(window);
        while let Some(handle) = current {
            let window = self.windows.get(&handle)?;
            if let Some(id) = window.effect_ids().find(|id| {
                let fields = &self.effects.objects[id].fields;
                fields.class == CONTROLLER && fields.group == group
            }) {
                return Some(id);
            }
            current = window.parent;
        }
        None
    }

    fn finish(&mut self, id: EffectId, reset: bool) {
        let effect = &self.effects.objects[&id];
        let Some(mut handle) = effect.owner else {
            return;
        };
        let mut trigger = effect.fields.trigger;
        let group = effect.fields.group;
        if group != 0 {
            let Some(controller) = self.controller(handle, group) else {
                return;
            };
            let Some(controller) = self.effects.objects.get_mut(&controller) else {
                return;
            };
            controller.pending = controller.pending.saturating_sub(1);
            if controller.pending != 0 {
                return;
            }
            let Some(root) = controller.owner else { return };
            handle = root;
            trigger = controller.fields.trigger;
        }
        if trigger <= 1 && self.effects.transitions.remove(&handle) {
            self.effects
                .changes
                .events
                .push(window_event(handle, VISIBILITY_TRANSITION_END, 0));
        }
        if !reset || group != 0 {
            self.effects
                .changes
                .events
                .push(window_event(handle, EFFECT_END, 0));
        }
    }

    pub(super) fn command(&mut self, id: EffectId, command: Command, now: Instant) {
        let Some(effect) = self.effects.objects.get_mut(&id) else {
            return;
        };
        let owner = effect.owner;
        let trigger = effect.fields.trigger;
        if effect.fields.class == CONTROLLER {
            let Some(root) = owner else { return };
            let group = effect.fields.group;
            let members = self.group_members(root, group);
            if matches!(command, Command::Trigger(_)) {
                if let Some(entry) = self.effects.objects.get_mut(&id) {
                    entry.pending = members.len();
                }
                if trigger <= 1 {
                    self.effects.transitions.insert(root);
                }
            }
            for member in members {
                self.command(member, command, now);
            }
            return;
        }
        match command {
            Command::Reset(end) => {
                let previous = effect.run.value;
                effect.run.reset(end);
                self.apply_sample(id, previous);
                if self.effects.active.remove(&id).is_some() {
                    self.finish(id, true);
                }
            }
            Command::Trigger(end) => {
                if !effect.run.trigger(&effect.fields, end) {
                    self.finish(id, false);
                    return;
                }
                if let Some(window) = owner {
                    if trigger <= 1 {
                        self.effects.transitions.insert(window);
                    }
                    self.effects.active.insert(id, now);
                }
            }
        }
    }

    pub(super) fn attach_effect(&mut self, id: EffectId, handle: u32) {
        let Some(effect) = self.effects.objects.get_mut(&id) else {
            return;
        };
        let fields = &effect.fields;
        effect.owner = Some(handle);
        if fields.class == STATIC_ROTATE {
            effect.run.value = 1.0;
            self.invalidate(handle);
            return;
        }
        let end = initial_state(fields.trigger, &self.windows[&handle]);
        if fields.class == CONTROLLER {
            self.command(id, Command::Reset(end), Instant::now());
        } else {
            let previous = effect.run.value;
            if effect.run.attach(fields, end) {
                self.apply_sample(id, previous);
            }
        }
    }

    pub(in crate::windows) fn react_to_effect_messages(
        &mut self,
        handle: u32,
        messages: &[UiEvent],
    ) {
        let Some(window) = self.windows.get(&handle) else {
            return;
        };
        if !window.attached || window.layouts.is_empty() || messages.is_empty() {
            return;
        }
        let mut commands = Vec::new();
        for msg in messages {
            for id in window.effect_ids() {
                let effect = &self.effects.objects[&id];
                // StaticRotate only answers the matrix message.
                if effect.fields.class == STATIC_ROTATE {
                    continue;
                }
                let trigger = effect.fields.trigger;
                let end = match (msg.kind, trigger) {
                    (ATTACHED_FOLLOW_UP_MESSAGE, 0..=3) | (STATE_MESSAGE, 10 | 11) => {
                        initial_state(trigger, window)
                    }
                    _ => continue,
                };
                let mut ancestor = window.parent;
                let mut visible = true;
                while let Some(parent) = ancestor.and_then(|key| self.windows.get(&key)) {
                    if parent.flags & 1 == 0 {
                        visible = false;
                        break;
                    }
                    ancestor = parent.parent;
                }
                let cmd = if trigger <= 1 && !visible {
                    Command::Reset(end)
                } else {
                    Command::Trigger(end)
                };
                commands.push((id, cmd));
            }
        }
        if !commands.is_empty() {
            let now = Instant::now();
            for (id, command) in commands {
                self.command(id, command, now);
            }
        }
    }

    pub(in crate::windows) fn effect_notifications(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut self.effects.changes.events)
    }
}

pub(in crate::windows) fn attach_procedures(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
) {
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get(&handle) else {
        return;
    };
    let effects: Vec<_> = window.effect_ids().collect();
    if effects.is_empty() {
        return;
    }
    for id in effects {
        registry.attach_effect(id, handle);
    }
    flush(windows, events, registry);
}

pub(super) fn flush(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    mut registry: MutexGuard<'_, WindowRegistry>,
) {
    let Changes {
        resize,
        events: pending,
    } = std::mem::take(&mut registry.effects.changes);
    drop(registry);
    for handle in resize {
        move_window(windows, events, handle);
    }
    for event in pending {
        if lock(windows).registered(event.window, event.kind) {
            events(event);
        }
    }
}

fn command_handle(handle: u32, command: Command) {
    let mut registry = lock(&WINDOWS);
    let Some(&id) = registry.effects.handles.get(&handle) else {
        return;
    };
    registry.command(id, command, Instant::now());
    flush(&WINDOWS, &send_to_script, registry);
}

pub(crate) fn trigger_effect(handle: u32, reverse: bool) {
    command_handle(handle, Command::Trigger(!reverse));
}

pub(crate) fn reset_effect(handle: u32, reverse: bool) {
    command_handle(handle, Command::Reset(reverse));
}

pub(super) fn advance_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    now: Instant,
) {
    let mut registry = lock(windows);
    // Rendering the saved frame consumes the pending invalidations. A script
    // callback can invalidate again for the next one.
    registry.effects.dirty.clear();
    let mut active = std::mem::take(&mut registry.effects.active);
    active.retain(|&id, last| {
        let Some(effect) = registry.effects.objects.get_mut(&id) else {
            return false;
        };
        let elapsed = now.saturating_duration_since(*last).as_secs_f32();
        let previous = effect.run.value;
        let (sample, finished) = effect.run.advance(&mut effect.fields, elapsed);
        if sample.is_some() {
            registry.apply_sample(id, previous);
        }
        if finished {
            registry.finish(id, false);
        }
        *last = now;
        !finished
    });
    registry.effects.active = active;
    flush(windows, events, registry);
}

pub(crate) fn advance_ui_frame() {
    advance_with(&WINDOWS, &send_to_script, Instant::now());
    crate::windows::map_tags::advance_render();
}
