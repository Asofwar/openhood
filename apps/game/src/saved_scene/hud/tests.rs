//! Only this synthetic visitor supplies fixture windows. The runtime reads the DLL.

use std::{cell::Cell, ptr};

use eframe::egui::{self, epaint::Shape, Color32, TextureId};
use oh_scriptcore::{
    ui_frame::UiFrameSinkV1,
    ui_image_frame::{UiImageBytesSinkV1, UiImageSinkV1},
};

use super::*;

#[cfg(windows)]
mod native;

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

fn fixture(handle: u32) -> UiWindowV1 {
    UiWindowV1 {
        handle,
        class: 1,
        id: 2,
        flags: 1,
        state: 0,
        corners: [[20., 10.], [100., 10.], [100., 40.], [20., 40.]],
        clip: [25., 10., 90., 40.],
        root_size: [160., 90.],
        size: [80., 30.],
        color: 0x80ff_ffff,
        text: ptr::null(),
        text_len: 0,
        font_id: 1,
        font_pixels: 0.,
        line_spacing: 0.,
        bold: 0,
        italic: 0,
        text_color: u32::MAX,
        text_border: [0.; 4],
        horizontal_align: 1,
        vertical_align: 1,
        word_wrap: 0,
        overflow: 1,
        font_family: ptr::null(),
        font_family_len: 0,
        fill_color: 0,
        local_clip: [5., 0., 70., 30.],
    }
}

const KEY: Key = Key {
    type_id: 0x2f7d_0006,
    group: 3,
    instance: 0xabcd_1234_6789_ffff,
};

extern "system" fn windows(sink: Option<UiFrameSinkV1>, ctx: *mut c_void) -> i32 {
    let Some(sink) = sink else { return -1 };
    let mut first = fixture(10);
    first.fill_color = 0xffff_0000;
    sink(ctx, &first);
    let mut hidden = fixture(11);
    hidden.color = 0;
    sink(ctx, &hidden);
    sink(ctx, &fixture(12));
    3
}

extern "system" fn images(handle: u32, sink: Option<UiImageSinkV1>, ctx: *mut c_void) -> i32 {
    let Some(sink) = sink else { return -1 };
    if handle == 11 {
        return -1;
    }
    let mut layer = UiImageV1 {
        class_id: 0xcf3c_4eae,
        color: u32::MAX,
        key: KEY,
        uv: [0., 0., 1., 1.],
        scale: [1., 1.],
        ..Default::default()
    };
    if handle == 12 {
        layer.thumbnail_state = 3;
        layer.key = Key::default();
        layer.placeholder = KEY;
        layer.color = 0xff00_ff00;
    }
    sink(ctx, &layer);
    1
}

extern "system" fn bytes(
    t: u32,
    g: u32,
    i: u64,
    sink: Option<UiImageBytesSinkV1>,
    ctx: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    if (t, g, i) != (KEY.type_id, KEY.group, KEY.instance) {
        return -1;
    }
    READS.set(READS.get() + 1);
    let mut tga = [0u8; 22];
    tga[2] = 2;
    tga[12] = 1;
    tga[14] = 1;
    tga[16] = 32;
    tga[17] = 40;
    tga[18..].copy_from_slice(&[255, 255, 255, 160]);
    sink(ctx, tga.as_ptr(), tga.len());
    1
}

fn paint(ctx: &egui::Context, layer: &mut Layer) -> Result<egui::FullOutput> {
    let rect = geometry::rect([0., 0., 320., 180.]);
    let input = egui::RawInput {
        screen_rect: Some(rect),
        ..Default::default()
    };
    let mut result = None;
    let mut output = ctx.run_ui(input, |ui| {
        result = Some(
            layer
                .begin_frame(ui, rect, crate::saved_scene::hud::resize_directly)
                .and_then(|_| layer.paint(ui, rect)),
        );
    });
    output.textures_delta.clear();
    result.unwrap()?;
    Ok(output)
}

