use super::*;
use std::cell::RefCell;

fn operation(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    code: u32,
    [first, second, third]: [i64; 3],
    mut fourth: f32,
) -> Option<bool> {
    let (mut a, mut b, mut c) = (first as i32, second as i32, third as u32);
    grid::grid_generic_events(
        windows,
        events,
        grid,
        code,
        &mut a,
        &mut b,
        &mut c,
        &mut fourth,
    )
}

/// Move or press at a point in the grid's own coordinates.
fn mouse(router: &Router, grid: u32, kind: u32, point: [f32; 2], keys: [i32; 2]) -> bool {
    router.grid_control(UiEvent {
        area: [point[0], point[1], 0., 0.],
        third: keys[1],
        ..window_event(grid, kind, keys[0])
    })
}

/// A grid of 3 by 2 cells of 10 by 10 with a window in each but the last.
fn small_grid() -> (Mutex<WindowRegistry>, u32, Vec<u32>) {
    let mut r = WindowRegistry::new();
    let (grid, _) = r.create(GRID_CLASS).unwrap();
    let w = r.windows.get_mut(&grid).unwrap();
    w.properties.extend([
        (AREA_PROPERTY, PropertyValue::Rect([0., 0., 30., 20.])),
        (GRID_GUTTERS_PROPERTY, PropertyValue::Rect([0.; 4])),
        (GRID_CELL_GUTTER_PROPERTY, PropertyValue::Rect([0.; 4])),
        (
            grid::GRID_FLAGS_PROPERTY,
            PropertyValue::Unsigned(0x100_0000 | MODIFIERS),
        ),
        (
            grid::GRID_DEFAULT_COLUMN_WIDTH_PROPERTY,
            PropertyValue::Float(10.),
        ),
        (
            grid::GRID_DEFAULT_ROW_HEIGHT_PROPERTY,
            PropertyValue::Float(10.),
        ),
    ]);
    w.grid.selection = [2, i32::MAX];
    for event in [SELECTION_CHANGED, SINGLE_CLICK, DOUBLE_CLICK, MOUSE_OVER] {
        w.events.insert(event);
    }
    let cells: Vec<_> = (0..5).map(|_| r.create(WINDOW_CLASS).unwrap().0).collect();
    let windows = Mutex::new(r);
    add_child(&windows, &|_| {}, MAIN_WINDOW, grid);
    for (i, &cell) in cells.iter().enumerate() {
        let i = i as i64;
        let place = [i % 3, i / 3, i64::from(cell)];
        operation(
            &windows,
            &|_| {},
            grid,
            grid::GRID_SET_CELL_WINDOW,
            place,
            1.,
        )
        .unwrap();
    }
    operation(&windows, &|_| {}, grid, grid::GRID_REFRESH, [0; 3], 0.).unwrap();
    (windows, grid, cells)
}

#[test]
fn a_press_selects_its_cell_and_reports_clicks() {
    let (windows, grid, cells) = small_grid();
    let sent = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        sent.borrow_mut()
            .push((e.kind, e.argument, e.second, e.third, e.area[0]));
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    let state = |i: usize| lock(&windows).windows[&cells[i]].state_word().unwrap();
    assert!(mouse(&router, grid, DOWN, [15., 12.], [1000, 0]));
    let id = lock(&windows).windows[&grid].id as i32;
    assert_eq!(
        sent.take(),
        [
            (SINGLE_CLICK, 1, 1, 5, 1000.),
            (SELECTION_CHANGED, id, 0, 0, 0.)
        ]
    );
    assert_eq!(lock(&windows).windows[&grid].grid.selected, [(1, 1)]);
    assert_eq!(state(4) & 8, 8);
    // The same cell again within half a second is a double click.
    assert!(mouse(&router, grid, DOWN, [16., 13.], [1000, 0]));
    assert_eq!(sent.take(), [(DOUBLE_CLICK, 1, 1, 5, 1000.)]);
    // Later it is a click that changes no selection.
    let event = window_event(grid, DOWN, 1000);
    let later = Instant::now() + DOUBLE_CLICK_TIME * 2;
    assert_eq!(router.press_grid(event, [16., 13.], later), Some(true));
    assert_eq!(sent.take(), [(SINGLE_CLICK, 1, 1, 5, 1000.)]);
    // Another cell replaces the selection, however soon.
    assert!(mouse(&router, grid, DOWN, [5., 5.], [1000, 0]));
    assert_eq!(sent.take()[0], (SINGLE_CLICK, 0, 0, 5, 1000.));
    assert_eq!((state(0) & 8, state(4) & 8), (8, 0));
    // Control adds and removes a cell, shift fills the range.
    mouse(&router, grid, DOWN, [15., 5.], [1000, CONTROL]);
    assert_eq!(
        lock(&windows).windows[&grid].grid.selected,
        [(0, 0), (1, 0)]
    );
    mouse(&router, grid, DOWN, [15., 5.], [1000, CONTROL]);
    assert_eq!(lock(&windows).windows[&grid].grid.selected, [(0, 0)]);
    mouse(&router, grid, DOWN, [15., 15.], [1000, SHIFT]);
    assert_eq!(lock(&windows).windows[&grid].grid.selected.len(), 4);
    // The free slot at the end is a miss: the script hears it, no cell does.
    sent.take();
    assert!(!mouse(&router, grid, DOWN, [25., 15.], [1000, 0]));
    assert_eq!(sent.take()[0], (SINGLE_CLICK, -1, -1, 0, 1000.));
    assert_eq!(lock(&windows).windows[&grid].grid.selected.len(), 4);
}

