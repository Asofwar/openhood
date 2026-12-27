use super::*;
use crate::windows::images::ImageObject;

fn picture(f: &Fixture) -> u32 {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(137, 26)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    lock(&f.windows)
        .register_image(ImageObject::Encoded(bytes.into_inner().into()))
        .unwrap()
}

#[test]
fn page_moves_four_tracks_and_fixed_counts_bound_the_result() {
    let f = fixture([0., 0., 210., 80.]);
    for field in [GRID_COLUMN_COUNT_PROPERTY, GRID_ROW_COUNT_PROPERTY] {
        set_field(&f, field, PropertyValue::Signed(40));
    }
    let run = |code, delta| call(&f, &|_| {}, code, delta, 0, 0, 0.).0;
    assert_eq!(run(GRID_SCROLL_PAGE_H, 2), Some(true));
    assert_eq!(run(GRID_SCROLL_PAGE_V, 1), Some(true));
    assert_eq!(first_visible(&f), [8, 4]);
    assert_eq!(run(GRID_SCROLL_PAGE_H, -1), Some(true));
    assert_eq!(run(GRID_SCROLL_PAGE_V, -2), Some(true));
    assert_eq!(first_visible(&f), [4, 0]);
    assert_eq!(run(GRID_SCROLL_PAGE_H, 100), Some(true));
    assert_eq!(first_visible(&f), [39, 0]);
}

#[test]
fn hit_test_reports_only_real_cells_and_distinguishes_headers() {
    let f = fixture([0., 0., 210., 120.]);
    set_field(&f, GRID_FLAGS_PROPERTY, PropertyValue::Unsigned(0));
    let run = |code, a, b, c, value| call(&f, &|_| {}, code, a, b, c, value);
    let hit = |x, y| run(GRID_CURSOR_HIT_TEST, x, y, 77, 2.);
    run(GRID_SET_COLUMN_WIDTH, 0, 3, 0, 30.);
    run(GRID_SET_ROW_HEIGHT, 0, 2, 0, 20.);
    run(GRID_SET_EXTRA_DATA, 1, 0, 91, 3.);
    run(GRID_SET_EXTRA_DATA, 2, 1, 92, 3.);
    assert_eq!(run(GRID_REFRESH, 0, 0, 0, 0.).0, Some(true));
    assert_eq!(hit(2, 20), (Some(false), 2, 20, 0, 2.));
    assert_eq!(hit(34, 20), (Some(false), 34, 20, 0, 2.));
    assert_eq!(hit(35, 20), (Some(true), 1, 0, 5, 2.));
    assert_eq!(hit(65, 25), (Some(true), 2, 1, 5, 2.));
    set_field(
        &f,
        GRID_FLAGS_PROPERTY,
        PropertyValue::Unsigned(GRID_HEADER_COLUMN | GRID_HEADER_ROW),
    );
    run(GRID_REFRESH, 0, 0, 0, 0.);
    assert_eq!(hit(10, 10), (Some(true), 0, 0, 4, 2.));
    assert_eq!(hit(10, 46), (Some(true), 0, 1, 2, 2.));
    assert_eq!(hit(116, 10), (Some(true), 1, 0, 3, 2.));
    lock(&f.windows).windows.get_mut(&f.grid).unwrap().actual = None;
    assert_eq!(hit(10, 10).0, None);
}

#[test]
fn image_ownership_survives_a_script_release_and_preserves_cell_format_and_data() {
    let f = fixture([0., 0., 300., 200.]);
    let image = picture(&f);
    let run = |op, c| call(&f, &|_| {}, op, 0, 0, c, 3.);
    assert_eq!(run(GRID_GET_CELL_IMAGE, 77), (Some(false), 0, 0, 77, 3.));
    assert_eq!(run(GRID_SET_CELL_IMAGE, f.grid).0, Some(false));
    run(GRID_SET_EXTRA_DATA, 71);
    for code in GRID_CELL_COLORS {
        assert_eq!(run(code, code * 10).0, Some(true));
    }
    assert_eq!(run(GRID_SET_CELL_IMAGE, image).0, Some(true));
    lock(&f.windows).release_image(image);
    assert_eq!(run(GRID_GET_CELL_IMAGE, 0), (Some(true), 0, 0, image, 3.));
    assert_eq!(run(GRID_GET_COLUMN_WIDTH, 0).4, 139.);
    assert_eq!(run(GRID_GET_ROW_HEIGHT, 0).4, 28.);
    assert_eq!(run(GRID_GET_EXTRA_DATA, 0).3, 71);
    let cell = lock(&f.windows).windows[&f.grid].grid.cells[&(0, 0)];
    assert_eq!(cell.colors, [430, 460, 450, 440].map(Some));
    assert!(cell_text::set_with(&f.windows, &|_| {}, f.grid, 0, 0, "caption".into()).is_some());
    assert_eq!(run(GRID_GET_CELL_IMAGE, 9).0, Some(false));
    let mut registry = lock(&f.windows);
    assert!(registry.images.contains_key(&image));
    registry.release_image(image);
    assert!(!registry.images.contains_key(&image));
    assert_eq!(registry.grid_text[&f.grid][&(0, 0)].value, "caption");
}

