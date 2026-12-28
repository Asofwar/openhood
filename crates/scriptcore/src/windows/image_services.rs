//! Images supplied by a world package or a scene capture, and pixel reads.
mod cas;
mod outfit;
mod product;
pub(crate) use cas::{
    build_cas_sample, cas_thumbnail, render_cas, render_cas_design, render_sample,
};
pub(super) use cas::{draw_cas, request_cas};
pub(super) use outfit::request_outfit;
pub(crate) use product::Late;
pub(super) use product::{draw_product, request_effect, request_product};
use std::{
    ffi::c_void,
    io::Cursor,
    ptr::null_mut,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use anyhow::{ensure, Context, Result};
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use oh_dbpf::Tgi;
use oh_formats::types;

use super::{lock, thumbnails, ImageObject, WINDOWS};
use crate::installed_image::{installed_file, section, word, ImageSection, Section};

const SWATCHES: u32 = 0xe6e3_4048;
const SIDE: usize = 10;
type Palette = [u32; SIDE * SIDE];

/// Private keys are scoped to the lifetime of a non-reused UI handle.
/// They are never published into a package or the save's resource index.
pub(super) fn owned_key(handle: u32) -> Tgi {
    Tgi {
        type_id: types::IMAG_PNG,
        group: u32::MAX,
        instance: u64::from(handle),
    }
}

pub(super) fn owned_bytes(key: Tgi) -> Option<Arc<[u8]>> {
    let handle = u32::try_from(key.instance).ok()?;
    if key != owned_key(handle) {
        return None;
    }
    match &lock(&WINDOWS).images.get(&handle)?.source {
        ImageObject::Encoded(bytes) if !bytes.is_empty() => Some(Arc::clone(bytes)),
        _ => None,
    }
}

pub(super) fn register(bytes: Vec<u8>) -> u32 {
    let source = ImageObject::Encoded(bytes.into());
    lock(&WINDOWS).register_image(source).unwrap_or(0)
}

/// Save thumbnails are held by the caller even after its slot is unmapped.
pub(crate) fn register_png(bytes: &[u8]) -> Option<u32> {
    decode(types::IMAG_PNG, bytes).ok()?;
    Some(register(bytes.to_vec()))
}

struct Capture {
    image: u32,
    args: [u32; 6],
}

static CAPTURES: Mutex<Vec<Capture>> = Mutex::new(Vec::new());

/// The caller owns a live handle before pixels are available. A second
/// reference keeps the image alive even if the caller releases it early.
pub(crate) fn capture(args: [u32; 6], callback: *mut c_void) -> u32 {
    if !crate::saved_frames::has_frame_producer() {
        return 0;
    }
    let image = register(Vec::new());
    if image == 0 {
        return 0;
    }
    if !super::services::retain_capture(image, callback) {
        lock(&WINDOWS).release_image(image);
        crate::saved_native_reader::record_unimplemented("UIManager_CaptureSceneAsImage");
        return 0;
    }
    lock(&WINDOWS).retain_image(image);
    CAPTURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Capture { image, args });
    image
}

fn capture_png([style, x, y, width, height, skill]: [u32; 6]) -> Result<Vec<u8>> {
    let frame = crate::scene_picture::capture(style, x, y, width, height, skill)
        .context("invalid scene capture")?;
    encode_png(&frame.rgba, [frame.width, frame.height])
}

fn encode_png(rgba: &[u8], [width, height]: [u32; 2]) -> Result<Vec<u8>> {
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
    Ok(png)
}

/// No registry lock crosses the renderer readback or a managed callback.
pub(super) fn process_captures() {
    let pending = std::mem::take(&mut *CAPTURES.lock().unwrap_or_else(PoisonError::into_inner));
    if pending.is_empty() {
        return;
    }
    if crate::saved_frames::has_frame_producer() && crate::recording::scene_frame().is_none() {
        CAPTURES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .splice(..0, pending);
        return;
    }
    for Capture { image, args } in pending {
        let encoded = capture_png(args);
        {
            let mut registry = lock(&WINDOWS);
            if let Some(entry) = registry.images.get_mut(&image) {
                match encoded {
                    Ok(png) => entry.source = ImageObject::Encoded(png.into()),
                    Err(error) => {
                        eprintln!("Cannot encode captured UI image: {error:#}");
                        entry.source = ImageObject::CaptureFailed;
                    }
                }
            }
        }
        super::services::complete_capture(image);
        lock(&WINDOWS).release_image(image);
    }
}

