//! Steering clearance changes are independent of the routing search filter.
//! A pair expands one body and installs the reference on the other body.
use super::super::{
    record_unimplemented_in, route_animation::Animation, steering_flags, Reader, READERS,
};
use crate::resources;
use oh_world::native_objects::vehicle::{
    AvoidanceSettings, Clearance, VehicleRouteUpdate as Update,
};

mod spacing;

pub(super) fn normal(flags: u32) -> Option<Clearance> {
    let [front, rear, radius] = resources::steering_dimensions(flags).ok()??;
    let sides = resources::steering_sides(flags).ok()?;
    Some(Clearance {
        radius,
        offsets: [front, rear],
        sides,
        separation: 0.,
        extended: !matches!(flags & 0xcf00, 0 | 0x100 | 0x800..=0xb00),
        history: 10,
    })
}

pub(super) fn animation(reader: &mut Reader, guid: u64, animation: &Animation) {
    let Some(settings) = reader.world.vehicle_route_settings(guid) else {
        return;
    };
    let mut field = settings.avoidance;
    reader
        .world
        .update_vehicle_route(guid, Update::AnimationSpec(animation.spec()));
    if field.paired || field.snorkeling {
        return;
    }
    if let Some((offsets, radius)) = animation.clearance() {
        if let Some(mut shape) = field.clearance.or_else(|| normal(animation.age_species())) {
            shape.offsets = offsets;
            shape.radius = radius;
            field.clearance = Some(shape);
            reader
                .world
                .update_vehicle_route(guid, Update::Avoidance(field));
        }
    }
}

fn swimming(mut base: Clearance, child: bool, prior: Option<Clearance>) -> Clearance {
    let scale = if child { 1.5 } else { 2. };
    let [x, z, back_x, back_z] = base.sides;
    base.radius *= scale;
    base.sides = [back_z, z, back_x, x].map(|v| v * scale);
    let mut shape = prior.unwrap_or(base);
    shape.sides = base.sides;
    shape.offsets[0] = 1.5;
    shape.radius = base.radius;
    shape
}

pub(crate) fn snorkel(guid: u64, enable: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(settings) = reader.world.vehicle_route_settings(guid) else {
        return;
    };
    let mut field = settings.avoidance;
    let entry = if enable {
        "RouteManager_SetAvoidanceFieldForSnorkeling"
    } else {
        "RouteManager_ResetAvoidanceFieldForSnorkeling"
    };
    // A Sim whose species is unknown has no known clearance either.
    let Ok(flags) = steering_flags(guid) else {
        record_unimplemented_in(reader, entry);
        return;
    };
    if flags != 0 {
        let Some(base) = normal(flags) else {
            record_unimplemented_in(reader, entry);
            return;
        };
        field.clearance = Some(if enable {
            swimming(base, flags & 0x7f == 4, field.clearance)
        } else {
            base
        });
    } else if enable {
        return;
    }
    field.snorkeling = enable;
    reader
        .world
        .update_vehicle_route(guid, Update::Avoidance(field));
}

/// Which body receives the dimensions, and which installed spacing applies.
fn select(owner_flags: u32, owner_age: u32, partner_flags: u32) -> (bool, usize) {
    match partner_flags & 0xcf00 {
        0x400 => (false, 1),
        0x500 => (false, if owner_age == 4 { 3 } else { 2 }),
        0x200 => (true, 4),
        _ if owner_flags & 0xcf00 == 0xe00 => (true, 6),
        _ => (false, 0),
    }
}

fn combined(
    mut shape: Clearance,
    own: Clearance,
    companion: Clearance,
    gap: f32,
    on_owner: bool,
) -> Clearance {
    let (expanded, other) = if on_owner {
        (own, companion)
    } else {
        (companion, own)
    };
    shape.sides = expanded.sides;
    if on_owner {
        shape.sides[1] += 0.25;
        shape.history = 15;
    }
    shape.sides[3] = gap + other.sides[3];
    shape.offsets[0] = shape.sides[3];
    shape.radius = if (own.radius - companion.radius).is_sign_negative() {
        companion.radius
    } else {
        own.radius
    };
    shape.separation = gap;
    shape.extended = true;
    shape
}

