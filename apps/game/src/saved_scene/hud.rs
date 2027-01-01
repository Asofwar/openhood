//! Draw only the live UI windows and resources published by the active script DLL.

use std::{
    collections::HashMap,
    ffi::c_void,
    io::Write,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use eframe::egui::{self, Mesh, Painter, Rect, TextureHandle, TextureOptions};
use oh_scriptcore::{
    ui_frame::{
        CopyUiTextV1, GetUiEditV1, QueueUiKeyV1, QueueUiMouseV1, QueueUiTextV1, ResizeUiV1,
        SetUiEditPlacesV1, TakeCursorPositionV1, UiCursorV1, UiEditV1, UiWindowV1, VisitUiFontV1,
        VisitUiFrameV1, VisitUiPointerFrameV1, COPY_UI_TEXT_SYMBOL_V1, QUEUE_UI_KEY_SYMBOL_V1,
        QUEUE_UI_MOUSE_SYMBOL_V1, QUEUE_UI_TEXT_SYMBOL_V1, RESIZE_UI_SYMBOL_V1,
        TAKE_CURSOR_POSITION_SYMBOL_V1, TEXT_EDIT_CLASS, UI_EDIT_PLACES_SYMBOL_V1,
        UI_EDIT_SYMBOL_V1, UI_FONT_SYMBOL_V1, UI_FRAME_SYMBOL_V1, UI_POINTER_FRAME_SYMBOL_V1,
    },
    ui_image_frame::{UiImageKeyV1 as Key, UiImageV1, VisitUiImageBytesV1, VisitUiImageV1},
};

mod bitmap;
mod cursor;
mod drawable;
mod frame_border;
mod geometry;
mod heads;
mod mouse;
mod portraits;
#[cfg(test)]
mod tests;
mod text;

pub(super) use bitmap::particle_image;
use bitmap::Bitmap;
use geometry::{tint, Plane};

#[derive(Clone)]
pub(super) struct Source {
    resize: ResizeUiV1,
    control: Option<oh_scriptcore::ui_frame::TakeUiControlV1>,
    /// The mode the first window starts with. Width zero is the ordinary window.
    pub(super) start: oh_scriptcore::ui_frame::UiControlV1,
    quits: Option<oh_scriptcore::ui_frame::UiQuitRequestedV1>,
    windows: VisitUiFrameV1,
    font: Option<VisitUiFontV1>,
    pointer: Option<VisitUiPointerFrameV1>,
    queue_mouse: Option<QueueUiMouseV1>,
    queue_key: Option<QueueUiKeyV1>,
    queue_text: Option<QueueUiTextV1>,
    edit: Option<GetUiEditV1>,
    edit_places: Option<SetUiEditPlacesV1>,
    copy_text: Option<CopyUiTextV1>,
    take_cursor: Option<TakeCursorPositionV1>,
    images: VisitUiImageV1,
    bytes: VisitUiImageBytesV1,
    _library: Option<Arc<libloading::Library>>,
}

impl Source {
    pub(super) fn load(library: Arc<libloading::Library>) -> Result<Self> {
        // SAFETY: pin this DLL for the lifetime of all function pointers.
        // Each versioned callback ABI is shared with oh-scriptcore.
        unsafe {
            Ok(Self {
                resize: *library
                    .get::<ResizeUiV1>(RESIZE_UI_SYMBOL_V1)
                    .context("find the live UI client resize callback")?,
                control: Some(
                    *library
                        .get::<oh_scriptcore::ui_frame::TakeUiControlV1>(
                            oh_scriptcore::ui_frame::TAKE_UI_CONTROL_SYMBOL_V1,
                        )
                        .context("find the live UI display request reader")?,
                ),
                start: library
                    .get::<oh_scriptcore::ui_frame::StartDisplayV1>(
                        oh_scriptcore::ui_frame::START_DISPLAY_SYMBOL_V1,
                    )
                    .ok()
                    .map_or_else(Default::default, |start| start()),
                quits: Some(
                    *library
                        .get::<oh_scriptcore::ui_frame::UiQuitRequestedV1>(
                            oh_scriptcore::ui_frame::UI_QUIT_REQUESTED_SYMBOL_V1,
                        )
                        .context("find the live UI quit request reader")?,
                ),
                windows: *library
                    .get::<VisitUiFrameV1>(UI_FRAME_SYMBOL_V1)
                    .context("find the live UI window visitor")?,
                font: library
                    .get::<VisitUiFontV1>(UI_FONT_SYMBOL_V1)
                    .ok()
                    .map(|visit| *visit),
                pointer: Some(
                    *library
                        .get::<VisitUiPointerFrameV1>(UI_POINTER_FRAME_SYMBOL_V1)
                        .context("find the live UI pointer visitor")?,
                ),
                take_cursor: library
                    .get::<TakeCursorPositionV1>(TAKE_CURSOR_POSITION_SYMBOL_V1)
                    .ok()
                    .map(|take| *take),
                queue_mouse: Some(
                    *library
                        .get::<QueueUiMouseV1>(QUEUE_UI_MOUSE_SYMBOL_V1)
                        .context("find the live UI mouse queue")?,
                ),
                queue_key: library
                    .get::<QueueUiKeyV1>(QUEUE_UI_KEY_SYMBOL_V1)
                    .ok()
                    .map(|queue| *queue),
                queue_text: library
                    .get::<QueueUiTextV1>(QUEUE_UI_TEXT_SYMBOL_V1)
                    .ok()
                    .map(|queue| *queue),
                edit: library
                    .get::<GetUiEditV1>(UI_EDIT_SYMBOL_V1)
                    .ok()
                    .map(|read| *read),
                edit_places: library
                    .get::<SetUiEditPlacesV1>(UI_EDIT_PLACES_SYMBOL_V1)
                    .ok()
                    .map(|send| *send),
                copy_text: library
                    .get::<CopyUiTextV1>(COPY_UI_TEXT_SYMBOL_V1)
                    .ok()
                    .map(|copy| *copy),
                images: *library
                    .get::<VisitUiImageV1>(b"oh_visit_ui_image_v1")
                    .context("find the live drawable visitor")?,
                bytes: *library
                    .get::<VisitUiImageBytesV1>(b"oh_visit_ui_image_bytes_v1")
                    .context("find the live UI resource visitor")?,
                _library: Some(library),
            })
        }
    }

    fn decode(&self, key: Key, limit: u32) -> Result<Option<Bitmap>> {
        struct Request {
            kind: u32,
            limit: u32,
            response: Option<Result<Option<Bitmap>>>,
        }
        extern "system" fn receive(context: *mut c_void, pointer: *const u8, size: usize) {
            // SAFETY: the bridge lends one resource for the callback. The context
            // is unique for this call and points to the slot below.
            let request = unsafe { &mut *context.cast::<Request>() };
            request.response = Some(
                catch_unwind(AssertUnwindSafe(|| {
                    ensure!(request.response.is_none(), "duplicate HUD image payload");
                    ensure!(
                        !pointer.is_null() && size > 0 && size <= isize::MAX as usize,
                        "invalid HUD image buffer"
                    );
                    let bytes = unsafe { std::slice::from_raw_parts(pointer, size) };
                    Bitmap::decode(request.kind, bytes, request.limit)
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("HUD image decoder panicked"))),
            );
        }
        let mut request = Request {
            kind: key.type_id,
            limit,
            response: None,
        };
        match (self.bytes)(
            key.type_id,
            key.group,
            key.instance,
            Some(receive),
            (&mut request as *mut Request).cast(),
        ) {
            1 => request.response.context("HUD resource has no payload")?,
            0 if request.response.is_none() => Ok(None),
            _ => anyhow::bail!("cannot read HUD resource {key:?}"),
        }
    }

    fn texture(
        &self,
        painter: &Painter,
        key: Key,
        mask: Key,
        limit: u32,
    ) -> Result<Option<TextureHandle>> {
        let Some(mut bitmap) = self.decode(key, limit)? else {
            return Ok(None);
        };
        if mask != Key::default() {
            let Some(mask) = self.decode(mask, limit)? else {
                return Ok(None);
            };
            bitmap.apply_mask(&mask)?;
        }
        Ok(Some(painter.ctx().load_texture(
            format!(
                "hud-{:08x}-{:08x}-{:016x}",
                key.type_id, key.group, key.instance
            ),
            bitmap.image(),
            TextureOptions::LINEAR,
        )))
    }

    #[cfg(test)]
    pub(super) fn empty_fixture() -> Self {
        use oh_scriptcore::{
            ui_frame::UiFrameSinkV1,
            ui_image_frame::{UiImageBytesSinkV1, UiImageSinkV1},
        };
        extern "system" fn resize(_: u32, _: u32) {}
        extern "system" fn windows(_: Option<UiFrameSinkV1>, _: *mut c_void) -> i32 {
            0
        }
        extern "system" fn images(_: u32, _: Option<UiImageSinkV1>, _: *mut c_void) -> i32 {
            -1
        }
        extern "system" fn bytes(
            _: u32,
            _: u32,
            _: u64,
            _: Option<UiImageBytesSinkV1>,
            _: *mut c_void,
        ) -> i32 {
            -1
        }
        Self {
            resize,
            control: None,
            start: Default::default(),
            quits: None,
            windows,
            font: None,
            pointer: None,
            queue_mouse: None,
            queue_key: None,
            queue_text: None,
            edit: None,
            edit_places: None,
            copy_text: None,
            take_cursor: None,
            images,
            bytes,
            _library: None,
        }
    }

    /// Whether the game quits, asked while nobody sees the window. A new mode
    /// stays with the scripts until a frame takes it: they count the frames
    /// until the window has answered it.
    pub(super) fn quits_unseen(&self) -> bool {
        self.quits.is_some_and(|quits| quits() != 0)
    }

    /// [`Self::empty_fixture`] with requests of the scripts.
    #[cfg(test)]
    pub(super) fn request_fixture(
        control: oh_scriptcore::ui_frame::TakeUiControlV1,
        quits: oh_scriptcore::ui_frame::UiQuitRequestedV1,
        cursor: TakeCursorPositionV1,
    ) -> Self {
        Self {
            control: Some(control),
            quits: Some(quits),
            take_cursor: Some(cursor),
            ..Self::empty_fixture()
        }
    }

    /// [`Self::empty_fixture`] with live input queues.
    #[cfg(test)]
    pub(super) fn input_fixture(mouse: QueueUiMouseV1, key: QueueUiKeyV1) -> Self {
        Self {
            queue_mouse: Some(mouse),
            queue_key: Some(key),
            ..Self::empty_fixture()
        }
    }
}

struct Texture {
    handle: Option<TextureHandle>,
    used: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    windows: usize,
    fills: usize,
    images: usize,
    text: usize,
    unresolved_text: usize,
    absent: usize,
    pending: usize,
    needs_render: usize,
    failed: usize,
}

pub(super) struct Layer {
    source: Source,
    /// The size the game draws in full screen, `None` in a window.
    pub(super) fullscreen_extent: Option<[u32; 2]>,
    /// Gives the window a client size in pixels and a place for it.
    pub(super) place: Option<Box<dyn Fn([u32; 2])>>,
    portraits: portraits::Cache,
    heads: heads::Textures,
    textures: HashMap<(Key, Key), Texture>,
    images: Vec<UiImageV1>,
    fonts: text::Fonts,
    last: Option<Counts>,
    cursor: cursor::State,
    mouse: mouse::State,
    /// The window shapes of the last live paint, shown again while a step runs.
    recorded: Vec<egui::epaint::ClippedShape>,
    /// The cursor descriptor of the last live paint.
    last_cursor: Option<UiCursorV1>,
    /// The client size last passed to `oh_resize_ui_v1`.
    applied: Option<[u32; 2]>,
    /// Input held during a step until the next resize.
    held: Vec<egui::Event>,
}

impl Layer {
    /// [`Source::quits_unseen`] of the window's source.
    pub(super) fn quits_unseen(&self) -> bool {
        self.source.quits_unseen()
    }

    /// Drops a script's cursor move from the time nobody saw the window.
    pub(super) fn drop_cursor_request(&self) {
        if let Some(take) = self.source.take_cursor {
            // SAFETY: the pinned DLL writes at most one pair of client pixels.
            unsafe { take(&mut [0; 2]) };
        }
    }

    /// Resize in physical pixels, accounting for the viewport's scale.
    /// Refresh and fullscreen notifications use the device's actual mode.
    pub(super) fn apply_control(&mut self, ui: &egui::Ui) -> bool {
        let Some(take) = self.source.control else {
            return false;
        };
        let control = take();
        if control.quit != 0 {
            return true;
        }
        let limit = ui.input(|input| input.max_texture_side);
        if [control.width, control.height]
            .iter()
            .all(|&n| n != 0 && n as usize <= limit)
        {
            self.fullscreen_extent =
                (control.fullscreen != 0).then_some([control.width, control.height]);
            if let Some(place) = self.place.as_ref().filter(|_| control.fullscreen == 0) {
                place([control.width, control.height]);
                return false;
            }
            let size = egui::vec2(control.width as f32, control.height as f32)
                / ui.ctx().pixels_per_point();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(control.fullscreen != 0));
            if control.fullscreen == 0 {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }
        }
        false
    }

    /// A borderless window can span the monitor while rendering the game's
    /// chosen pixel dimensions. Paint and hit testing use the same mapping.
    pub(super) fn render_rect(&self, ui: &egui::Ui, viewport: Rect) -> Rect {
        match self.fullscreen_extent {
            Some([w, h]) if ui.input(|input| input.viewport().fullscreen != Some(false)) => {
                let size = egui::vec2(w as f32, h as f32) / ui.ctx().pixels_per_point();
                Rect::from_min_size(viewport.min, size)
            }
            _ => viewport,
        }
    }

    /// The Sims whose portraits the last painted frame had to render.
    pub(super) fn portrait_subjects(&self) -> impl Iterator<Item = u64> + '_ {
        self.portraits.subjects.iter().copied()
    }

    pub(super) fn set_portrait_models(&mut self, models: &[super::sims::portrait::ModelId]) {
        self.portraits.models.clear();
        self.portraits.models.extend_from_slice(models);
    }

    pub(super) fn for_window(mut source: Source, interactive: bool) -> Self {
        if !interactive {
            source.pointer = None;
            source.queue_mouse = None;
            source.queue_key = None;
            source.queue_text = None;
            source.take_cursor = None;
        }
        Self::new(source)
    }

    pub(super) fn new(source: Source) -> Self {
        Self {
            source,
            fullscreen_extent: None,
            place: None,
            portraits: Default::default(),
            heads: Default::default(),
            textures: HashMap::new(),
            images: Vec::new(),
            fonts: Default::default(),
            last: None,
            cursor: Default::default(),
            mouse: Default::default(),
            recorded: Vec::new(),
            last_cursor: None,
            applied: None,
            held: Vec::new(),
        }
    }

    pub(super) fn paint(&mut self, ui: &egui::Ui, viewport: Rect) -> Result<()> {
        self.apply_cursor_request(ui, viewport);
        let layer = ui.layer_id();
        let first = ui
            .ctx()
            .graphics(|g| g.get(layer).map_or(0, |list| list.all_entries().len()));
        let visit = self.source.windows;
        let pointer = self.source.pointer;
        let mut frame = Frame {
            layer: self,
            painter: ui.painter(),
            viewport,
            limit: ui
                .input(|i| i.max_texture_side.try_into())
                .context("invalid HUD texture limit")?,
            counts: Counts::default(),
            result: Ok(()),
        };
        let context = (&mut frame as *mut Frame<'_>).cast();
        let mut cursor = UiCursorV1::default();
        let position = ui.input(|input| input.pointer.hover_pos()).filter(|p| {
            (viewport.left()..viewport.right()).contains(&p.x)
                && (viewport.top()..viewport.bottom()).contains(&p.y)
        });
        let count = if let Some(pointer) = pointer {
            let point = position.map_or(egui::vec2(-1., -1.), |p| {
                (p - viewport.min) / viewport.size()
            });
            // SAFETY: both the descriptor and the frame live until the visitor returns.
            unsafe { pointer(point.x, point.y, Some(window), context, &mut cursor) }
        } else {
            visit(Some(window), context)
        };
        frame.result?;
        let counts = frame.counts;
        ensure!(
            count >= 0,
            "UIManager cannot publish a HUD frame, check the active display area"
        );
        ensure!(
            usize::try_from(count).ok() == Some(counts.windows),
            "incomplete live HUD frame"
        );
        let limit = frame.limit;
        self.recorded = ui.ctx().graphics(|g| {
            g.get(layer).map_or_else(Vec::new, |list| {
                list.all_entries().skip(first).cloned().collect()
            })
        });
        self.last_cursor = pointer.map(|_| cursor);
        if let Some(pos) = position.filter(|_| pointer.is_some()) {
            self.paint_cursor(ui, viewport, pos, cursor, limit)?;
        }
        // Old handles drop when a window disappears or changes its image.
        self.portraits.finish_frame();
        self.fonts.finish_frame();
        self.textures
            .retain(|_, texture| std::mem::take(&mut texture.used));
        if self.last.replace(counts) != Some(counts) {
            writeln!(std::io::stdout().lock(),
                "BOOT_STAGE\tHUD frame ({} windows, {} fills, {} images, {} texts, {} unresolved texts, {} absent, {} pending, {} need rendering, {} failed)",
                counts.windows, counts.fills, counts.images, counts.text, counts.unresolved_text, counts.absent, counts.pending, counts.needs_render, counts.failed)?;
        }
        Ok(())
    }
}

impl Layer {
    /// Shows the last live HUD again without any native call that the
    /// simulation could observe. The cursor follows the pointer; a cursor
    /// drawn by a script window stays where the last live paint put it.
    pub(super) fn repaint(&mut self, ui: &egui::Ui, viewport: Rect) -> Result<()> {
        let layer = ui.layer_id();
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(layer);
            for shape in &self.recorded {
                list.add(shape.clip_rect, shape.shape.clone());
            }
        });
        let position = ui.input(|input| input.pointer.hover_pos()).filter(|p| {
            (viewport.left()..viewport.right()).contains(&p.x)
                && (viewport.top()..viewport.bottom()).contains(&p.y)
        });
        if let (Some(cursor), Some(pos)) = (self.last_cursor, position) {
            let limit = ui
                .input(|i| i.max_texture_side.try_into())
                .context("invalid HUD texture limit")?;
            self.paint_cursor(ui, viewport, pos, cursor, limit)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn resize_directly(resize: ResizeUiV1, [width, height]: [u32; 2]) -> Result<()> {
    resize(width, height);
    Ok(())
}

struct Frame<'a> {
    layer: &'a mut Layer,
    painter: &'a Painter,
    viewport: Rect,
    limit: u32,
    counts: Counts,
    result: Result<()>,
}

extern "system" fn window(context: *mut c_void, pointer: *const UiWindowV1) {
    // SAFETY: the synchronous DLL visitor releases its registry lock before
    // lending one window and its strings, all valid only inside this call.
    let frame = unsafe { &mut *context.cast::<Frame<'_>>() };
    if frame.result.is_ok() {
        frame.result = catch_unwind(AssertUnwindSafe(|| {
            let window = unsafe { pointer.as_ref() }.context("missing HUD window")?;
            frame
                .draw(window)
                .with_context(|| format!("paint UI window {:08X}", window.handle))
        }))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("live HUD painter panicked")));
    }
}