pub(super) fn decode(kind: u32, bytes: &[u8]) -> Result<RgbaImage> {
    let format = match kind {
        0x2f7d_0002 => ImageFormat::Jpeg,
        types::IMAG_PNG => ImageFormat::Png,
        0x2f7d_0006 => ImageFormat::Tga,
        _ => anyhow::bail!("unsupported pixel source"),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let image = reader.decode()?.into_rgba8();
    ensure!(image.width() != 0 && image.height() != 0, "empty image");
    Ok(image)
}

fn load(key: Tgi) -> Option<RgbaImage> {
    if let Some(bytes) = owned_bytes(key) {
        return decode(key.type_id, &bytes).ok();
    }
    thumbnails::with_bytes(key, |bytes| decode(key.type_id, bytes))
        .ok()
        .flatten()
}

fn sample(image: &RgbaImage, x: f32, y: f32) -> [f32; 4] {
    // The host rounds to nearest-even, then performs an unsigned bound
    // check. An out-of-range index therefore selects the final texel.
    let position = |n: u32, value: f32| {
        let rounded = (n as f32 * value).round_ties_even();
        if rounded >= 0. && rounded < n as f32 {
            rounded as u32
        } else {
            n - 1
        }
    };
    let pixel = image.get_pixel(position(image.width(), x), position(image.height(), y));
    pixel.0.map(|c| f32::from(c) * (1. / 255.))
}

fn pixel(key: [u8; 16], x: f32, y: f32) -> Option<[f32; 4]> {
    let key = crate::resources::managed_key(key);
    if !matches!(key.type_id, 0x2f7d_0002 | types::IMAG_PNG | 0x2f7d_0006)
        || !x.is_finite()
        || !y.is_finite()
    {
        return None;
    }
    Some(sample(&load(key)?, x, y))
}

pub(crate) fn pick(key: [u8; 16], x: f32, y: f32) -> *mut c_void {
    pixel(key, x, y).map_or(null_mut(), |rgba| {
        crate::slots::allocate_counted_words(&rgba.map(f32::to_bits)).unwrap_or(null_mut())
    })
}

/// The original return is a caller-owned SAFEARRAY(VT_R4). Mono's counted
/// word layout remains private to the compatibility export above.
pub(crate) fn pick_array(key: [u8; 16], x: f32, y: f32) -> *mut c_void {
    pixel(key, x, y).map_or(null_mut(), |rgba| {
        crate::native::safearray::allocate(&rgba).unwrap_or_else(|error| {
            eprintln!("Cannot return UI pixel: {error:#}");
            null_mut()
        })
    })
}

fn colors(image: &RgbaImage) -> Palette {
    let mut out = [0; SIDE * SIDE];
    for (x, y, pixel) in image.enumerate_pixels().take(SIDE * image.width() as usize) {
        if x < SIDE as u32 {
            let [r, g, b, _] = pixel.0;
            out[y as usize * SIDE + x as usize] = u32::from_be_bytes([255, r, g, b]);
        }
    }
    out
}

fn gradients(base: [u32; SIDE]) -> Palette {
    std::array::from_fn(|i| {
        let [_, r, g, b] = base[i / SIDE].to_be_bytes();
        let factor = (i % SIDE) as u8;
        let shade = |c: u8| c - factor * (c / SIDE as u8);
        u32::from_be_bytes([255, shade(r), shade(g), shade(b)])
    })
}

// The retail color table precedes the UI entry point registry. Locate
// the registry from consecutive API names instead of baking in a palette
// or an image address. Accept exactly one complete, opaque set of rows.
fn base_colors(data: &[u8], names: &ImageSection) -> Option<[u32; SIDE]> {
    let entries = [
        "ScriptCore.UIManager::UIManager_InitUIHierarchyImpl\0",
        "ScriptCore.UIManager::UIManager_InitUserToolHelperImpl\0",
        "ScriptCore.UIManager::UIManager_RegisterCustomControlFactoryImpl\0",
    ];
    let prefix = SIDE * 4;
    let mut hits = (prefix..=data.len().checked_sub(entries.len() * 8)?)
        .step_by(4)
        .filter_map(|i| {
            for (j, name) in entries.iter().enumerate() {
                let offset = word(data, i + 8 * j + 4).checked_sub(names.address)? as usize;
                if !names.bytes.get(offset..)?.starts_with(name.as_bytes()) {
                    return None;
                }
            }
            let palette: [u32; SIDE] = std::array::from_fn(|j| word(data, i - prefix + j * 4));
            palette.iter().all(|p| p >> 24 == 255).then_some(palette)
        });
    let result = hits.next()?;
    hits.next().is_none().then_some(result)
}

fn fallback() -> Result<&'static Palette> {
    static COLORS: OnceLock<Palette> = OnceLock::new();
    if let Some(colors) = COLORS.get() {
        return Ok(colors);
    }
    let mut file = installed_file()?;
    let data = section(&mut file, Section::Data)?;
    let names = section(&mut file, Section::ReadOnly)?;
    let rows = base_colors(&data.bytes, &names).context("missing UI color palette")?;
    Ok(COLORS.get_or_init(|| gradients(rows)))
}