#[test]
fn replacing_a_window_with_an_image_keeps_the_window_reusable() {
    let f = fixture([0., 0., 300., 200.]);
    let image = picture(&f);
    let child = cell_window(&f.windows, [12., 12.]);
    let run = |op, value| call(&f, &|_| {}, op, 0, 0, value, 0.).0;
    assert_eq!(run(GRID_SET_CELL_WINDOW, child), Some(true));
    assert_eq!(run(GRID_SET_CELL_IMAGE, image), Some(true));
    {
        let mut registry = lock(&f.windows);
        registry.release_image(image);
        assert_eq!(registry.windows[&child].parent, None);
        assert!(!registry.windows[&child].attached);
        assert!(registry.windows[&f.inner].children.is_empty());
    }
    assert_eq!(run(GRID_SET_CELL_WINDOW, child), Some(true));
    let registry = lock(&f.windows);
    assert_eq!(registry.windows[&f.inner].children, [child]);
    assert!(registry.windows[&child].attached);
    assert!(!registry.images.contains_key(&image));
}

#[test]
fn deleting_tracks_moves_cell_payloads_but_preserves_unrelated_track_metadata() {
    let f = fixture([0., 0., 420., 200.]);
    let run = |code, a, b, c, value| call(&f, &|_| {}, code, a, b, c, value);
    let image = picture(&f);
    let child = cell_window(&f.windows, [12., 12.]);
    run(GRID_SET_CELL_WINDOW, 0, 1, child, 0.);
    run(GRID_SET_CELL_IMAGE, 1, 3, image, 0.);
    lock(&f.windows).release_image(image);
    run(GRID_SET_EXTRA_DATA, 1, 3, 17, 3.);
    run(GRID_SET_EXTRA_DATA, 3, 0, 59, 1.);
    run(GRID_SET_COLUMN_WIDTH, 3, 1, 0, 48.);
    cell_text::set_with(&f.windows, &|_| {}, f.grid, 3, 4, "retained".into()).unwrap();
    assert_eq!(run(GRID_DELETE_ROWS, 1, -1, 0, 0.).0, Some(false));
    assert_eq!(run(GRID_DELETE_ROWS, 1, 0, 0, 0.).0, Some(true));
    assert_eq!(run(GRID_GET_CELL_WINDOW, 0, 1, 0, 0.).3, child);
    // The script releases the window that it was given.
    assert_eq!(lock(&f.windows).windows[&child].script_refs, 1);
    assert_eq!(run(GRID_DELETE_ROWS, 1, 2, 0, 0.).0, Some(true));
    assert_eq!(lock(&f.windows).windows[&child].parent, None);
    assert_eq!(run(GRID_GET_EXTRA_DATA, 1, 1, 0, 3.).3, 17);
    assert_eq!(run(GRID_DELETE_COLUMNS, 1, 1, 0, 0.).0, Some(true));
    assert_eq!(run(GRID_GET_EXTRA_DATA, 3, 0, 0, 1.).3, 59);
    assert_eq!(run(GRID_GET_COLUMN_WIDTH, 3, 0, 0, 0.).4, 48.);
    let registry = lock(&f.windows);
    assert_eq!(registry.grid_text[&f.grid][&(2, 2)].value, "retained");
    assert!(!registry.images.contains_key(&image));
}

#[test]
fn cell_colors_use_bounds_and_sparse_clear_releases_the_last_image() {
    let f = fixture([0., 0., 240., 130.]);
    let run = |code, a, b, c| call(&f, &|_| {}, code, a, b, c, 0.).0;
    let image = picture(&f);
    set_field(&f, GRID_ROW_COUNT_PROPERTY, PropertyValue::Signed(1));
    assert_eq!(run(43, 0, 1, 13), Some(false));
    assert_eq!(run(GRID_SET_CELL_IMAGE, 0, 1, image), Some(false));
    assert_eq!(run(43, 0, 0, 0), Some(true));
    set_field(&f, GRID_ROW_COUNT_PROPERTY, PropertyValue::Signed(-1));
    assert_eq!(
        run(GRID_SET_CELL_IMAGE, 2_000_000, 700_000, image),
        Some(true)
    );
    lock(&f.windows).release_image(image);
    assert_eq!(run(GRID_CLEAR_ALL_CELLS, 0, 0, 0), Some(true));
    let registry = lock(&f.windows);
    assert!(registry.windows[&f.grid].grid.cells.is_empty());
    assert!(!registry.images.contains_key(&image));
}

#[test]
fn a_window_cannot_make_the_grid_its_own_descendant() {
    let f = fixture([0., 0., 240., 130.]);
    let child = cell_window(&f.windows, [12., 12.]);
    let put = |window| call(&f, &|_| {}, GRID_SET_CELL_WINDOW, 0, 0, window, 0.).0;
    assert_eq!(put(child), Some(true));
    for rejected in [f.grid, f.inner, MAIN_WINDOW, child] {
        assert_eq!(put(rejected), Some(false));
    }
    let registry = lock(&f.windows);
    assert_eq!(registry.windows[&f.inner].children, [child]);
    assert_eq!(
        registry.windows[&f.grid].grid.cells[&(0, 0)].window,
        Some(child)
    );
}
