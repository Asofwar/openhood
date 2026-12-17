//! Region capture shared by UI images and World snapshot requests.
use std::ffi::c_void;

use crate::{photo_resource, recording::Frame, save_resource_scope};
use image::{imageops, ImageBuffer, Rgba};
use oh_dbpf::Tgi;

const INVALID: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

fn output_size(style: u32, width: u32, memory: bool) -> [u32; 2] {
    if memory {
        [512, 512]
    } else if width > 472 && !matches!(style, 0 | 5..=8) {
        [512, 256]
    } else {
        [256, 256]
    }
}

fn crop(
    frame: &Frame,
    [style, x, y, width, height, skill]: [u32; 6],
    memory: bool,
) -> Option<Frame> {
    if x >= frame.width || y >= frame.height || style >= 16 {
        return None;
    }
    let available = [frame.width - x, frame.height - y];
    let width = if width == 0 {
        available[0]
    } else {
        width.min(available[0])
    };
    let height = if height == 0 {
        available[1]
    } else {
        height.min(available[1])
    };
    let [w, h] = output_size(style, width, memory);
    let view =
        ImageBuffer::<Rgba<u8>, _>::from_raw(frame.width, frame.height, frame.rgba.as_slice())?;
    let area = imageops::crop_imm(&view, x, y, width, height);
    let pixels = imageops::resize(&*area, w, h, imageops::FilterType::Triangle);
    let rgba = super::effects::apply(pixels, [width, height], style, skill)?.into_raw();
    Some(Frame {
        width: w,
        height: h,
        rgba,
    })
}

pub(crate) fn capture(
    style: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    skill: u32,
) -> Option<Frame> {
    let frame = crate::recording::scene_frame()?;
    crop(&frame, [style, x, y, width, height, skill], false)
}

pub(crate) fn request(args: [u32; 6], memory: bool, callback: *mut c_void) {
    let caller = crate::tasks::oh_task_current();
    if caller == 0 || callback.is_null() {
        return;
    }
    let owner = save_resource_scope::active_package().ok().flatten();
    let Some(image) = crate::tasks::external(|| {
        let frame = crate::recording::scene_frame()?;
        crop(&frame, args, memory)
    }) else {
        return;
    };
    let key = owner.zip(image).and_then(|(owner, image)| {
        photo_resource::store_image(
            &owner,
            &image.rgba,
            [image.width as usize, image.height as usize],
        )
        .ok()
    });
    if !crate::photo_capture::deliver_key(callback, caller, key.unwrap_or(INVALID)) {
        if let Some(key) = key {
            save_resource_scope::delete_photo(&key);
        }
        crate::saved_native_reader::record_unimplemented("World_CaptureSceneForMemoryOrPicture");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_rectangle_and_texture_dimensions_are_independent() {
        let frame = Frame {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
        };
        let image = crop(&frame, [1, 1, 0, 1, 1, 0], true).unwrap();
        assert_eq!([image.width, image.height], [512, 512]);
        assert!(image.rgba.chunks_exact(4).all(|p| p == [0, 255, 0, 255]));
        assert!(crop(&frame, [1, 2, 0, u32::MAX, 1, 0], false).is_none());
        assert_eq!(output_size(2, 472, false), [256; 2]);
        assert_eq!(output_size(2, 473, false), [512, 256]);
        assert_eq!(output_size(8, 700, false), [256; 2]);
    }
}
