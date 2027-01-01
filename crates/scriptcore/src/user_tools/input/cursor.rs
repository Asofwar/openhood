//! The mark of a terrain brush on the ground: a visual whose name tells the
//! shape and the state of the brush, as wide as the brush itself.

use super::{brush_index, pointer, same, tool_edit, Arc, Brush, Choice, Tool};
use crate::saved_native_reader::swarm;
use oh_formats::objd::build::TerrainBrush;
use oh_world::native_objects::effect::EffectCommand;

/// The name hashes of `LotTerrainBrushSquare`, `LotWaterBrushSquare` and
/// `LotPaintBrushSquare`. Every other tip has the round mark.
const SQUARE_TIPS: [u64; 3] = [
    0xc936_3bc5_0b11_5156,
    0x1937_9451_e093_7c1c,
    0x4dff_22c7_2899_b2bf,
];
/// The softness of the three tools before the panel sends one.
const SOFTNESS: [f32; 3] = [10., 5., 5.];
/// The share of the width that the inner contour loses for each softness step.
const INNER: f32 = 0.0666;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Cursor {
    guid: u64,
    name: &'static str,
}

/// The visual of a brush. A stroke that the lot refuses has a name of its own
/// (`…Error`), which is not shown here.
fn name(tool: u32, square: bool, operation: u32, active: bool) -> Option<&'static str> {
    let pair = match (tool, operation, active) {
        (15, 2, false) => ["terrainLowerCirInactive", "terrainLowerSqInactive"],
        (15, 2, true) => ["terrainLowerCirActive", "terrainLowerSqActive"],
        (15, 3, false) => ["terrainSoftenCirInactive", "terrainSoftenSqInactive"],
        (15, 3, true) => ["terrainSoftenCirActive", "terrainSoftenSqActive"],
        (15, 1, true) => ["terrainRaiseCirActive", "terrainRaiseSqActive"],
        (15, _, _) => ["terrainRaiseCirInactive", "terrainRaiseSqInactive"],
        (18, 5, true) => ["terrainPaintCirAdd", "terrainPaintSqAdd"],
        (18, 6, true) => ["terrainPaintCirRemove", "terrainPaintSqRemove"],
        (18, _, _) => ["terrainPaintCirInactive", "terrainPaintSqInactive"],
        (23, _, false) => ["waterPondCirInactive", "waterPondSqInactive"],
        (23, _, true) => ["waterPondCirActive", "waterPondSqActive"],
        _ => return None,
    };
    Some(pair[usize::from(square)])
}

/// The softness of a brush, also before the panel sends one.
pub(super) fn softness(tool: u32, brush: Brush) -> f32 {
    let initial = brush_index(tool).map_or(0., |index| SOFTNESS[index]);
    brush.softness.unwrap_or(initial)
}

/// The widths of the two contours, each with its number.
fn widths(tool: usize, product: &TerrainBrush, brush: Brush) -> [f32; 4] {
    let width = product.width * brush.width.unwrap_or(1.);
    let softness = brush.softness.unwrap_or(SOFTNESS[tool]);
    [width, 0., width * (1. - INNER * softness), 1.]
}

impl Tool {
    /// What the mark shows, once the pointer has been over the ground.
    fn mark(&self) -> Option<(pointer::Hit, bool, bool)> {
        let capture = &self.capture;
        let shift = capture.modifiers & 1 != 0;
        let other = shift ^ (self.choice.id == 18 && self.mode != 0);
        Some((capture.last?, other, capture.active))
    }
}

/// Puts the mark of the current brush below the pointer.
pub(super) fn show(choice: &Arc<Choice>, brush: Brush) {
    let Some(index) = brush_index(choice.id) else {
        return;
    };
    let Some((Some((hit, other, active)), old)) = same(choice, |tool| (tool.mark(), tool.cursor))
    else {
        return;
    };
    let Some(product) = tool_edit::brush(choice.id, choice.keys[0]) else {
        return;
    };
    let square = SQUARE_TIPS.contains(&product.tip.instance);
    let operation = product.operations[usize::from(other)];
    let Some(name) = name(choice.id, square, operation, active) else {
        return;
    };
    let Some(point) = tool_edit::lot().and_then(|lot| tool_edit::on_ground(lot, hit.point)) else {
        return;
    };
    let mut cursor = old;
    if old.name != name {
        let guid = swarm::create(Some(name.to_owned()));
        cursor = Cursor { guid, name };
        if same(choice, |tool| tool.cursor = cursor).is_none() {
            remove(cursor);
            return;
        }
        remove(old);
    }
    if cursor.guid == 0 {
        return;
    }
    swarm::set_frame(cursor.guid, point, [0., 0., 1.], [0., 1., 0.]);
    let widths = widths(index, &product, brush);
    swarm::parameters::floats(cursor.guid, 2, Some(Some(widths.to_vec())));
    if old != cursor {
        let start = EffectCommand::Start {
            transition: 0,
            notify: false,
        };
        swarm::transition(cursor.guid, start);
    }
}

pub(super) fn remove(cursor: Cursor) {
    if cursor.guid != 0 {
        swarm::transition(cursor.guid, EffectCommand::Stop { transition: 1 });
        crate::object_factory::destroy(cursor.guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_tells_the_tool_the_tip_and_the_state() {
        let names = [
            (15, false, 1, false, "terrainRaiseCirInactive"),
            (15, true, 1, true, "terrainRaiseSqActive"),
            (15, false, 2, true, "terrainLowerCirActive"),
            (15, true, 2, false, "terrainLowerSqInactive"),
            (15, false, 3, true, "terrainSoftenCirActive"),
            (18, true, 5, true, "terrainPaintSqAdd"),
            (18, false, 6, true, "terrainPaintCirRemove"),
            (18, false, 6, false, "terrainPaintCirInactive"),
            (23, false, 0, true, "waterPondCirActive"),
            (23, true, 0, false, "waterPondSqInactive"),
        ];
        for (tool, square, operation, active, expected) in names {
            assert_eq!(name(tool, square, operation, active), Some(expected));
        }
        assert_eq!(name(8, false, 1, true), None);
    }

    #[test]
    fn the_inner_contour_shrinks_with_the_softness() {
        let key = super::super::EMPTY;
        let product = TerrainBrush {
            operations: [1, 2],
            tip: key,
            rotation: 0.,
            width: 2.,
            strength: 1.,
            texture: None,
        };
        let sent = |width, softness| {
            let brush = Brush { width, softness };
            widths(0, &product, brush).map(|v| (v * 1000.).round())
        };
        assert_eq!(sent(Some(2.5), Some(0.)), [5000., 0., 5000., 1000.]);
        assert_eq!(sent(Some(2.5), Some(5.)), [5000., 0., 3335., 1000.]);
        assert_eq!(sent(None, None), [2000., 0., 668., 1000.]);
    }
}
