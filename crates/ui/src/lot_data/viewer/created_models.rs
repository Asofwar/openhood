//! Convert live scene nodes to the same coordinate space as the lot's saved objects.
use anyhow::{ensure, Context, Result};
use glam::{Mat3, Quat, Vec3};
use oh_dbpf::Tgi;
use oh_render::preview::wgpu;

use super::{
    installed::openings,
    objects::{Contact, CreatedPlacement, LotObjects},
    OpenLot,
};

/// One published Model node. Its transform is in world space, including any parent.
#[derive(Clone, Copy, PartialEq)]
pub struct CreatedModel {
    pub guid: u64,
    pub handle: u32,
    pub key: Tgi,
    /// The object's catalog key, if it is known.
    pub catalog: Option<Tgi>,
    /// The object whose slot it stands in, such as a shelf.
    pub parent: Option<u64>,
    pub world: [[f32; 3]; 4],
    pub level: i32,
    pub in_room: bool,
    pub allow_hiding: bool,
    /// MeteorShadow clocks, curve and spin, in the published shader parameter order:
    /// set time, duration, elapsed at set, final scale, acceleration, angular speed,
    /// velocity fraction, current shader time. Absence restores the model's own material.
    pub meteor: Option<[f32; 8]>,
}

/// The created models of the last frame and where they stand on the lot. A
/// town has thousands that never move, and a row that is the same again keeps
/// its placement.
#[derive(Default)]
pub(super) struct CreatedRows {
    /// Origin and yaw of the lot, from which the placements follow.
    lot: (Option<[f32; 3]>, f32),
    nodes: Vec<CreatedModel>,
    /// The level of each node and whether it has a placement.
    shown: Vec<(Option<u32>, bool)>,
    /// Those of the nodes that have one, in the same order.
    placements: Vec<CreatedPlacement>,
    #[cfg(test)]
    placed: usize,
}

impl CreatedRows {
    /// Places the rows that are new or changed. `place` gives nothing for a
    /// model that cannot be drawn, which is asked about again in each frame.
    fn follow(
        &mut self,
        nodes: &[CreatedModel],
        lot: (Option<[f32; 3]>, f32),
        level_of: impl Fn(i32) -> Option<u32>,
        mut place: impl FnMut(&CreatedModel, u32) -> Result<Option<CreatedPlacement>>,
    ) -> Result<()> {
        if self.lot != lot {
            self.nodes.clear();
            self.shown.clear();
            self.placements.clear();
            self.lot = lot;
        }
        #[cfg(test)]
        let placed = &mut self.placed;
        let mut place = |node: &CreatedModel, level: Option<u32>| {
            let Some(level) = level else {
                return Ok(None);
            };
            #[cfg(test)]
            {
                *placed += 1;
            }
            place(node, level)
        };
        // Most rows are on one floor.
        let mut floor = None;
        let mut level_of = |node: &CreatedModel| {
            let known = floor.filter(|&(level, _)| level == node.level);
            floor
                .insert(known.unwrap_or_else(|| (node.level, level_of(node.level))))
                .1
        };
        // The first row that needs a place in the list which the last frame
        // does not have, and the number of placements before it.
        let (mut first, mut next) = (0, 0);
        while let (Some(node), Some(old)) = (nodes.get(first), self.nodes.get_mut(first)) {
            let level = level_of(node);
            let (old_level, shown) = self.shown[first];
            if old != node || old_level != level || (!shown && level.is_some()) {
                if old.guid != node.guid {
                    break;
                }
                let at = place(node, level)?;
                if at.is_some() != shown {
                    break;
                }
                if let Some(at) = at {
                    self.placements[next] = at;
                }
                (*old, self.shown[first]) = (*node, (level, shown));
            }
            next += usize::from(shown);
            first += 1;
        }
        if first == nodes.len() && first == self.nodes.len() {
            return Ok(());
        }
        // Both lists are in the order of the GUIDs.
        let old_nodes = self.nodes.split_off(first);
        let old_shown = self.shown.split_off(first);
        let mut old_placements = self.placements.split_off(next).into_iter();
        let old = old_nodes.into_iter().zip(old_shown);
        let old = old.map(|(node, (level, shown))| {
            let at = shown.then(|| old_placements.next()).flatten();
            (node, level, at)
        });
        let mut old = old.peekable();
        for node in &nodes[first..] {
            let level = level_of(node);
            while old.next_if(|(row, ..)| row.guid < node.guid).is_some() {}
            let same = old.next_if(|(row, on, at)| row == node && *on == level && at.is_some());
            let at = match same {
                Some((.., at)) => at,
                None => place(node, level)?,
            };
            self.nodes.push(*node);
            self.shown.push((level, at.is_some()));
            self.placements.extend(at);
        }
        Ok(())
    }