#[test]
fn bitmap_cursor_tracks_the_viewport_and_releases_the_os_cursor_outside_it() -> Result<()> {
    use oh_scriptcore::ui_frame::UiCursorV1;
    unsafe extern "C" fn pointer(
        x: f32,
        y: f32,
        _: Option<UiFrameSinkV1>,
        _: *mut c_void,
        out: *mut UiCursorV1,
    ) -> i32 {
        if [x, y] != [0.25, 0.5] && [x, y] != [-1., -1.] {
            return -1;
        }
        unsafe {
            out.write(UiCursorV1 {
                id: 0x1002,
                image: KEY,
                hotspot: [3, 2],
                window: 0,
            })
        };
        0
    }
    READS.set(0);
    let source = || Source {
        pointer: Some(pointer),
        bytes,
        ..Source::empty_fixture()
    };
    assert!(Layer::for_window(source(), false).source.pointer.is_none());
    let mut layer = Layer::for_window(source(), true);
    let ctx = egui::Context::default();
    let mut render = |pos: egui::Pos2| -> Result<_> {
        let mut result = None;
        let input = egui::RawInput {
            screen_rect: Some(geometry::rect([0., 0., 400., 200.])),
            events: vec![egui::Event::PointerMoved(pos)],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            result = Some(layer.paint(ui, geometry::rect([20., 10., 340., 190.])));
        });
        output.textures_delta.clear();
        result.unwrap()?;
        Ok(output)
    };
    for _ in 0..2 {
        let output = render(egui::pos2(100., 100.))?;
        assert_eq!(output.platform_output.cursor_icon, egui::CursorIcon::None);
        let mesh = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Mesh(m) => Some(m),
                _ => None,
            })
            .context("missing cursor bitmap")?;
        assert_eq!(mesh.vertices[0].pos, egui::pos2(97., 98.));
    }
    assert_eq!(READS.get(), 1);
    let output = render(egui::pos2(5., 5.))?;
    assert_eq!(
        output.platform_output.cursor_icon,
        egui::CursorIcon::Default
    );
    assert!(layer.textures.is_empty());
    Ok(())
}

