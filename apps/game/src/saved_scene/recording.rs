//! Make the current GPU scene available on demand. Viewport requests are
//! separate because egui only has the final composited image after paint.
use anyhow::{ensure, Context, Result};
use eframe::egui;
use libloading::Library;
use oh_render::preview::{wgpu, RenderTarget};
use oh_scriptcore::recording_frame::*;
use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Mutex},
};

struct Scene {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: RenderTarget,
}

static SCENE: Mutex<Option<Arc<Scene>>> = Mutex::new(None);

pub(super) fn load_present(library: &Library) -> Result<PresentSceneV1> {
    // SAFETY: the worker is joined before releasing the supplying DLL.
    Ok(*unsafe { library.get::<PresentSceneV1>(PRESENT_SCENE_V1) }
        .context("find the recorder frame notification")?)
}

pub(super) struct Binding(SetSceneReaderV1);

impl Binding {
    pub(super) fn attach(library: &Library) -> Result<Self> {
        // SAFETY: registration outlives the worker and is released before DLL unload.
        let set = *unsafe { library.get::<SetSceneReaderV1>(SET_SCENE_READER_V1) }
            .context("find the scene capture registration")?;
        ensure!(set(Some(read)) == 1, "scene capture registration refused");
        Ok(Self(set))
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        (self.0)(None);
        SCENE.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// Drops the target of a lost device. A target of the next one can equal it.
pub(super) fn forget() {
    SCENE.lock().unwrap_or_else(|e| e.into_inner()).take();
}

pub(super) fn present(
    notify: PresentSceneV1,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &RenderTarget,
    has_ui: bool,
) {
    {
        let mut source = SCENE.lock().unwrap_or_else(|e| e.into_inner());
        if source
            .as_ref()
            .map_or(true, |scene| scene.target.color != target.color)
        {
            *source = Some(Arc::new(Scene {
                device: device.clone(),
                queue: queue.clone(),
                target: target.clone(),
            }));
        }
    }
    notify(u8::from(has_ui));
}

extern "system" fn read(sink: ScenePixelsV1, context: *mut c_void) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(scene) = SCENE.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return 0;
        };
        let [width, height] = scene.target.size;
        let pixels =
            match super::sims::portrait::readback((&scene.device, &scene.queue), &scene.target) {
                Ok(data) => data,
                Err(error) => {
                    eprintln!("Cannot read the current scene: {error:#}");
                    return 0;
                }
            };
        // SAFETY: both pointers are borrowed for this synchronous callback.
        unsafe { sink(context, width, height, pixels.as_ptr(), pixels.len()) }
    }))
    .unwrap_or(0)
}

pub(super) struct Viewport {
    request: RequestViewportV1,
    submit: SubmitViewportV1,
    library: Arc<Library>,
}

impl Viewport {
    pub(super) fn load(library: Arc<Library>) -> Result<Self> {
        // SAFETY: the viewport and each outstanding callback pin this library.
        unsafe {
            Ok(Self {
                request: *library.get::<RequestViewportV1>(REQUEST_VIEWPORT_V1)?,
                submit: *library.get::<SubmitViewportV1>(SUBMIT_VIEWPORT_V1)?,
                library,
            })
        }
    }

    pub(super) fn request(&self, ctx: &egui::Context) {
        let ticket = (self.request)();
        if ticket == 0 {
            return;
        }
        let mut pending = Request {
            ticket,
            submit: self.submit,
            _library: self.library.clone(),
        };
        ctx.request_screenshot(move |image| pending.complete(&image));
    }
}

struct Request {
    ticket: u64,
    submit: SubmitViewportV1,
    _library: Arc<Library>,
}

impl Request {
    fn complete(&mut self, image: &egui::ColorImage) {
        let [width, height] = image.resolution();
        let pixels: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
        // SAFETY: ScriptCore copies this finished RGBA image before returning.
        unsafe {
            (self.submit)(
                self.ticket,
                width as u32,
                height as u32,
                pixels.as_ptr(),
                pixels.len(),
            );
        }
        self.ticket = 0;
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if self.ticket != 0 {
            // SAFETY: null with a zero length cancels a request during window teardown.
            unsafe { (self.submit)(self.ticket, 0, 0, std::ptr::null(), 0) };
        }
    }
}
