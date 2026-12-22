//! Capture is local to a specific tool instance. Hits come from the live
//! viewport, never from the last pointer position of a different view.

use super::{
    brush_index, events, hand, lists, same, tool_edit, Arc, Brush, Choice, Tool, EMPTY, MANAGER,
};
use crate::scene_pick::kind;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    kind: u32,
    pub(super) id: u64,
    point: [f32; 3],
}

impl Hit {
    fn read(x: f32, y: f32) -> Option<Self> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let pixel = [x, y].map(|p| p.floor() as i32);
        let (kind, id, point) = crate::windows::pick::tool_hit(pixel)?;
        point
            .iter()
            .all(|x| x.is_finite())
            .then_some(Self { kind, id, point })
    }

    fn object(self) -> Option<tool_edit::Subject> {
        if self.kind != kind::OBJECT || self.id == 0 {
            return None;
        }
        tool_edit::subject(self.id)
    }
}

struct Action {
    choice: Arc<Choice>,
    mode: u32,
    modifiers: u32,
    hit: Option<Hit>,
    start: Option<Hit>,
    path: Vec<[f32; 3]>,
    elapsed_ms: f32,
    brush: Brush,
    turn: i32,
    dimensions: Option<[i32; 2]>,
    stairs: (u32, bool),
    single_sector: bool,
    inventory: i32,
    created: Option<u64>,
}

/// Modifier bits as the tools read them. The hand frees an object from the
/// grid with one of them, and passes over slots while exactly the other two
/// are down.
const FREE: u32 = 4;
const PASS_SLOTS: u32 = 3;

fn modifier_bits(mask: u32) -> u32 {
    ((mask & 1) << 1) | ((mask & 2) >> 1) | (mask & 4)
}

impl Tool {
    fn pointer(
        &mut self,
        event: u32,
        hit: Option<Hit>,
        mask: u32,
        drop: bool,
        brush: Brush,
    ) -> Option<Action> {
        let capture = &mut self.capture;
        match event {
            0 => {
                capture.down = true;
                capture.began = Some(std::time::Instant::now());
                capture.origin = hit;
                capture.active = hit.is_some();
                capture.path.clear();
            }
            1 if capture.down || drop => {
                capture.down = false;
                capture.active = false;
            }
            2 => {}
            3 => {
                *capture = Default::default();
                return None;
            }
            _ => return None,
        }
        capture.modifiers = modifier_bits(mask);
        capture.last = hit;
        capture.snap = None;
        if (capture.active || event == 1) && matches!(self.choice.id, 15 | 18 | 23) {
            if let Some(point) = hit.map(|hit| hit.point) {
                if capture.path.last() != Some(&point) {
                    capture.path.push(point);
                }
            }
        }
        let start = capture.origin;
        let path = if event == 1 {
            capture.origin = None;
            std::mem::take(&mut capture.path)
        } else {
            Vec::new()
        };
        Some(Action {
            choice: self.choice.clone(),
            mode: self.mode,
            modifiers: capture.modifiers,
            hit,
            start,
            path,
            brush,
            turn: self.turn,
            dimensions: self.dimensions,
            stairs: (1, false),
            single_sector: false,
            inventory: self.inventory,
            created: self.created,
            elapsed_ms: capture
                .began
                .map_or(0., |t| t.elapsed().as_secs_f32() * 1000.),
        })
    }
}

