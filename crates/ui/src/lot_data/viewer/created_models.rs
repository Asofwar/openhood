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
#[derive(Clone, Copy)]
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

impl OpenLot {
    /// Replace just the live portion of the object and reflection-probe placement lists.
    pub fn set_created_models(
        &mut self,
        device: &wgpu::Device,
        nodes: &[CreatedModel],
    ) -> Result<()> {
        let mut local = Vec::with_capacity(nodes.len());
        for node in nodes {
            let Some(level) = self.level_id(node.level) else {
                continue;
            };
            let position = self
                .particle_position(node.world[3], false)
                .context("invalid created model world position")?;
            let axis = |i: usize| self.world_vector_to_lot(Vec3::from_array(node.world[i]));
            let basis = Mat3::from_cols(axis(0), axis(1), axis(2));
            // The technique's default rotation axis is (1, 1, 1) in world space.
            let meteor_axis = self.world_vector_to_lot(Vec3::ONE).normalize();
            match place(node, level, Vec3::from_array(position), basis, meteor_axis) {
                Ok(placement) => local.push(placement),
                // One model the stream cannot draw must not cost the whole frame.
                Err(error) => {
                    if self.unplaced_models.insert(node.guid) {
                        eprintln!("Skipped created model: {error:#}");
                    }
                }
            }
        }
        let vfs = self.assets.vfs();
        let count = show(&mut self.objects, &local, |product| {
            openings::wall_contact(vfs, product)
        })?;
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_created_models(&local)?;
        }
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
    for product in placements.iter().filter_map(|node| node.catalog) {
        objects.learn_wall_object(product, || contact(product));
    }
    objects.set_created_models(placements)
}

/// The lot placement of one created model, or why it cannot be drawn. The
/// error names the model and its published world basis.
fn place(
    node: &CreatedModel,
    level: u32,
    position: Vec3,
    basis: Mat3,
    meteor_axis: Vec3,
) -> Result<CreatedPlacement> {
    let pose = match node.meteor {
        Some(data) => meteor_pose(data, basis, meteor_axis)
            .map(|meteor| (1., basis.z_axis.x.atan2(basis.z_axis.z), None, Some(meteor))),
        None => instance_pose(basis, node.parent.is_some())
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

/// Splits a rotation with a uniform scale into the scale, the yaw of its
/// forward axis and the tilt applied before it. An unscaled upright model
/// keeps exactly the instance it had before scales and tilts existed.
///
/// The rotation of a car that follows a sloping road is a quaternion shorter
/// than one, and the steeper the road, the less its basis is a rotation. Such
/// a quaternion is the tilt as it is. What such a car carries turns its basis
/// further, and the rotation nearest to the forward axis stands for that.
fn instance_pose(basis: Mat3, carried: bool) -> Result<(f32, f32, Option<Quat>)> {
    let mut scale = basis.determinant().cbrt();
    ensure!(
        basis.is_finite() && scale.is_finite() && scale > 1e-6,
        "the model basis is singular or mirrored"
    );
    if (scale - 1.).abs() < 1e-4 {
        scale = 1.;
    }
    let mut rotation = basis * scale.recip();
    if !(rotation.transpose() * rotation).abs_diff_eq(Mat3::IDENTITY, 0.001) {
        if let Some(tilt) = short_quaternion(basis) {
            return Ok((1., 0., Some(tilt)));
        }
        ensure!(
            carried,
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
            let basis = Mat3::from_cols_array_2d(&[node.world[0], node.world[1], node.world[2]]);
            place(
                node,
                lot.levels[0].id,
                Vec3::new(12., 2., 14.),
                basis,
                Vec3::Y,
            )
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

    #[test]
    fn a_car_on_any_slope_is_drawn_by_the_basis_it_has() -> Result<()> {
        for degrees in [5_f32, 19., 24., 35., 45., 60., 80.] {
            for heading in [0.3_f32, 1.4, -0.9] {
                let rise = degrees.to_radians();
                let direction =
                    Quat::from_rotation_y(heading) * Vec3::new(0., rise.sin(), rise.cos());
                let (basis, _) = car_on_a_slope(direction);
                let (scale, yaw, tilt) = instance_pose(basis, false)
                    .with_context(|| format!("{degrees} degrees, heading {heading}"))?;
                let instance = Instance::new([0.; 3], scale, yaw)
                    .with_tilt(tilt.context("no tilt")?.to_array());
                for point in [Vec3::X, Vec3::Y, Vec3::Z] {
                    let drawn = Vec3::from_array(instance.transform_point(point.to_array()));
                    assert!(
                        drawn.abs_diff_eq(basis * point, 0.003),
                        "{degrees} degrees, heading {heading}: {drawn} for {}",
                        basis * point
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn what_a_car_on_a_slope_carries_is_drawn_and_a_sheared_model_alone_is_not() -> Result<()> {
        let (car, _) = car_on_a_slope(Vec3::new(0.2, 0.7, 0.6));
        let load = car * Mat3::from_rotation_x(0.8) * Mat3::from_rotation_z(0.5);
        assert!(instance_pose(load, false).is_err());
        let (scale, yaw, tilt) = instance_pose(load, true)?;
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
        let placement = place(&node, level, at, Mat3::IDENTITY, Vec3::Y)?;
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
        let (scale, yaw, tilt) = instance_pose(lot.transpose() * world, false)?;
        assert_eq!(scale, 1.);
        assert!((yaw + 0.7).abs() < 1.0e-6);
        assert_eq!(tilt, None);
        // A lying model keeps its heading and carries the rest as a tilt.
        let lying = Mat3::from_rotation_y(0.4) * Mat3::from_rotation_x(0.6);
        let (_, yaw, tilt) = instance_pose(lying, false)?;
        let tilt = tilt.context("a tilted model needs a tilt")?;
        assert!((Mat3::from_rotation_y(yaw) * Mat3::from_quat(tilt)).abs_diff_eq(lying, 1e-5));
        // Straight up or down along Z still decomposes.
        let (_, yaw, tilt) =
            instance_pose(Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2), false)?;
        let tilt = tilt.context("a vertical model needs a tilt")?;
        assert!((Mat3::from_rotation_y(yaw) * Mat3::from_quat(tilt))
            .abs_diff_eq(Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2), 1e-5));
        // A car on a sloping road, as the world has published it.
        let slope = Mat3::from_cols(
            Vec3::new(0.44054466, -0.0011482313, 0.8917579),
            Vec3::new(-0.17265874, 0.98114985, 0.084698334),
            Vec3::new(-0.8748842, -0.19231103, 0.4321419),
        );
        let (scale, yaw, tilt) = instance_pose(slope, false)?;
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
        assert!(instance_pose(stretched, false).is_err());
        assert!(instance_pose(Mat3::from_diagonal(Vec3::new(-1., 1., 1.)), true).is_err());
        assert!(instance_pose(Mat3::ZERO, true).is_err());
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
