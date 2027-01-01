//! Capture is local to a specific tool instance. Hits come from the live
//! viewport, never from the last pointer position of a different view.

use super::{
    brush_index, cursor, events, hand, lists, same, tool_edit, Arc, Brush, Choice, Settings, Tool,
    EMPTY, MANAGER,
};
use crate::{saved_native_reader::wall_placement, scene_pick::kind};
use anyhow::{bail, ensure, Context, Result};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    kind: u32,
    pub(super) id: u64,
    pub(super) point: [f32; 3],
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

    fn name(self) -> String {
        match self.kind {
            kind::OBJECT => format!("the object {:016X}", self.id),
            kind::WALL => "a wall".into(),
            kind::FLOOR => "a floor".into(),
            kind::TERRAIN => "the terrain".into(),
            other => format!("a surface of kind {other}"),
        }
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
                capture.origin = hit;
                capture.active = hit.is_some();
                capture.path.clear();
                capture.painted = Default::default();
                capture.step = None;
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
        capture.slot = capture.slot.filter(|(at, _)| Some(*at) == hit);
        if (capture.active || event == 1) && matches!(self.choice.id, 15 | 18 | 23) {
            if let Some(point) = hit.map(|hit| hit.point) {
                if capture.path.last() != Some(&point) {
                    capture.path.push(point);
                }
            }
        }
        let mut action = self.action(brush);
        if event == 1 {
            self.capture.origin = None;
            action.path = std::mem::take(&mut self.capture.path);
        }
        Some(action)
    }

    /// What the tool does where the pointer is.
    fn action(&self, brush: Brush) -> Action {
        let capture = &self.capture;
        Action {
            choice: self.choice.clone(),
            mode: self.mode,
            modifiers: capture.modifiers,
            hit: capture.last,
            start: capture.origin,
            path: Vec::new(),
            brush,
            turn: self.turn,
            dimensions: self.dimensions,
            stairs: (1, false),
            single_sector: false,
            inventory: self.inventory,
            created: self.created,
        }
    }
}

/// Shows the gesture again after a key, a button of the panel or another mode
/// has changed it under a pointer that stays where it is.
pub(super) fn refresh() {
    let action = {
        let Ok(holder) = MANAGER.lock() else {
            return;
        };
        let Some(manager) = holder.as_ref() else {
            return;
        };
        let Some(tool) = manager.active.as_ref() else {
            return;
        };
        let brush = brush_index(tool.choice.id)
            .map(|i| manager.settings.brushes[i])
            .unwrap_or_default();
        let mut action = tool.action(brush);
        action.set(&manager.settings);
        action
    };
    cursor::show(&action.choice, action.brush);
    // A move of the pointer names no reason either.
    let _ = action.show();
}

/// The time between two steps of a held brush, as in the original. Steps that
/// a slow pass has missed are not made up for.
const STEP: Duration = Duration::from_millis(50);

/// Changes the ground below a held brush when its next step is due. The edit
/// itself is made once, by the release.
pub(crate) fn hold(now: Instant) {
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
        let Some(i) = brush_index(tool.choice.id) else {
            return;
        };
        let capture = &mut tool.capture;
        if !capture.active || capture.step.is_some_and(|due| now < due) {
            return;
        }
        capture.step = Some(now + STEP);
        let path = capture.path.clone();
        let mut action = tool.action(manager.settings.brushes[i]);
        action.path = path;
        action
    };
    // The release names the reason of a stroke that changes nothing.
    let _ = action.step();
}

