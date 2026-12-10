use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_dbpf::Tgi;
use oh_formats::{lot, rcol::lite};
use oh_vfs::Vfs;
use oh_world::lot::LotSpec;

#[derive(Default)]
pub(in crate::lot_data) struct SavedSources {
    pub(super) complete: bool,
    sources: Vec<Source>,
    placements: BTreeMap<u64, Placement>,
}

struct Placement {
    parent: Option<u64>,
    pose: Option<(Vec3, Quat)>,
    room_position: Option<([f32; 2], i32)>,
}

struct Source {
    index: u32,
    id: u64,
    key: Option<Tgi>,
    dimmer: Option<f32>,
    tint: Option<[f32; 3]>,
    visible: Option<bool>,
}

impl SavedSources {
    pub(super) fn record(
        &mut self,
        index: u32,
        p: &lot::Placement<'_>,
        keys: &lot::KeyTable<'_>,
        origin: Vec3,
        world_to_lot: Quat,
    ) {
        if let Some(t) = &p.transform {
            let position = world_to_lot * (Vec3::from_array(t.position) - origin);
            let rotation = world_to_lot * Quat::from_array(t.rotation);
            let parent = t.parent.as_ref().map(|p| p.object_id);
            let root = parent.is_none();
            let room_position = p.location.and_then(|location| {
                if !root || location.level == i32::MAX {
                    return None;
                }
                let local = match location.flags {
                    0 | 2 => [location.x, location.z],
                    0x80 | 0x82 => [position.x, position.z],
                    _ => return None,
                };
                Some((local, location.level))
            });
            self.placements.insert(
                p.prefix.id,
                Placement {
                    parent,
                    pose: (root && position.is_finite() && rotation.is_normalized())
                        .then_some((position, rotation)),
                    room_position,
                },
            );
        }
        if !p.prefix.components.contains(&0xda6c_50fd) {
            return;
        }
        self.sources.push(Source {
            index,
            id: p.prefix.id,
            key: p
                .lighting_ref
                .and_then(|ordinal| keys.keys.get(&ordinal).copied()),
            dimmer: p.lighting_dimmer,
            tint: p.lighting_color,
            visible: if p.prefix.components.contains(&0x50b3_d17c) {
                p.visual_visible
            } else {
                Some(true)
            },
        });
    }
}

pub(in crate::lot_data) struct PlacedLight {
    pub owner: u64,
    pub room: i16,
    pub position: Vec3,
    pub source: lite::Light,
    pub tint: [f32; 3],
    pub dimmer: f32,
}

impl PlacedLight {
    pub(super) fn effective_color(&self) -> Vec3 {
        // Deserialization publishes the override only when every channel is nonnegative.
        let color = if self.tint.iter().all(|&c| c >= 0.) {
            self.tint
        } else {
            self.source.color
        };
        Vec3::from_array(color) * self.dimmer
    }

    /// Direct sample used by the installed base game's BareBulb source.
    /// Callers supply the solver's surface-normal bias and the light's on/off state.
    pub(in crate::lot_data) fn point_sample(
        &self,
        room: i16,
        sample: Vec3,
        normal: Vec3,
        normal_bias: f32,
        enabled: bool,
    ) -> Option<Vec3> {
        if self.source.kind != 3 || self.room != room || !normal_bias.is_finite() {
            return None;
        }
        if !enabled {
            return Some(Vec3::ZERO);
        }
        let delta = self.position - sample;
        let distance_sq = delta.length_squared();
        let cosine = normal.dot(delta.try_normalize()?);
        let angular = (cosine * (1. - normal_bias) + normal_bias).max(0.);
        let brightness =
            (self.source.intensity * self.dimmer * angular * 0.075 / distance_sq).min(2.);
        Some(self.effective_color() * brightness)
    }
}

pub(in crate::lot_data) struct LightInventory {
    pub lights: Vec<PlacedLight>,
    pub rooms: super::lighting_membership::RoomSources,
    uncertain_layers: BTreeSet<Option<u32>>,
    pub errors: Vec<String>,
}

impl LightInventory {
    pub(super) fn complete_layer(&self, layer: u32) -> bool {
        !self.uncertain_layers.contains(&None) && !self.uncertain_layers.contains(&Some(layer))
    }
}

