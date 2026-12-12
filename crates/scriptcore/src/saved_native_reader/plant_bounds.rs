//! Bounds for the loose spatial index. InRange tests the owner's position,
//! not the surfaces of the individual plants.

use oh_formats::{lot::PlantInstance, speedtree::Collision};

#[cfg(native_stubs)]
pub(super) fn from_saved(
    objects: &[crate::saved_world_objects::SavedWorldObject],
) -> std::collections::HashMap<u64, f32> {
    use oh_dbpf::Tgi;
    use oh_formats::{speedtree, types};
    let mut shapes = std::collections::HashMap::new();
    objects
        .iter()
        .filter_map(|object| {
            let plants = object.plants.as_ref()?;
            let key = Tgi {
                type_id: types::SPT2,
                ..plants.model
            };
            let shape = shapes.entry(key).or_insert_with(|| {
                let vfs = crate::resources::player_vfs().ok()?;
                let bytes = vfs.read(&vfs.get(&key)?).ok()?;
                speedtree::collision(&bytes, key).ok()
            });
            Some((object.guid, bound(&plants.instances, (*shape)?)?))
        })
        .collect()
}

fn bound(plants: &[PlantInstance], shape: Collision) -> Option<f32> {
    let root = &plants.first()?.columns;
    let project = |point: [f32; 4], axis: usize| {
        (root[axis][0] * point[0] + root[axis][1] * point[1]) + root[axis][2] * point[2]
    };
    let length = |x: f32, y: f32, z: f32| ((z * z + y * y) + x * x).sqrt();
    let mut outer = 0_f32;
    for plant in plants {
        // Transform each translation into the first instance's frame.
        let offset = |i| project(plant.columns[3], i) - project(root[3], i);
        let height = plant.instance_factor * shape.half_height;
        let radius = plant.instance_factor * shape.radius;
        let distance = length(offset(0), offset(1) + height, offset(2));
        let extent = if shape.kind == 3 {
            distance + length(radius, height, radius)
        } else {
            // The capsule stores its squared bound. Recover its radius
            // before adding the distance to the centre.
            let r = height + radius;
            (f64::from(distance) + f64::from(r * r).sqrt()) as f32
        };
        if !extent.is_finite() || plant.instance_factor < 0.0 {
            return None;
        }
        outer = outer.max(extent);
    }
    Some(outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plant(x: f32, y: f32, z: f32, instance_factor: f32) -> PlantInstance {
        PlantInstance {
            // Quarter turn about Y.
            columns: [
                [0., 0., -1., 0.],
                [0., 1., 0., 0.],
                [1., 0., 0., 0.],
                [x, y, z, 1.],
            ],
            instance_factor,
        }
    }

    #[test]
    fn bound_includes_each_scaled_capsule_at_its_relative_height() {
        let shape = Collision {
            half_height: 2.,
            radius: 0.5,
            kind: 2,
        };
        let root = plant(270., 70., 160., 0.5);
        assert_eq!(bound(std::slice::from_ref(&root), shape), Some(2.25));
        let other = plant(273., 69., 164., 0.5);
        assert_eq!(bound(&[root, other], shape), Some(6.25));
        assert_eq!(bound(&[], shape), None);
    }

    #[test]
    fn box_uses_the_half_diagonal_instead_of_a_capsule() {
        let shape = Collision {
            half_height: 1.,
            radius: 2.,
            kind: 3,
        };
        let plants = [plant(500., 11., 660., 1.), plant(500., 8., 656., 3.)];
        assert_eq!(bound(&plants[..1], shape), Some(4.));
        assert_eq!(bound(&plants, shape), Some(13.));
    }
}
