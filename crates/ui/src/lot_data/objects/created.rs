//! Created objects share the lot's catalog decoder, model leases and instance batches.
use super::{
    placement_instance, BTreeMap, BTreeSet, Instance, LotObjects, Placement, Stand, Tgi, Vec3,
};
use anyhow::{ensure, Context, Result};
use glam::{Mat3, Quat, Vec3Swizzles};

#[derive(Clone, Copy, Debug)]
pub(in crate::lot_data) struct CreatedPlacement {
    pub guid: u64,
    pub handle: u32,
    pub key: Tgi,
    /// The catalog product, which tells how the object touches its walls.
    pub catalog: Option<Tgi>,
    /// The object whose slot it stands in, which takes it out of sight too.
    pub parent: Option<u64>,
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

    fn stand(&self) -> Stand {
        Stand {
            level: self.level,
            origin: self.position.xz(),
            yaw: self.yaw,
            scale: self.scale,
        }
    }

    /// The transform of the pose, without the light of a room.
    fn upright(&self) -> Instance {
        placement_instance(self.position, self.scale, self.yaw, self.tilt).with_rug_layer(self.rug)
    }

    /// Whether the pose is a new one.
    fn set_pose(&mut self, pose: Pose) -> bool {
        if self.pose() == pose {
            return false;
        }
        let (point, yaw, tilt, level, in_room) = pose;
        self.position = point;
        self.yaw = yaw;
        self.tilt = tilt;
        self.level = level;
        self.in_room = in_room;
        self.transform = self.upright();
        self.light_generation = None;
        true
    }

    /// Whether the placement already stands as the node asks.
    fn shows(&self, node: &CreatedPlacement) -> bool {
        self.native_id == Some(node.guid)
            && self.key == node.key
            && self.scale == node.scale
            && self.pose() == (node.position, node.yaw, node.tilt, node.level, node.in_room)
            && self.allow_hiding == node.allow_hiding
    }

    fn update_meteor(&mut self, pose: Option<(f32, Mat3)>) {
        if let Some((scale, basis)) = pose {
            // Scaling happens after model selection. Keep the original size for LOD.
            self.transform =
                Instance::meteor_shadow(self.position.to_array(), scale, basis.to_cols_array_2d());
        } else if self.transform.is_meteor_shadow() {
            self.transform = self.upright();
        } else {
            return;
        }
        self.light_generation = None;
    }
}

impl LotObjects {
    /// Reads how many rugs lie under each rug that lies on another one. The
    /// reader gets the last revision and has no rows while it holds.
    pub(in crate::lot_data) fn refresh_rugs(
        &mut self,
        read: impl FnOnce(u64) -> (u64, Vec<(u64, u16)>),
    ) {
        let (revision, rows) = read(self.rugs.0);
        if revision == self.rugs.0 {
            return;
        }
        self.rugs = (revision, rows.into_iter().collect());
        for placement in &mut self.placements {
            let guid = placement.native_id;
            let under = guid.and_then(|guid| self.rugs.1.get(&guid)).copied();
            let under = under.unwrap_or(0);
            if placement.rug != under {
                placement.rug = under;
                placement.transform = placement.transform.with_rug_layer(under);
            }
        }
    }