impl SavedSources {
    pub(in crate::lot_data) fn resolve(
        &self,
        lot: &LotSpec,
        vfs: &Vfs,
        room_bytes: &[u8],
        lowest_level: i32,
    ) -> Result<LightInventory> {
        ensure!(self.complete, "incomplete placement stream");
        let rooms = lot::rooms::parse(room_bytes)?;
        let [width, depth, _] = rooms.dimensions();
        ensure!([width, depth] == lot.size, "lighting room-grid dimensions");
        let objects = lot
            .objects
            .iter()
            .map(|o| (o.id, o))
            .collect::<BTreeMap<_, _>>();
        let elevations = lot
            .levels
            .iter()
            .map(|l| (l.id, l.elevation))
            .collect::<BTreeMap<_, _>>();
        let mut rigs = BTreeMap::new();
        let mut inventory = LightInventory {
            lights: Vec::new(),
            rooms: Default::default(),
            uncertain_layers: BTreeSet::new(),
            errors: Vec::new(),
        };
        for placed in &self.sources {
            let mut known_layer = None;
            let result = (|| -> Result<()> {
                let key = placed
                    .key
                    .filter(|k| k.type_id == lite::TYPE_ID)
                    .context("missing LITE key")?;
                let rig = match rigs.entry(key) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let resource = vfs.get(&key).with_context(|| format!("missing {key}"))?;
                        entry.insert(lite::parse_resource(&vfs.read(&resource)?)?)
                    }
                };
                // No transformed source can enter a room's list for an occluder-only rig.
                // The first floor pass does not consult its optional occlusion lists.
                if !rig.lights.iter().any(|s| (3..=11).contains(&s.kind)) {
                    return Ok(());
                }
                let visible = placed
                    .visible
                    .context("unresolved lighting owner visibility")?;
                let placement = self
                    .placements
                    .get(&placed.id)
                    .context("unresolved emitter transform")?;
                let mut root = placement;
                let mut ancestors = std::collections::BTreeSet::new();
                while let Some(parent) = root.parent {
                    ensure!(ancestors.insert(parent), "cyclic emitter attachment");
                    root = self
                        .placements
                        .get(&parent)
                        .context("missing emitter parent")?;
                }
                let (local, level) = root
                    .room_position
                    .context("missing root emitter location")?;
                let dimmer = placed
                    .dimmer
                    .filter(|x| x.is_finite())
                    .context("missing finite dimmer")?;
                let tint = placed
                    .tint
                    .filter(|rgb| rgb.iter().all(|x| x.is_finite()))
                    .context("missing finite tint")?;
                let layer = level
                    .checked_sub(lowest_level)
                    .and_then(|layer| u32::try_from(layer).ok())
                    .context("missing emitter level")?;
                known_layer = Some(layer);
                ensure!(
                    rooms.room(local, layer).is_some(),
                    "emitter outside room grid"
                );
                let (origin, rotation, scale) = if let Some((origin, rotation)) = placement.pose {
                    (origin, rotation, 1.)
                } else {
                    let object = objects
                        .get(&placed.index)
                        .context("unresolved attached emitter transform")?;
                    let elevation = elevations
                        .get(&object.level)
                        .context("missing object elevation")?;
                    let origin = Vec3::from_array(object.position) + Vec3::Y * *elevation;
                    (origin, Quat::from_rotation_y(object.yaw), object.scale)
                };
                let object_to_lot = glam::Affine3A::from_scale_rotation_translation(
                    Vec3::splat(scale),
                    rotation,
                    origin,
                );
                let has_world_light = rig.lights.iter().any(|source| source.kind == 11);
                for source in &rig.lights {
                    let position =
                        object_to_lot.transform_point3(Vec3::from_array(source.position));
                    let room = super::lighting_membership::emitter_room(
                        &rooms,
                        layer,
                        [position.x, position.z],
                    )?;
                    let light = PlacedLight {
                        owner: placed.id,
                        room,
                        source: source.clone(),
                        position,
                        dimmer,
                        tint,
                    };
                    if visible
                        && (source.kind != 3 || light.effective_color().element_sum() >= 0.003)
                    {
                        inventory.rooms.record(
                            &rooms,
                            layer,
                            inventory.lights.len(),
                            source,
                            object_to_lot,
                            has_world_light,
                        )?;
                    }
                    inventory.lights.push(light);
                }
                Ok(())
            })();
            if let Err(error) = result {
                inventory.uncertain_layers.insert(known_layer);
                inventory
                    .errors
                    .push(format!("Light {:016X}: {error:#}", placed.id));
            }
        }
        Ok(inventory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::types;
    use oh_vfs::GameInstall;
    use std::path::PathBuf;

    #[test]
    #[ignore = "requires the Aurora Skies P01 save and the installed base-game catalog"]
    fn resolves_saved_aurora_lamp_in_its_room() -> Result<()> {
        let world =
            PathBuf::from(std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?);
        let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game directory")?);
        let install = GameInstall::discover_with_user_content(&game, None)?;
        let mut sources = install.sources().to_vec();
        sources.push(oh_vfs::Source::new(&world, 0));
        let vfs = Vfs::new(sources)?;
        let mut lot = super::super::read_lot(
            &world,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0xae66_0050_4969_0af0,
            },
        )?;
        lot.catalog.attachments.apply(&mut lot.spec, &vfs);
        let grid = lot.catalog.room_grid.context("saved rooms")?;
        let solved = lot.catalog.object_appearance.lighting.resolve(
            &lot.spec,
            &vfs,
            &grid,
            lot.catalog.lowest_level,
        )?;
        let matching: Vec<_> = solved
            .lights
            .iter()
            .filter(|s| s.owner == 0x880f_00e0_8bdd_6870 && s.source.kind == 3)
            .collect();
        let [lamp] = matching.as_slice() else {
            anyhow::bail!("expected one placed BareBulb")
        };
        assert_eq!(lamp.room, 26);
        assert!((lamp.position - Vec3::new(26., 3.12969, 32.5)).length() < 1e-4);
        assert_eq!(lamp.source.kind, 3);
        assert_eq!(lamp.source.intensity, 65.);
        assert_eq!(lamp.tint, [-1.; 3]);
        assert_eq!(lamp.dimmer, 1.);
        let sample = lamp.position - Vec3::Y * 3.;
        let direct = lamp
            .point_sample(lamp.room, sample, Vec3::Y, 0., true)
            .unwrap();
        assert!(
            (direct - Vec3::from_array(lamp.source.color) * (65. * 0.075 / 9.)).length() < 1e-4
        );
        assert_eq!(
            lamp.point_sample(lamp.room, sample, Vec3::Y, 0., false),
            Some(Vec3::ZERO)
        );
        Ok(())
    }
}
