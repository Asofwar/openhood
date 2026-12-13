//! Each non-duplicate blend is resolved once and retained until a clear or free.
use std::sync::Arc;

use oh_dbpf::Tgi;
use oh_formats::morphs::Blend;

use super::{with, FACE};
use crate::{facial_blend, resources::managed_key};

pub(super) struct Weight {
    pub(super) key: Tgi,
    pub(super) amount: f32,
    // The builder owns this resource independently of any FacialBlend handle.
    _resource: Arc<Blend>,
}

pub(crate) fn set(handle: u32, bytes: [u8; 16], amount: f32) -> bool {
    let key = managed_key(bytes);
    with(handle, |b| {
        if let Some(weight) = b.facial_blends.iter_mut().find(|w| w.key == key) {
            weight.amount = amount;
        } else {
            let Some(resource) = facial_blend::load_key(key) else {
                return false;
            };
            b.facial_blends.push_front(Weight {
                key,
                amount,
                _resource: resource,
            });
        }
        b.dirty |= FACE;
        true
    })
}

pub(crate) fn get(handle: u32, bytes: [u8; 16]) -> f32 {
    let key = managed_key(bytes);
    with(handle, |b| {
        b.facial_blends
            .iter()
            .find(|w| w.key == key)
            .map_or(0., |w| w.amount)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_builder::{clear_facial_blends, create, free, is_dirty, parts};
    use oh_dbpf::{Package, PackageWriter};
    use std::sync::PoisonError;

    #[test]
    fn update_needs_no_second_load_and_clear_releases_resources() -> anyhow::Result<()> {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut a = [0; 16];
        a[..4].copy_from_slice(&oh_formats::types::FACE.to_le_bytes());
        a[8] = 9;
        let mut b = a;
        b[7] = 4;
        let mut bad = a;
        bad[15] = 8;
        // Version 3 has an inline name, type and region count.
        let mut blend = 3u32.to_le_bytes().to_vec();
        blend.push(0);
        blend.extend(6u32.to_le_bytes());
        blend.extend(0u32.to_le_bytes());
        let mut package = PackageWriter::new();
        package.add(managed_key(a), &blend, false)?;
        package.add(managed_key(b), &blend, true)?;
        package.add(managed_key(bad), &[0], false)?;
        let mount = crate::save_resource_scope::mount_saved_world(
            Arc::new(Package::from_bytes(package.finish()?)?),
            None,
            None,
        )?;
        let h = create();
        assert!(!set(h, bad, 0.5));
        assert!(!is_dirty(h));
        assert_eq!(get(h, bad), 0.);
        assert!(set(h, a, 0.25));
        assert!(set(h, b, -1.5));
        assert_eq!(get(h, a), 0.25);
        assert_eq!(get(h, b), -1.5);
        assert_eq!(with(h, |builder| builder.dirty), FACE);
        let token = with(h, |builder| {
            Arc::downgrade(&builder.facial_blends[0]._resource)
        });
        clear_facial_blends(h);
        assert!(token.upgrade().is_none());
        assert!(set(h, a, 0.5));
        assert!(set(h, b, 0.125));
        drop(mount);
        with(h, |builder| builder.dirty = 0);
        assert!(set(h, a, 0.));
        assert!(is_dirty(h));
        assert_eq!(get(h, a), 0.);
        assert!(set(h, a, 1.5));
        assert_eq!(get(h, a), 1.5);
        let token = with(h, |builder| {
            assert_eq!(builder.facial_blends.len(), 2);
            assert_eq!(builder.facial_blends[0].key, managed_key(b));
            Arc::downgrade(&builder.facial_blends[1]._resource)
        });
        parts::clear(h, false, std::ptr::null_mut());
        assert!(token.upgrade().is_none());
        assert_eq!(get(h, a), 0.);
        free(h);
        assert!(!set(h, a, 1.));
        Ok(())
    }
}
