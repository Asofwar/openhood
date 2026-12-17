//! Encoders for the layouts parsed by the native save reader. Indices supplied
//! by the caller belong to the output table, even for newly created objects.
use super::{
    route::{DestinationShape, Route, RouteGoal, LOT, POINT, RADIAL, SLOTS},
    sacs::{Driver, GRAPH_TYPE},
    Error, NativePayload, HEADER_SIZE, KEY_SIZE, SLOT_SIZE,
};
use oh_dbpf::Tgi;

fn word(n: usize) -> Result<u32, Error> {
    u32::try_from(n).map_err(|_| Error::Layout)
}

fn byte(n: usize) -> Result<u8, Error> {
    u8::try_from(n).map_err(|_| Error::Layout)
}

fn key(out: &mut Vec<u8>, tgi: Tgi) {
    out.extend(tgi.type_id.to_le_bytes());
    out.extend(tgi.group.to_le_bytes());
    out.extend(tgi.instance.to_le_bytes());
}

fn counted<T: Copy, const N: usize>(
    out: &mut Vec<u8>,
    records: &[T],
    bytes: fn(T) -> [u8; N],
) -> Result<(), Error> {
    out.extend(word(records.len())?.to_le_bytes());
    out.extend(records.iter().copied().flat_map(bytes));
    Ok(())
}

