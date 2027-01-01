//! Puts a window of a chosen size on the work area, as the original does.

/// The outer position and the client size of a window whose client should be
/// `size`. The `frame` counts too: the whole window is cut to the work area
/// (left, top, right, bottom) and centred in it.
fn fit(size: [u32; 2], frame: [u32; 2], work: [i32; 4]) -> ([i32; 2], [u32; 2]) {
    let axis = |n: usize| {
        let room = work[n + 2].saturating_sub(work[n]).max(0);
        let outer = size[n].saturating_add(frame[n]).min(room.unsigned_abs());
        let at = work[n] + (room - outer as i32) / 2;
        (at, outer.saturating_sub(frame[n]).max(1))
    };
    let ((x, width), (y, height)) = (axis(0), axis(1));
    ([x, y], [width, height])
}

/// Gives `window` a client size in pixels and leaves a full screen for it.
/// `ViewportBuilder` and `ViewportCommand` of egui count in points and know no
/// work area.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn in_work_area(window: std::sync::Arc<winit::window::Window>) -> Box<dyn Fn([u32; 2])> {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA},
    };

    Box::new(move |size| {
        // A full screen has no frame to measure.
        window.set_fullscreen(None);
        let mut work = RECT::default();
        // SAFETY: this query writes one RECT, and `work` is valid for it.
        let known = unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, std::ptr::from_mut(&mut work).cast(), 0)
        } != 0;
        let client = if known {
            let (outer, inner) = (window.outer_size(), window.inner_size());
            let frame = [
                outer.width.saturating_sub(inner.width),
                outer.height.saturating_sub(inner.height),
            ];
            let work = [work.left, work.top, work.right, work.bottom];
            let (at, client) = fit(size, frame, work);
            window.set_outer_position(winit::dpi::PhysicalPosition::<i32>::from(at));
            client
        } else {
            size
        };
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::<u32>::from(client));
    })
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn a_window_is_centred_in_the_work_area_and_no_larger() {
        let frame = [16, 39];
        let work = [0, 0, 1920, 1040];
        assert_eq!(fit([1280, 801], frame, work), ([312, 100], [1280, 801]));
        assert_eq!(fit([1920, 800], frame, work), ([0, 100], [1904, 800]));
        assert_eq!(fit([1280, 1080], frame, work), ([312, 0], [1280, 1001]));
        assert_eq!(fit([3840, 2160], frame, work), ([0, 0], [1904, 1001]));
        // The taskbar stands on the left and at the top.
        let work = [100, 40, 1920, 1080];
        assert_eq!(fit([1004, 761], frame, work), ([500, 160], [1004, 761]));
        assert_eq!(fit([1920, 1080], frame, work), ([100, 40], [1804, 1001]));
    }
}
