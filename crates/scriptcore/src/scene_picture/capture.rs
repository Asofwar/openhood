//! Region capture shared by UI images and World snapshot requests.
use std::ffi::c_void;

use crate::{photo_resource, recording::Frame, save_resource_scope};
use image::{imageops, ImageBuffer, Rgba, RgbaImage};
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
    let rgba = apply(pixels, style, skill)?.into_raw();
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

fn texture(name: &str) -> Option<RgbaImage> {
    let key = Tgi {
        type_id: oh_formats::types::DDS,
        group: 0,
        instance: crate::clip_ids::name_hash(name.as_bytes()),
    };
    let bytes = crate::resources::read_installed_resource(key).ok()?;
    let dds = oh_formats::texture::parse(&bytes).ok()?;
    let (w, h) = dds.mips().first()?.dimensions();
    RgbaImage::from_raw(w, h, dds.to_rgba8(0).ok()?)
}

fn ramp(image: &mut RgbaImage, name: &str) -> Option<()> {
    let table = texture(name)?;
    if table.width() != 256 {
        return None;
    }
    for p in image.pixels_mut() {
        let [r, g, b, a] = p.0;
        let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 + 500) / 1000;
        *p = *table.get_pixel(luma, 0);
        p[3] = a;
    }
    Some(())
}

fn paint(mut image: RgbaImage, map: &str) -> Option<RgbaImage> {
    let filter = texture(map)?;
    let (w, h) = image.dimensions();
    let filter = imageops::resize(&filter, w, h, imageops::FilterType::Triangle);
    let source = image.clone();
    for (x, y, p) in image.enumerate_pixels_mut() {
        let [u, v, gain, _] = filter.get_pixel(x, y).0;
        let coord = |c: u8, size: u32| (u32::from(c) * (size - 1) + 127) / 255;
        *p = *source.get_pixel(coord(u, w), coord(v, h));
        for c in &mut p.0[..3] {
            *c = ((u16::from(*c) * u16::from(gain) + 127) / 255) as u8;
        }
    }
    Some(image)
}

fn apply(mut image: RgbaImage, style: u32, skill: u32) -> Option<RgbaImage> {
    let (w, h) = image.dimensions();
    match style {
        0 | 1 => (),
        2 => ramp(&mut image, "ScreenGrabRamp_FlatGray")?,
        3 => ramp(&mut image, "ScreenGrabRamp_Sepia")?,
        4 => image = paint(image, "ScreenGrabFilter_Photo")?,
        5..=8 | 15 => {
            let alternate = skill % 2 != 0;
            let filter = match style {
                5 | 6 => {
                    if alternate {
                        "ScreenGrabFilter_PaintedStrokes2"
                    } else {
                        "ScreenGrabFilter_PaintedStrokes"
                    }
                }
                7 => "ScreenGrabFilter_Warped",
                8 => "ScreenGrabFilter_Pointillist",
                _ => {
                    if alternate {
                        "ScreenGrabFilter_SketchPencil2"
                    } else {
                        "ScreenGrabFilter_SketchPencil"
                    }
                }
            };
            image = paint(image, filter)?;
            match style {
                6 => ramp(
                    &mut image,
                    if alternate {
                        "ScreenGrabRamp_Gloom2"
                    } else {
                        "ScreenGrabRamp_Gloom"
                    },
                )?,
                15 => ramp(&mut image, "ScreenGrabRamp_FlatGray")?,
                _ => (),
            }
        }
        9 => {
            for (x, y, p) in image.enumerate_pixels_mut() {
                let sx = (x as f32 + 0.5) / w as f32 - 0.5;
                let sy = (y as f32 + 0.5) / h as f32 - 0.5;
                let gain = (1. - 2. * (sx * sx + sy * sy)).max(0.);
                for c in &mut p.0[..3] {
                    *c = (f32::from(*c) * gain).round() as u8
                }
            }
        }
        10 => {
            let halo = imageops::blur(&image, (h as f32).sqrt());
            for (p, glow) in image.pixels_mut().zip(halo.pixels()) {
                for i in 0..3 {
                    p[i] = 255 - ((255 - u16::from(p[i])) * (255 - u16::from(glow[i])) / 255) as u8;
                }
            }
        }
        11 | 12 => {
            let overlay = texture(if style == 11 {
                "GnomeFail"
            } else {
                "Fingerfail"
            })?;
            let tw = (h * overlay.width() / overlay.height()).min(w);
            let overlay = imageops::resize(&overlay, tw, h, imageops::FilterType::Triangle);
            imageops::overlay(&mut image, &overlay, i64::from(w - tw), 0);
        }
        13 => image = imageops::blur(&image, (h as f32).sqrt() / 4.),
        14 => {
            // The failure is photographic grain, independent of the simulation RNG.
            let mut noise = photo_resource::counter().ok()?;
            for p in image.pixels_mut() {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                let delta = (noise as i8) / 2;
                for c in &mut p.0[..3] {
                    *c = c.saturating_add_signed(delta)
                }
            }
        }
        _ => return None,
    }
    Some(image)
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
