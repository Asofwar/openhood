//! Register the local stylesheet once per HUD and reuse its font files across styles.

use std::ffi::c_void;

use anyhow::{ensure, Context as _, Result};
use eframe::egui::{Context, FontData, FontFamily, FontInsert, FontPriority, InsertFontFamily};
use oh_scriptcore::ui_frame::VisitUiFontV1;

#[derive(Default)]
pub(super) struct Faces {
    families: Vec<FontFamily>,
}

impl Faces {
    pub(super) fn resolve(
        &mut self,
        ctx: &Context,
        visit: VisitUiFontV1,
        style: u32,
    ) -> Result<Option<FontFamily>> {
        extern "system" fn receive(context: *mut c_void, data: *const u8, len: usize) {
            // SAFETY: the DLL calls the sink synchronously and each font is
            // borrowed for this call only. Copy the bytes before returning.
            let files = unsafe { &mut *context.cast::<Option<Vec<FontData>>>() };
            if data.is_null() || len == 0 || len > isize::MAX as usize {
                *files = None;
            } else if let Some(files) = files {
                let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                files.push(FontData::from_owned(bytes.to_vec()));
            }
        }

        let mut files = Some(Vec::<FontData>::new());
        let index = visit(
            style,
            self.families.is_empty().then_some(receive),
            (&mut files as *mut Option<Vec<FontData>>).cast(),
        );
        let files = files.context("invalid HUD font file")?;
        if index == 0 && files.is_empty() {
            return Ok(None);
        }
        ensure!(
            index > 0 && index as usize <= self.families.len() + files.len(),
            "invalid HUD font index for style {style}"
        );
        if !files.is_empty() {
            self.register(ctx, files);
        }
        Ok(Some(self.families[index as usize - 1].clone()))
    }

    fn register(&mut self, ctx: &Context, files: Vec<FontData>) {
        let ids: Vec<_> = (1..=files.len())
            .map(|n| format!("HUD package {n}"))
            .collect();
        self.families = ids
            .iter()
            .map(|id| FontFamily::Name(id.clone().into()))
            .collect();
        // Each face heads one family. Missing glyphs use the other faces
        // in declaration order, just like ScriptCore's text measurement.
        for (i, file) in files.into_iter().enumerate() {
            let families = self
                .families
                .iter()
                .enumerate()
                .map(|(j, family)| InsertFontFamily {
                    family: family.clone(),
                    priority: if i == j {
                        FontPriority::Highest
                    } else {
                        FontPriority::Lowest
                    },
                })
                .collect();
            ctx.add_font(FontInsert::new(&ids[i], file, families));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Color32, FontId};
    use oh_dbpf::{Package, Tgi};

    #[test]
    #[ignore = "reads only the Russian HUD face in Game/Bin/UI/UI.package"]
    fn packaged_hud_face_rasterizes_cyrillic() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
        let package = Package::open(std::path::Path::new(&game).join("Game/Bin/UI/UI.package"))?;
        let key = Tgi {
            type_id: 0x062e_9ee0,
            group: 0,
            instance: 0x6240_a2a5_7329_c3aa, // TrebuchetEAbold
        };
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi == key)
            .context("HUD face")?;
        let bytes = package.read(entry)?;
        let ctx = Context::default();
        let mut faces = Faces::default();
        faces.register(&ctx, vec![FontData::from_owned(bytes.into_owned())]);
        let font = FontId::new(32. / 3., faces.families[0].clone());
        let text = "Ёжик Я";
        let mut output = ctx.run_ui(Default::default(), |ui| {
            assert!(ui.fonts_mut(|fonts| fonts.has_glyphs(&font, text)));
            let galley = ui
                .painter()
                .layout_no_wrap(text.into(), font.clone(), Color32::WHITE);
            assert!(galley.mesh_bounds.is_positive());
        });
        output.textures_delta.clear();
        Ok(())
    }
}