pub(crate) fn mouse(event: u32, x: f32, y: f32, button: u32, mask: u32) {
    if event > 3 || (event < 2 && button != 1000) {
        return;
    }
    if event == 3 {
        if let Ok(mut manager) = MANAGER.lock() {
            if let Some(manager) = manager.as_mut() {
                manager.settings.cancel_repeat();
            }
        }
    }
    let Some(choice) = super::with_current(|tool| tool.choice.clone()) else {
        return;
    };
    let hit = if event == 3 { None } else { Hit::read(x, y) };
    let hit = if event == 0 && !matches!(choice.id, 28 | 29) {
        hit.filter(|h| {
            tool_edit::lot()
                .and_then(|lot| tool_edit::local(lot, h.point))
                .is_some()
                && (brush_index(choice.id).is_none()
                    || tool_edit::brush_ready(choice.id, choice.keys[0]))
        })
    } else {
        hit
    };
    let drop = event == 1 && choice.id == 4 && hand::drop_on_mouse_up();
    let action = {
        let Ok(mut holder) = MANAGER.lock() else {
            return;
        };
        let Some(manager) = holder.as_mut() else {
            return;
        };
        let Some(tool) = manager.active.as_mut() else {
            return;
        };
        if !Arc::ptr_eq(&choice, &tool.choice) {
            return;
        }
        let brush = brush_index(tool.choice.id)
            .map(|i| manager.settings.brushes[i])
            .unwrap_or_default();
        let mut action = tool.pointer(event, hit, mask, drop, brush);
        if let Some(a) = &mut action {
            a.single_sector = manager.settings.single_sector;
            a.stairs = (
                manager.settings.stairs_width.unwrap_or(1),
                manager.settings.auto_railing,
            );
        }
        action
    };
    let Some(action) = action else {
        return;
    };
    match (event, action.choice.id) {
        (0, 11) => action.design(),
        (2, 4 | 19 | 20 | 28) => action.preview(),
        (1, 4 | 19 | 20 | 28) => action.hand(drop),
        (1, 29) => {
            if let Some(hit) = action.hit.filter(|h| h.kind == kind::TERRAIN) {
                if tool_edit::parcel(action.choice.keys, hit.point, action.turn).is_some()
                    && same(&action.choice, |_| ()).is_some()
                {
                    super::set(28, [EMPTY; 3], None, 0);
                }
            }
        }
        (1, 12 | 50) => {
            if let Some(item) = action
                .hit
                .and_then(Hit::object)
                .filter(|item| !crate::saved_native_reader::is_stair_object(item.id))
            {
                tool_edit::delete(item.id, false, false);
            } else if let Some(gesture) = action.gesture() {
                tool_edit::build(gesture);
            }
        }
        (1, 0 | 3 | 6 | 8 | 16 | 17 | 25 | 26 | 27 | 30 | 31) => {
            if let Some(gesture) = action.gesture() {
                tool_edit::build(gesture);
            }
        }
        (1, 22) => action.eyedropper(),
        (1, 1 | 2) => action.finish(),
        (1, 13..=15 | 18 | 23) => action.terrain(),
        _ => {}
    }
}

fn held(choice: &Arc<Choice>) -> Option<u64> {
    match choice.id {
        4 => Some(hand::hand_object()).filter(|&id| id != 0),
        19 | 20 => same(choice, |tool| tool.created).flatten(),
        28 => same(choice, |tool| tool.created.or(tool.selected_world)).flatten(),
        _ => None,
    }
}

/// Keep the preview visible while letting the pick ray reach its support.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_tool_model_v1() -> u64 {
    super::with_current(|tool| tool.choice.clone())
        .as_ref()
        .and_then(held)
        .unwrap_or(0)
}

/// Resolve the tool outside the scene's reader lock. Neither model submission
/// nor moving the mouse changes the object's transform or manager.
pub(crate) fn preview_target() -> Option<(u64, u64, oh_world::native_objects::NativeTransform)> {
    let (choice, hit, turn, created, snap, aim) = super::with_current(|tool| {
        (
            tool.choice.clone(),
            tool.capture.last,
            tool.turn,
            tool.created,
            tool.capture.snap,
            tool.capture.aim,
        )
    })?;
    let point = hit?.point;
    let id = held(&choice)?;
    if choice.id == 4 && !hand::hand_visible() {
        return None;
    }
    let owner = if choice.id == 28 {
        tool_edit::world_target(point)?
    } else {
        tool_edit::lot()?
    };
    let pose = if let Some((_, pose)) = snap.filter(|(held, _)| *held == id) {
        pose
    } else {
        // The next move of the pointer sets the aim of a new object.
        let point = aim.filter(|(held, _)| *held == id).map_or(point, |a| a.1);
        tool_edit::preview_pose(id, point, turn, created == Some(id))?
    };
    same(&choice, |_| (owner, id, pose))
}

fn release(choice: &Arc<Choice>, id: u64) {
    let active = same(choice, |tool| {
        if tool.created == Some(id) {
            tool.created = None;
        }
        if tool.selected_world == Some(id) {
            tool.selected_world = None;
        }
        tool.turn = 0;
        tool.inventory = 0;
        tool.capture.validity = None;
        tool.capture.snap = None;
        tool.capture.aim = None;
    });
    if active.is_some() && choice.id == 4 && hand::hand_object() == id {
        hand::hand_detach();
    }
}

pub(super) fn delete_held(choice: &Arc<Choice>) {
    let Some(id) = held(choice) else {
        return;
    };
    let created = same(choice, |tool| tool.created == Some(id)).unwrap_or(false);
    if created {
        release(choice, id);
        events::world(35, id, 1);
        crate::object_factory::destroy(id);
    } else {
        let removed = if choice.id == 28 {
            tool_edit::delete_world(id)
        } else {
            let stowed = same(choice, |tool| tool.take_stowed()).unwrap_or(false);
            tool_edit::delete(id, true, stowed)
        };
        if removed {
            release(choice, id);
        }
    }
}

