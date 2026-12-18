//! Created objects share the lot's catalog decoder, model leases and instance batches.
use super::{placement_instance, BTreeMap, BTreeSet, Instance, LotObjects, Placement, Tgi, Vec3};
use anyhow::{ensure, Context, Result};
use glam::{Mat3, Quat};

#[derive(Clone, Copy, Debug)]
pub(in crate::lot_data) struct CreatedPlacement {
    pub guid: u64,
    pub handle: u32,
    pub key: Tgi,
    pub position: Vec3,
    /// The uniform scale of a created model; a moved saved model keeps its own.
    pub scale: f32,
    pub yaw: f32,
    /// The rotation before the yaw of a model that does not stand upright.
    pub tilt: Option<Quat>,
    pub level: u32,
    pub in_room: bool,
    pub allow_hiding: bool,
    pub meteor: Option<(f32, Mat3)>,
}

/// Position, yaw, tilt, level and room membership of a placement.
pub(super) type Pose = (Vec3, f32, Option<Quat>, u32, bool);

impl Placement {
    fn pose(&self) -> Pose {
        (self.position, self.yaw, self.tilt, self.level, self.in_room)
    }

    fn set_pose(&mut self, pose: Pose) {
        if self.pose() == pose {
            return;
        }
        let (point, yaw, tilt, level, in_room) = pose;
        self.position = point;
        self.yaw = yaw;
        self.tilt = tilt;
        self.level = level;
        self.in_room = in_room;
        self.transform = placement_instance(point, self.scale, yaw, tilt);
        self.light_generation = None;
    }

    fn update_meteor(&mut self, pose: Option<(f32, Mat3)>) {
        if let Some((scale, basis)) = pose {
            // Scaling happens after model selection. Keep the original size for LOD.
            self.transform =
                Instance::meteor_shadow(self.position.to_array(), scale, basis.to_cols_array_2d());
        } else if self.transform.is_meteor_shadow() {
            self.transform = placement_instance(self.position, self.scale, self.yaw, self.tilt);
        } else {
            return;
        }
        self.light_generation = None;
    }
}