    pub(in crate::lot_data) fn set_created_models(
        &mut self,
        nodes: &[CreatedPlacement],
    ) -> Result<usize> {
        let authored = self.placements.len() - self.created_count;
        self.live_parents.clear();
        if self.created_count == 0 && nodes.is_empty() && self.authored_poses.is_empty() {
            return Ok(authored);
        }
        // A picked-up saved model has a live transform but keeps its authored
        // ID, scale and material, and is bound to the walls at its new place.
        // Removing the preview restores the original pose and walls unless the world published its committed move.
        let mut created = Vec::new();
        let mut previous = std::mem::take(&mut self.authored_poses);
        // The plants of a group come in the order of the file, then those that
        // joined it in play, which have no placement there.
        let mut numbers = BTreeMap::new();
        // The plants of a group follow each other, and a town has thousands
        // that are no placements of this lot.
        let mut last = None;
        for node in nodes {
            let (_, has_placement) = *last.insert(
                last.filter(|&(guid, _)| guid == node.guid)
                    .unwrap_or_else(|| {
                        let first = (node.guid, 0);
                        (node.guid, self.authored_indices.contains_key(&first))
                    }),
            );
            if !has_placement {
                created.push(node);
                continue;
            }
            let number = numbers.entry(node.guid).or_insert(0);
            let key = (node.guid, *number);
            *number += 1;
            if let Some(&index) = self.authored_indices.get(&key).filter(|&&i| i < authored) {
                let p = &mut self.placements[index];
                self.live_parents.insert(p.id, node.parent);
                let origin = previous.remove(&index).unwrap_or_else(|| p.pose());
                self.authored_poses.insert(index, origin);
                if p.set_pose((node.position, node.yaw, node.tilt, node.level, node.in_room)) {
                    self.wall_objects.place(p.id, p.key, p.stand());
                }
            } else {
                created.push(node);
            }
        }
        for (index, origin) in previous {
            let p = &mut self.placements[index];
            p.set_pose(origin);
            self.wall_objects.unplace(p.id);
        }
        let nodes = &created[..];
        let base = self.placements[..authored]
            .iter()
            .map(|p| p.id)
            .max()
            .unwrap_or(0);
        // No saved parent has one of these IDs, so only a parent has to be kept.
        self.live_parents.extend(nodes.iter().filter_map(|node| {
            let parent = node.parent?;
            Some((base.checked_add(node.handle)?, Some(parent)))
        }));
        // While the same nodes are listed, only those that changed are placed
        // again. The shader clock does not invalidate geometry or LOD leases.
        if nodes.len() == self.created_count
            && (self.placements[authored..].iter().zip(nodes))
                .all(|(p, node)| p.id.checked_sub(base) == Some(node.handle))
        {
            let mut new_model = false;
            for (index, node) in (authored..).zip(nodes) {
                let placement = &mut self.placements[index];
                if placement.shows(node) {
                    placement.update_meteor(node.meteor);
                    continue;
                }
                new_model |= placement.key != node.key;
                let before = placement.clone();
                self.placements[index] = self.place_created(before.id, node, Some(before));
            }
            if new_model {
                self.release_models();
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
        let mut previous = self
            .placements
            .drain(authored..)
            .map(|p| (p.id, p))
            .collect::<BTreeMap<_, _>>();
        for node in nodes {
            let id = base + node.handle;
            let before = previous.remove(&id);
            let placement = self.place_created(id, node, before);
            self.placements.push(placement);
        }
        for id in previous.into_keys() {
            self.wall_objects.unplace(id);
        }
        self.created_count = nodes.len();
        self.release_models();
        Ok(self.placements.len())
    }

    /// The placement of a created node. One that did not change keeps its
    /// light and lamps while others move.
    fn place_created(
        &mut self,
        id: u32,
        node: &CreatedPlacement,
        mut before: Option<Placement>,
    ) -> Placement {
        if let Some(mut placement) = before.take_if(|p| p.shows(node)) {
            placement.update_meteor(node.meteor);
            return placement;
        }
        let lod = (before.as_ref())
            .filter(|p| p.key == node.key)
            .and_then(|p| p.lod);
        let rug = self.rugs.1.get(&node.guid).copied().unwrap_or(0);
        let mut placement = Placement {
            native_id: Some(node.guid),
            allow_hiding: node.allow_hiding,
            id,
            level: node.level,
            in_room: node.in_room,
            light_generation: None,
            lamps: Vec::new(),
            key: node.key,
            position: node.position,
            scale: node.scale,
            yaw: node.yaw,
            tilt: node.tilt,
            rug,
            transform: placement_instance(node.position, node.scale, node.yaw, node.tilt)
                .with_rug_layer(rug),
            lod,
            diffuse: None,
        };
        placement.update_meteor(node.meteor);
        let stands = |p: &Placement| (p.pose(), p.scale);
        let moved = before.map(|p| stands(&p)) != Some(stands(&placement));
        if let Some(product) = node.catalog.filter(|_| moved) {
            self.wall_objects.place(id, product, placement.stand());
        }
        placement
    }

    /// Drops the models that no placement uses any more.
    fn release_models(&mut self) {
        let retained = (self.placements.iter())
            .map(|p| p.key)
            .collect::<BTreeSet<_>>();
        self.models.retain(|key, _| retained.contains(key));
    }
}
#[cfg(test)]
mod tests {
    use super::super::{Behind, Contact, Fills, WallObjects};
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
            catalog: None,
            parent: None,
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

    /// A lamp beside the lot disappears in the distance and never keeps the lot
    /// waiting. The same model on the lot is drawn from anywhere.
    #[test]
    fn what_stands_on_the_street_ends_at_its_draw_distance() -> Result<()> {
        use super::super::ObjectStatus;
        use crate::lot_data::demo;
        use oh_assets::{AssetServer, LoadedAsset};
        use oh_render::preview::CameraView;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let key = lot.objects[0].model.0;
        lot.objects[0].position = [5., 0., 5.];
        let width = lot.size[0] as f32 * lot.cell_size;
        let mut objects = LotObjects::new(&lot, 50.)?;
        let lamp = CreatedPlacement {
            guid: 9,
            handle: 4,
            key,
            catalog: None,
            parent: None,
            position: Vec3::new(width + 6., 0., 5.),
            scale: 1.,
            yaw: 0.,
            tilt: None,
            level: lot.levels[0].id,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let count = objects.set_created_models(&[lamp])?;
        let [own, street] = [count - 2, count - 1].map(|index| objects.placements[index].id);
        let server = |loads: bool| -> Result<AssetServer> {
            let mut server = AssetServer::new(oh_vfs::Vfs::new(Vec::new())?, 1, 1 << 20)?;
            server.register(move |_, key| {
                ensure!(loads, "no model");
                let mut lods = demo::model(key)?.context("no demo model")?;
                for lod in &mut lods {
                    lod.colors.iter_mut().for_each(Vec::clear);
                    lod.mesh.radius = 1.;
                }
                Ok(LoadedAsset::new(
                    super::super::ObjectModel {
                        lods,
                        radius: 2.,
                        fade: None,
                    },
                    1,
                ))
            })?;
            Ok(server)
        };
        let ready = server(true)?;
        let seen = |objects: &mut LotObjects, away: f32| -> Result<[bool; 2]> {
            let eye = [width, 3., 5. + away];
            let camera = CameraView::look_at(eye, [width, 0., 5.], 1., [0.1, 3000.])?;
            let start = std::time::Instant::now();
            loop {
                let frame = objects.update(&ready, &camera);
                if !frame.models.is_empty() {
                    let hidden = |id| frame.objects[&id] == ObjectStatus::Hidden;
                    return Ok([!hidden(own), !hidden(street)]);
                }
                ensure!(start.elapsed().as_secs() < 5, "the model never loaded");
                std::thread::yield_now();
            }
        };
        assert_eq!(seen(&mut objects, 190.)?, [true, true]);
        assert_eq!(seen(&mut objects, 210.)?, [true, false]);
        // Only the object of the lot is waited for.
        let mut waiting = LotObjects::new(&lot, 50.)?;
        waiting.placements.clear();
        waiting.set_created_models(&[lamp])?;
        let camera = CameraView::look_at([width, 3., 15.], [width, 0., 5.], 1., [0.1, 90.])?;
        let frame = waiting.update(&server(false)?, &camera);
        assert!(frame.pending_levels.is_empty());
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
            catalog: None,
            parent: None,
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
    fn a_created_model_that_stays_keeps_its_light_while_another_moves() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let mut objects = LotObjects::new(&lot, 50.)?;
        let first = objects.placements.len();
        let tree = CreatedPlacement {
            guid: 8,
            handle: 4,
            key: lot.objects[0].model.0,
            catalog: None,
            parent: None,
            position: Vec3::new(12., 2., 14.),
            scale: 1.,
            yaw: 0.6,
            tilt: None,
            level: lot.levels[0].id,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let car = |x| CreatedPlacement {
            guid: 9,
            handle: 5,
            position: Vec3::new(x, 2., 20.),
            ..tree
        };
        objects.set_created_models(&[car(1.), tree])?;
        let mut show = |nodes: &[CreatedPlacement]| -> Result<Vec<_>> {
            for placement in &mut objects.placements[first..] {
                placement.light_generation = Some(7);
            }
            objects.set_created_models(nodes)?;
            Ok((objects.placements[first..].iter())
                .map(|p| (p.native_id, p.position, p.light_generation))
                .collect())
        };
        let lit = (Some(8), tree.position, Some(7));
        // Only the car looks for its lamps again.
        let moved = (Some(9), car(2.).position, None);
        assert_eq!(show(&[car(2.), tree])?, [moved, lit]);
        // Neither does one that leaves the list change the light of the tree.
        assert_eq!(show(&[tree])?, [lit]);
        // A tree that changed itself does not keep its light.
        let inside = CreatedPlacement {
            in_room: true,
            ..tree
        };
        assert_eq!(show(&[inside])?, [(Some(8), tree.position, None)]);
        Ok(())
    }

    #[test]
    fn a_rug_keeps_its_place_in_the_order_when_it_moves() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let mut objects = LotObjects::new(&lot, 50.)?;
        let saved = objects.placements[0].clone();
        objects.bind_native_ids(&BTreeMap::from([(saved.id, 77)]), &BTreeSet::new());
        let last = objects.placements.len();
        let rug = |guid, x| CreatedPlacement {
            guid,
            handle: 130,
            key: saved.key,
            catalog: None,
            parent: None,
            position: saved.position + Vec3::X * x,
            scale: saved.scale,
            yaw: saved.yaw,
            tilt: None,
            level: saved.level,
            in_room: saved.in_room,
            allow_hiding: false,
            meteor: None,
        };
        let layer = |objects: &LotObjects, index: usize, under| {
            let p = &objects.placements[index];
            let plain = placement_instance(p.position, p.scale, p.yaw, p.tilt);
            assert_eq!(
                format!("{:?}", p.transform),
                format!("{:?}", plain.with_rug_layer(under)),
                "{index}"
            );
        };
        objects.refresh_rugs(|previous| (previous + 4, vec![(77, 2), (78, 1)]));
        layer(&objects, 0, 2);
        // One rug is bought and the saved one moves.
        objects.set_created_models(&[rug(78, 0.), rug(77, 1.)])?;
        layer(&objects, 0, 2);
        layer(&objects, last, 1);
        objects.refresh_rugs(|previous| (previous, Vec::new()));
        layer(&objects, 0, 2);
        objects.refresh_rugs(|previous| (previous + 1, vec![(78, 3)]));
        layer(&objects, 0, 0);
        layer(&objects, last, 3);
        Ok(())
    }

    #[test]
    fn plants_that_joined_a_saved_tree_stand_beside_those_of_the_file() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.objects.truncate(2);
        lot.objects[1].model = lot.objects[0].model;
        let mut objects = LotObjects::new(&lot, 50.)?;
        let ids = objects.placements.iter().map(|p| (p.id, 77)).collect();
        objects.bind_native_ids(&ids, &BTreeSet::new());
        let saved = objects.placements.clone();
        let plant = |handle: u32, x: f32| CreatedPlacement {
            handle,
            position: Vec3::new(x, 0., 3.),
            ..placed(&saved[0], 77, 3.)
        };
        let nodes = [plant(5, 1.), plant(6, 2.), plant(7, 4.)];
        let places = |objects: &LotObjects| -> Vec<_> {
            objects.placements.iter().map(|p| p.position.x).collect()
        };
        assert_eq!(objects.set_created_models(&nodes)?, 3);
        assert_eq!(places(&objects), [1., 2., 4.]);
        assert!(objects.placements.iter().all(|p| p.native_id == Some(77)));
        assert_eq!(objects.index_of_guid(77), Some(0));
        assert_eq!(objects.set_created_models(&[])?, 2);
        let before: Vec<_> = saved.iter().map(|p| p.position.x).collect();
        assert_eq!(places(&objects), before);
        Ok(())
    }

    /// Two walls a cell apart, with a window of the first object's product on the first.
    fn window_between_walls() -> Result<(LotObjects, Placement)> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.objects.truncate(1);
        let level = lot.objects[0].level;
        let mut wall = lot.walls[0].clone();
        wall.level = level;
        wall.room = None;
        lot.walls = [(4, 4), (5, 6)]
            .map(|(id, z)| oh_world::lot::WallSpec {
                id,
                from: [2, z],
                to: [3, z],
                ..wall.clone()
            })
            .to_vec();
        lot.objects[0].position = [2.5, 0., 3.5];
        lot.objects[0].yaw = 0.;
        lot.objects[0].scale = 1.;
        let mut objects = LotObjects::new(&lot, 50.)?;
        let window = objects.placements[0].clone();
        let mut walls = WallObjects::new(&lot, &[]);
        let contact = Contact {
            lines: vec![[[-0.5, 0.5], [0.5, 0.5]]],
            fills: Some(Fills::Window),
        };
        walls.learn(window.key, || Some(contact));
        let behind = Behind {
            walls: vec![4],
            fills: Some(Fills::Window),
            ..Behind::default()
        };
        walls.insert_saved(window.id, behind);
        objects.set_wall_objects(walls);
        objects.bind_native_ids(&BTreeMap::from([(window.id, 77)]), &BTreeSet::new());
        Ok((objects, window))
    }

    fn placed(window: &Placement, guid: u64, z: f32) -> CreatedPlacement {
        CreatedPlacement {
            guid,
            handle: 9,
            key: window.key,
            catalog: Some(window.key),
            parent: None,
            position: Vec3::new(2.5, 0., z),
            scale: 1.,
            yaw: 0.,
            tilt: None,
            level: window.level,
            in_room: window.in_room,
            allow_hiding: false,
            meteor: None,
        }
    }

    /// Which of the walls 4 and 5 take the placement down with them.
    fn hidden_by(objects: &mut LotObjects, index: usize) -> [bool; 2] {
        let level = objects.placements[index].level;
        [4, 5].map(|wall| {
            objects.set_lowered_walls(Some(super::super::LoweredWalls {
                level,
                walls: BTreeMap::from([(wall, [false; 2])]),
                from_outer: BTreeSet::new(),
                all: true,
            }));
            let id = objects.placements[index].id;
            objects.behind_walls.contains(&id)
        })
    }

    #[test]
    fn a_moved_saved_window_hides_with_the_wall_it_stands_on_now() -> Result<()> {
        let (mut objects, window) = window_between_walls()?;
        assert_eq!(hidden_by(&mut objects, 0), [true, false]);
        objects.set_created_models(&[placed(&window, 77, 5.5)])?;
        assert_eq!(hidden_by(&mut objects, 0), [false, true]);
        // Turned around, it stands on the wall behind its back again.
        let turned = CreatedPlacement {
            yaw: std::f32::consts::PI,
            ..placed(&window, 77, 4.5)
        };
        objects.set_created_models(&[turned])?;
        assert_eq!(hidden_by(&mut objects, 0), [true, false]);
        objects.set_created_models(&[placed(&window, 77, 5.5)])?;
        objects.set_created_models(&[])?;
        assert_eq!(hidden_by(&mut objects, 0), [true, false]);
        Ok(())
    }

    /// Lowers the wall 4, which slopes down from an outer wall if `outer`, and tells
    /// whether the first placement hides.
    fn hides(objects: &mut LotObjects, raised: [bool; 2], outer: bool) -> bool {
        objects.set_lowered_walls(Some(super::super::LoweredWalls {
            level: objects.placements[0].level,
            walls: BTreeMap::from([(4, raised)]),
            from_outer: outer.then_some(4).into_iter().collect(),
            all: false,
        }));
        objects.behind_walls.contains(&objects.placements[0].id)
    }

    /// Makes the saved window of `window_between_walls` a door.
    fn door_between_walls() -> Result<LotObjects> {
        let (mut objects, window) = window_between_walls()?;
        let mut walls = objects.wall_objects.clone();
        let door = Behind {
            fills: Some(Fills::Door),
            ..walls.get(window.id).unwrap().clone()
        };
        walls.insert_saved(window.id, door);
        objects.set_wall_objects(walls);
        Ok(objects)
    }

    #[test]
    fn a_door_stays_where_its_wall_slopes_down_from_an_outer_wall() -> Result<()> {
        let (mut window, _) = window_between_walls()?;
        let mut door = door_between_walls()?;
        for raised in [[true, false], [false, true]] {
            assert!(!hides(&mut door, raised, true));
            assert!(hides(&mut door, raised, false));
            assert!(hides(&mut window, raised, true));
        }
        assert!(hides(&mut door, [false; 2], false));
        Ok(())
    }

    #[test]
    fn a_door_keeps_what_it_showed_until_its_answer_comes() -> Result<()> {
        let down = |door: &mut LotObjects| hides(door, [false; 2], false);
        let waiting = |door: &LotObjects| door.waiting_doors().collect::<Vec<_>>();
        let mut door = door_between_walls()?;
        door.set_live_doors(Some(1), &[]);
        assert!(waiting(&door).is_empty());
        // The door was in sight when its wall went down.
        assert!(!down(&mut door));
        assert_eq!(waiting(&door), [77]);
        door.set_live_doors(Some(1), &[(77, false)]);
        for _ in 0..3 {
            assert!(down(&mut door));
            assert!(waiting(&door).is_empty());
            door.set_live_doors(Some(1), &[]);
        }
        // A new rule asks again. The door does not flash until then.
        door.set_live_doors(Some(2), &[]);
        assert!(down(&mut door));
        assert_eq!(waiting(&door), [77]);
        door.set_live_doors(Some(2), &[(77, true)]);
        assert!(!down(&mut door));
        door.set_live_doors(Some(3), &[]);
        assert!(!down(&mut door));
        assert_eq!(waiting(&door), [77]);
        // The same when the wall comes up and goes down again.
        door.set_live_doors(Some(3), &[(77, false)]);
        assert!(down(&mut door));
        door.set_lowered_walls(None);
        assert!(waiting(&door).is_empty());
        // An answer that comes while the wall is up is of no use.
        door.set_live_doors(Some(3), &[(77, false)]);
        assert!(!down(&mut door));
        assert_eq!(waiting(&door), [77]);
        // Nobody is asked where every door hides. One that did stays hidden when the
        // scripts begin to decide.
        door.set_live_doors(Some(0), &[]);
        assert!(down(&mut door));
        assert!(waiting(&door).is_empty());
        door.set_live_doors(Some(4), &[]);
        assert!(down(&mut door));
        assert_eq!(waiting(&door), [77]);
        // Nobody is asked about a window.
        let (mut window, _) = window_between_walls()?;
        window.set_live_doors(Some(1), &[]);
        assert!(down(&mut window));
        assert!(waiting(&window).is_empty());
        Ok(())
    }

    #[test]
    fn a_view_beside_the_window_leaves_the_doors_as_they_are() -> Result<()> {
        let mut door = door_between_walls()?;
        door.set_live_doors(Some(1), &[]);
        assert!(!hides(&mut door, [false; 2], false));
        door.set_live_doors(Some(1), &[(77, false)]);
        // A detail view draws the whole lot with its walls up, or with others down.
        door.set_live_doors(None, &[]);
        door.set_lowered_walls(None);
        assert!(hides(&mut door, [false; 2], false));
        assert_eq!(door.waiting_doors().count(), 0);
        door.set_live_doors(Some(1), &[]);
        assert!(hides(&mut door, [false; 2], false));
        assert_eq!(door.waiting_doors().count(), 0);
        Ok(())
    }

    #[test]
    fn a_new_window_hides_with_its_wall_and_with_walls_down() -> Result<()> {
        let (mut objects, window) = window_between_walls()?;
        assert_eq!(objects.set_created_models(&[placed(&window, 8, 3.5)])?, 2);
        assert_eq!(hidden_by(&mut objects, 1), [true, false]);
        let id = objects.placements[1].id;
        objects.set_created_models(&[placed(&window, 8, 5.5)])?;
        assert_eq!(hidden_by(&mut objects, 1), [false, true]);
        // Away from every wall nothing hides it.
        objects.set_created_models(&[placed(&window, 8, 9.5)])?;
        assert_eq!(hidden_by(&mut objects, 1), [false, false]);
        assert!(objects.wall_objects.get(id).unwrap().walls.is_empty());
        // A product that stays with lowered walls has no walls to look up.
        let chair = CreatedPlacement {
            catalog: None,
            parent: None,
            handle: 10,
            ..placed(&window, 9, 3.5)
        };
        objects.set_created_models(&[chair])?;
        assert_eq!(hidden_by(&mut objects, 1), [false, false]);
        assert_eq!(objects.wall_objects.get(id), None);
        assert_eq!(objects.wall_objects.get(objects.placements[1].id), None);
        Ok(())
    }

    #[test]
    fn a_window_in_the_hand_stays_in_sight_with_walls_down() -> Result<()> {
        let (mut objects, window) = window_between_walls()?;
        // A new one and the picked-up saved one, both over a lowered wall.
        objects.set_created_models(&[placed(&window, 8, 3.5), placed(&window, 77, 3.5)])?;
        objects.set_held(8);
        assert_eq!(hidden_by(&mut objects, 1), [false, false]);
        assert_eq!(hidden_by(&mut objects, 0), [true, false]);
        objects.set_held(77);
        assert_eq!(hidden_by(&mut objects, 1), [true, false]);
        assert_eq!(hidden_by(&mut objects, 0), [false, false]);
        // Put down, it goes with its wall.
        objects.set_held(0);
        assert_eq!(hidden_by(&mut objects, 1), [true, false]);
        assert_eq!(hidden_by(&mut objects, 0), [true, false]);
        Ok(())
    }

    #[test]
    fn build_mode_keeps_doors_and_windows_but_not_a_painting() -> Result<()> {
        let (mut objects, window) = window_between_walls()?;
        let painting = Tgi {
            instance: u64::MAX,
            ..window.key
        };
        let contact = Contact {
            lines: vec![[[-0.5, 0.5], [0.5, 0.5]]],
            fills: None,
        };
        objects.learn_wall_object(painting, || Some(contact));
        let node = CreatedPlacement {
            catalog: Some(painting),
            ..placed(&window, 8, 3.5)
        };
        objects.set_created_models(&[node])?;
        objects.set_build_mode(true);
        assert_eq!(hidden_by(&mut objects, 0), [false, false]);
        assert_eq!(hidden_by(&mut objects, 1), [true, false]);
        objects.set_build_mode(false);
        assert_eq!(hidden_by(&mut objects, 0), [true, false]);
        Ok(())
    }

    #[test]
    fn what_stands_on_a_hidden_shelf_goes_with_it_until_it_is_taken_off() -> Result<()> {
        let (mut objects, shelf) = window_between_walls()?;
        let item = |guid, handle, parent| CreatedPlacement {
            catalog: None,
            handle,
            parent,
            ..placed(&shelf, guid, 3.5)
        };
        // A vase on the shelf, a flower in the vase and a cup on the floor.
        let nodes = [
            item(9, 11, Some(8)),
            item(8, 10, Some(77)),
            item(10, 12, None),
        ];
        for _ in 0..2 {
            // The second, unchanged frame takes the short way.
            objects.set_created_models(&nodes)?;
            for index in [0, 1, 2] {
                assert_eq!(hidden_by(&mut objects, index), [true, false], "{index}");
            }
            assert_eq!(hidden_by(&mut objects, 3), [false, false]);
        }
        objects.set_created_models(&[item(9, 11, Some(8)), item(8, 10, None)])?;
        assert_eq!(hidden_by(&mut objects, 1), [false, false]);
        assert_eq!(hidden_by(&mut objects, 2), [false, false]);
        // The shelf in the hand keeps what stands on it in sight.
        objects.set_created_models(&nodes)?;
        objects.set_held(77);
        assert_eq!(hidden_by(&mut objects, 1), [false, false]);
        Ok(())
    }

    #[test]
    fn a_saved_object_on_a_saved_shelf_goes_with_it_until_the_world_moves_it() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.objects.truncate(2);
        let [shelf, cup] = [lot.objects[0].id, lot.objects[1].id];
        let level = lot.objects[0].level;
        lot.objects[1].level = level;
        let mut objects = LotObjects::new(&lot, 50.)?;
        objects.bind_native_ids(&BTreeMap::from([(shelf, 77), (cup, 78)]), &BTreeSet::new());
        let mut walls = WallObjects::default();
        let behind = Behind {
            walls: vec![4],
            ..Behind::default()
        };
        walls.insert_saved(shelf, behind);
        objects.set_wall_objects(walls);
        objects.set_saved_parents(BTreeMap::from([(cup, 77)]));
        assert_eq!(hidden_by(&mut objects, 1), [true, false]);
        let cup = objects.placements[1].clone();
        let taken = CreatedPlacement {
            catalog: None,
            key: cup.key,
            ..placed(&cup, 78, 9.5)
        };
        objects.set_created_models(&[taken])?;
        assert_eq!(hidden_by(&mut objects, 1), [false, false]);
        objects.set_created_models(&[])?;
        assert_eq!(hidden_by(&mut objects, 1), [true, false]);
        Ok(())
    }

    #[test]
    fn meteor_reset_restores_the_same_placement_without_touching_its_neighbor() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let original = CreatedPlacement {
            guid: 3,
            handle: 6,
            key: lot.objects[0].model.0,
            catalog: None,
            parent: None,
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
            catalog: None,
            parent: None,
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
