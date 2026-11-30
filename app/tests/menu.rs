//! Menus: a submenu opens beside its menu, never on top of it, even near the window's edge, and only after the
//! pointer rests on its row for a second, or at once on a click.

mod common;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use herbs_terminal::commands::{Command, MenuItem};

#[test]
fn a_tall_submenu_at_the_right_edge_opens_to_the_left() {
    // A menu against the right edge of a short window, with a submenu taller than the window (as Shell is).
    let mut h = menu_harness();
    h.run();
    // The row's label also holds its ▸; it's the only "Shell" row until the submenu opens.
    let shell = h.get_by_label_contains("Shell").rect();
    h.get_by_label_contains("Shell").hover();
    for _ in 0..6 {
        h.step();
    }
    let first = h.get_by_label_contains("Entry 01").rect();
    assert!(first.right() <= shell.left() + 1.0, "the submenu ({first:?}) covers the menu ({shell:?})");
    // Pointing at another item closes it.
    h.get_by_label_contains("New Tab").hover();
    h.run();
    h.run();
    assert!(h.query_by_label_contains("Entry 01").is_none(), "the submenu stayed open");
}

#[test]
fn a_submenu_taller_than_the_window_fits_it_and_scrolls() {
    // Shell's 30 rows don't fit a 520-point window: the submenu stays inside it and its last row scrolls into view.
    let mut h = menu_harness();
    h.run_steps(8);
    h.get_by_label_contains("Shell").click();
    h.run_steps(8);
    h.run_steps(8);
    let first = h.get_by_label_contains("Entry 01").rect();
    assert!(first.top() >= 0.0, "the submenu starts above the window ({first:?})");
    // In the middle of the menu, clear of the arrows at its edges (pointing at one scrolls on its own).
    let pointer = first.center() + egui::vec2(0.0, 200.0);
    for _ in 0..8 {
        h.event(egui::Event::PointerMoved(pointer));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(8);
    }
    let last = h.get_by_label_contains("Entry 30").rect();
    assert!(last.bottom() <= 520.0 && last.top() >= 0.0, "the last row ({last:?}) isn't in the window");
}

/// A menu against the right edge of a short window, with a submenu taller than the window (as Shell is). Each step
/// is a quarter of a second.
fn menu_harness() -> Harness<'static> {
    let shell: Vec<MenuItem> = (1..=30).map(|i| MenuItem::item(&format!("Entry {i:02}"), Command::NewTab, "")).collect();
    let items = vec![MenuItem::item("New Tab", Command::NewTab, ""), MenuItem::Submenu { title: "Shell".into(), items: shell }];
    Harness::builder()
        .with_size([820.0, 520.0])
        .with_step_dt(0.25)
        .with_context_setup(herbs_terminal::fonts::install)
        .build_ui(move |ui| {
            egui::Area::new(egui::Id::unique("main-menu")).fixed_pos(egui::pos2(590.0, 10.0)).show(ui.ctx(), |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| herbs_terminal::menu::show(ui, &items));
            });
        })
}

#[test]
fn a_submenu_opens_after_a_second_of_pointing_or_at_once_on_a_click() {
    let mut h = menu_harness();
    h.run();
    h.get_by_label_contains("Shell").hover();
    for _ in 0..3 {
        h.step();
    }
    assert!(h.query_by_label_contains("Entry 01").is_none(), "the submenu opened before a second had passed");
    for _ in 0..3 {
        h.step();
    }
    assert!(h.query_by_label_contains("Entry 01").is_some(), "the submenu didn't open after a second");

    // Pointing away and back starts the wait again; a click opens it at once.
    h.get_by_label_contains("New Tab").hover();
    h.step();
    h.step();
    assert!(h.query_by_label_contains("Entry 01").is_none(), "the submenu stayed open");
    h.get_by_label_contains("Shell").hover();
    h.step();
    assert!(h.query_by_label_contains("Entry 01").is_none(), "the submenu opened at once on pointing");
    h.get_by_label_contains("Shell").click();
    h.step();
    h.step();
    assert!(h.query_by_label_contains("Entry 01").is_some(), "a click didn't open the submenu");
}