impl LotObjects {
    pub(in crate::lot_data) fn set_created_models(
        &mut self,
        nodes: &[CreatedPlacement],
    ) -> Result<usize> {
        let authored = self.placements.len() - self.created_count;
        if self.created_count == 0 && nodes.is_empty() && self.authored_poses.is_empty() {
            return Ok(authored);
        }
        // A picked-up saved model has a live transform but keeps its authored
        // ID, scale, wall binding and material. Removing the preview restores
        // the original pose unless the world published its committed move.
        let mut created = Vec::new();
        let mut previous = std::mem::take(&mut self.authored_poses);
        for node in nodes {
            if let Some(&index) = self
                .authored_indices
                .get(&node.guid)
                .filter(|&&i| i < authored)
            {
                let p = &mut self.placements[index];
                let origin = previous.remove(&index).unwrap_or_else(|| p.pose());
                self.authored_poses.insert(index, origin);
                p.set_pose((node.position, node.yaw, node.tilt, node.level, node.in_room));
            } else {
                created.push(*node);
            }
        }
        for (index, origin) in previous {
            self.placements[index].set_pose(origin);
        }
        let nodes = &created[..];
        let base = self.placements[..authored]
            .iter()
            .map(|p| p.id)
            .max()
            .unwrap_or(0);
        if nodes.len() == self.created_count
            && self.placements[authored..]
                .iter()
                .zip(nodes)
                .all(|(p, node)| {
                    p.native_id == Some(node.guid)
                        && p.id.checked_sub(base) == Some(node.handle)
                        && p.key == node.key
                        && p.position == node.position
                        && p.scale == node.scale
                        && p.yaw == node.yaw
                        && p.tilt == node.tilt
                        && p.level == node.level
                        && p.in_room == node.in_room
                        && p.allow_hiding == node.allow_hiding
                })
        {
            // Advancing the shader clock does not invalidate geometry or LOD leases.
            for (placement, node) in self.placements[authored..].iter_mut().zip(nodes) {
                placement.update_meteor(node.meteor);
            }
            return Ok(self.placements.len());
        }
        // Handles are unique for the life of the world. Keep authored IDs intact
        // and place the full handle above them without truncating a GUID.
        let mut live = BTreeSet::new();
        for node in nodes {
            ensure!(
                node.handle != 0 && live.insert(node.handle),
                "duplicate or null created model handle"
            );
            base.checked_add(node.handle)
                .context("created object ID overflow")?;
        }
        let previous = self
            .placements
            .drain(authored..)
            .map(|p| (p.id, p))
            .collect::<BTreeMap<_, _>>();
        for node in nodes {
            let id = base + node.handle;
            let lod = previous
                .get(&id)
                .filter(|p| p.key == node.key)
                .and_then(|p| p.lod);
            let mut placement = Placement {
                native_id: Some(node.guid),
                allow_hiding: node.allow_hiding,
                id,
                level: node.level,
                in_room: node.in_room,
                light_generation: None,
                key: node.key,
                position: node.position,
                scale: node.scale,
                yaw: node.yaw,
                tilt: node.tilt,
                transform: placement_instance(node.position, node.scale, node.yaw, node.tilt),
                lod,
                diffuse: None,
            };
            placement.update_meteor(node.meteor);
            self.placements.push(placement);
        }
        self.created_count = nodes.len();
        let retained = self
            .placements
            .iter()
            .map(|p| p.key)
            .collect::<BTreeSet<_>>();
        self.models.retain(|key, _| retained.contains(key));
        Ok(self.placements.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tilted_created_model_keeps_its_tilt_and_an_upright_one_is_unchanged() -> Result<()> {
        use glam::Quat;
        let lot = crate::lot_data::demo::courtyard();
        let mut objects = LotObjects::new(&lot, 50.)?;
        let count = objects.placements.len();
        let tilt = Quat::from_rotation_x(0.6);
        let node = CreatedPlacement {
            guid: 9,
            handle: 4,
            key: lot.objects[0].model.0,
            position: Vec3::new(12., 2., 14.),
            scale: 1.,
            yaw: 0.6,
            tilt: Some(tilt),
            level: lot.levels[0].id,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let point = |objects: &LotObjects| {
            Vec3::from_array(
                objects.placements[count]
                    .transform
                    .transform_point([0., 1., 0.]),
            )
        };
        assert_eq!(objects.set_created_models(&[node])?, count + 1);
        let expected = node.position + Quat::from_rotation_y(0.6) * tilt * Vec3::Y;
        assert!(point(&objects).abs_diff_eq(expected, 1e-5));
        // Standing it up again replaces the instance with the plain upright one.
        let upright = CreatedPlacement { tilt: None, ..node };
        assert_eq!(objects.set_created_models(&[upright])?, count + 1);
        let plain = Instance::new(node.position.to_array(), 1., 0.6);
        assert_eq!(
            point(&objects).to_array(),
            plain.transform_point([0., 1., 0.])
        );
        Ok(())
    }

    #[test]
    fn a_preview_moves_one_saved_model_and_cancel_restores_its_pose() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let mut objects = LotObjects::new(&lot, 50.)?;
        let original = objects.placements[0].clone();
        objects.bind_native_ids(&BTreeMap::from([(original.id, 77)]), &BTreeSet::new());
        let count = objects.placements.len();
        let preview = CreatedPlacement {
            guid: 77,
            handle: 130,
            key: original.key,
            position: original.position + Vec3::X,
            scale: 1.,
            yaw: original.yaw + 0.5,
            tilt: None,
            level: original.level,
            in_room: original.in_room,
            allow_hiding: false,
            meteor: None,
        };
        assert_eq!(objects.set_created_models(&[preview])?, count);
        assert_eq!(objects.placements[0].position, preview.position);
        assert_eq!(objects.placements[0].id, original.id);
        assert_eq!(objects.set_created_models(&[])?, count);
        assert_eq!(objects.placements[0].position, original.position);
        assert_eq!(objects.placements[0].yaw, original.yaw);
        Ok(())
    }

    #[test]
    fn meteor_reset_restores_the_same_placement_without_touching_its_neighbor() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let original = CreatedPlacement {
            guid: 3,
            handle: 6,
            key: lot.objects[0].model.0,
            position: Vec3::new(12., 2., 14.),
            scale: 1.,
            yaw: 0.6,
            tilt: None,
            level: lot.levels[0].id,
            in_room: true,
            allow_hiding: false,
            meteor: None,
        };
        let neighbor = CreatedPlacement {
            guid: 4,
            handle: 7,
            ..original
        };
        lot.objects.clear();
        let mut objects = LotObjects::new(&lot, 32.)?;
        objects.set_created_models(&[original, neighbor])?;
        let saved = objects.placements[0]
            .transform
            .transform_point([1., 0., 0.]);
        for placement in &mut objects.placements {
            placement.light_generation = Some(53);
            placement.transform = placement.transform.with_interior_light([0.25; 3]);
            placement.lod = Some(1);
        }
        for size in [0.5, 1., 4.] {
            let shadow = CreatedPlacement {
                meteor: Some((size, Mat3::IDENTITY)),
                ..original
            };
            objects.set_created_models(&[shadow, neighbor])?;
            let placement = &objects.placements[0];
            assert_eq!(placement.lod, Some(1));
            assert_eq!(
                placement.transform.transform_point([1., 0., 0.]),
                [12. + size, 2., 14.]
            );
            assert!(placement.transform.is_meteor_shadow());
            assert_eq!(placement.light_generation, None);
            assert_eq!(
                objects.placements[1].transform.interior_light(),
                Some([0.25; 3])
            );
        }
        objects.set_created_models(&[original, neighbor])?;
        assert_eq!(
            objects.placements[0]
                .transform
                .transform_point([1., 0., 0.]),
            saved
        );
        assert!(!objects.placements[0].transform.is_meteor_shadow());
        assert_eq!(objects.placements[1].light_generation, Some(53));
        Ok(())
    }

    #[test]
    fn created_models_keep_distinct_ids_across_moves_reentry_and_removal() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let mut objects = LotObjects::new(&lot, 32.)?;
        let authored = objects.placements.len();
        let item = CreatedPlacement {
            guid: 0x1234_5678_0000_0001,
            handle: 1,
            key: lot.objects[0].model.0,
            position: Vec3::new(1., 2., 3.),
            scale: 1.,
            yaw: 0.,
            tilt: None,
            level: lot.levels[0].id,
            in_room: true,
            allow_hiding: true,
            meteor: None,
        };
        let mut other = CreatedPlacement {
            guid: item.guid + (1 << 32),
            handle: 2,
            ..item
        };
        assert_eq!(objects.set_created_models(&[item, other])?, authored + 2);
        let id = objects.placements[authored + 1].id;
        assert!(lot.objects.iter().all(|placed| placed.id < id));
        objects.placements[authored + 1].lod = Some(1);
        assert!(objects.set_created_models(&[item, item]).is_err());
        assert_eq!(objects.placements.len(), authored + 2);
        other.position.x = 8.;
        other.allow_hiding = false;
        assert_eq!(objects.set_created_models(&[other])?, authored + 1);
        let placement = &objects.placements[authored];
        assert_eq!(placement.native_id, Some(other.guid));
        assert_eq!(placement.id, id);
        assert_eq!(placement.lod, Some(1));
        assert_eq!(
            placement.transform.transform_point([0.; 3]),
            other.position.to_array()
        );
        assert!(!placement.allow_hiding);
        assert_eq!(objects.set_created_models(&[other])?, authored + 1);
        assert_eq!(objects.set_created_models(&[])?, authored);
        assert!(objects
            .placements
            .iter()
            .map(|p| p.id)
            .eq(lot.objects.iter().map(|o| o.id)));
        Ok(())
    }
}
