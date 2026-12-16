//! DDS resources for memory pictures in the active save.
mod bc1;
#[cfg(test)]
mod tests;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::types;

use crate::save_resource_scope;

const SIDE: usize = 512;
const GROUP: u32 = 0x0269_d005;

pub(crate) fn is_photo(key: &Tgi) -> bool {
    key.type_id == types::DDS && key.group == GROUP
}

/// World_DeleteTravelDBResource accepts a managed key and returns a one-byte boolean.
pub(crate) fn delete(bytes: [u8; 16]) -> i8 {
    let key = crate::resources::managed_key(bytes);
    if is_photo(&key) || crate::recording::is_video(&key) {
        return i8::from(save_resource_scope::delete_photo(&key));
    }
    if bytes != [0; 16] {
        crate::saved_native_reader::record_initialization_stub("World_DeleteTravelDBResource");
    }
    0
}

/// Publish the completed memory picture and return its exact resource key.
pub(crate) fn store(rgba: &[u8]) -> Result<Tgi> {
    let owner = save_resource_scope::active_package()?.context("no active world for a photo")?;
    store_image(&owner, rgba, [SIDE; 2])
}

pub(crate) fn store_image(
    owner: &std::sync::Arc<oh_dbpf::Package>,
    rgba: &[u8],
    dimensions: [usize; 2],
) -> Result<Tgi> {
    let dds = encode_image(rgba, dimensions)?;
    let key = Tgi {
        type_id: types::DDS,
        group: GROUP,
        instance: counter()?,
    };
    save_resource_scope::add_photo(owner, key, dds)
}

#[allow(unsafe_code)]
pub(crate) fn counter() -> Result<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryPerformanceCounter(value: *mut i64) -> i32;
    }
    let mut ticks = 0;
    // SAFETY: The counter writes one LARGE_INTEGER to the live output slot.
    ensure!(
        unsafe { QueryPerformanceCounter(&mut ticks) } != 0,
        "cannot read the photo counter"
    );
    Ok(ticks as u64)
}

/// A full mip chain in the legacy DDS header, without a DX10 extension.
#[cfg(test)]
fn encode(rgba: &[u8]) -> Result<Vec<u8>> {
    encode_image(rgba, [SIDE; 2])
}

fn encode_image(rgba: &[u8], [width, height]: [usize; 2]) -> Result<Vec<u8>> {
    ensure!(
        matches!(width, 256 | 512)
            && matches!(height, 256 | 512)
            && rgba.len() == width * height * 4,
        "invalid scene picture"
    );
    let levels = width.max(height).ilog2() + 1;
    let mut header = [0u32; 32];
    header[0] = u32::from_le_bytes(*b"DDS ");
    header[1] = 124;
    header[2] = 0x000a_1007; // Required fields, linear size and mip count
    header[3] = height as u32;
    header[4] = width as u32;
    header[5] = (width * height / 2) as u32;
    header[6] = 1;
    header[7] = levels;
    header[19] = 32;
    header[20] = 4; // DDPF_FOURCC
    header[21] = u32::from_le_bytes(*b"DXT1");
    header[27] = 0x0040_1000; // DDSCAPS_TEXTURE | DDSCAPS_MIPMAP
    let mut result = Vec::with_capacity(128 + width * height * 2 / 3 + 32);
    for word in header {
        result.extend(word.to_le_bytes());
    }
    let mut pixels = rgba.to_vec();
    for level in 0..levels {
        let w = (width >> level).max(1);
        let h = (height >> level).max(1);
        for y in (0..h).step_by(4) {
            for x in (0..w).step_by(4) {
                // Partial blocks repeat the last column and row of the image.
                let colors = std::array::from_fn(|i| {
                    let u = (x + i % 4).min(w - 1);
                    let v = (y + i / 4).min(h - 1);
                    let from = (v * w + u) * 4;
                    [pixels[from], pixels[from + 1], pixels[from + 2]]
                });
                result.extend(bc1::block(colors));
            }
        }
        if level + 1 < levels {
            reduce(&mut pixels, w, h);
        }
    }
    Ok(result)
}

/// Reduce in place. Round up horizontal pairs before averaging vertically.
fn reduce(pixels: &mut [u8], width: usize, height: usize) {
    let average = |a: u8, b: u8| (u16::from(a) + u16::from(b)).div_ceil(2) as u8;
    let w = (width / 2).max(1);
    let dx = usize::from(width > 1) * 4;
    let dy = usize::from(height > 1) * 4 * width;
    for y in 0..(height / 2).max(1) {
        for x in 0..w {
            let offset = (y * width + x) * 8;
            let output = (y * w + x) * 4;
            for channel in 0..3 {
                let first = offset + channel;
                let second = first + dy;
                pixels[output + channel] = average(
                    average(pixels[first], pixels[first + dx]),
                    average(pixels[second], pixels[second + dx]),
                );
            }
        }
    }
}
