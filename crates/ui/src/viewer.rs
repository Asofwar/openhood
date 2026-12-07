use egui::{Color32, FontId, Frame, Layout, Margin, RichText, ScrollArea, TextEdit, Ui};

pub(crate) const TEXT: Color32 = Color32::from_rgb(230, 237, 248);
pub(crate) const MUTED: Color32 = Color32::from_rgb(149, 168, 190);
const ACCENT: Color32 = Color32::from_rgb(113, 214, 237);
const PANEL: Color32 = Color32::from_rgb(23, 29, 40);
const BORDER: Color32 = Color32::from_rgb(49, 61, 77);

/// A searchable catalog row with a key accepted by the loader.
pub struct SearchRow {
    pub name: String,
    pub key: String,
    searchable: String,
}

impl SearchRow {
    /// Prepares case-insensitive search strings for the result list.
    pub fn new(name: String, key: String) -> Self {
        let searchable = format!("{name} {key}").to_lowercase();
        Self {
            name,
            key,
            searchable,
        }
    }
}

/// Catalog search controls and current query.
#[derive(Default)]
pub struct SearchPanel {
    pub query: String,
}

impl SearchPanel {
    /// Shows the search field and catalog matches. Enter opens the first match or the typed TGI.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rows: &[SearchRow],
        active: Option<&str>,
    ) -> Option<String> {
        ui.label(RichText::new("Catalog").size(20.).strong().color(TEXT));
        ui.add_space(10.);
        let search = ui.add(
            TextEdit::singleline(&mut self.query)
                .hint_text("Search name or TGI")
                .desired_width(f32::INFINITY),
        );
        let query = self.query.trim().to_lowercase();
        let filtered: Vec<_> = rows
            .iter()
            .filter(|row| row.searchable.contains(&query))
            .collect();
        let mut open = None;
        let has_tgi = query.matches(':').count() == 2;
        if (search.has_focus() || search.lost_focus())
            && ui.input(|input| input.key_pressed(egui::Key::Enter))
        {
            if has_tgi {
                open = Some(query.clone());
            } else if !query.is_empty() {
                open = filtered.first().map(|row| row.key.clone());
            }
        }
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} objects", filtered.len()))
                    .small()
                    .color(MUTED),
            );
            if has_tgi && ui.small_button("Open TGI").clicked() {
                open = Some(query.clone());
            }
        });
        ui.separator();
        ScrollArea::vertical().auto_shrink([false; 2]).show_rows(
            ui,
            42.,
            filtered.len(),
            |ui, range| {
                for &row in &filtered[range] {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 42.),
                        egui::Sense::click(),
                    );
                    let selected = active == Some(row.key.as_str());
                    if selected || response.hovered() {
                        let tint = if selected {
                            Color32::from_rgb(31, 59, 72)
                        } else {
                            Color32::from_rgb(34, 43, 57)
                        };
                        ui.painter().rect_filled(rect, 5., tint);
                    }
                    let name = if row.name.is_empty() {
                        "Unnamed object"
                    } else {
                        &row.name
                    };
                    let wrap = rect.width() - 16.;
                    let painter = ui.painter().with_clip_rect(rect);
                    let galley = painter.layout(
                        name.into(),
                        FontId::proportional(14.),
                        if selected { ACCENT } else { TEXT },
                        wrap,
                    );
                    painter.galley(rect.left_top() + egui::vec2(8., 4.), galley, TEXT);
                    painter.text(
                        rect.left_top() + egui::vec2(8., 23.),
                        egui::Align2::LEFT_TOP,
                        &row.key,
                        FontId::monospace(10.),
                        MUTED,
                    );
                    if response.on_hover_text(name).clicked() {
                        open = Some(row.key.clone());
                    }
                }
            },
        );
        open
    }
}