#[test]
fn window_order_clip_and_resource_lifetime_follow_the_bridge() -> Result<()> {
    READS.set(0);
    let mut layer = Layer::new(Source {
        windows,
        images,
        bytes,
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let output = paint(&ctx, &mut layer)?;
        let mut meshes = Vec::new();
        for shape in &output.shapes {
            if let Shape::Mesh(mesh) = &shape.shape {
                assert_eq!(shape.clip_rect, geometry::rect([50., 20., 180., 80.]));
                meshes.push(mesh);
            }
        }
        assert_eq!(meshes.len(), 3);
        assert_eq!(meshes[0].texture_id, TextureId::default());
        assert_eq!(
            meshes[0].vertices[0].color,
            Color32::from_rgba_unmultiplied(255, 0, 0, 128)
        );
        assert_eq!(meshes[1].vertices[0].pos, egui::pos2(50., 20.));
        assert_eq!(meshes[1].vertices[0].uv.x, 5. / 80.);
        assert_eq!(
            meshes[2].vertices[0].color,
            Color32::from_rgba_unmultiplied(0, 255, 0, 128)
        );
        assert_eq!(meshes[1].texture_id, meshes[2].texture_id);
        assert_ne!(meshes[1].texture_id, TextureId::default());
        assert_eq!(layer.last.unwrap().images, 2);
        assert_eq!(layer.last.unwrap().pending, 0);
        assert_eq!(layer.last.unwrap().needs_render, 1);
        assert_eq!(READS.get(), 1);
    }
    layer.source = Source::empty_fixture();
    let _ = paint(&ctx, &mut layer)?;
    assert!(layer.textures.is_empty());
    assert_eq!(layer.last.unwrap().windows, 0);
    Ok(())
}

#[test]
fn a_repaint_during_a_step_shows_the_last_hud_without_calling_the_bridge() -> Result<()> {
    thread_local! {
        static VISITS: Cell<usize> = const { Cell::new(0) };
        static TAKES: Cell<usize> = const { Cell::new(0) };
    }
    extern "system" fn counted(sink: Option<UiFrameSinkV1>, ctx: *mut c_void) -> i32 {
        VISITS.set(VISITS.get() + 1);
        windows(sink, ctx)
    }
    unsafe extern "C" fn take(_: *mut [i32; 2]) -> i32 {
        TAKES.set(TAKES.get() + 1);
        0
    }
    READS.set(0);
    let mut layer = Layer::new(Source {
        windows: counted,
        images,
        bytes,
        take_cursor: Some(take),
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    let rect = geometry::rect([0., 0., 320., 180.]);
    let frame = |live: bool, layer: &mut Layer| -> Result<egui::FullOutput> {
        let input = egui::RawInput {
            screen_rect: Some(rect),
            ..Default::default()
        };
        let mut result = None;
        let mut output = ctx.run_ui(input, |ui| {
            result = Some(if live {
                layer.paint(ui, rect)
            } else {
                layer.repaint(ui, rect)
            });
        });
        output.textures_delta.clear();
        result.unwrap()?;
        Ok(output)
    };
    let live = frame(true, &mut layer)?;
    assert_eq!((VISITS.get(), TAKES.get(), READS.get()), (1, 1, 1));
    assert!(!live.shapes.is_empty());
    for _ in 0..3 {
        let replay = frame(false, &mut layer)?;
        assert_eq!(replay.shapes, live.shapes);
    }
    assert_eq!((VISITS.get(), TAKES.get(), READS.get()), (1, 1, 1));
    assert_eq!(
        layer.textures.len(),
        1,
        "a replay must keep its textures alive"
    );
    Ok(())
}

#[test]
fn missing_masks_and_unbuilt_thumbnails_do_not_draw_unmasked_or_stale_images() -> Result<()> {
    extern "system" fn layers(handle: u32, sink: Option<UiImageSinkV1>, ctx: *mut c_void) -> i32 {
        let Some(sink) = sink else { return -1 };
        let mut layer = UiImageV1 {
            key: KEY,
            color: u32::MAX,
            ..Default::default()
        };
        if handle == 10 {
            layer.mask = Key { instance: 3, ..KEY };
            sink(ctx, &layer);
            1
        } else {
            for state in [1, 3, 4] {
                layer.thumbnail_state = state;
                sink(ctx, &layer);
            }
            3
        }
    }
    extern "system" fn missing_mask(
        t: u32,
        g: u32,
        i: u64,
        sink: Option<UiImageBytesSinkV1>,
        ctx: *mut c_void,
    ) -> i32 {
        if i == 3 {
            0
        } else {
            bytes(t, g, i, sink, ctx)
        }
    }
    READS.set(0);
    let mut layer = Layer::new(Source {
        windows,
        images: layers,
        bytes: missing_mask,
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let _ = paint(&ctx, &mut layer)?;
        let counts = layer.last.unwrap();
        assert_eq!((counts.images, counts.absent), (0, 1));
        assert_eq!(
            (counts.pending, counts.needs_render, counts.failed),
            (1, 1, 1)
        );
    }
    assert_eq!(READS.get(), 1);
    Ok(())
}

#[test]
fn corrupted_window_and_image_snapshots_do_not_reuse_previous_content() {
    extern "system" fn incomplete(_: Option<UiFrameSinkV1>, _: *mut c_void) -> i32 {
        1
    }
    let mut layer = Layer::new(Source::empty_fixture());
    layer.source.windows = incomplete;
    let ctx = egui::Context::default();
    assert!(paint(&ctx, &mut layer).is_err());
    layer.source.windows = windows;
    assert!(paint(&ctx, &mut layer).is_err());
    layer.source.images = images;
    assert!(paint(&ctx, &mut layer).is_err());
}

#[test]
fn text_uses_the_published_metrics_and_is_transformed_with_the_window() -> Result<()> {
    extern "system" fn labels(sink: Option<UiFrameSinkV1>, ctx: *mut c_void) -> i32 {
        let Some(sink) = sink else { return -1 };
        let mut label = fixture(21);
        let text = "Abc";
        label.text = text.as_ptr();
        label.text_len = text.len();
        label.font_pixels = 12.;
        label.line_spacing = 14.;
        sink(ctx, &label);
        label.font_pixels = 0.;
        sink(ctx, &label);
        2
    }
    extern "system" fn empty(_: u32, _: Option<UiImageSinkV1>, _: *mut c_void) -> i32 {
        0
    }
    let mut layer = Layer::new(Source {
        windows: labels,
        images: empty,
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    let mut output = paint(&ctx, &mut layer)?;
    let bounds = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.mesh_bounds),
            _ => None,
        })
        .unwrap();
    assert!(bounds.is_positive());
    assert!((bounds.center().x - 120.).abs() < 4.);
    assert!((bounds.center().y - 50.).abs() < 8.);
    assert_eq!(layer.last.unwrap().text, 1);
    assert_eq!(layer.last.unwrap().unresolved_text, 1);
    assert!(!ctx
        .tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point)
        .is_empty());
    Ok(())
}

/// The radio buttons of the purchase dialog are 22 units wide and start their
/// captions at 28.
#[test]
fn a_caption_that_may_overflow_is_drawn_beside_its_narrow_button() -> Result<()> {
    extern "system" fn radio(sink: Option<UiFrameSinkV1>, ctx: *mut c_void) -> i32 {
        let Some(sink) = sink else { return -1 };
        for overflow in [0, 1, 2] {
            let text = "Unfurnished";
            let mut value = fixture(1);
            value.size = [22.; 2];
            value.corners = [[20., 20.], [42., 20.], [42., 42.], [20., 42.]];
            value.text = text.as_ptr();
            value.text_len = text.len();
            value.font_pixels = 14.;
            value.line_spacing = 16.;
            value.text_color = u32::MAX;
            value.text_border = [28., 0., 0., 0.];
            value.horizontal_align = 4;
            value.overflow = overflow;
            value.clip = [0., 0., 160., 90.];
            sink(ctx, &value);
        }
        3
    }
    extern "system" fn empty(_: u32, _: Option<UiImageSinkV1>, _: *mut c_void) -> i32 {
        0
    }
    let mut layer = Layer::new(Source {
        windows: radio,
        images: empty,
        ..Source::empty_fixture()
    });
    let output = paint(&egui::Context::default(), &mut layer)?;
    let drawn: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(text) => Some((text.galley.mesh_bounds, shape.clip_rect)),
            _ => None,
        })
        .collect();
    // A clipped or shortened caption has no room at all.
    let [(bounds, clip)] = drawn[..] else {
        panic!("{} captions", drawn.len());
    };
    // The picture is twice as large as the layout.
    assert!((bounds.left() - 96.).abs() < 3., "{bounds:?}");
    assert!(bounds.width() > 100., "{bounds:?}");
    assert!((bounds.center().y - 62.).abs() < 6., "{bounds:?}");
    assert!(clip.contains_rect(bounds), "{clip:?}");
    Ok(())
}

