use egui::{RichText, Slider, Ui};

use crate::viewer::{MUTED, TEXT};

/// Inputs for the current preview. The app owns preset selection and build requests.
pub struct Controls<'a> {
    pub outfit: Option<(&'a [&'a str], &'a mut usize)>,
    pub weights: &'a mut [(String, f32)],
    pub makeup: Option<&'a mut bool>,
}

/// Shows the saved presets and returns a different selection, if requested.
pub fn presets(ui: &mut Ui, labels: &[&str], selected: usize) -> Option<usize> {
    heading(ui, "Presets");
    let mut choice = None;
    for (index, label) in labels.iter().enumerate() {
        if ui.selectable_label(index == selected, *label).clicked() && index != selected {
            choice = Some(index);
        }
    }
    choice
}

/// Draws the editable controls and returns whether the model needs rebuilding.
pub fn edit(ui: &mut Ui, controls: Controls<'_>) -> bool {
    let mut changed = false;
    if let Some((options, selected)) = controls.outfit {
        heading(ui, "Outfit");
        for (index, option) in options.iter().enumerate() {
            changed |= ui.radio_value(selected, index, *option).changed();
        }
    }
    if !controls.weights.is_empty() {
        ui.add_space(12.);
        heading(ui, "Morphs");
        for (label, weight) in controls.weights {
            ui.label(label.as_str());
            changed |= ui
                .add(Slider::new(weight, -1.0..=1.0).fixed_decimals(2))
                .changed();
        }
    }
    if let Some(makeup) = controls.makeup {
        ui.add_space(12.);
        heading(ui, "Materials");
        changed |= ui.checkbox(makeup, "Makeup").changed();
    }
    changed
}

/// Shows completed render state, absent optional parts and assembly diagnostics.
pub fn details(
    ui: &mut Ui,
    parts: &[String],
    status: &str,
    material_status: &str,
    warnings: &[String],
) {
    heading(ui, "Selected parts");
    ui.label(RichText::new(status).color(MUTED));
    for part in parts {
        ui.label(part);
    }
    if !material_status.is_empty() {
        ui.add_space(8.);
        ui.label(RichText::new(material_status).color(MUTED));
    }
    if !warnings.is_empty() {
        ui.add_space(12.);
        heading(ui, "Diagnostics");
        for warning in warnings {
            ui.label(warning);
        }
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(17.).strong().color(TEXT));
    ui.add_space(4.);
}