/// Metadata for the currently selected detail level.
pub struct Details<'a> {
    pub name: &'a str,
    pub model: &'a str,
    pub vertices: usize,
    pub triangles: usize,
    pub textures: &'a [String],
    pub lods: &'a [String],
}

/// Draws the model properties and presents LOD and wireframe controls.
pub fn properties(ui: &mut Ui, details: &Details<'_>, lod: &mut usize, wire: &mut bool) {
    ui.label(RichText::new("Model").size(20.).strong().color(TEXT));
    ui.add_space(10.);
    ui.label(RichText::new(details.name).strong().size(16.));
    ui.label(
        RichText::new(details.model)
            .monospace()
            .small()
            .color(MUTED),
    );
    ui.add_space(14.);
    egui::Grid::new("preview-counts")
        .num_columns(2)
        .spacing([14., 7.])
        .show(ui, |ui| {
            for (name, value) in [
                ("Vertices", details.vertices),
                ("Triangles", details.triangles),
                ("Diffuse textures", details.textures.len()),
            ] {
                ui.label(RichText::new(name).color(MUTED));
                ui.label(RichText::new(value.to_string()).monospace());
                ui.end_row();
            }
        });
    ui.add_space(14.);
    ui.separator();
    ui.add_space(6.);
    egui::ComboBox::from_id_salt("preview-lod")
        .selected_text(&details.lods[*lod])
        .show_ui(ui, |ui| {
            for (index, label) in details.lods.iter().enumerate() {
                ui.selectable_value(lod, index, label);
            }
        });
    ui.checkbox(wire, "Wireframe");
    if !details.textures.is_empty() {
        ui.add_space(12.);
        ScrollArea::vertical().show(ui, |ui| {
            for texture in details.textures {
                ui.label(RichText::new(texture).monospace().small().color(MUTED));
            }
        });
    }
}

/// Draws the window header and clears the camera when the reset button is used.
pub fn header(ui: &mut Ui, ready: bool) -> bool {
    header_for(ui, "Model viewer", ready)
}

/// Shows the shared viewer header with a mode label.
pub fn header_for(ui: &mut Ui, mode: &str, ready: bool) -> bool {
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("OpenHood").size(19.).strong().color(ACCENT));
        ui.separator();
        ui.label(RichText::new(mode).size(15.).color(TEXT));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            reset = ui
                .add_enabled(ready, egui::Button::new("Reset camera"))
                .clicked();
        });
    });
    reset
}

/// Returns the frame of a viewport sidebar or header.
pub fn panel_frame() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(egui::Stroke::new(1., BORDER))
        .inner_margin(Margin::same(14))
}

/// Shows the asset pool's live cache counters below the selected model.
pub fn cache_metrics(
    ui: &mut Ui,
    loads: u64,
    hits: u64,
    evictions: u64,
    resident: usize,
    budget: usize,
) {
    const MIB: f64 = 1024.0 * 1024.0;
    ui.label(RichText::new("Asset cache").strong().color(TEXT));
    egui::Grid::new("asset-cache-counters")
        .num_columns(2)
        .spacing([14., 5.])
        .show(ui, |ui| {
            for (label, value) in [
                ("Loads", loads.to_string()),
                ("Hits", hits.to_string()),
                ("Evictions", evictions.to_string()),
                (
                    "Memory",
                    format!(
                        "{:.2} / {:.0} MiB",
                        resident as f64 / MIB,
                        budget as f64 / MIB
                    ),
                ),
            ] {
                ui.label(RichText::new(label).color(MUTED));
                ui.label(RichText::new(value).monospace());
                ui.end_row();
            }
        });
}

/// Shows progress or load errors in the viewport.
pub fn viewport_message(ui: &mut Ui, message: &str, loading: bool) {
    ui.centered_and_justified(|ui| {
        ui.horizontal(|ui| {
            if loading {
                ui.spinner();
            }
            ui.label(RichText::new(message).size(16.).color(MUTED));
        });
    });
}