#[test]
fn packaged_styles_share_faces_and_keep_the_fallback_order() -> Result<()> {
    use egui::FontFamily;
    use oh_scriptcore::ui_frame::UiFontSinkV1;

    extern "system" fn font(id: u32, sink: Option<UiFontSinkV1>, ctx: *mut c_void) -> i32 {
        if let Some(sink) = sink {
            READS.set(READS.get() + 1);
            let defs = egui::FontDefinitions::default();
            for family in [FontFamily::Monospace, FontFamily::Proportional] {
                let bytes = defs.font_data[&defs.families[&family][0]].bytes();
                sink(ctx, bytes.as_ptr(), bytes.len());
            }
        }
        match id {
            1 => 2,
            2 => 1,
            _ => -1,
        }
    }
    extern "system" fn labels(sink: Option<UiFrameSinkV1>, ctx: *mut c_void) -> i32 {
        let Some(sink) = sink else { return -1 };
        let text = "Abc";
        let name = "OpenHood Test";
        let mut label = fixture(21);
        label.text = text.as_ptr();
        label.text_len = text.len();
        label.font_family = name.as_ptr();
        label.font_family_len = name.len();
        label.font_pixels = 12.;
        sink(ctx, &label);
        label.font_id = 2;
        label.bold = 1;
        sink(ctx, &label);
        2
    }
    extern "system" fn empty(_: u32, _: Option<UiImageSinkV1>, _: *mut c_void) -> i32 {
        0
    }
    READS.set(0);
    let mut layer = Layer::new(Source {
        windows: labels,
        font: Some(font),
        images: empty,
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    let _ = paint(&ctx, &mut layer)?;
    let output = paint(&ctx, &mut layer)?;
    let families = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(text) => Some(text.galley.job.sections[0].format.font_id.family.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(READS.get(), 1);
    assert_eq!(families.len(), 2);
    ctx.fonts(|fonts| {
        let definitions = fonts.definitions();
        assert_eq!(
            definitions.families[&families[0]],
            ["HUD package 2", "HUD package 1"]
        );
        assert_eq!(
            definitions.families[&families[1]],
            ["HUD package 1", "HUD package 2"]
        );
    });
    Ok(())
}

#[test]
#[cfg(windows)]
#[ignore = "requires the Arial family installed on Windows"]
fn renders_the_requested_system_face_after_registration() -> Result<()> {
    extern "system" fn labels(sink: Option<UiFrameSinkV1>, ctx: *mut c_void) -> i32 {
        let Some(sink) = sink else { return -1 };
        let mut label = fixture(21);
        let text = "Текст";
        let name = "Arial";
        label.text = text.as_ptr();
        label.text_len = text.len();
        label.font_family = name.as_ptr();
        label.font_family_len = name.len();
        label.font_pixels = 12.;
        label.line_spacing = 14.;
        label.bold = 1;
        label.italic = 1;
        sink(ctx, &label);
        1
    }
    extern "system" fn empty(_: u32, _: Option<UiImageSinkV1>, _: *mut c_void) -> i32 {
        0
    }
    let mut layer = Layer::new(Source {
        windows: labels,
        images: empty,
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    let _ = paint(&ctx, &mut layer)?;
    let output = paint(&ctx, &mut layer)?;
    let galley = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Text(text) => Some(&text.galley),
            _ => None,
        })
        .context("missing text geometry")?;
    assert_eq!(
        galley.job.sections[0].format.font_id.family,
        egui::FontFamily::Name("HUD Arial true true".into())
    );
    assert!(galley.mesh_bounds.is_positive());
    assert!(!ctx
        .tessellate(output.shapes, output.pixels_per_point)
        .is_empty());
    Ok(())
}

#[test]
#[ignore = "requires a wgpu adapter, renders only synthetic controls into an offscreen texture"]
fn composited_pixels_match_the_published_paint_order_and_clip() -> Result<()> {
    check_composite(false)?;
    check_composite(true)
}

fn check_composite(with_head: bool) -> Result<()> {
    use eframe::egui_wgpu::{Renderer, ScreenDescriptor};
    use oh_render::preview::{wgpu, RenderTarget};

    let scene = super::super::SavedSceneRenderer::open()?;
    let (device, queue) = (&scene.device, &scene.queue);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut renderer = Renderer::new(device, wgpu::TextureFormat::Rgba8Unorm, Default::default());
    let target = RenderTarget::new(device, [320, 180]);
    let screen = ScreenDescriptor {
        size_in_pixels: target.size,
        pixels_per_point: 1.,
    };
    let mut layer = Layer::new(Source {
        windows,
        images,
        bytes,
        ..Source::empty_fixture()
    });
    if with_head {
        let head = RenderTarget::new(device, [2, 2]);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &head.color,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        queue.submit([encoder.finish()]);
        let heads = [(10, head.color)].into();
        layer.heads.update(device, &mut renderer, &heads);
        let id = layer.heads.id(10).unwrap();
        assert!(renderer.texture(&id).is_some());
        layer.heads.update(device, &mut renderer, &heads);
        assert_eq!(layer.heads.id(10), Some(id));
    }
    let ctx = egui::Context::default();
    let rect = geometry::rect([0., 0., 320., 180.]);
    let input = egui::RawInput {
        screen_rect: Some(rect),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| layer.paint(ui, rect).unwrap());
    let meshes = ctx.tessellate(output.shapes, 1.);
    for (id, deltas) in output.textures_delta.set.drain() {
        for delta in deltas {
            renderer.update_texture(device, queue, id, &delta);
        }
    }
    output.textures_delta.clear();
    let mut encoder = device.create_command_encoder(&Default::default());
    let commands = renderer.update_buffers(device, queue, &mut encoder, &meshes, &screen);
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), &meshes, &screen);
    }
    // Copy just one scanline. No application frames are read back by the live path.
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("HUD test scanline"),
        size: 320 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut source = target.color.texture().as_image_copy();
    source.origin.y = 40;
    encoder.copy_texture_to_buffer(
        source,
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: Default::default(),
        },
        wgpu::Extent3d {
            width: 320,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(commands.into_iter().chain([encoder.finish()]));
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    super::super::finish_gpu_work(device, validation)?;
    rx.recv_timeout(std::time::Duration::from_secs(3))??;
    let pixels = buffer.slice(..).get_mapped_range()?;
    let (pixels, _) = pixels.as_chunks::<4>();
    assert_eq!(pixels[49], [0, 0, 255, 255]);
    assert_eq!(pixels[180], [0, 0, 255, 255]);
    for x in [50, 100, 179] {
        // A private scene replaces both the red fill and the regular image
        // of the first control. The translucent green overlay stays on top.
        let expected = if with_head {
            [88u8, 80, 87, 255]
        } else {
            [115, 135, 115, 255]
        };
        let pixel = pixels[x];
        assert!(
            pixel
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 3),
            "{x}: {pixel:?}"
        );
    }
    if let Some(id) = layer.heads.id(10) {
        layer
            .heads
            .update(device, &mut renderer, &Default::default());
        assert!(renderer.texture(&id).is_none());
        assert!(layer.heads.id(10).is_none());
    }
    Ok(())
}

