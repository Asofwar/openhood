//! The simulation lends its outfit bytes only for this callback. Give the
//! scene worker its own copy and encode the reply outside the render thread.
mod effects;
pub(super) use effects::Filters;

use super::{
    sims::portrait::{Packed, Painted, Studio},
    SceneRequest, REQUESTS,
};
use anyhow::{ensure, Context, Result};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use oh_scriptcore::thumbnail_frame::PortraitV1;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc},
};

pub(super) struct Request {
    pub frame: PortraitV1,
    pub bytes: Vec<u8>,
    pub model: Option<Packed>,
}

/// What belongs to one GPU device, by the number of devices before it.
pub(super) struct Bound<T> {
    pub devices: u32,
    pub item: T,
}

/// Composing the maps takes most of the time of a portrait. The renderer lends
/// its device for it, draws frames meanwhile and then only draws the model.
/// After a loss of the device all of it begins again.
fn paint<S, P>(
    mut studio: impl FnMut() -> Result<Bound<S>>,
    paint: impl Fn(S) -> Result<P>,
    mut draw: impl FnMut(Bound<P>) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let mut lent = studio()?;
    loop {
        let devices = lent.devices;
        let drawn = paint(lent.item).and_then(|item| draw(Bound { devices, item }));
        let Err(error) = drawn else { return drawn };
        lent = studio()?;
        if lent.devices == devices {
            return Err(error);
        }
    }
}

fn submit(request: Request) -> Result<Vec<u8>> {
    let [width, height] = request.frame.extent;
    ensure!(
        (1..=512).contains(&width) && (1..=512).contains(&height),
        "invalid portrait dimensions"
    );
    let sender = REQUESTS
        .lock()
        .ok()
        .and_then(|active| active.as_ref().map(|r| r.sender.clone()))
        .context("saved renderer unavailable for a portrait")?;
    let request = Arc::new(request);
    let studio = || {
        let (reply, result) = mpsc::channel();
        sender
            .send(SceneRequest::PortraitStudio(Arc::clone(&request), reply).patient())
            .context("ask for a portrait studio")?;
        result.recv().context("receive a portrait studio")?
    };
    let draw = |painted: Bound<Painted>| {
        let (reply, result) = mpsc::channel();
        let painted = Box::new(painted);
        sender
            .send(SceneRequest::ExportPortrait(Arc::clone(&request), painted, reply).patient())
            .context("submit outfit portrait")?;
        result.recv().context("receive outfit portrait")?
    };
    let pixels = paint(
        studio,
        |studio: Studio| studio.paint(request.model.as_ref()),
        draw,
    )?;
    ensure!(
        pixels.len() == (width * height * 4) as usize,
        "portrait size mismatch"
    );
    let mut data = Vec::new();
    PngEncoder::new(&mut data).write_image(&pixels, width, height, ExtendedColorType::Rgba8)?;
    Ok(data)
}

/// # Safety
/// The caller owns one readable request, a SIMO of length `length`, and a
/// writable output of `capacity` bytes for this call.
pub(super) unsafe extern "system" fn produce(
    frame: *const PortraitV1,
    bytes: *const u8,
    length: usize,
    model: *const oh_scriptcore::sim_frame::SimModelV2,
    png: *mut u8,
    capacity: usize,
) -> usize {
    if frame.is_null()
        || bytes.is_null()
        || length == 0
        || length > isize::MAX as usize
        || png.is_null()
    {
        return 0;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Borrowed inputs are copied before sending the message.
        let frame = unsafe { frame.read_unaligned() };
        let bytes = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
        // SAFETY: A non-null model is borrowed with all arrays from the synchronous visitor.
        let model = if model.is_null() {
            None
        } else {
            Some(unsafe { Packed::capture(&*model)? })
        };
        submit(Request {
            frame,
            bytes,
            model,
        })
    })) {
        Ok(Ok(data)) if data.len() <= capacity => {
            // SAFETY: The checked allocation is separate from the encoder's buffer.
            unsafe { png.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
            data.len()
        }
        Ok(Err(error)) => {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "Outfit portrait failed: {error:#}"
            );
            0
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Loses the device in each of the first `lost` drawings. The ninth is no good.
    fn drawn(lost: u32) -> (Result<Vec<u8>>, u32) {
        let (devices, painted) = (Cell::new(0), Cell::new(0));
        let result = paint(
            || {
                Ok(Bound {
                    devices: devices.get(),
                    item: (),
                })
            },
            |()| {
                painted.set(painted.get() + 1);
                Ok(())
            },
            |bound| {
                assert_eq!(bound.devices, devices.get());
                if devices.get() < lost {
                    devices.set(devices.get() + 1);
                }
                ensure!(bound.devices == lost && lost < 9, "no picture");
                Ok(vec![1])
            },
        );
        (result, painted.get())
    }

    #[test]
    fn a_portrait_is_painted_again_on_a_new_device_only() {
        let (picture, painted) = drawn(0);
        assert_eq!((picture.unwrap(), painted), (vec![1], 1));
        let (picture, painted) = drawn(2);
        assert_eq!((picture.unwrap(), painted), (vec![1], 3));
        // A failure on a device that still works is final.
        let (picture, painted) = drawn(9);
        assert!(picture.is_err());
        assert_eq!(painted, 10);
    }
}