fn read_palette(instance: u64) -> Result<Palette> {
    let key = Tgi {
        type_id: SWATCHES,
        group: 0,
        instance,
    };
    let words = thumbnails::with_bytes(key, |bytes| {
        let data = bytes.get(..SIDE * SIDE * 4).context("short swatch array")?;
        Ok(std::array::from_fn(|i| word(data, i * 4)))
    });
    if let Ok(Some(words)) = words {
        return Ok(words);
    }
    if let Some(image) = load(Tgi {
        type_id: types::IMAG_PNG,
        ..key
    }) {
        return Ok(colors(&image));
    }
    fallback().copied()
}

fn palette_array(palette: Palette) -> Result<*mut c_void> {
    use crate::native::safearray::{allocate, UInt};
    // FieldMarshal specifies VT_UINT, not VT_UI4.
    allocate(&palette.map(UInt))
}

pub(crate) fn swatches_array(instance: u64) -> *mut c_void {
    read_palette(instance)
        .and_then(palette_array)
        .unwrap_or_else(|error| {
            eprintln!("Cannot return UI swatches: {error:#}");
            null_mut()
        })
}

pub(crate) fn swatches(instance: u64) -> *mut c_void {
    read_palette(instance)
        .and_then(|palette| crate::slots::allocate_counted_words(&palette))
        .unwrap_or_else(|_| {
            crate::saved_native_reader::record_unimplemented(
                "UIManager_GetColorPickerSwatchesImpl",
            );
            null_mut()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn original_array_results_preserve_automation_type_and_channel_order() -> Result<()> {
        use crate::native::safearray::{destroy, read, UInt};
        let palette = std::array::from_fn(|index| 0xff00_0000 + index as u32);
        let colors = palette_array(palette)?;
        // SAFETY: Each descriptor is owned by this test, read before destroy.
        let words = unsafe { read::<UInt>(colors) };
        unsafe { destroy(colors) };
        assert_eq!(words, Some(Some(palette.map(UInt).to_vec())));

        let image = RgbaImage::from_pixel(1, 1, image::Rgba([6, 12, 24, 48]));
        let mut data = Cursor::new(Vec::new());
        image.write_to(&mut data, ImageFormat::Png)?;
        let handle = register(data.into_inner());
        assert_ne!(handle, 0);
        let key = crate::resources::managed_key_bytes(Some(owned_key(handle)));
        let result = pick_array(key, 0., 0.);
        lock(&WINDOWS).release_image(handle);
        assert!(!result.is_null());
        // SAFETY: No image reference is needed after the values are copied.
        let values = unsafe { read::<f32>(result) };
        unsafe { destroy(result) };
        assert_eq!(values, Some(Some(sample(&image, 0., 0.).to_vec())));
        assert!(pick_array(key, 0., 0.).is_null());
        Ok(())
    }

    #[test]
    fn pixels_round_and_clamp_while_swatches_force_opaque_rgb() {
        let image = RgbaImage::from_fn(4, 2, |x, y| image::Rgba([x as u8, y as u8, 100, 51]));
        let pixel = sample(&image, 0.375, 1.);
        assert_eq!(pixel[0].to_bits(), (2f32 / 255.).to_bits());
        assert_eq!(pixel[1], 1. / 255.);
        assert!((pixel[3] - 0.2).abs() < 0.00001);
        assert_eq!(sample(&image, 0.125, 0.)[0], 0.);
        let swatches = colors(&image);
        assert_eq!(swatches[13], 0xff03_0164);
        assert_eq!(swatches[14], 0);
    }

    #[test]
    fn gradients_use_a_channel_step_truncated_once_per_row() {
        let colors = gradients([0xff29_3364; SIDE]);
        assert_eq!(colors[0], 0xff29_3364);
        assert_eq!(colors[9], 0xff05_060a);
        assert_eq!(colors[10], colors[0]);
    }

    #[test]
    fn palette_reader_rejects_incomplete_or_ambiguous_registries() {
        let mut names = ImageSection {
            address: 100,
            bytes: Vec::new(),
        };
        let mut data = vec![255; SIDE * 4];
        for method in [
            "InitUIHierarchyImpl",
            "InitUserToolHelperImpl",
            "RegisterCustomControlFactoryImpl",
        ] {
            data.extend([0; 4]);
            data.extend((names.address + names.bytes.len() as u32).to_le_bytes());
            names
                .bytes
                .extend(format!("ScriptCore.UIManager::UIManager_{method}\0").bytes());
        }
        assert_eq!(base_colors(&data, &names), Some([u32::MAX; SIDE]));
        assert!(base_colors(&data[4..], &names).is_none());
        data.extend_from_within(..);
        assert!(base_colors(&data, &names).is_none());
    }
}