pub(super) fn turn(choice: &Arc<Choice>, direction: i32) {
    if choice.id == 29 {
        same(choice, |tool| {
            tool.turn = (tool.turn + direction).rem_euclid(8)
        });
        return;
    }
    if matches!(choice.id, 16 | 31) {
        same(choice, |tool| {
            tool.turn = (tool.turn - direction * 2).rem_euclid(8)
        });
        return;
    }
    let Some(id) = held(choice) else {
        return;
    };
    if same(choice, |tool| {
        tool.turn = (tool.turn + direction).rem_euclid(8)
    })
    .is_some()
    {
        events::world(39, id, 0);
    }
}

impl Action {
    fn design(&self) {
        let Some(hit) = self.hit else {
            return;
        };
        let kind = match hit.kind {
            kind::WALL => 3,
            kind::FLOOR => 2,
            kind::OBJECT => 1,
            _ => return,
        };
        if self.choice.flags & 1 == 0 {
            // BBCompositorManager schedules a second pick and creates the
            // temporary compositor model on the simulator thread.
            events::world(21, 0, 0);
        } else if kind != 1 {
            if let Some((key, preset, _)) = crate::design::swap::pick(kind, hit.point) {
                events::pattern(key, preset);
            }
        } else if let Some(item) = hit.object() {
            if let (Some(key), Some(preset)) = (item.key, item.preset) {
                events::pattern(key, preset);
            }
        }
    }

    fn snap(&self, id: u64) -> Option<oh_world::native_objects::NativeTransform> {
        let hit = self
            .hit
            .filter(|h| h.kind == kind::OBJECT && h.id != 0 && h.id != id)?;
        (self.choice.id == 4 && self.modifiers != PASS_SLOTS)
            .then(|| tool_edit::find_slot(id, hit.id, hit.point))
            .flatten()
    }

    /// Where the held object goes. World editor objects follow the pointer.
    fn aim(&self, id: u64) -> Option<[f32; 3]> {
        let point = self.hit?.point;
        if self.choice.id == 28 {
            return Some(point);
        }
        Some(tool_edit::aim(id, point, self.modifiers & FREE != 0))
    }

    fn preview(&self) {
        let Some(id) = held(&self.choice) else {
            return;
        };
        if self.choice.id == 4 && !hand::hand_visible() {
            return;
        }
        let snap = self.snap(id);
        let aim = self.aim(id);
        let valid = snap.is_some()
            || aim.is_some_and(|point| {
                tool_edit::can_place(
                    id,
                    point,
                    self.created == Some(id),
                    self.turn,
                    self.choice.id == 28,
                )
            });
        let wall = self.hit.is_some_and(|h| h.kind == kind::WALL);
        let Some(previous) = same(&self.choice, |tool| {
            tool.capture.snap = snap.map(|pose| (id, pose));
            tool.capture.aim = aim.map(|point| (id, point));
            tool.capture.validity.replace((id, valid, wall))
        }) else {
            return;
        };
        if previous.map(|p| (p.0, p.1)) != Some((id, valid)) {
            events::world(41, id, u64::from(valid));
        }
        if previous.map(|p| (p.0, p.2)) != Some((id, wall)) {
            events::world(42, id, u64::from(!wall));
        }
        events::world(if valid { 37 } else { 38 }, id, 0);
    }

    fn hand(&self, drop: bool) {
        let Some(id) = held(&self.choice) else {
            let Some(object) = self.hit.and_then(Hit::object) else {
                return;
            };
            if self.choice.id == 28 {
                if tool_edit::world_subject(object).is_some() {
                    same(&self.choice, |tool| tool.selected_world = Some(object.id));
                }
                return;
            }
            if self.choice.id != 4 {
                return;
            }
            if object.script && self.modifiers & 3 == 3 && events::world(43, object.id, 0) {
                events::world(44, object.id, 0);
                return;
            }
            if !tool_edit::can_pick_up(object) {
                return;
            }
            if same(&self.choice, |_| ()).is_none() {
                return;
            }
            if hand::hand_attach(object.id, false) {
                events::pickup(
                    object.id,
                    events::Pickup::Grabbed,
                    object.key.unwrap_or(EMPTY),
                );
            }
            return;
        };
        if self.choice.id == 4 && !hand::hand_visible() {
            if drop && hand::hand_object() == id && hand::hand_attach(id, false) {
                hand::show(false);
            }
            return;
        }
        let created = self.created == Some(id);
        if let Some(point) = self.aim(id) {
            let snap = self.snap(id);
            if same(&self.choice, |_| ()).is_none() {
                return;
            }
            let placed = match snap {
                Some(pose) => tool_edit::place_in_slot(id, pose, created),
                None => tool_edit::place(
                    id,
                    point,
                    created,
                    self.turn,
                    self.choice.id == 28,
                    self.hit.is_some_and(|h| h.kind == kind::WALL),
                ),
            };
            if placed == tool_edit::Placing::CannotAfford {
                // The object stays in the hand, and nothing else is told.
                if drop && hand::hand_object() == id {
                    hand::hand_attach(id, false);
                }
                events::cannot_afford(point);
                return;
            }
            if placed == tool_edit::Placing::Done {
                release(&self.choice, id);
                if self.inventory != 0 {
                    events::world(67, id, u64::MAX);
                }
                return;
            }
        }
        if drop && hand::hand_object() == id {
            // An invalid drop keeps the object in the hand. It must not
            // retry on an unrelated mouse-up with no corresponding press.
            hand::hand_attach(id, false);
        }
        events::world(38, id, 0);
    }

