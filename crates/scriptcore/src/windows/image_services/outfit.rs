//! Portraits of an outfit that no object wears, like the Sim in the button
//! bar of Create a Sim. ScriptCore prepares the scene as it does for the
//! portraits of a saved household: the index selects the pose there.
use super::{cas, lock, thumbnails, ImageObject, WINDOWS};
use crate::{
    resources,
    thumbnail_frame::PortraitV1,
    thumbnail_manager::{painter, portraits::Shot, preparation},
};
use oh_formats::{audio_tuning::name_hash, sim_presets, types};

/// The scene to prepare and the picture to take of it. An object draws its own
/// portrait. The material inputs of an outfit without an object are unknown and
/// stay without a picture. Scripts name the geometry `thumbnail`.
fn plan(
    request: &thumbnails::Request,
    extent: [u32; 2],
) -> Option<(preparation::Request, PortraitV1)> {
    if request.source.type_id != types::SIMO
        || request.template != 0
        || request.live_update
        || !matches!(request.camera, 0..=3)
        || !(request.geometry == 0 || request.geometry == name_hash("thumbnail"))
        || request.material != 0
    {
        return None;
    }
    let frame = PortraitV1 {
        outfit: request.source.into(),
        age_gender: request.age_gender,
        index: request.index,
        camera: request.camera,
        technique: request.technique.try_into().ok()?,
        extent,
        ..Default::default()
    };
    let scene = preparation::Request::outfit(request.source, request.index, request.size);
    Some((scene, frame))
}

/// Queues the portrait for the next step of the simulation, which prepares it.
/// It is painted while the game goes on. The images keep their state until then. False if none of them asks for such a portrait.
pub(in crate::windows) fn request_outfit(targets: &[(u32, usize)]) -> bool {
    let Some((scene, mut frame, key, cache, owner, urgent)) = ({
        let registry = lock(&WINDOWS);
        targets.iter().find_map(|&(handle, index)| {
            let ImageObject::Thumbnail(image) = &registry.images.get(&handle)?.source else {
                return None;
            };
            let item = image.variants.get(index)?;
            let (scene, frame) = plan(&image.request, item.extent)?;
            // The portrait of the Sim in the editor replaces the last one. It
            // must not wait for a whole list of new faces.
            let urgent = image.request.placeholder != 0;
            Some((scene, frame, item.key, item.cache, image.owner, urgent))
        })
    }) else {
        return false;
    };
    let Some(outfit) = frame.outfit.key() else {
        return false;
    };
    // The editor writes its next look under the same key.
    let Ok(bytes) = resources::with_outfit(outfit, |data| Ok(data.to_vec())) else {
        return false;
    };
    if frame.age_gender == 0 {
        let Ok(parsed) = sim_presets::parse_simo(&bytes) else {
            return false;
        };
        frame.age_gender = parsed.appearance.age_gender_species();
    }
    let destination = cache.then(|| cas::destination(key)).flatten();
    let targets = targets.to_vec();
    let index = frame.index;
    let subject = painter::Subject { key, index, cache };
    preparation::enqueue(vec![scene], urgent, move |scenes| {
        let shot = scenes
            .first()
            .map(|scene| Shot::new(frame, bytes.into(), scene));
        painter::portrait(subject, urgent, shot, move |png| {
            let state = cas::publish(owner, key, destination, png);
            thumbnails::finish(targets, state);
        });
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::Tgi;

    fn request() -> thumbnails::Request {
        let source = Tgi {
            type_id: types::SIMO,
            group: 0x12,
            instance: 0xCA5,
        };
        thumbnails::Request::outfit(source, -5)
    }

    #[test]
    fn an_outfit_without_an_object_is_prepared_with_its_own_pose_index() {
        let (scene, frame) = plan(&request(), [128, 128]).expect("the bar asks for this portrait");
        assert_eq!((scene.template, scene.target), (types::SIMO.into(), 0xCA5));
        assert_eq!((scene.index, scene.kind), (-5, 3));
        assert_eq!(scene.values, [0x12, 0, 0]);
        assert_eq!(frame.outfit.key(), Some(request().source));
        assert_eq!((frame.index, frame.extent), (-5, [128, 128]));
    }

    #[test]
    fn breeds_and_horses_are_taken_with_the_cameras_of_the_whole_body() {
        for camera in [2, 3] {
            let mut request = request();
            request.camera = camera;
            let (_, frame) = plan(&request, [256, 256]).expect("the list of breeds asks for it");
            assert_eq!(frame.camera, camera);
        }
    }

    #[test]
    fn other_portraits_are_not_taken_over() {
        let refused = |change: fn(&mut thumbnails::Request)| {
            let mut request = request();
            change(&mut request);
            plan(&request, [128, 128]).is_none()
        };
        assert!(refused(|request| request.template = 7));
        assert!(refused(|request| request.source.type_id = types::CASP));
        assert!(refused(|request| request.live_update = true));
        assert!(refused(|request| request.camera = 4));
        assert!(refused(|request| request.material = 1));
        assert!(refused(|request| request.geometry = 1));
    }
}