    /// The reflection draws once in many frames, so it gets the placements
    /// only then.
    pub(super) fn show_in_probe(&self, probe: &mut LotObjects) -> Result<()> {
        probe.set_created_models(&self.placements).map(drop)
    }
}

impl OpenLot {
    /// Replace just the live portion of the object placements. The reflection
    /// probe takes the same ones when it draws.
    pub fn set_created_models(
        &mut self,
        device: &wgpu::Device,
        nodes: &[CreatedModel],
    ) -> Result<()> {
        let mut created = std::mem::take(&mut self.created);
        let turn = -self.probe_yaw;
        // The technique's default rotation axis is (1, 1, 1) in world space.
        let meteor_axis = self.world_vector_to_lot(Vec3::ONE).normalize();
        let mut failed = Vec::new();
        created.follow(
            nodes,
            (self.world_origin, self.probe_yaw),
            |level| self.level_id(level),
            |node, level| {
                let position = self
                    .particle_position(node.world[3], false)
                    .context("invalid created model world position")?;
                let position = Vec3::from_array(position);
                // One model the stream cannot draw must not cost the whole frame.
                Ok(place(node, level, position, turn, meteor_axis)
                    .map_err(|error| failed.push((node.guid, error)))
                    .ok())
            },
        )?;
        for (guid, error) in failed {
            if self.unplaced_models.insert(guid) {
                eprintln!("Skipped created model: {error:#}");
            }
        }
        self.created = created;
        let vfs = self.assets.vfs();
        let count = show(&mut self.objects, &self.created.placements, |product| {
            openings::wall_contact(vfs, product)
        })?;
        self.object_gpu.reserve_instances(device, count)
    }
}

/// Publishes the placements after reading how their products touch walls, so that a
/// new one hides with its wall from its first frame.
fn show(
    objects: &mut LotObjects,
    placements: &[CreatedPlacement],
    contact: impl Fn(Tgi) -> Option<Contact>,
) -> Result<usize> {
    // The plants of a group are one product in a row.
    let mut products: Vec<_> = placements.iter().filter_map(|node| node.catalog).collect();
    products.dedup();
    for product in products {
        objects.learn_wall_object(product, || contact(product));
    }
    objects.set_created_models(placements)
}

/// The lot placement of one created model, or why it cannot be drawn. `turn` is
/// the yaw that takes world directions into the lot. The error names the model
/// and its published world basis.
fn place(
    node: &CreatedModel,
    level: u32,
    position: Vec3,
    turn: f32,
    meteor_axis: Vec3,
) -> Result<CreatedPlacement> {
    let [x, y, z, _] = node.world.map(Vec3::from_array);
    let world = Mat3::from_cols(x, y, z);
    let pose = match node.meteor {
        Some(data) => {
            let basis = Mat3::from_rotation_y(turn) * world;
            meteor_pose(data, basis, meteor_axis)
                .map(|meteor| (1., basis.z_axis.x.atan2(basis.z_axis.z), None, Some(meteor)))
        }
        None => instance_pose(world, turn, node.parent.is_some())
            .map(|(scale, yaw, tilt)| (scale, yaw, tilt, None)),
    };
    let (scale, yaw, tilt, meteor) = pose.with_context(|| {
        let [x, y, z, _] = node.world;
        format!(
            "created model {:016X} with world basis columns {x:?} {y:?} {z:?}",
            node.guid
        )
    })?;
    Ok(CreatedPlacement {
        guid: node.guid,
        handle: node.handle,
        key: node.key,
        catalog: node.catalog,
        parent: node.parent,
        position,
        scale,
        yaw,
        tilt,
        level,
        in_room: node.in_room,
        allow_hiding: node.allow_hiding,
        meteor,
    })
}