extern "system" fn image(context: *mut c_void, pointer: *const UiImageV1) {
    // SAFETY: Frame::draw supplies the vector, owned by the window thread.
    // An omitted record is detected by the count check after the visit.
    if let Some(image) = unsafe { pointer.as_ref() } {
        unsafe { (*context.cast::<Vec<UiImageV1>>()).push(*image) };
    }
}

impl Frame<'_> {
    fn draw(&mut self, window: &UiWindowV1) -> Result<()> {
        self.counts.windows += 1;
        let Some(mut plane) = Plane::new(
            self.viewport,
            window.root_size,
            window.corners,
            window.size,
            window.clip,
            window.local_clip,
        )?
        else {
            return Ok(());
        };
        if window.color >> 24 == 0 {
            return Ok(());
        }
        if window.flags & 0x400 == 0
            && window.clip == [0., 0., window.root_size[0], window.root_size[1]]
            && window.local_clip == [0., 0., window.size[0], window.size[1]]
        {
            // An unclipped control can have a glow larger than the control itself.
            plane.local_clip = Rect::EVERYTHING;
        }
        let painter = self.painter.with_clip_rect(plane.clip);
        if let Some(texture) = self.layer.heads.id(window.handle) {
            let mut mesh = Mesh::with_texture(texture);
            plane.quad(
                &mut mesh,
                plane.bounds(),
                geometry::rect([0., 0., 1., 1.]),
                tint(u32::MAX, window.color),
            );
            painter.add(mesh);
            self.counts.images += 1;
            return Ok(());
        }
        let fill = tint(window.fill_color, window.color);
        if fill.a() > 0 {
            plane.fill(&painter, fill);
            self.counts.fills += 1;
        }
        self.layer.images.clear();
        let count = (self.layer.source.images)(
            window.handle,
            Some(image),
            (&mut self.layer.images as *mut Vec<_>).cast(),
        );
        ensure!(
            usize::try_from(count).ok() == Some(self.layer.images.len()),
            "incomplete drawable layer list"
        );
        for index in 0..self.layer.images.len() {
            let layer = self.layer.images[index];
            let key = match layer.thumbnail_state {
                0 | 2 => layer.key,
                1 => {
                    self.counts.pending += 1;
                    layer.placeholder
                }
                3 => layer.placeholder,
                4 => {
                    self.counts.failed += 1;
                    layer.placeholder
                }
                other => anyhow::bail!("unknown thumbnail state {other}"),
            };
            if key != Key::default() || layer.thumbnail_state == 3 {
                self.draw_image(&painter, &plane, window.color, &layer, key, false)?;
            } else if layer.class_id == frame_border::CLASS {
                if let Some(mesh) = frame_border::draw(&plane, &layer, window.color) {
                    painter.add(mesh);
                    self.counts.fills += 1;
                }
            } else if layer.class_id == drawable::DIALOG && layer.index == 0 {
                let color = tint(layer.background_color, window.color);
                if color.a() != 0 {
                    plane.fill_area(&painter, drawable::area(&plane, &layer), color);
                    self.counts.fills += 1;
                }
            }
            if layer.glow_mask != Key::default() {
                self.draw_image(
                    &painter,
                    &plane,
                    window.color,
                    &layer,
                    layer.glow_mask,
                    true,
                )?;
            }
        }
        let edit = self.text_field(window);
        if window.text_len > 0 || edit.is_some() {
            if window.font_pixels <= 0. {
                self.counts.unresolved_text += 1;
            } else if self.layer.fonts.draw(
                &painter,
                &plane,
                window,
                edit,
                self.layer.source.font,
            )? {
                self.counts.text += 1;
                if let Some(send) = self.layer.source.edit_places.filter(|_| edit.is_some()) {
                    if let Some(places) = self.layer.fonts.changed_places(window.handle) {
                        let caret = text::caret_width(window.font_pixels);
                        // SAFETY: the DLL copies the places during the call.
                        unsafe { send(window.handle, places.as_ptr(), places.len(), caret) };
                    }
                }
            }
        }
        Ok(())
    }

    /// The caret and the selection of a text field.
    fn text_field(&self, window: &UiWindowV1) -> Option<UiEditV1> {
        let read = self
            .layer
            .source
            .edit
            .filter(|_| window.class == TEXT_EDIT_CLASS)?;
        let mut edit = UiEditV1::default();
        // SAFETY: `edit` is a live local, and the DLL writes one value to it.
        (unsafe { read(window.handle, &mut edit) } == 1).then_some(edit)
    }

    fn draw_image(
        &mut self,
        painter: &Painter,
        plane: &Plane,
        shade: u32,
        layer: &UiImageV1,
        key: Key,
        glow: bool,
    ) -> Result<()> {
        let color = tint(if glow { layer.glow_color } else { layer.color }, shade);
        if color.a() == 0 {
            return Ok(());
        }
        let mask = if glow { Key::default() } else { layer.mask };
        let mut portrait = None;
        if !glow && layer.thumbnail_state == 3 {
            match self.layer.portraits.texture(
                layer,
                painter,
                &self.layer.source,
                self.limit,
                super::render_portrait,
            )? {
                portraits::State::Ready(handle) => portrait = Some(handle),
                portraits::State::Unresolved => self.counts.needs_render += 1,
                portraits::State::MissingMask => {
                    self.counts.absent += 1;
                    return Ok(());
                }
                portraits::State::Failed => self.counts.failed += 1,
            }
        }
        let texture = match portrait.as_ref() {
            Some(handle) => Some(handle),
            None if key == Key::default() => return Ok(()),
            None => self.layer.texture(painter, key, mask, self.limit)?,
        };
        if let Some(handle) = texture {
            let mut paint = drawable::Paint {
                plane,
                color,
                mesh: Mesh::with_texture(handle.id()),
                texture_size: handle.resolution_vec2(),
            };
            paint.draw(layer, glow)?;
            if !paint.mesh.is_empty() {
                painter.add(paint.mesh);
                self.counts.images += 1;
            }
        } else {
            self.counts.absent += 1;
        }
        Ok(())
    }
}

impl Layer {
    fn texture(
        &mut self,
        painter: &Painter,
        key: Key,
        mask: Key,
        limit: u32,
    ) -> Result<Option<&TextureHandle>> {
        let entry = match self.textures.entry((key, mask)) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let handle = self
                    .source
                    .texture(painter, key, mask, limit)
                    .with_context(|| format!("decode HUD image {key:?} with mask {mask:?}"))?;
                entry.insert(Texture { handle, used: true })
            }
        };
        entry.used = true;
        Ok(entry.handle.as_ref())
    }
}