#[test]
fn hovering_moves_the_draw_state_and_reports_each_cell_once() {
    let (windows, grid, cells) = small_grid();
    let sent = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        sent.borrow_mut().push((e.kind, e.argument, e.second));
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    let states = || {
        let r = lock(&windows);
        [0, 1].map(|i: usize| r.windows[&cells[i]].state_word().unwrap() & 7)
    };
    for x in [2., 5., 12.] {
        assert!(mouse(&router, grid, MOVE, [x, 5.], [0, 0]));
        assert_eq!(states(), if x < 10. { [2, 0] } else { [0, 2] });
    }
    assert_eq!(sent.take(), [(MOUSE_OVER, 0, 0), (MOUSE_OVER, 1, 0)]);
    router.leave_grid(grid);
    assert_eq!(states(), [0, 0]);
    // Coming back to the same cell reports it again.
    assert!(mouse(&router, grid, MOVE, [12., 5.], [0, 0]));
    assert_eq!(sent.take(), [(MOUSE_OVER, 1, 0)]);
    assert!(!mouse(&router, grid, MOVE, [25., 15.], [0, 0]));
    assert_eq!(states(), [0, 0]);
    assert!(sent.take().is_empty());
}

/// `ItemGrid` over the installed layouts, with the calls its script makes.
#[test]
#[ignore = "requires UI.package under OPENHOOD_GAME_DIR"]
fn installed_catalogue_fills_every_cell_and_a_click_reaches_the_script() {
    const CONTENT_ICON: u32 = 0x0671_f8f8;
    const ITEMS: usize = 7;
    let dir = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
    let package = oh_dbpf::Package::open(dir.join("Game/Bin/UI/UI.package")).unwrap();
    let read = |instance| {
        let entry = package
            .entries()
            .iter()
            .find(|entry| {
                (entry.tgi.type_id, entry.tgi.group, entry.tgi.instance)
                    == (LAYOUT_TYPE, 0, instance)
            })
            .unwrap();
        parse_layout(&package.read(entry).unwrap()).unwrap()
    };
    let icon = read(0x7d10_cd00_cc56_ef3c);
    // BuildCatalogItem, BuyCatalogItem, BuildCatalogPatternItem,
    // BuildStructureItem and BuildCatalogTerrainPaintItem.
    for item in [
        0x40b7_158e_ccc2_9cadu64,
        0x1f6f_4503_d904_b915,
        0xfa0c_ea71_96b3_b963,
        0x5da8_42d2_98e5_5af7,
        0x5d16_b74c_8295_b188,
    ] {
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 1280., 720.]);
        r.factories.insert(CONTENT_ICON);
        let layer = r.add_native(0, UI_HIERARCHY[0].1, false).unwrap();
        let windows = Mutex::new(r);
        let sent = RefCell::new(Vec::new());
        let icon_areas = RefCell::new(0);
        let events = |event: UiEvent| {
            let class = lock(&windows).windows.get(&event.source).map(|w| w.class);
            // CustomContentIcon.PreInit adds its layout and listens.
            if event.kind == LOAD_EVENT && class == Some(CONTENT_ICON) {
                build_layout(&windows, &|_| {}, &icon, Some(event.source)).unwrap();
                lock(&windows).set_registration(event.source, AREA_CHANGE_MESSAGE, true);
            } else if event.kind == AREA_CHANGE_MESSAGE {
                *icon_areas.borrow_mut() += 1;
            } else if [SINGLE_CLICK, SELECTION_CHANGED].contains(&event.kind) {
                sent.borrow_mut()
                    .push((event.kind, event.argument, event.second, event.third));
            }
        };
        build_layout(&windows, &events, &read(0x3f6b_ca39_3649_b728), Some(layer)).unwrap();
        let grid = lock(&windows).child(layer, 0x0582_0671, true).unwrap();
        let run = |code, arguments, f| operation(&windows, &events, grid, code, arguments, f);
        // The fields of the Buy catalogue: three columns, two rows shown.
        for (property, rect) in [
            (GRID_CELL_GUTTER_PROPERTY, [0., 0., 4., 0.]),
            (GRID_GUTTERS_PROPERTY, [6., 7., 14., 1.]),
            (GRID_CLIP_GUTTER_PROPERTY, [0., 11., 3., 7.]),
        ] {
            assert!(set_rect_float_with(&windows, &events, grid, property, rect));
        }
        {
            let mut r = lock(&windows);
            let w = r.windows.get_mut(&grid).unwrap();
            w.properties.extend([
                (
                    grid::GRID_DEFAULT_COLUMN_WIDTH_PROPERTY,
                    PropertyValue::Float(58.),
                ),
                (
                    grid::GRID_DEFAULT_ROW_HEIGHT_PROPERTY,
                    PropertyValue::Float(54.),
                ),
                (grid::GRID_COLUMN_COUNT_PROPERTY, PropertyValue::Signed(3)),
                (grid::GRID_ROW_COUNT_PROPERTY, PropertyValue::Signed(3)),
                // ItemGrid.PreInit adds ForwardDrawStates.
                (
                    grid::GRID_FLAGS_PROPERTY,
                    PropertyValue::Unsigned(0x0301_1980),
                ),
            ]);
            w.events.extend([SINGLE_CLICK, SELECTION_CHANGED]);
        }
        let inset = lock(&windows).windows[&grid].parent.unwrap();
        assert!(set_rect_float_with(
            &windows,
            &events,
            inset,
            AREA_PROPERTY,
            [0., 0., 194., 116.]
        ));
        run(grid::GRID_SET_COLUMN_WIDTH, [0, 3, 0], 58.).unwrap();
        run(grid::GRID_SET_ROW_HEIGHT, [0, 3, 0], 54.).unwrap();
        let graph = read(item);
        let mut cells = Vec::new();
        for i in 0..ITEMS {
            let layout = build_layout(&windows, &events, &graph, None).unwrap();
            let cell = lock(&windows).exported_window(layout, 1).unwrap();
            grid::change_flag(&windows, &events, cell, 1, false);
            let place = [(i % 3) as i64, (i / 3) as i64, i64::from(cell)];
            assert_eq!(run(grid::GRID_SET_CELL_WINDOW, place, 1.), Some(true));
            cells.push(cell);
        }
        assert_eq!(run(grid::GRID_REFRESH, [0; 3], 0.), Some(true));
        {
            let r = lock(&windows);
            for (i, cell) in cells.iter().enumerate() {
                let w = &r.windows[cell];
                assert_eq!(w.flags & 1 != 0, i < 6, "item {item:#x} cell {i}");
                if i < 6 {
                    let [l, t, right, bottom] = w.actual.unwrap();
                    let first = r.windows[&cells[0]].actual.unwrap();
                    assert_eq!(l - first[0], 58. * (i % 3) as f32);
                    assert_eq!(t - first[1], 54. * (i / 3) as f32);
                    assert!(right > l && bottom > t);
                }
            }
        }
        assert!(*icon_areas.borrow() >= ITEMS);
        // A press on the middle of the fifth item, through the hit test.
        let callback = |event| {
            events(event);
            0
        };
        let router = Router {
            windows: &windows,
            callback: &callback,
        };
        let point = {
            let r = lock(&windows);
            let [x, y] = r.window_to_screen(cells[4], [27., 27.]).unwrap();
            [x / 1280., y / 720.]
        };
        // The tooltip of an item asks for the cell under the cursor.
        {
            let mut r = lock(&windows);
            let screen = r.window_to_screen(cells[4], [27., 27.]).unwrap();
            let (_, local) = r.screen_to_window(grid, screen).unwrap();
            assert_eq!(r.grid_hit_test(grid, local), Some(Some((5, (1, 1)))));
        }
        for kind in [MOVE, DOWN] {
            router.pointer(UiMouseV1 {
                kind,
                position: point,
                key: if kind == DOWN { 1000 } else { 0 },
                modifiers: 0,
            });
        }
        let id = lock(&windows).windows[&grid].id as i32;
        assert_eq!(
            sent.take(),
            [(SINGLE_CLICK, 1, 1, 5), (SELECTION_CHANGED, id, 0, 0)],
            "item {item:#x}"
        );
        assert_eq!(
            lock(&windows).windows[&cells[4]].state_word().unwrap() & 10,
            10
        );
        // The bar of the script scrolls by a row. The next frame shows it.
        let top = |cell| lock(&windows).windows[&cell].actual.unwrap()[1];
        let (first, second) = (top(cells[0]), top(cells[3]));
        run(grid::GRID_SCROLL_UNITS_V, [54, 0, 0], 0.).unwrap();
        grid::refresh_stale(&windows, &events);
        let r = lock(&windows);
        assert_eq!(r.windows[&cells[3]].actual.unwrap()[1], first);
        assert_eq!(r.windows[&cells[6]].actual.unwrap()[1], second);
        let shown = |i: usize| r.windows[&cells[i]].flags & 1 != 0;
        assert!(!shown(0) && shown(3) && shown(6), "item {item:#x}");
    }
}
