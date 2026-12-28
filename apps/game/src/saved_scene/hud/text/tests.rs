use super::*;

fn field(text: &str, edit: UiEditV1) -> (Vec<Rect>, Option<Rect>, Vec<Rect>) {
    let mut result = None;
    let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        let font = FontId::new(12., FontFamily::Proportional);
        let job = LayoutJob::simple(text.to_owned(), font, Color32::BLACK, f32::INFINITY);
        let galley = ui.painter().layout_job(job);
        let (selection, caret) = marks(&galley, egui::vec2(4., 5.), edit, 1.);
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

/// The places in a text and its caret in front of one character.
fn placed(text: &str, width: f32, caret: u32) -> (Vec<UiEditPlaceV1>, Rect) {
    let mut result = None;
    let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        let font = FontId::new(12., FontFamily::Proportional);
        let job = LayoutJob::simple(text.to_owned(), font, Color32::BLACK, width);
        let galley = ui.painter().layout_job(job);
        let origin = egui::vec2(4., 5.);
        let mut found = Vec::new();
        places(&galley, origin, &mut found);
        let edit = UiEditV1 {
            caret,
            ..Default::default()
        };
        result = Some((found, marks(&galley, origin, edit, 1.).1.unwrap()));
    });
    output.textures_delta.clear();
    result.unwrap()
}

#[test]
fn a_wrapped_row_begins_with_its_first_character_and_shows_the_caret_there() {
    let (places, caret) = placed("aaaa bbbb", 40., 5);
    assert_eq!(places.len(), 10);
    let (first, second) = (places[0], places[5]);
    assert!(second.top >= first.bottom, "the text did not wrap");
    assert_eq!(second.left, first.left);
    assert!(places[4].top == first.top && places[6].left > second.left);
    assert_eq!(caret.min.y, second.top);
    assert!(caret.min.x <= second.left);
}

#[test]
fn every_character_and_the_end_have_a_place_on_their_row() {
    let result = placed("ab\nc", f32::INFINITY, 0).0;
    assert_eq!(result.len(), 5);
    assert_eq!((result[0].left, result[0].top), (4., 5.));
    assert!(result[0].left < result[1].left && result[1].left < result[2].left);
    assert_eq!((result[3].left, result[4].top), (4., result[3].top));
    assert!(result[3].top >= result[0].bottom);
}

#[test]
fn a_text_larger_than_its_field_begins_at_the_edge_of_the_field() {
    let area = Rect::from_min_max(egui::pos2(4., 5.), egui::pos2(104., 25.));
    // Centred lines reach to both sides of their origin.
    let fits = Rect::from_min_max(egui::pos2(-30., 0.), egui::pos2(30., 10.));
    let origin = egui::vec2(54., 10.);
    assert_eq!(field_origin(area, fits, origin), origin);
    let large = Rect::from_min_max(egui::pos2(-80., 0.), egui::pos2(80., 40.));
    let placed = field_origin(area, large, egui::vec2(54., -5.));
    assert_eq!(large.min + placed, area.min);
}

#[test]
fn places_are_told_once_until_they_change_or_the_field_was_away() {
    let place = |left| UiEditPlaceV1 {
        left,
        top: 0.,
        bottom: 9.,
    };
    let mut sent = SentPlaces::default();
    assert!(sent.change(7, &[place(1.)]));
    sent.finish_frame();
    assert!(!sent.change(7, &[place(1.)]));
    assert!(sent.change(8, &[place(1.)]));
    sent.finish_frame();
    assert!(sent.change(7, &[place(1.), place(2.)]));
    sent.finish_frame();
    sent.finish_frame();
    assert!(sent.change(7, &[place(1.), place(2.)]));
}

#[test]
fn the_caret_grows_with_the_font() {
    let widths = [12., 19.5, 20., 39., 80.].map(caret_width);
    assert_eq!(widths, [1., 1., 2., 2., 4.]);
}