/// The surface that a press begins on.
fn pressed(choice: &Choice, x: f32, y: f32) -> Result<Hit> {
    let hit = Hit::read(x, y).context("no surface under the pointer")?;
    if !matches!(choice.id, 28 | 29) {
        let lot = tool_edit::lot().context("no lot is edited")?;
        tool_edit::local(lot, hit.point).context("the press is outside the lot")?;
        ensure!(
            brush_index(choice.id).is_none() || tool_edit::brush_ready(choice.id, choice.keys[0]),
            "the brush is not ready"
        );
    }
    Ok(hit)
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
        if event == 0 {
            super::super::trace_idle(u32::MAX, &anyhow::anyhow!("no tool is taken"));
        }
        return;
    };
    let hit = match event {
        0 => pressed(&choice, x, y)
            .map_err(|reason| super::super::trace_idle(choice.id, &reason))
            .ok(),
        3 => None,
        _ => Hit::read(x, y),
    };
    if event != 2 {
        // The end of a gesture makes the edit itself or none.
        tool_edit::preview::clear();
    }
    if matches!(event, 0 | 3) {
        tool_edit::ground::clear();
    }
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
            a.set(&manager.settings);
        }
        action
    };
    let Some(action) = action else {
        return;
    };
    cursor::show(&action.choice, action.brush);
    if let Err(reason) = action.run(event, drop) {
        // A press that began nowhere has named its own reason. A move is not
        // over yet, and the release says what stopped it.
        if event == 2 {
            return;
        }
        if event == 0 || action.start.is_some() || drop {
            super::super::trace_idle(action.choice.id, &reason);
        }
    }
}

