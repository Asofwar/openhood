//! Publish the world texture (or sculpture) and its UI sizes as one result.
//! No script can observe a key until all requested images have been produced.
use super::{Package, Resource, SavedWorld, Tgi, SAVED_WORLD};
use oh_formats::types;
use std::sync::Arc;

fn occupied(world: &SavedWorld, key: &Tgi) -> bool {
    world.entries.contains_key(key)
        || world.photos.contains_key(key)
        || world.imported.contains_key(key)
        || crate::resources::installed_resource_exists(key) == Some(true)
}

/// Generated keys share an instance across all sizes. Reserve the whole
/// family, including evicted keys still referenced by an earlier UI job.
pub(crate) fn publish(
    owner: &Arc<Package>,
    mut key: Tgi,
    mut resource: Vec<u8>,
    mut sizes: Vec<(Tgi, Vec<u8>)>,
    consumed: &[Tgi],
) -> Option<Tgi> {
    if resource.is_empty() || sizes.is_empty() || sizes.iter().any(|(_, bytes)| bytes.is_empty()) {
        return None;
    }
    let mut mount = SAVED_WORLD.lock().ok()?;
    let world = mount.as_mut().filter(|w| Arc::ptr_eq(&w.package, owner))?;
    if consumed.iter().any(|source| {
        source.type_id != types::DDS
            || source.group != 0x0276_a838
            || !world.photos.contains_key(source)
    }) {
        return None;
    }
    loop {
        for (image, _) in &mut sizes {
            image.instance = key.instance;
        }
        if !occupied(world, &key)
            && !sizes.iter().any(|(image, _)| {
                occupied(world, image) || world.household_thumbnails.revision(*image) != 0
            })
        {
            break;
        }
        key.instance = key.instance.checked_add(1)?;
    }
    if key.type_id == types::MODL && !crate::sculpture::identify(&mut resource, key) {
        return None;
    }
    for (image, bytes) in sizes {
        // Revision zero was checked under this same mount lock.
        world.household_thumbnails.publish(image, 0);
        world.imported.insert(image, Resource::Bytes(bytes.into()));
    }
    world.photos.insert(key, Resource::Bytes(resource.into()));
    for source in consumed {
        world.photos.remove(source);
        for size in 0..4 {
            let image = Tgi {
                type_id: 0x56fe_4680 + size,
                ..*source
            };
            if world.imported.remove(&image).is_some() {
                world.household_thumbnails.invalidate(image);
            }
        }
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{save_resource_scope as scope, saved_native_reader::TEST_WORLD};
    use oh_dbpf::PackageWriter;

    #[test]
    fn all_sizes_move_past_collisions_and_stale_or_incomplete_jobs_preserve_inputs(
    ) -> anyhow::Result<()> {
        let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let input = Tgi {
            type_id: types::DDS,
            group: 0x0276_a838,
            instance: 4,
        };
        let result = Tgi {
            group: 0x02bd_69a0,
            instance: 19,
            ..input
        };
        let image = Tgi {
            type_id: 0x56fe_4682,
            ..result
        };
        let mut writer = PackageWriter::new();
        writer.add(image, b"already in the world", false)?;
        let owner = Arc::new(Package::from_bytes(writer.finish()?)?);
        let _mount = scope::mount_saved_world(owner.clone(), None, None)?;
        scope::add_photo(&owner, input, vec![1])?;
        let sizes = || vec![(image, vec![2])];
        let missing = Tgi {
            instance: 9,
            ..input
        };
        assert!(publish(&owner, result, vec![3], sizes(), &[input, missing]).is_none());
        assert!(scope::contains(&input));
        let output = publish(&owner, result, vec![3], sizes(), &[input]).unwrap();
        assert_eq!(output.instance, 20);
        assert!(!scope::contains(&input));
        assert!(scope::contains(&output));
        let thumbnail = Tgi {
            instance: output.instance,
            ..image
        };
        assert!(scope::contains(&thumbnail));
        assert_eq!(
            scope::with_resource(&image, |v| Ok(v.to_vec()))?.unwrap(),
            b"already in the world"
        );
        assert!(publish(&owner, result, vec![3], sizes(), &[input]).is_none());
        Ok(())
    }
}