    fn eyedropper(&self) {
        if let Some(hit) = self
            .hit
            .filter(|hit| matches!(hit.kind, kind::FLOOR | kind::WALL))
        {
            let (kind, tool) = if hit.kind == kind::WALL {
                (3, 1)
            } else {
                (2, 2)
            };
            if let Some((product, preset, text)) = crate::design::swap::pick(kind, hit.point) {
                let keys = [product, preset, EMPTY];
                events::eyedropper(tool, keys, text.as_deref());
                if same(&self.choice, |_| ()).is_some() {
                    super::set(tool as i32, keys, text, 1);
                }
            }
            return;
        }
        let Some(item) = self.hit.and_then(Hit::object) else {
            return;
        };
        let Some(key) = item.key else {
            return;
        };
        if item.script && !events::world(53, item.id, 0) {
            return;
        }
        let product = lists::collection_key(key);
        let Some(id) = lists::collection_tool(product) else {
            return;
        };
        let keys = [product, item.preset.unwrap_or(EMPTY), EMPTY];
        events::eyedropper(id, keys, None);
        // ScriptCore may have started the new tool synchronously.
        if same(&self.choice, |_| ()).is_some() {
            super::set(id as i32, keys, None, 1);
        }
    }

    fn gesture(&self) -> Option<tool_edit::Gesture> {
        let hit = self.hit?;
        Some(tool_edit::Gesture {
            tool: self.choice.id,
            keys: self.choice.keys,
            xml: self.choice.xml.clone(),
            mode: self.mode,
            modifiers: self.modifiers,
            start: self.start.unwrap_or(hit).point,
            end: hit.point,
            target: hit.kind,
            turn: self.turn,
            dimensions: self.dimensions,
            stairs: self.stairs,
            single_sector: self.single_sector,
        })
    }

    fn finish(&self) {
        let Some(hit) = self.hit else {
            return;
        };
        let kind = match (self.choice.id, hit.kind) {
            (1, kind::WALL) => 3,
            (2, kind::FLOOR | kind::TERRAIN) => 2,
            _ => return,
        };
        let flood = (self.mode & 2 != 0) ^ (self.modifiers & 2 != 0);
        if kind == 2 {
            if let Some(gesture) = self.gesture() {
                tool_edit::finish_area(gesture);
            }
            return;
        }
        let erase = (self.mode & 1 != 0) ^ (self.modifiers & 1 != 0);
        crate::design::swap::paint(
            kind,
            hit.point,
            if erase { [EMPTY; 3] } else { self.choice.keys },
            if erase { None } else { self.choice.xml.clone() },
            flood,
        );
    }

    fn terrain(&self) {
        let Some(hit) = self.hit.or(self.start) else {
            return;
        };
        let Some(lot) = tool_edit::lot() else {
            return;
        };
        let start = self.start.unwrap_or(hit);
        tool_edit::terrain(
            lot,
            tool_edit::Stroke {
                tool: self.choice.id,
                key: self.choice.keys[0],
                mode: self.mode,
                modifiers: self.modifiers,
                start: start.point,
                end: hit.point,
                trail: &self.path,
                width: self.brush.width,
                softness: self.brush.softness,
                elapsed_ms: self.elapsed_ms,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_rejects_spurious_release_and_lost_focus_discards_the_stroke() {
        let mut tool = Tool::new(Arc::new(super::super::tests::choice(15)));
        let hit = Some(Hit {
            kind: kind::TERRAIN,
            id: 0,
            point: [2., 3., 4.],
        });
        let brush = Brush::default();
        assert!(tool.pointer(1, hit, 0, false, brush).is_none());
        assert!(tool.pointer(0, hit, 1, false, brush).is_some());
        assert!(tool.capture.active);
        assert_eq!(tool.capture.modifiers, 2);
        tool.pointer(2, hit, 6, false, brush);
        assert_eq!(tool.capture.path.len(), 1);
        assert_eq!(tool.capture.modifiers, 5);
        tool.pointer(3, None, 0, false, brush);
        assert!(!tool.capture.active);
        assert!(tool.capture.path.is_empty());
        assert!(tool.pointer(1, hit, 0, false, brush).is_none());
    }
}