pub(super) fn held(choice: &Arc<Choice>) -> Option<u64> {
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
        let aim = aim.filter(|(held, _)| *held == id);
        let (point, turn) = aim.map_or((point, turn), |(_, aim)| (aim.point, turn));
        tool_edit::preview_pose(id, point, turn, created == Some(id), choice.id == 28)?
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
        tool.capture.slot = None;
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

/// Moves the held object to the next free slot of the object that it is on.
pub(super) fn next_slot(choice: &Arc<Choice>) -> Result<()> {
    let id = held(choice).context("the tool holds nothing")?;
    let now =
        same(choice, |tool| (tool.capture.last, tool.capture.snap)).context("another tool")?;
    let (Some(hit), Some((_, pose))) = now else {
        bail!("the held object is in no slot");
    };
    let slot = pose.parent.context("the held object is in no slot")?;
    let next = tool_edit::find_slot(id, slot.guid, hit.point, Some(slot.slot_hash));
    let next = next.context("the object has no other free slot")?;
    same(choice, |tool| {
        tool.capture.snap = Some((id, next));
        tool.capture.slot = Some((hit, next));
    });
    events::world(37, id, 0);
    Ok(())
}

/// Moves the held object up or down its wall.
pub(super) fn raise(choice: &Arc<Choice>, up: bool) -> Result<()> {
    let id = held(choice).context("the tool holds nothing")?;
    let by = wall_placement::raise(id, up).map_err(anyhow::Error::msg)?;
    // The object stays at its place on the wall until the pointer moves.
    same(choice, |tool| {
        if let Some((_, aim)) = tool.capture.aim.as_mut().filter(|(held, _)| *held == id) {
            aim.point[1] += by;
        }
    });
    Ok(())
}

impl Action {
    fn set(&mut self, settings: &Settings) {
        self.single_sector = settings.single_sector;
        self.stairs = (settings.stairs_width.unwrap_or(1), settings.auto_railing);
    }

    /// Whether the scene shows what the tool would do here. A flight of stairs
    /// follows the pointer before the press too.
    fn previews(&self, tool: u32) -> bool {
        match tool {
            0 | 2 | 3 | 8 | 25 | 26 | 30 => self.start.is_some(),
            16 => self.modifiers & 1 == 0,
            _ => false,
        }
    }

    /// Shows the edit of the gesture, or the lot as it is when a release here
    /// would make none.
    fn show(&self) -> Result<()> {
        let gesture = if self.previews(self.choice.id) {
            self.gesture().map(Some)
        } else {
            Ok(None)
        };
        match gesture {
            Ok(Some(gesture)) => tool_edit::preview::show(&gesture),
            none => {
                tool_edit::preview::clear();
                none.map(|_| ())
            }
        }
    }

    /// The error names why a press or release did nothing.
    fn run(&self, event: u32, drop: bool) -> Result<()> {
        match (event, self.choice.id) {
            (0, 11) => self.design()?,
            (0, 15 | 18 | 23) => hold(Instant::now()),
            (2, 4 | 19 | 20 | 28) => self.preview(),
            (2, _) => self.show()?,
            (1, 4 | 19 | 20 | 28) => self.hand(drop)?,
            (1, 29) => {
                let hit = self
                    .hit
                    .filter(|h| h.kind == kind::TERRAIN)
                    .context("no terrain under the pointer")?;
                tool_edit::parcel(self.choice.keys, hit.point, self.turn)
                    .context("the lot cannot be put there")?;
                if same(&self.choice, |_| ()).is_some() {
                    super::set(28, [EMPTY; 3], None, 0);
                }
            }
            (1, 12 | 50) => {
                if let Some(item) = self
                    .hit
                    .and_then(Hit::object)
                    .filter(|item| !crate::saved_native_reader::is_stair_object(item.id))
                {
                    ensure!(
                        tool_edit::delete(item.id, false, false),
                        "the object {:016X} cannot be deleted",
                        item.id
                    );
                } else {
                    tool_edit::build(self.gesture()?)?;
                }
            }
            (1, 0 | 3 | 6 | 8 | 16 | 17 | 25 | 26 | 27 | 30 | 31) => {
                tool_edit::build(self.gesture()?)?;
            }
            (1, 22) => self.eyedropper()?,
            (1, 1 | 2) => self.finish()?,
            (1, 13 | 14) => self.terrain()?,
            (1, 15 | 18 | 23) => self.sculpt()?,
            (1, id) if id != 11 => bail!("the tool has no action on the lot"),
            _ => {}
        }
        Ok(())
    }

    fn design(&self) -> Result<()> {
        // The press has named the missing surface already.
        let Some(hit) = self.hit else {
            return Ok(());
        };
        let kind = match hit.kind {
            kind::WALL => 3,
            kind::FLOOR => 2,
            kind::OBJECT => 1,
            _ => bail!("no design under the pointer"),
        };
        if self.choice.flags & 1 == 0 {
            // BBCompositorManager schedules a second pick and creates the
            // temporary compositor model on the simulator thread.
            events::world(21, 0, 0);
        } else if kind != 1 {
            let (key, preset, _) = crate::design::swap::pick(kind, hit.point)
                .context("the surface has no material")?;
            events::pattern(key, preset);
        } else {
            let item = hit.object().context("the object is gone")?;
            let (key, preset) = item
                .key
                .zip(item.preset)
                .context("the object has no design")?;
            events::pattern(key, preset);
        }
        Ok(())
    }

    fn snap(&self, id: u64) -> Option<oh_world::native_objects::NativeTransform> {
        let hit = self
            .hit
            .filter(|h| h.kind == kind::OBJECT && h.id != 0 && h.id != id)?;
        if self.choice.id != 4 || self.modifiers == PASS_SLOTS {
            return None;
        }
        let chosen = same(&self.choice, |tool| tool.capture.slot).flatten();
        chosen
            .filter(|(at, _)| *at == hit)
            .map(|(_, pose)| pose)
            .or_else(|| tool_edit::find_slot(id, hit.id, hit.point, None))
    }

    /// Moves a new object to where it goes.
    fn carry(&self, id: u64) -> Option<tool_edit::Aim> {
        let aim = self.aim(id)?;
        // The object keeps the turn that a wall gave it.
        same(&self.choice, |tool| tool.turn = aim.turn);
        if self.created == Some(id) {
            tool_edit::carry(id, aim.point, aim.turn);
        }
        Some(aim)
    }

    /// Where the held object goes. World editor objects follow the pointer.
    fn aim(&self, id: u64) -> Option<tool_edit::Aim> {
        let hit = self.hit?;
        let pointer = tool_edit::Pointer {
            point: hit.point,
            wall: hit.kind == kind::WALL,
            free: self.modifiers & FREE != 0,
        };
        if self.choice.id == 28 {
            return Some(tool_edit::Aim {
                point: hit.point,
                turn: self.turn,
                wall: pointer.wall,
            });
        }
        let created = self.created == Some(id);
        Some(tool_edit::aim(id, pointer, self.turn, created))
    }

    fn preview(&self) {
        let Some(id) = held(&self.choice) else {
            return;
        };
        if self.choice.id == 4 && !hand::hand_visible() {
            return;
        }
        let aim = self.carry(id);
        let snap = self.snap(id);
        let valid = snap.is_some()
            || aim.is_some_and(|aim| {
                tool_edit::can_place(
                    id,
                    aim.point,
                    self.created == Some(id),
                    aim.turn,
                    self.choice.id == 28,
                )
            });
        let wall = aim.is_some_and(|aim| aim.wall);
        let Some(previous) = same(&self.choice, |tool| {
            tool.capture.snap = snap.map(|pose| (id, pose));
            tool.capture.aim = aim.map(|aim| (id, aim));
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

    fn hand(&self, drop: bool) -> Result<()> {
        let Some(id) = held(&self.choice) else {
            let object = self
                .hit
                .and_then(Hit::object)
                .context("no object under the pointer")?;
            if self.choice.id == 28 {
                ensure!(
                    tool_edit::world_subject(object).is_some(),
                    "the object does not belong to the open world"
                );
                same(&self.choice, |tool| tool.selected_world = Some(object.id));
                return Ok(());
            }
            ensure!(self.choice.id == 4, "the tool holds nothing");
            if object.script && self.modifiers & 3 == 3 && events::world(43, object.id, 0) {
                events::world(44, object.id, 0);
                return Ok(());
            }
            ensure!(
                tool_edit::can_pick_up(object),
                "the object {:016X} cannot be picked up",
                object.id
            );
            if same(&self.choice, |_| ()).is_none() {
                return Ok(());
            }
            ensure!(
                hand::hand_attach(object.id, false),
                "the hand does not take the object {:016X}",
                object.id
            );
            events::pickup(
                object.id,
                events::Pickup::Grabbed,
                object.key.unwrap_or(EMPTY),
            );
            return Ok(());
        };
        if self.choice.id == 4 && !hand::hand_visible() {
            if drop && hand::hand_object() == id && hand::hand_attach(id, false) {
                hand::show(false);
            }
            bail!("the held object is hidden");
        }
        let created = self.created == Some(id);
        let mut reason = "no surface under the pointer";
        if let Some(aim) = self.carry(id) {
            let snap = self.snap(id);
            if same(&self.choice, |_| ()).is_none() {
                return Ok(());
            }
            let placed = match snap {
                Some(pose) => tool_edit::place_in_slot(id, pose, created),
                None => tool_edit::place(
                    id,
                    aim.point,
                    created,
                    aim.turn,
                    self.choice.id == 28,
                    aim.wall,
                ),
            };
            match placed {
                tool_edit::Placing::CannotAfford => {
                    // The object stays in the hand, and nothing else is told.
                    if drop && hand::hand_object() == id {
                        hand::hand_attach(id, false);
                    }
                    events::cannot_afford(aim.point);
                    bail!("the family cannot pay for the object");
                }
                tool_edit::Placing::Done => {
                    release(&self.choice, id);
                    if self.inventory != 0 {
                        events::world(67, id, u64::MAX);
                    }
                    return Ok(());
                }
                tool_edit::Placing::Invalid(why) => reason = why,
            }
        }
        if drop && hand::hand_object() == id {
            // An invalid drop keeps the object in the hand. It must not
            // retry on an unrelated mouse-up with no corresponding press.
            hand::hand_attach(id, false);
        }
        events::world(38, id, 0);
        bail!("the object {id:016X} stays in the hand: {reason}")
    }

    fn eyedropper(&self) -> Result<()> {
        if let Some(hit) = self
            .hit
            .filter(|hit| matches!(hit.kind, kind::FLOOR | kind::WALL))
        {
            let (kind, tool) = if hit.kind == kind::WALL {
                (3, 1)
            } else {
                (2, 2)
            };
            let (product, preset, text) = crate::design::swap::pick(kind, hit.point)
                .context("the surface has no material")?;
            let keys = [product, preset, EMPTY];
            events::eyedropper(tool, keys, text.as_deref());
            if same(&self.choice, |_| ()).is_some() {
                super::set(tool as i32, keys, text, 1);
            }
            return Ok(());
        }
        let item = self
            .hit
            .and_then(Hit::object)
            .context("nothing to copy under the pointer")?;
        let key = item.key.context("the object is no product")?;
        ensure!(
            !item.script || events::world(53, item.id, 0),
            "the object's script refused to be copied"
        );
        let product = lists::collection_key(key);
        let id = lists::collection_tool(product).context("no tool places the object")?;
        let keys = [product, item.preset.unwrap_or(EMPTY), EMPTY];
        events::eyedropper(id, keys, None);
        // ScriptCore may have started the new tool synchronously.
        if same(&self.choice, |_| ()).is_some() {
            super::set(id as i32, keys, None, 1);
        }
        Ok(())
    }

    fn gesture(&self) -> Result<tool_edit::Gesture> {
        let hit = self.hit.context("no surface under the pointer")?;
        Ok(tool_edit::Gesture {
            tool: self.choice.id,
            keys: self.choice.keys,
            xml: self.choice.xml.clone(),
            mode: self.mode,
            modifiers: self.modifiers,
            start: self.start.unwrap_or(hit).point,
            end: hit.point,
            from: self.start.unwrap_or(hit).kind,
            target: hit.kind,
            eye: crate::saved_native_reader::camera::position(),
            turn: self.turn,
            dimensions: self.dimensions,
            stairs: self.stairs,
            single_sector: self.single_sector,
        })
    }

    fn finish(&self) -> Result<()> {
        let hit = self.hit.context("no surface under the pointer")?;
        let kind = match (self.choice.id, hit.kind) {
            (1, kind::WALL) => 3,
            (2, kind::FLOOR | kind::TERRAIN) => 2,
            // A wall in front of the floor does not stop a stroke over it.
            (2, _)
                if self
                    .start
                    .is_some_and(|start| matches!(start.kind, kind::FLOOR | kind::TERRAIN)) =>
            {
                2
            }
            (1, _) => bail!("no wall under the pointer, but {}", hit.name()),
            _ => bail!("no floor under the pointer, but {}", hit.name()),
        };
        let flood = (self.mode & 2 != 0) ^ (self.modifiers & 2 != 0);
        if kind == 2 {
            return tool_edit::finish_area(self.gesture()?);
        }
        let erase = (self.mode & 1 != 0) ^ (self.modifiers & 1 != 0);
        crate::design::swap::paint(
            kind,
            hit.point,
            if erase { [EMPTY; 3] } else { self.choice.keys },
            if erase { None } else { self.choice.xml.clone() },
            flood,
        )
    }

    fn terrain(&self) -> Result<()> {
        let (lot, stroke) = self.stroke()?;
        ensure!(
            tool_edit::terrain(lot, stroke),
            "the terrain did not change"
        );
        Ok(())
    }

    /// Ends the stroke of a brush. The height has had its steps, and the paint
    /// still gets the end of the path.
    fn sculpt(&self) -> Result<()> {
        if self.choice.id == 18 {
            self.step()?;
        }
        ensure!(tool_edit::ground::finish(), "the terrain did not change");
        Ok(())
    }

    /// Shows the ground with one more step of the brush.
    fn step(&self) -> Result<()> {
        let (lot, mut stroke) = self.stroke()?;
        if self.choice.id != 18 {
            // The pointer has left the ground.
            self.hit.context("no surface under the pointer")?;
            stroke.softness = Some(cursor::softness(self.choice.id, self.brush));
            return tool_edit::ground::sculpt(lot, stroke);
        }
        let painted = same(&self.choice, |tool| {
            std::mem::take(&mut tool.capture.painted)
        });
        let mut painted = painted.unwrap_or_default();
        let result = tool_edit::ground::paint(lot, stroke, &mut painted);
        same(&self.choice, |tool| tool.capture.painted = painted);
        result
    }

    fn stroke(&self) -> Result<(u64, tool_edit::Stroke<'_>)> {
        let hit = self
            .hit
            .or(self.start)
            .context("no surface under the pointer")?;
        let lot = tool_edit::lot().context("no lot is edited")?;
        let stroke = tool_edit::Stroke {
            tool: self.choice.id,
            key: self.choice.keys[0],
            mode: self.mode,
            modifiers: self.modifiers,
            start: self.start.unwrap_or(hit).point,
            end: hit.point,
            trail: &self.path,
            width: self.brush.width,
            softness: self.brush.softness,
        };
        Ok((lot, stroke))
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
