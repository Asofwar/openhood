use super::*;

fn field(text: &str, edit: UiEditV1) -> (Vec<Rect>, Option<Rect>, Vec<Rect>) {
    let mut result = None;
    let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        let font = FontId::new(12., FontFamily::Proportional);
        let job = LayoutJob::simple(text.to_owned(), font, Color32::BLACK, f32::INFINITY);
        let galley = ui.painter().layout_job(job);
        let (selection, caret) = marks(&galley, egui::vec2(4., 5.), edit);
        let rows = galley.rows.iter().map(|row| row.rect()).collect();
        result = Some((selection, caret, rows));
    });
    output.textures_delta.clear();
    result.unwrap()
}

#[test]
fn an_empty_field_has_a_caret_and_text_moves_it() {
    let at = |caret| UiEditV1 {
        caret,
        ..Default::default()
    };
    let empty = field("", at(0)).1.unwrap();
    assert_eq!((empty.min, empty.width()), (egui::pos2(4., 5.), 1.));
    assert!(empty.height() > 0.);
    let end = field("ab", at(2)).1.unwrap();
    assert!(end.min.x > field("ab", at(1)).1.unwrap().min.x);
    assert_eq!(field("ab", at(u32::MAX)).1, None);
}

#[test]
fn a_selection_covers_its_part_of_every_row() {
    let edit = UiEditV1 {
        selection: [1, 6],
        caret: u32::MAX,
        ..Default::default()
    };
    let (selection, _, rows) = field("abc\ndef\nghi", edit);
    assert_eq!(selection.len(), 2);
    assert!(selection[0].min.x > 4. && selection[1].min.x == 4.);
    assert!(selection[0].max.x >= rows[0].max.x + 4.);
    assert!(selection[1].max.x < rows[1].max.x + 4.);
}

#[test]
fn only_selected_characters_change_their_colour() {
    let font = FontId::new(12., FontFamily::Proportional);
    let mut job = LayoutJob::simple("\u{416}abc".to_owned(), font, Color32::BLACK, 90.);
    color_selection(&mut job, [1, 3], Color32::RED);
    let parts: Vec<_> = job
        .sections
        .iter()
        .map(|section| {
            let range = section.byte_range.start.0..section.byte_range.end.0;
            (&job.text[range], section.format.color)
        })
        .collect();
    assert_eq!(
        parts,
        [
            ("\u{416}", Color32::BLACK),
            ("ab", Color32::RED),
            ("c", Color32::BLACK)
        ]
    );
    assert_eq!(job.wrap.max_width, 90.);
}

#[test]
fn every_character_and_the_end_have_a_place_on_their_row() {
    let mut result = Vec::new();
    let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        let font = FontId::new(12., FontFamily::Proportional);
        let job = LayoutJob::simple("ab\nc".to_owned(), font, Color32::BLACK, f32::INFINITY);
        result = places(&ui.painter().layout_job(job), egui::vec2(4., 5.));
    });
    output.textures_delta.clear();
    assert_eq!(result.len(), 5);
    assert_eq!((result[0].left, result[0].top), (4., 5.));
    assert!(result[0].left < result[1].left && result[1].left < result[2].left);
    assert_eq!((result[3].left, result[4].top), (4., result[3].top));
    assert!(result[3].top >= result[0].bottom);
}