#[test]
fn generated_portraits_share_pixels_across_masks_and_outlive_the_model() -> Result<()> {
    use super::super::sims::portrait::ModelId;
    use oh_scriptcore::ui_image_frame::PRIVATE_THUMBNAIL;
    let mut cache = portraits::Cache::default();
    let outfit = oh_dbpf::Tgi {
        type_id: oh_formats::types::SIMO,
        group: 3,
        instance: 5,
    };
    let model = ModelId {
        handle: 9,
        guid: 12,
        outfit,
    };
    let mut image = UiImageV1 {
        image: 17,
        world: 1,
        template: 12,
        pose: 1,
        age_gender: 0x2110,
        key: Key {
            type_id: 0x0580_a2cc,
            group: 1,
            instance: 5,
        },
        source: Key {
            type_id: outfit.type_id,
            group: 3,
            instance: 5,
        },
        thumbnail_state: 3,
        extent: [2; 2],
        ..Default::default()
    };
    let source = Source {
        bytes,
        ..Source::empty_fixture()
    };
    let ctx = egui::Context::default();
    let renders = Cell::new(0);
    READS.set(0);
    let mut result = None;
    let mut output = ctx.run_ui(Default::default(), |ui| {
        result = Some((|| -> Result<()> {
            let get = |cache: &mut portraits::Cache, image: &UiImageV1| {
                cache.texture(image, ui.painter(), &source, 1024, |_| {
                    renders.set(renders.get() + 1);
                    Ok(vec![255; 16])
                })
            };
            assert!(matches!(
                get(&mut cache, &image)?,
                portraits::State::Unresolved
            ));
            cache.models.push(model);
            let id = |state| match state {
                portraits::State::Ready(texture) => texture.id(),
                _ => panic!("missing generated portrait"),
            };
            let original = id(get(&mut cache, &image)?);
            image.mask = KEY;
            let masked = id(get(&mut cache, &image)?);
            assert_ne!(original, masked);
            cache.finish_frame();
            image.image += 1;
            assert_eq!(id(get(&mut cache, &image)?), masked);
            assert_eq!(READS.get(), 1);
            assert_eq!(renders.get(), 1);
            image.flags = PRIVATE_THUMBNAIL;
            assert_ne!(id(get(&mut cache, &image)?), masked);
            image.image += 1;
            let private = id(get(&mut cache, &image)?);
            assert_eq!(id(get(&mut cache, &image)?), private);
            assert_eq!(renders.get(), 3);
            image.flags = 0;
            cache.models[0].handle += 1;
            assert_ne!(id(get(&mut cache, &image)?), masked);
            cache.finish_frame();
            cache.finish_frame();
            let _ = get(&mut cache, &image)?;
            assert_eq!(renders.get(), 4);
            // The Sim changes clothes while the image is out of sight.
            cache.models[0].outfit.instance = 6;
            cache.finish_frame();
            cache.finish_frame();
            let _ = id(get(&mut cache, &image)?);
            image.image += 1;
            assert!(matches!(
                get(&mut cache, &image)?,
                portraits::State::Unresolved
            ));
            assert_eq!(renders.get(), 4);
            // Only the latest images keep a picture that nobody sees.
            cache.models[0].outfit.instance = 5;
            for _ in 0..80 {
                image.image += 1;
                image.pose = 1 + image.image as i32 % 5;
                let _ = get(&mut cache, &image)?;
                cache.finish_frame();
            }
            assert!(cache.shown.len() <= 64);
            Ok(())
        })());
    });
    output.textures_delta.clear();
    result.unwrap()
}
