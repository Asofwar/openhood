//! CAS picking uses an eight-bit code with five regions per body slot.
use std::{
    ffi::c_void,
    sync::{Arc, PoisonError, RwLock},
};

use super::with;
use crate::sim_frame::CasMaterialV1;

const PATTERNS: u32 = 4;

pub(crate) type Material = Arc<RwLock<CasMaterialV1>>;

pub(super) struct State {
    mode: u32,
    indices: [u32; 2],
    slots: [u8; 61],
    bodies: [u8; 51],
    published: Option<Material>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            mode: 0,
            indices: [0; 2],
            slots: [0; 61],
            bodies: [0; 51],
            published: None,
        }
    }
}

impl State {
    fn code(&self, body: i32, region: i32) -> u32 {
        if !(1..=60).contains(&body) {
            return 0;
        }
        let slot = u32::from(self.slots[body as usize]);
        (slot * 5 + 1).wrapping_add(region as u32)
    }

    fn resolve(&self, code: i32) -> Option<(i32, i32)> {
        if code == 0 {
            return Some((0, 4));
        }
        let value = (code as u8).checked_sub(1)?;
        Some((
            i32::from(self.bodies[usize::from(value / 5)]),
            i32::from(value % 5),
        ))
    }

    fn reserve(&mut self, body: u32) {
        if !(1..=60).contains(&body) || self.slots[body as usize] != 0 {
            return;
        }
        let Some(index) = self.bodies.iter().position(|&id| id == 0) else {
            return;
        };
        // Zero is both the first valid slot and the forward-map sentinel.
        self.slots[body as usize] = index as u8;
        self.bodies[index] = body as u8;
    }

    pub(super) fn prepare(&mut self, parts: impl Iterator<Item = u32>, geometry: bool) -> Material {
        if self.mode == PATTERNS {
            for body in parts {
                self.reserve(body);
            }
        }
        let parameters = CasMaterialV1 {
            mode: self.mode,
            highlight: normalized(self.indices[0]),
            selection: normalized(self.indices[1]),
            pick_slots: self.slots,
            reserved: [0; 3],
        };
        if !geometry {
            if let Some(active) = &self.published {
                *active.write().unwrap_or_else(PoisonError::into_inner) = parameters;
                return active.clone();
            }
        }
        let active = Arc::new(RwLock::new(parameters));
        self.published = Some(active.clone());
        active
    }
}

fn normalized(index: u32) -> f32 {
    index as f32 * (1. / 255.)
}

pub(crate) fn mode(handle: u32, next: u32) {
    with(handle, |b| {
        let previous = b.picking.mode;
        if previous == next {
            return;
        }
        if matches!(previous, 2 | 3) || matches!(next, 2 | 3) {
            b.dirty_atlases[1] |= 4;
        }
        if previous == PATTERNS || next == PATTERNS {
            b.dirty_atlases[1] |= 0x19;
        }
        if (5..=7).contains(&previous) {
            b.dirty_atlases[1] |= 8;
        }
        b.dirty |= 0x200;
        b.picking.mode = next;
    });
}

pub(crate) fn index(handle: u32, selected: bool, value: u32) {
    with(handle, |b| {
        b.picking.indices[usize::from(selected)] = value;
        if let Some(material) = &b.picking.published {
            let mut material = material.write().unwrap_or_else(PoisonError::into_inner);
            if selected {
                material.selection = normalized(value);
            } else {
                material.highlight = normalized(value);
            }
        }
    })
}

pub(crate) fn encode(handle: u32, body: i32, region: i32) -> u32 {
    with(handle, |b| {
        if b.part_cache.is_some() {
            b.picking.code(body, region)
        } else {
            0
        }
    })
}

/// # Safety
/// Non-null outputs must point to writable managed Int32 values.
#[allow(unsafe_code)]
pub(crate) unsafe fn decode(handle: u32, code: i32, body: *mut c_void, region: *mut c_void) {
    let Some((kind, area)) = with(handle, |b| {
        b.part_cache.as_ref()?;
        b.picking.resolve(code)
    }) else {
        return;
    };
    for (output, value) in [(body, kind), (region, area)] {
        if !output.is_null() {
            // SAFETY: the caller supplies writable, possibly unaligned fields.
            unsafe {
                output.cast::<i32>().write_unaligned(value);
            }
        }
    }
}

#[cfg(test)]
mod tests;