/// Encodes the complete world resource. Empty slots do not consume body bytes.
pub fn table(
    groups: &[u8],
    keys: &[Tgi],
    slots: &[Option<NativePayload<'_>>],
) -> Result<Vec<u8>, Error> {
    let keys_start = super::region_end(HEADER_SIZE, slots.len(), SLOT_SIZE)?;
    let data_start = super::region_end(keys_start, keys.len(), KEY_SIZE)?;
    let mut out = Vec::new();
    out.extend(1u32.to_le_bytes());
    out.extend(word(groups.len())?.to_le_bytes());
    out.extend(groups);
    out.extend(b"NOBJ");
    for field in [
        0x101,
        slots.len(),
        HEADER_SIZE,
        keys.len(),
        keys_start,
        data_start,
    ] {
        out.extend(word(field)?.to_le_bytes());
    }
    let mut offset = 0i32;
    for entry in slots {
        let (kind, start) = if let Some(body) = entry {
            let start = offset;
            offset = offset
                .checked_add(i32::try_from(body.bytes.len()).map_err(|_| Error::Layout)?)
                .ok_or(Error::Layout)?;
            (body.type_id, start)
        } else {
            (0, -1)
        };
        out.extend(kind.to_le_bytes());
        out.extend(start.to_le_bytes());
    }
    for &k in keys {
        key(&mut out, k);
    }
    out.try_reserve(offset as usize)
        .map_err(|_| Error::Layout)?;
    for body in slots.iter().flatten() {
        out.extend(body.bytes);
    }
    Ok(out)
}

/// Encodes a v8 route with the destination slot in the new directory.
pub fn route(value: &Route, goal: Option<i32>) -> Result<Vec<u8>, Error> {
    if value.positions.len() != value.position_objects.len() || goal.is_some_and(|i| i < 0) {
        return Err(Error::Layout);
    }
    let mut out = 8u16.to_le_bytes().to_vec();
    for list in &value.initial_arrays {
        counted(&mut out, list, u32::to_le_bytes)?;
    }
    out.extend(value.object_fields.into_iter().flat_map(u64::to_le_bytes));
    counted(&mut out, &value.following_array, u32::to_le_bytes)?;
    out.extend(value.routing_words.into_iter().flat_map(u32::to_le_bytes));
    out.extend(0x0538_3c7fu32.to_le_bytes());
    out.extend(value.filter_words.into_iter().flat_map(u32::to_le_bytes));
    let filter = &value.filter;
    out.extend(5u16.to_le_bytes());
    out.extend(
        filter
            .leading_objects
            .into_iter()
            .flat_map(u64::to_le_bytes),
    );
    for list in &filter.leading_lists {
        counted(&mut out, list, u64::to_le_bytes)?;
    }
    out.extend(filter.trailing_object.to_le_bytes());
    counted(&mut out, &filter.trailing_list, u64::to_le_bytes)?;
    out.extend(0x0538_3d30u32.to_le_bytes());
    let mut flags = value.flags | u32::from(goal.is_some());
    if value.matrix.is_none() {
        flags &= !0x18;
    }
    out.extend(flags.to_le_bytes());
    if let Some(matrix) = value.matrix {
        if flags & 0x18 == 0 {
            return Err(Error::Layout);
        }
        out.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
    }
    if flags & 1 != 0 {
        out.extend(goal.unwrap_or(-1).to_le_bytes());
    }
    out.extend(0x0538_3dc9u32.to_le_bytes());
    out.extend(
        i32::try_from(value.positions.len())
            .map_err(|_| Error::Layout)?
            .to_le_bytes(),
    );
    for position in &value.positions {
        out.extend(position.iter().copied().flat_map(f32::to_le_bytes));
    }
    out.extend(
        value
            .position_objects
            .iter()
            .copied()
            .flat_map(u64::to_le_bytes),
    );
    if !value.positions.is_empty() {
        out.push(u8::from(value.position_flag.ok_or(Error::Layout)?));
    }
    out.extend(value.final_word.to_le_bytes());
    Ok(out)
}

/// Encodes a v6 goal including each destination's scoring weights.
pub fn goal(value: &RouteGoal) -> Result<Vec<u8>, Error> {
    if value.destination_version != 4 {
        return Err(Error::Layout);
    }
    let mut out = 6u16.to_le_bytes().to_vec();
    out.extend(value.destination_version.to_le_bytes());
    out.extend(word(value.destinations.len())?.to_le_bytes());
    for dest in &value.destinations {
        let kind = match &dest.shape {
            DestinationShape::Point { .. } => POINT,
            DestinationShape::Lot { .. } => LOT,
            DestinationShape::Radial { .. } => RADIAL,
            DestinationShape::SlotArray { .. } => SLOTS,
        };
        out.extend(kind.to_le_bytes());
        out.extend(dest.tag.to_le_bytes());
        out.extend(dest.weight.to_le_bytes());
        counted(&mut out, &dest.score_function_weights, f32::to_le_bytes)?;
        match &dest.shape {
            DestinationShape::Point {
                position,
                direction,
            } => {
                out.extend(
                    position
                        .iter()
                        .chain(direction)
                        .copied()
                        .flat_map(f32::to_le_bytes),
                );
            }
            DestinationShape::Lot { lot_id } => out.extend(lot_id.to_le_bytes()),
            DestinationShape::Radial {
                cone_vector,
                center_point,
                target_id,
                facing_preference,
                cone_angle_radians,
                min_radius,
                max_radius,
                preferred_radius,
                preferred_spacing,
                vertical_raycast_offset,
            } => {
                out.extend(
                    cone_vector
                        .iter()
                        .chain(center_point)
                        .copied()
                        .flat_map(f32::to_le_bytes),
                );
                out.extend(target_id.to_le_bytes());
                out.extend(facing_preference.to_le_bytes());
                for n in [
                    cone_angle_radians,
                    min_radius,
                    max_radius,
                    preferred_radius,
                    preferred_spacing,
                    vertical_raycast_offset,
                ] {
                    out.extend(n.to_le_bytes());
                }
            }
            DestinationShape::SlotArray {
                object_fields,
                slot_type,
                flag,
                slots,
            } => {
                out.extend(object_fields.iter().copied().flat_map(u64::to_le_bytes));
                out.extend(slot_type.to_le_bytes());
                out.push(u8::from(*flag));
                out.extend(word(slots.len())?.to_le_bytes());
                for &(name, weight) in slots {
                    out.extend(name.to_le_bytes());
                    out.extend(weight.to_le_bytes());
                }
            }
        }
    }
    out.extend(value.trailing_word.to_le_bytes());
    out.extend(
        value
            .trailing_objects
            .into_iter()
            .flat_map(u64::to_le_bytes),
    );
    counted(&mut out, &value.trailing_values, f32::to_le_bytes)?;
    Ok(out)
}

fn pairs(out: &mut Vec<u8>, pairs: &[(u32, u32)]) {
    for &(first, second) in pairs {
        out.extend(first.to_le_bytes());
        out.extend(second.to_le_bytes());
    }
}

/// Writes driver parameters, actor playback, nested driver references and layers.
pub fn driver(value: &Driver) -> Result<Vec<u8>, Error> {
    if value.graph.type_id != GRAPH_TYPE
        || (value.priority.is_none() && !value.extra_options.is_empty())
    {
        return Err(Error::Layout);
    }
    let mut out = Vec::new();
    key(&mut out, value.graph);
    out.extend([
        0,
        0,
        byte(value.extra_options.len() + usize::from(value.priority.is_some()))?,
        byte(value.actors.len())?,
    ]);
    out.extend(value.header_reserved.to_le_bytes());
    if let Some(priority) = value.priority {
        out.extend(priority.to_le_bytes());
    }
    out.extend(
        value
            .extra_options
            .iter()
            .copied()
            .flat_map(u32::to_le_bytes),
    );
    for actor in &value.actors {
        out.extend(actor.name.to_le_bytes());
        out.extend(actor.version.to_le_bytes());
        let extension = actor.extension.is_some()
            || !actor.operations.is_empty()
            || !actor.extra_options.is_empty();
        out.push(byte(actor.extra_options.len() + usize::from(extension))?);
        out.push(byte(actor.queued_states.len())?);
        out.extend(actor.object.to_le_bytes());
        if extension {
            out.push(byte(actor.operations.len())?);
            out.extend(actor.extension.unwrap_or_default());
            out.extend(
                actor
                    .extra_options
                    .iter()
                    .copied()
                    .flat_map(u32::to_le_bytes),
            );
        }
        out.extend(actor.states[..5].iter().copied().flat_map(u32::to_le_bytes));
        out.extend(actor.flags.to_le_bytes());
        out.extend(actor.states[5].to_le_bytes());
        out.extend(actor.control.to_le_bytes());
        pairs(&mut out, &actor.queued_states);
        for operation in &actor.operations {
            if operation.driver < -1 {
                return Err(Error::Layout);
            }
            out.extend(operation.state.to_le_bytes());
            out.extend(operation.value.to_le_bytes());
            out.extend(operation.driver.to_le_bytes());
        }
        let track = &actor.track;
        out.push(byte(track.options.len())?);
        out.extend(track.flags);
        out.push(byte(track.layers.len())?);
        out.extend(track.options.iter().copied().flat_map(u32::to_le_bytes));
        for layer in &track.layers {
            out.extend(layer.id.to_le_bytes());
            out.extend(layer.value.to_le_bytes());
            out.extend(layer.flags);
            out.push(byte(layer.bindings.len())?);
            for &(actor, binding) in &layer.bindings {
                out.extend(binding.to_le_bytes());
                out.extend(actor.to_le_bytes());
            }
        }
        out.extend(track.counter.to_le_bytes());
    }
    out.extend(value.selected_actor.to_le_bytes());
    out.extend(value.parameter_flags);
    out.push(byte(value.parameters.len())?);
    out.push(byte(value.text_parameters.len())?);
    pairs(&mut out, &value.parameters);
    for (name, text) in &value.text_parameters {
        out.extend(name.to_le_bytes());
        counted(&mut out, text, u16::to_le_bytes)?;
    }
    Ok(out)
}