fn meteor_pose(data: [f32; 8], basis: Mat3, axis: Vec3) -> Result<(f32, Mat3)> {
    let [set, duration, start, end_scale, acceleration, rotation, velocity, now] = data;
    ensure!(
        data.into_iter().all(f32::is_finite) && duration > 0. && axis.is_normalized(),
        "invalid meteor animation parameters"
    );
    let left = ((set - now) + (duration - start)).max(0.) * duration.recip();
    let accelerated = left * (1. + acceleration) * (left + acceleration).recip();
    let weight = (accelerated + velocity * left) * (1. + velocity).recip();
    let scale = end_scale + weight * (0.01 - end_scale);
    // Reduce the phase before spinning the already oriented model about its origin.
    let cycles = rotation * now * std::f32::consts::TAU.recip() + 0.5;
    let angle = (cycles - cycles.floor()) * std::f32::consts::TAU - std::f32::consts::PI;
    let rotated = Mat3::from_axis_angle(axis, angle) * basis;
    ensure!(
        scale.is_finite() && rotated.is_finite(),
        "invalid meteor transform"
    );
    Ok((scale, rotated))
}

/// Splits a rotation with a uniform scale, turned into the lot, into the scale,
/// the yaw of its forward axis and the tilt applied before it. An unscaled
/// upright model keeps exactly the instance it had before scales and tilts
/// existed.
///
/// The rotation of a car that follows a sloping road is a quaternion shorter
/// than one, and the steeper the road, the less its basis is a rotation. Such
/// a quaternion is the tilt as it is, and the turn of the lot is the yaw: the
/// two together are in general no single quaternion. What such a car carries
/// turns its basis further, and the rotation nearest to the forward axis stands
/// for that and for a basis that is off by some percent.
fn instance_pose(world: Mat3, turn: f32, carried: bool) -> Result<(f32, f32, Option<Quat>)> {
    let basis = Mat3::from_rotation_y(turn) * world;
    let mut scale = basis.determinant().cbrt();
    ensure!(
        basis.is_finite() && scale.is_finite() && scale > 1e-6,
        "the model basis is singular or mirrored"
    );
    if (scale - 1.).abs() < 1e-4 {
        scale = 1.;
    }
    let mut rotation = basis * scale.recip();
    let square = rotation.transpose() * rotation;
    if !square.abs_diff_eq(Mat3::IDENTITY, 0.001) {
        if let Some(tilt) = short_quaternion(world) {
            return Ok((1., turn, Some(tilt)));
        }
        ensure!(
            carried || square.abs_diff_eq(Mat3::IDENTITY, 0.09),
            "the model basis is not a rotation with a uniform scale"
        );
        let forward = basis.z_axis.normalize();
        let right = basis.y_axis.cross(forward).normalize();
        rotation = Mat3::from_cols(right, forward.cross(right), forward);
    }
    let yaw = rotation.z_axis.x.atan2(rotation.z_axis.z);
    let heading = Mat3::from_rotation_y(yaw);
    if rotation.abs_diff_eq(heading, 0.001) {
        return Ok((scale, yaw, None));
    }
    let tilt = Quat::from_mat3(&(heading.transpose() * rotation)).normalize();
    Ok((scale, yaw, Some(tilt)))
}