#[test]
fn a_submenu_looks_like_its_menu() {
    // Rows of different lengths, as in Edit: each spans the submenu's width, as the main menu's rows do, and none
    // is drawn as a framed button until the pointer is on it.
    let edit = vec![MenuItem::item("Undo", Command::NewTab, ""), MenuItem::item("Clear Scrollback", Command::NewTab, "")];
    let items = vec![MenuItem::item("New Tab", Command::NewTab, ""), MenuItem::Submenu { title: "Edit".into(), items: edit }];
    let mut h = Harness::builder()
        .with_size([820.0, 520.0])
        .with_step_dt(0.25)
        .with_context_setup(|ctx| {
            herbs_terminal::fonts::install(ctx);
            herbs_terminal::theme::apply(ctx, &herbs_terminal::theme::Chrome::of(true));
        })
        .build_ui(move |ui| {
            egui::Area::new(egui::Id::unique("main-menu")).fixed_pos(egui::pos2(590.0, 10.0)).show(ui.ctx(), |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| herbs_terminal::menu::show(ui, &items));
            });
        });
    h.run();
    h.get_by_label_contains("Edit").click();
    h.run();
    let undo = h.get_by_label_contains("Undo").rect();
    let clear = h.get_by_label_contains("Clear Scrollback").rect();
    assert!((undo.width() - clear.width()).abs() < 0.5, "submenu rows hug their text: {undo:?} vs {clear:?}");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    std::fs::create_dir_all(&dir).unwrap();
    h.render().expect("drawing off screen").save(dir.join("menu-submenu.png")).unwrap();
}

#[test]
fn pictures_of_the_edit_shell_and_window_menus() {
    // The real menus, with two tabs and a selection, so every new item shows as it does in the window.
    let context = herbs_terminal::commands::MenuContext {
        tabs: vec!["Terminal 1".into(), "Terminal 2".into()],
        profiles: vec!["Basic".into()],
        current_profile: "Basic".into(),
        presets: Vec::new(),
        current_preset: String::new(),
        color_scheme: "System".into(),
        multiexec: false,
        connected: false,
        keep_on_top: false,
        secure_entry: false,
        can_undo_close: false,
        pinned: false,
        has_selection: true,
        // A new profile's own: on under Linux, as in Ptyxis.
        option_as_meta: cfg!(target_os = "linux"),
        mouse_reporting: true,
        read_only: false,
        inspector: false,
        overview: false,
        macros: vec!["Answer yes".into(), "Deploy web".into()],
        ..Default::default()
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    std::fs::create_dir_all(&dir).unwrap();
    for dark in [true, false] {
        for title in ["Edit", "Shell", "Window", "Macros"] {
            let mut items = herbs_terminal::commands::main_menu(&context);
            if title == "Macros" {
                // It's inside Shell: opened from Shell's own list.
                items = herbs_terminal::commands::shell_items(&context);
            }
            let mut h = Harness::builder()
                .with_size([760.0, 1200.0])
                .with_pixels_per_point(2.0)
                .with_step_dt(0.25)
                .renderer(common::gpu())
                .with_context_setup(move |ctx| {
                    herbs_terminal::fonts::install(ctx);
                    herbs_terminal::theme::apply(ctx, &herbs_terminal::theme::Chrome::of(dark));
                })
                .build_ui(move |ui| {
                    egui::Area::new(egui::Id::unique("main-menu")).fixed_pos(egui::pos2(10.0, 10.0)).show(ui.ctx(), |ui| {
                        egui::Frame::menu(ui.style()).show(ui, |ui| herbs_terminal::menu::show(ui, &items));
                    });
                });
            h.run();
            // The row's label is its title and its ▸ ("New Window" contains "Window" too).
            h.get_all_by_label_contains(title)
                .find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with(title)))
                .expect("the submenu's row")
                .click();
            h.run();
            h.run();
            let name = format!("{}menu-{}.png", if dark { "" } else { "light-" }, title.to_lowercase());
            h.render().expect("drawing off screen").save(dir.join(name)).unwrap();
        }
    }
}
