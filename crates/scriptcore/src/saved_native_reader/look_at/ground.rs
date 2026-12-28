//! The ground under a diver or an animal, and the turn of the body it causes.

use std::f32::consts::FRAC_PI_2;

use anyhow::{anyhow, Context, Result};
use oh_anim::slope::{Body, Footing, Slope};
use oh_formats::species_definitions::is_human;

use super::super::{
    component_queries::{LARGE_ANIMAL_OFF, SCUBA, SCUBA_NON_SIMPLE_BODY, SCUBA_ROUTE},
    display_pose,
    lot_queries::with_world,
    Reader,
};
use crate::route_plan::Unsupported;

const SPECIES: u32 = 0xCF00;
const HORSE: u32 = 0x200;
/// The front and back edge and half the width of the ground under a diver.
const DIVER_REACH: ([f32; 2], f32) = ([1., -1.4], 0.5);
/// Radians a second.
const TURN_RATE: f32 = 5. * FRAC_PI_2;
const DIVER_TURN_RATE: f32 = 0.5;

/// A Sim whose pose follows the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Stand {
    Diver { ahead: bool, rate: f32 },
    Animal { species: u32 },
    Rider { mount: u64 },
}

impl Stand {
    /// `parent` is the Sim that carries this one, with its species.
    fn new(flags: u32, species: u32, parent: Option<(u64, u32)>) -> Option<Self> {
        if flags & LARGE_ANIMAL_OFF != 0 {
            return None;
        }
        if !is_human(species) {
            return parent.is_none().then_some(Self::Animal { species });
        }
        if flags & SCUBA != 0 {
            return Some(Self::Diver {
                ahead: flags & SCUBA_ROUTE != 0,
                rate: if flags & SCUBA_NON_SIMPLE_BODY != 0 {
                    DIVER_TURN_RATE
                } else {
                    TURN_RATE
                },
            });
        }
        let (mount, _) = parent.filter(|(_, species)| species & SPECIES == HORSE)?;
        Some(Self::Rider { mount })
    }

    pub(super) fn mount(self) -> Option<u64> {
        match self {
            Self::Rider { mount } => Some(mount),
            _ => None,
        }
    }

    pub(super) fn body(self) -> Body {
        match self {
            Self::Diver { .. } => Body::Diver,
            Self::Animal { .. } => Body::Animal,
            Self::Rider { .. } => Body::Rider,
        }
    }

    /// The turn after `dt` more seconds. `None` leaves the pose as it is: the
    /// Sim is outside the world or on an upper storey.
    pub(super) fn advance(
        self,
        reader: &Reader,
        owner: u64,
        slope: Slope,
        dt: f32,
    ) -> Result<Option<Slope>> {
        let (ahead, rate, (reach, side)) = match self {
            // The queue keeps the slope of the mount in place of its own.
            Self::Rider { .. } => return Ok(Some(slope)),
            Self::Diver { ahead, rate } => (ahead, rate, DIVER_REACH),
            Self::Animal { species } => (true, TURN_RATE, foot_boundary(species)?),
        };
        let pose = display_pose(reader, owner)
            .map_err(|()| anyhow!("unresolved pose"))?
            .context("missing place")?;
        let footing = Footing {
            axes: [pose.x_axis(), pose.up, pose.z_axis()],
            reach,
            side,
        };
        let Some(heights) = ground(reader, pose.position, &footing, ahead)? else {
            return Ok(None);
        };
        let normal = footing.normal(heights);
        let slope = slope.follow(footing.pitch(normal), footing.own_pitch(), rate, dt);
        let Self::Animal { species } = self else {
            return Ok(Some(slope));
        };
        let legs = crate::resources::leg_height(species)
            .with_context(|| format!("ambiguous leg height of species {species:X}"))?;
        Ok(Some(slope.on_legs(legs, normal)))
    }
}

fn foot_boundary(species: u32) -> Result<([f32; 2], f32)> {
    let [side, front, _, back] = crate::resources::foot_boundary(species)
        .with_context(|| format!("ambiguous foot boundary of species {species:X}"))?;
    Ok(([front, -back], side))
}

type Heights = Option<[f32; 4]>;

/// The heights under the corners. `None` outside when the body takes no part.
fn ground(
    reader: &Reader,
    position: [f32; 3],
    footing: &Footing,
    ahead: bool,
) -> Result<Option<Heights>> {
    let package = crate::save_resource_scope::active_package()?;
    let [x, _, z] = position;
    with_world(reader, package.as_deref(), |world| {
        if !world.inside_world(x, z, true)? {
            return Ok(None);
        }
        for lot in world.lots_near(x, z) {
            let point = lot.local(position);
            if lot.contains(point) && lot.nearest_level(point, false)? != 0 {
                return Ok(None);
            }
        }
        if !ahead {
            return Ok(Some(None));
        }
        let mut heights = [0.; 4];
        for (height, [dx, dz]) in heights.iter_mut().zip(footing.corners()) {
            *height = world.ground_sample([x + dx, z + dz], 0, true, true, false)?;
        }
        let known = !heights
            .into_iter()
            .any(crate::route_search::height::missing);
        Ok(Some(known.then_some(heights)))
    })
    .map_err(|Unsupported| anyhow!("unresolved ground at {position:?}"))
}

/// Everybody whose built model stands on the ground.
pub(super) fn stands(reader: &Reader) -> std::collections::BTreeMap<u64, Stand> {
    let species = crate::sim_models::snapshot(reader.handle, |guid, state| match state {
        crate::sim_models::State::Built(model) => {
            Some((guid, model.character.outfit.appearance.age_gender_species()))
        }
        _ => None,
    });
    let parent = |guid| {
        let handle = reader.world.handle_for_guid(guid)?;
        let parent = reader.world.get(handle)?.transform?.parent?.guid;
        species.iter().find(|(guid, _)| *guid == parent).copied()
    };
    species
        .iter()
        .filter_map(|&(guid, flags)| {
            let animation = reader.components.get(&guid)?.animation_flags()?;
            let stand = Stand::new(animation, flags, parent(guid))?;
            Some((guid, stand))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADULT: u32 = 0x20;

    #[test]
    fn divers_free_animals_and_riders_follow_the_ground() {
        let human = ADULT | 0x100;
        let dog = ADULT | 0x400;
        let horse = ADULT | HORSE;
        assert_eq!(Stand::new(8, human, None), None);
        let still = Stand::Diver {
            ahead: false,
            rate: TURN_RATE,
        };
        assert_eq!(Stand::new(8 | SCUBA, human, None), Some(still));
        let swims = Stand::Diver {
            ahead: true,
            rate: DIVER_TURN_RATE,
        };
        let flags = SCUBA | SCUBA_ROUTE | SCUBA_NON_SIMPLE_BODY;
        assert_eq!(Stand::new(flags, human, None), Some(swims));
        assert_eq!(Stand::new(flags | LARGE_ANIMAL_OFF, human, None), None);
        assert_eq!(
            Stand::new(8, dog, None),
            Some(Stand::Animal { species: dog })
        );
        assert_eq!(Stand::new(8 | LARGE_ANIMAL_OFF, dog, None), None);
        // A dog in somebody's arms, and who sits on what.
        assert_eq!(Stand::new(8, dog, Some((7, human))), None);
        assert_eq!(
            Stand::new(8, human, Some((7, horse))),
            Some(Stand::Rider { mount: 7 })
        );
        assert_eq!(Stand::new(8, human, Some((7, human))), None);
    }
}
