//! Convert live scene nodes to the same coordinate space as the lot's saved objects.
use anyhow::{ensure, Context, Result};
use glam::{Mat3, Vec3};
use oh_dbpf::Tgi;
use oh_render::preview::wgpu;

use super::{objects::CreatedPlacement, OpenLot};

/// One published Model node. Its transform is in world space, including any parent.
#[derive(Clone, Copy)]
pub struct CreatedModel {
    pub guid: u64,
    pub handle: u32,
    pub key: Tgi,
    pub world: [[f32; 3]; 4],
    pub level: i32,
    pub in_room: bool,
    pub allow_hiding: bool,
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
            let yaw =
                instance_yaw(basis).with_context(|| format!("created model {:016X}", node.guid))?;
            local.push(CreatedPlacement {
                guid: node.guid,
                handle: node.handle,
                key: node.key,
                position: Vec3::from_array(position),
                yaw,
                level,
                in_room: node.in_room,
                allow_hiding: node.allow_hiding,
            });
        }
        let count = self.objects.set_created_models(&local)?;
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_created_models(&local)?;
        }
        self.object_gpu.reserve_instances(device, count)
    }
}

fn instance_yaw(basis: Mat3) -> Result<f32> {
    // The shared object shader accepts the same upright transforms as installed::object_spec.
    ensure!(basis.is_finite(), "invalid model basis");
    let yaw = basis.z_axis.x.atan2(basis.z_axis.z);
    ensure!(
        basis.abs_diff_eq(Mat3::from_rotation_y(yaw), 0.001),
        "the lot instance stream requires an upright model"
    );
    Ok(yaw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_heading_is_removed_before_yaw_reaches_the_instance() -> Result<()> {
        let lot = Mat3::from_rotation_y(1.3);
        let world = lot * Mat3::from_rotation_y(-0.7);
        assert!((instance_yaw(lot.transpose() * world)? + 0.7).abs() < 1.0e-6);
        assert!(instance_yaw(Mat3::from_rotation_x(0.6)).is_err());
        let scaled = Mat3::from_diagonal(Vec3::new(0.95, 1., 1. / 0.95));
        assert!(instance_yaw(scaled).is_err());
        assert!(instance_yaw(Mat3::ZERO).is_err());
        Ok(())
    }
}