/// The quaternion of at most unit length whose rotation formula, which the
/// vertex shader uses too, gives the basis. A scaled model has none.
fn short_quaternion(basis: Mat3) -> Option<Quat> {
    // With q = (v, w) the basis is 1 - 2|v|^2 + 2vv^T + 2w[v].
    let square = (3. - (basis.x_axis.x + basis.y_axis.y + basis.z_axis.z)) / 4.;
    let products = (basis + basis.transpose()) * 0.25;
    let halves = Vec3::new(
        basis.y_axis.z - basis.z_axis.y,
        basis.z_axis.x - basis.x_axis.z,
        basis.x_axis.y - basis.y_axis.x,
    ) * 0.25;
    let own = |axis: usize| products.col(axis)[axis] - 0.5 + square;
    let axis = (0..3).max_by(|&a, &b| own(a).total_cmp(&own(b)))?;
    let length = own(axis).max(0.).sqrt();
    let mut vector = products.col(axis) / length;
    vector[axis] = length;
    let quaternion = Quat::from_vec4(vector.extend(halves[axis] / length));
    let columns = Mat3::from_cols_array(&std::array::from_fn(|i| {
        let point = Vec3::AXES[i / 3];
        let twist = 2. * vector.cross(point);
        (point + quaternion.w * twist + vector.cross(twist))[i % 3]
    }));
    // Not a number fails the comparison too.
    (columns.abs_diff_eq(basis, 0.001) && quaternion.length_squared() < 1.001).then_some(quaternion)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_render::preview::Instance;

    #[test]
    fn meteor_curve_uses_the_set_clock_and_does_not_restart_on_pause() -> Result<()> {
        let axis = Vec3::ONE.normalize();
        let at = |now| meteor_pose([30., 8., 2., 4., 0.5, 0., 2., now], Mat3::IDENTITY, axis);
        let (size, _) = at(28.)?;
        assert!((size - 0.01).abs() < 1e-6);
        let (size, pose) = at(32.)?;
        // Half the remaining duration gives a weight of (0.75 + 1) / 3.
        assert!((size - (4. + (0.01 - 4.) * (1.75 / 3.))).abs() < 1e-6);
        assert_eq!(at(32.)?, (size, pose));
        assert_eq!(at(36.)?.0, 4.);
        assert_eq!(at(37.)?.0, 4.);
        assert!(meteor_pose([0.; 8], Mat3::IDENTITY, axis).is_err());
        assert!(meteor_pose([f32::NAN; 8], Mat3::IDENTITY, axis).is_err());
        Ok(())
    }

    #[test]
    fn meteor_rotation_is_about_the_world_axis_after_applying_the_model_basis() -> Result<()> {
        let lot = Mat3::from_rotation_y(-0.7);
        let world = Mat3::from_rotation_y(0.4);
        let axis = Vec3::ONE.normalize();
        let (size, basis) = meteor_pose(
            [4., 2., 0., 3., 0.5, std::f32::consts::FRAC_PI_4, 2., 6.],
            lot * world,
            lot * axis,
        )?;
        let expected = lot * Mat3::from_axis_angle(axis, -std::f32::consts::FRAC_PI_2) * world;
        assert!(basis.abs_diff_eq(expected, 1e-5));
        assert_eq!(size, 3.);
        Ok(())
    }

    #[test]
    fn a_scaled_model_is_placed_at_its_size_and_a_sheared_one_is_reported_alone() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let mut objects = LotObjects::new(&lot, 50.)?;
        let count = objects.placements_len();
        let node = |guid, handle, basis: Mat3| CreatedModel {
            guid,
            handle,
            key: lot.objects[0].model.0,
            catalog: None,
            parent: None,
            world: [
                basis.x_axis.to_array(),
                basis.y_axis.to_array(),
                basis.z_axis.to_array(),
                [12., 2., 14.],
            ],
            level: 0,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let at = |node: &CreatedModel| {
            let position = Vec3::new(12., 2., 14.);
            place(node, lot.levels[0].id, position, 0., Vec3::Y)
        };
        let scaled = at(&node(1, 1, Mat3::from_rotation_y(0.5) * 2.))?;
        assert_eq!(scaled.scale, 2.);
        assert!((scaled.yaw - 0.5).abs() < 1e-6 && scaled.tilt.is_none());
        let mut shear = Mat3::IDENTITY;
        shear.y_axis.x = 0.2;
        let error = format!("{:#}", at(&node(2, 2, shear)).unwrap_err());
        assert!(error.contains("0000000000000002") && error.contains("[0.2, 1.0, 0.0]"));
        // The scaled model alone reaches the lot and draws at twice its size.
        assert_eq!(objects.set_created_models(&[scaled])?, count + 1);
        let tip = objects.created_transform_point(count, [0., 1., 0.]);
        assert!(Vec3::from_array(tip).abs_diff_eq(Vec3::new(12., 4., 14.), 1e-5));
        Ok(())
    }

    /// The basis of a car that looks along `direction`, built like the
    /// original does: its two cross products keep their lengths.
    fn car_on_a_slope(direction: Vec3) -> (Mat3, Quat) {
        let forward = direction.normalize();
        let right = Vec3::new(forward.z, 0., -forward.x);
        let up = forward.cross(right);
        let root = (1. + right.x + up.y + forward.z).sqrt();
        let [x, y, z] = [up.z - forward.y, forward.x - right.z, right.y - up.x];
        let half = 0.5 / root;
        let quaternion = Quat::from_xyzw(x * half, y * half, z * half, root * 0.5);
        let axis = Vec3::new(quaternion.x, quaternion.y, quaternion.z);
        let turn = |v: Vec3| {
            let twist = 2. * axis.cross(v);
            v + quaternion.w * twist + axis.cross(twist)
        };
        let basis = Mat3::from_cols(turn(Vec3::X), turn(Vec3::Y), turn(Vec3::Z));
        (basis, quaternion)
    }

    /// How far the drawn axes of a model are from its published basis on a lot
    /// that `turn` takes the world into.
    fn drawing_error(world: Mat3, turn: f32) -> Result<f32> {
        let (scale, yaw, tilt) = instance_pose(world, turn, false)
            .with_context(|| format!("lot turned by {turn}, basis {world}"))?;
        let mut instance = Instance::new([0.; 3], scale, yaw);
        if let Some(tilt) = tilt {
            instance = instance.with_tilt(tilt.to_array());
        }
        let expected = Mat3::from_rotation_y(turn) * world;
        Ok(Vec3::AXES
            .into_iter()
            .map(|point| {
                let drawn = Vec3::from_array(instance.transform_point(point.to_array()));
                (drawn - expected * point).abs().max_element()
            })
            .fold(0., f32::max))
    }

    #[test]
    fn a_car_on_any_slope_is_drawn_by_the_basis_it_has_on_every_lot() -> Result<()> {
        for degrees in [3_f32, 5., 10., 15., 19., 24., 35., 45., 60., 80.] {
            for heading in (0..36).map(|step| (step as f32 * 10. - 175.).to_radians()) {
                let rise = degrees.to_radians();
                let direction =
                    Quat::from_rotation_y(heading) * Vec3::new(0., rise.sin(), rise.cos());
                let (world, quaternion) = car_on_a_slope(direction);
                // The original has no heading to build near half a turn.
                if !(quaternion.is_finite() && quaternion.w > 0.05) {
                    continue;
                }
                for turn in (0..36).map(|step| (step as f32 * 10.).to_radians()) {
                    let error = drawing_error(world, turn)
                        .with_context(|| format!("{degrees} degrees, heading {heading}"))?;
                    assert!(
                        error < 0.003,
                        "{degrees} degrees, heading {heading}, lot {turn}: off by {error}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn cars_of_a_running_world_are_drawn_on_every_lot() -> Result<()> {
        // Bases on slopes of 4 to 12 degrees, as the world has published them.
        let cars = [
            [
                [-0.024211764, -0.0018132627, 0.99009603],
                [-0.18955179, 0.98168564, -0.004641548],
                [-0.9717837, -0.18959993, -0.023938537],
            ],
            [
                [0.0020048618, 0.00016824156, -0.9980726],
                [0.087466344, 0.99616003, 0.00017438829],
                [0.99423265, -0.08746636, 0.0019898415],
            ],
            [
                [0.048360527, -0.0021401867, 0.98833555],
                [-0.20465454, 0.97854465, 0.0098409355],
                [-0.96691686, -0.20487982, 0.047106266],
            ],
            [
                [-0.97830856, 7.4547715e-6, -0.19612934],
                [-0.013133742, 0.99775535, 0.06562527],
                [0.1956891, 0.066926606, -0.9761076],
            ],
        ];
        for car in &cars {
            for turn in (0..72).map(|step| (step as f32 * 5.).to_radians()) {
                let error = drawing_error(Mat3::from_cols_array_2d(car), turn)?;
                assert!(error < 0.003, "lot {turn}: {car:?} off by {error}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_slightly_skewed_model_is_drawn_by_the_nearest_rotation() -> Result<()> {
        // No short quaternion gives this basis, and it is not carried.
        let mut skewed = Mat3::from_rotation_y(0.4) * Mat3::from_rotation_x(0.3);
        skewed.y_axis += skewed.x_axis * 0.05;
        assert!(short_quaternion(skewed).is_none());
        for turn in [0., 0.7, 2., -1.6] {
            assert!(drawing_error(skewed, turn)? < 0.06);
        }
        Ok(())
    }

    #[test]
    fn what_a_car_on_a_slope_carries_is_drawn_and_a_sheared_model_alone_is_not() -> Result<()> {
        let (car, _) = car_on_a_slope(Vec3::new(0.2, 0.9, 0.4));
        let load = car * Mat3::from_rotation_x(0.8) * Mat3::from_rotation_z(0.5);
        assert!(instance_pose(load, 0., false).is_err());
        let (scale, yaw, tilt) = instance_pose(load, 0., true)?;
        let turned = Quat::from_rotation_y(yaw) * tilt.context("no tilt")?;
        assert!((turned * Vec3::Z).abs_diff_eq(load.z_axis.normalize(), 1e-4));
        assert!((turned * Vec3::Y).dot(load.y_axis.normalize()) > 0.8 && scale > 0.);
        Ok(())
    }

    #[test]
    fn a_new_product_is_bound_to_its_wall_by_the_key_the_world_publishes() -> Result<()> {
        use crate::lot_data::objects::WallObjects;
        let mut lot = crate::lot_data::demo::courtyard();
        lot.walls.truncate(1);
        let wall = &mut lot.walls[0];
        (wall.from, wall.to) = ([2, 4], [3, 4]);
        wall.room = None;
        let (wall, level) = (wall.id, wall.level);
        let mut objects = LotObjects::new(&lot, 50.)?;
        objects.set_wall_objects(WallObjects::new(&lot, &[]));
        let product = Tgi {
            type_id: oh_formats::types::OBJD,
            group: 3,
            instance: 77,
        };
        let at = Vec3::new(2.5, 0., 4.5);
        let node = CreatedModel {
            guid: 5,
            handle: 5,
            key: lot.objects[0].model.0,
            catalog: Some(product),
            parent: Some(6),
            world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], at.to_array()],
            level: 0,
            in_room: true,
            allow_hiding: false,
            meteor: None,
        };
        let placement = place(&node, level, at, 0., Vec3::Y)?;
        assert_eq!(placement.parent, Some(6));
        show(&mut objects, &[placement], |key| {
            (key == product).then(|| Contact {
                lines: vec![[[-0.5, -0.5], [0.5, -0.5]]],
                fills: None,
            })
        })?;
        assert_eq!(objects.walls_of_guid(5), Some(vec![wall]));
        Ok(())
    }

    #[test]
    fn world_heading_is_removed_before_yaw_reaches_the_instance() -> Result<()> {
        let lot = Mat3::from_rotation_y(1.3);
        let world = lot * Mat3::from_rotation_y(-0.7);
        let (scale, yaw, tilt) = instance_pose(world, -1.3, false)?;
        assert_eq!(scale, 1.);
        assert!((yaw + 0.7).abs() < 1.0e-6);
        assert_eq!(tilt, None);
        // A lying model keeps its heading and carries the rest as a tilt.
        let lying = Mat3::from_rotation_y(0.4) * Mat3::from_rotation_x(0.6);
        let (_, yaw, tilt) = instance_pose(lying, 0., false)?;
        let tilt = tilt.context("a tilted model needs a tilt")?;
        assert!((Mat3::from_rotation_y(yaw) * Mat3::from_quat(tilt)).abs_diff_eq(lying, 1e-5));
        // Straight up or down along Z still decomposes.
        let (_, yaw, tilt) = instance_pose(
            Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2),
            0.,
            false,
        )?;
        let tilt = tilt.context("a vertical model needs a tilt")?;
        assert!((Mat3::from_rotation_y(yaw) * Mat3::from_quat(tilt))
            .abs_diff_eq(Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2), 1e-5));
        // A car on a sloping road, as the world has published it.
        let slope = Mat3::from_cols(
            Vec3::new(0.44054466, -0.0011482313, 0.8917579),
            Vec3::new(-0.17265874, 0.98114985, 0.084698334),
            Vec3::new(-0.8748842, -0.19231103, 0.4321419),
        );
        let (scale, yaw, tilt) = instance_pose(slope, 0., false)?;
        let tilt = tilt.context("a climbing car needs a tilt")?;
        assert_eq!((scale, yaw), (1., 0.));
        let drawn = Instance::new([0.; 3], scale, yaw).with_tilt(tilt.to_array());
        for (point, expected) in [
            (Vec3::X, slope.x_axis),
            (Vec3::Y, slope.y_axis),
            (Vec3::Z, slope.z_axis),
        ] {
            let drawn = Vec3::from_array(drawn.transform_point(point.to_array()));
            assert!(drawn.abs_diff_eq(expected, 1e-3), "{drawn} for {expected}");
        }
        let stretched = Mat3::from_diagonal(Vec3::new(0.95, 1., 1. / 0.95));
        assert!(instance_pose(stretched, 0., false).is_err());
        assert!(instance_pose(Mat3::from_diagonal(Vec3::new(-1., 1., 1.)), 0., true).is_err());
        assert!(instance_pose(Mat3::ZERO, 0., true).is_err());
        Ok(())
    }

    #[test]
    fn only_a_changed_row_is_placed_again() -> Result<()> {
        let row = |guid: u64, x: f32| CreatedModel {
            guid,
            handle: guid as u32,
            key: Tgi {
                type_id: 1,
                group: 0,
                instance: 1,
            },
            catalog: None,
            parent: None,
            world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [x, 0., 0.]],
            level: 0,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let mut created = CreatedRows::default();
        let mut follow = |nodes: &[CreatedModel], yaw: f32, floor: u32| -> Result<usize> {
            let before = created.placed;
            let put = |node: &CreatedModel, level| {
                let at = Vec3::from_array(node.world[3]);
                place(node, level, at, -yaw, Vec3::ONE).map(Some)
            };
            created.follow(nodes, (None, yaw), |_| Some(floor), put)?;
            let fresh: Vec<_> = (nodes.iter())
                .map(|node| put(node, floor).map(Option::unwrap))
                .collect::<Result<_>>()?;
            // Debug, for a placement has no comparison of its own.
            assert_eq!(format!("{:?}", created.placements), format!("{fresh:?}"));
            Ok(created.placed - before)
        };
        // Two plants of a group have one owner.
        let town = [row(1, 0.), row(2, 1.), row(2, 2.), row(5, 3.)];
        assert_eq!(follow(&town, 0., 0)?, 4);
        assert_eq!(follow(&town, 0., 0)?, 0);
        let mut moved = town;
        moved[2].world[3][0] = 9.;
        assert_eq!(follow(&moved, 0., 0)?, 1);
        assert_eq!(follow(&town, 0., 0)?, 1);
        assert_eq!(follow(&town[1..], 0., 0)?, 0, "the first one is gone");
        let joined = [row(0, 5.), town[1], town[2], row(3, 5.), town[3]];
        assert_eq!(follow(&joined, 0., 0)?, 2);
        assert_eq!(follow(&joined, 1., 0)?, 5, "the lot is turned");
        assert_eq!(follow(&joined, 1., 4)?, 5, "the floors have new numbers");
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with EP2 and an offscreen wgpu adapter"]
    fn installed_meteor_shadow_projects_the_animated_model_only_into_depth() -> Result<()> {
        use crate::lot_data::{demo, viewer::open_lot};
        use oh_render::preview::{
            CameraView, CascadeSettings, PreviewRenderer, RenderTarget, SceneBatches, SceneLight,
            SceneRenderer, StaticBatch, TerrainShadowCamera, TerrainShadowFrame,
        };
        use std::{
            path::PathBuf,
            time::{Duration, Instant},
        };
        let root =
            PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("missing game directory")?);
        let package = root.join("EP2/GameData/Shared/Packages/FullBuild_p04.package");
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let info = adapter.get_info();
        println!(
            "MeteorShadow adapter={} backend={:?}",
            info.name, info.backend
        );
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let scene = SceneRenderer::new(
            &device,
            &preview,
            CascadeSettings {
                resolution: 256,
                ..Default::default()
            },
        )?;
        let target = RenderTarget::new(&device, [1, 1]);
        let mut lot = open_lot(
            demo::PRESET,
            &[package],
            0,
            32 << 20,
            (&device, &queue),
            &preview,
        )?;
        lot.world_origin = Some([0.; 3]);
        let mut empty = demo::courtyard();
        empty.objects.clear();
        lot.objects = LotObjects::new(&empty, 32.)?;
        let camera = CameraView::look_at([12., 7., 17.], [12., 0., 10.], 1., [0.1, 40.])?;
        let light = [0.01, 1., 0.];
        let shadow = TerrainShadowFrame {
            projection: TerrainShadowCamera::default()
                .projection(&camera, light)
                .context("shadow projection")?,
            resolution: 1024,
        };
        // Keep the source entirely below the receiver. Normal model depth could never shade it.
        let node = |now| CreatedModel {
            guid: 1,
            handle: 1,
            key: Tgi {
                type_id: oh_formats::types::OBJD,
                group: 0x1800_0000,
                instance: 10_001_853,
            },
            catalog: None,
            parent: None,
            world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [13., -10., 10.]],
            level: 1,
            in_room: false,
            allow_hiding: false,
            meteor: Some([3., 8., 0., 4., 0.5, 0.4, 1., now]),
        };
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut sample = |nodes: &[CreatedModel], shadows: bool| -> Result<([u8; 4], usize)> {
            lot.set_created_models(&device, nodes)?;
            let deadline = Instant::now() + Duration::from_secs(10);
            let frame = loop {
                let frame = lot.objects.update(&lot.assets, &camera);
                if frame.groups.len() == nodes.len() {
                    break frame;
                }
                ensure!(
                    Instant::now() < deadline,
                    "meteor not ready: {:?}",
                    frame.objects
                );
                std::thread::yield_now();
            };
            assert!(frame.missing_textures.is_empty());
            let draw = lot
                .object_gpu
                .prepare((&device, &queue), &preview, &frame)?;
            assert_eq!(draw.scene_instances().draw_calls(), 0);
            assert_eq!(draw.stats.texture_uploads, 0);
            scene.draw_with_terrain_shadow(
                (&device, &queue),
                &preview,
                &target,
                (&camera, 0., None, Some(shadow)),
                &SceneBatches {
                    surfaces: &[StaticBatch {
                        mesh: &lot.terrain,
                        parts: None,
                    }],
                    objects: Some(draw.scene_instances()),
                },
                SceneLight {
                    toward_light: light,
                    shadows,
                    timestamps: false,
                },
            )?;
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                target.color.texture().as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &pixel,
                    layout: Default::default(),
                },
                target.color.texture().size(),
            );
            encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely())?;
            let rgba = *pixel
                .slice(..)
                .get_mapped_range()?
                .first_chunk::<4>()
                .unwrap();
            pixel.unmap();
            println!(
                "MeteorShadow time={:?} shadows={shadows} rgba={rgba:?} stats={:?}",
                nodes
                    .first()
                    .and_then(|node| node.meteor)
                    .map(|data| data[7]),
                draw.stats
            );
            Ok((rgba, draw.stats.mesh_uploads))
        };
        let (lit, _) = sample(&[], true)?;
        let (start, loaded) = sample(&[node(3.)], true)?;
        let (dark, reused) = sample(&[node(11.)], true)?;
        assert_eq!((loaded, reused), (1, 0));
        assert_eq!(lit, start);
        assert!(dark[1] < lit[1], "lit {lit:?} shadow {dark:?}");
        assert_eq!(dark, sample(&[node(11.)], true)?.0);
        let mut above_ground = node(11.);
        above_ground.world[3] = [12., 1., 10.];
        assert_eq!(sample(&[above_ground], false)?.0, sample(&[], false)?.0);
        assert_eq!(lit, sample(&[], true)?.0);
        assert!(pollster::block_on(check.pop()).is_none());
        Ok(())
    }
}