fn paired(reader: &mut Reader, owner: u64, other: u64, flags: u32, enable: bool) -> Option<()> {
    let Some(settings) = reader.world.vehicle_route_settings(owner) else {
        return Some(());
    };
    let Some(partner) = reader.world.vehicle_route_settings(other) else {
        return Some(());
    };
    let [_, age, _, species] = settings.animation_spec;
    let owner_flags = steering_flags(owner).ok()?;
    let (on_owner, index) = select(owner_flags, age, flags);
    let mut left = settings.avoidance;
    let mut right = partner.avoidance;
    left.paired = enable;
    let (target, link) = if on_owner {
        (&mut left, &mut right)
    } else {
        (&mut right, &mut left)
    };
    if enable {
        let gaps = spacing::installed()?;
        let own = normal(age | species)?;
        let companion = normal(flags)?;
        let shape = target
            .clearance
            .unwrap_or(if on_owner { own } else { companion });
        target.clearance = Some(combined(shape, own, companion, gaps[index], on_owner));
        link.partner = if on_owner { owner } else { other };
    } else {
        let target_flags = if on_owner {
            owner_flags
        } else {
            steering_flags(other).ok()?
        };
        if target_flags != 0 {
            target.clearance = Some(normal(target_flags)?);
        }
        link.partner = 0;
    }
    if owner == other {
        let merged = AvoidanceSettings {
            paired: enable,
            partner: link.partner,
            ..*target
        };
        reader
            .world
            .update_vehicle_route(owner, Update::Avoidance(merged));
    } else {
        reader
            .world
            .update_vehicle_route(owner, Update::Avoidance(left));
        reader
            .world
            .update_vehicle_route(other, Update::Avoidance(right));
    }
    Some(())
}

pub(crate) fn pair(owner: u64, other: u64, flags: u32, enable: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if paired(reader, owner, other, flags, enable).is_none() {
        record_unimplemented_in(reader, "RouteManager_InitShutdownPairedAvoidance");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Clearance = Clearance {
        radius: 0.5,
        offsets: [2., 1.],
        sides: [1., 2., 3., 4.],
        separation: 0.,
        extended: false,
        history: 10,
    };
    const B: Clearance = Clearance {
        radius: 1.,
        sides: [5., 6., 7., 8.],
        ..A
    };

    #[test]
    fn snorkeling_scales_the_base_once_and_preserves_the_rear_offset() {
        let mut old = A;
        old.offsets[1] = 7.;
        let next = swimming(A, true, Some(old));
        assert_eq!(next.sides, [6., 3., 4.5, 1.5]);
        assert_eq!(next.offsets, [1.5, 7.]);
        assert_eq!(next.radius, 0.75);
        assert_eq!(swimming(A, true, Some(next)), next);
        assert_eq!(swimming(A, false, None).sides, [8., 4., 6., 2.]);
    }

    #[test]
    fn species_overrides_precede_the_owners_fallback() {
        assert_eq!(select(0xe20, 4, 0x420), (false, 1));
        assert_eq!(select(0x120, 4, 0x520), (false, 3));
        assert_eq!(select(0x120, 8, 0x520), (false, 2));
        assert_eq!(select(0xe20, 4, 0x220), (true, 4));
        assert_eq!(select(0xe20, 4, 0x120), (true, 6));
        let primary = combined(A, A, B, 2., true);
        assert_eq!(primary.sides, [1., 2.25, 3., 10.]);
        assert_eq!(primary.radius, 1.);
        assert_eq!(primary.history, 15);
        let secondary = combined(B, A, B, 3., false);
        assert_eq!(secondary.sides, [5., 6., 7., 7.]);
        assert_eq!(secondary.offsets, [7., 1.]);
        assert_eq!(secondary.history, 10);
    }
}
