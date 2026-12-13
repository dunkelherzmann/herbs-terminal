//! Settings: drives each page off screen by its accessibility labels, checks what is saved and what the terminals
//! see (`Shared::look`), and saves a picture of every page to `target/pictures/`.

mod common;

use std::path::{Path, PathBuf};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use herbs_terminal::settings_ui::{self, SettingsAction, SettingsUi};
use herbs_terminal::theme::{self, Chrome};
use herbs_terminal::window::Shared;
use ht_core::settings::Settings;
use serde_json::json;

struct State {
    ui: SettingsUi,
    shared: Shared,
    applied: Option<bool>,
}

fn temp_dir(name: &str) -> PathBuf {
    common::folder(&format!("settings-{name}"))
}

/// The Settings window on `page`, 560 points wide, at double sharpness.
fn settings<'a>(name: &str, page: usize, dark: bool, prepare: impl FnOnce(&mut State)) -> Harness<'a, State> {
    let mut shared = Shared::for_tests(&temp_dir(name));
    shared.dark = dark;
    let mut ui = SettingsUi::default();
    ui.page = page;
    let mut state = State { ui, shared, applied: None };
    prepare(&mut state);
    Harness::builder()
        .with_size([settings_ui::WIDTH, settings_ui::page_height(page)])
        .with_pixels_per_point(2.0)
        .wgpu_setup(egui_kittest::wgpu::default_wgpu_setup())
        .build_ui_state(
            |ui, state: &mut State| {
                if state.applied != Some(state.shared.dark) {
                    state.applied = Some(state.shared.dark);
                    herbs_terminal::fonts::install(ui.ctx());
                    theme::apply(ui.ctx(), &Chrome::of(state.shared.dark));
                }
                // The whole window, as the viewport gives it, without the harness's margin.
                let full = ui.ctx().content_rect();
                let mut window = ui.new_child(egui::UiBuilder::new().max_rect(full));
                window.set_clip_rect(full);
                settings_ui::window(&mut window, &mut state.ui, &mut state.shared);
            },
            state,
        )
}

fn picture(harness: &mut Harness<'_, State>, name: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    std::fs::create_dir_all(&dir).unwrap();
    harness.render().expect("drawing off screen").save(dir.join(name)).unwrap();
}

fn saved(state: &State) -> Settings {
    Settings::load(&state.shared.settings_path).settings
}

fn select_all_and_type(harness: &mut Harness<'_, State>, label: &str, text: &str) {
    harness.get_by_label(label).click();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.get_by_label(label).type_text(text);
    harness.key_press(egui::Key::Enter);
    harness.run();
}

#[test]
fn changing_the_font_size_saves_it_and_the_terminals_follow() {
    let mut harness = settings("size", 1, true, |_| {});
    harness.run();
    harness.get_by_label("Editing profile: Basic");
    for _ in 0..5 {
        harness.get_by_label("Increase Size").click();
        harness.run();
    }
    assert_eq!(harness.state().shared.look(None).font_size, 18.0);
    assert_eq!(saved(harness.state()).default_profile().settings.font_size, 18.0);

    select_all_and_type(&mut harness, "Size", "20");
    assert_eq!(harness.state().shared.look(None).font_size, 20.0);

    let state = harness.state_mut();
    state.ui.set_control(&mut state.shared, "Text", "Size", &json!(100)).unwrap();
    assert_eq!(saved(harness.state()).default_profile().settings.font_size, 72.0, "sizes stay within 6–72");

    harness.get_by_label("Underline").click();
    harness.get_by_label("Blinking cursor").click();
    harness.run();
    let look = harness.state().shared.look(None);
    assert_eq!(look.cursor_shape, alacritty_terminal::vte::ansi::CursorShape::Underline);
    assert!(!look.cursor_blink);

    harness.get_by_label("Restore Defaults").click();
    harness.run();
    let restored = saved(harness.state()).default_profile().settings.clone();
    assert_eq!((restored.font_size, restored.cursor_blinks), (13.0, true));
}

#[test]
fn profiles_are_added_renamed_made_default_and_deleted_after_asking() {
    let mut harness = settings("profiles", 0, true, |_| {});
    harness.run();
    assert!(harness.get_by_label("Delete Profile").accesskit_node().is_disabled(), "the last profile can't be deleted");
    harness.get_by_label("New Profile").click();
    harness.run();
    assert_eq!(saved(harness.state()).profiles.len(), 2);
    assert_eq!(harness.state().ui.page_controls(&harness.state().shared, "Profiles")[0].value, json!("New Profile"), "the new profile is selected");

    select_all_and_type(&mut harness, "Name", "Work");
    let names: Vec<String> = saved(harness.state()).profiles.iter().map(|p| p.name.clone()).collect();
    assert_eq!(names, ["Basic", "Work"]);

    let state = harness.state_mut();
    state.ui.set_control(&mut state.shared, "Profiles", "Run command", &json!("ssh build-box")).unwrap();
    harness.get_by_label("Use as Default").click();
    harness.run();
    let settings = saved(harness.state());
    assert_eq!(settings.default_profile().name, "Work");
    assert_eq!(settings.default_profile().settings.startup_command, "ssh build-box");
    assert!(harness.get_by_label("Use as Default").accesskit_node().is_disabled());

    harness.get_by_label("Duplicate").click();
    harness.run();
    assert_eq!(harness.state().ui.page_controls(&harness.state().shared, "Profiles")[0].value, json!("Work copy"));
    picture(&mut harness, "settings-profiles-three.png");

    // Delete asks first, and Cancel keeps the profile.
    harness.get_by_label("Delete Profile").click();
    harness.run();
    harness.get_by_label("Delete the profile “Work copy”?");
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(saved(harness.state()).profiles.len(), 3);
    harness.get_by_label("Delete Profile").click();
    harness.run();
    harness.get_by_label("Delete").click();
    harness.run();
    let names: Vec<String> = saved(harness.state()).profiles.iter().map(|p| p.name.clone()).collect();
    assert_eq!(names, ["Basic", "Work"]);
}

#[test]
fn choosing_a_preset_colors_the_terminals_and_imported_ones_can_be_removed() {
    let mut harness = settings("presets", 4, true, |_| {});
    harness.run();
    assert!(harness.get_by_label("Remove").accesskit_node().is_disabled(), "built-in presets can't be removed");
    harness.get_by_label("Nord").click();
    harness.run();
    assert_eq!(saved(harness.state()).default_profile().settings.preset, "Nord");
    assert_eq!(harness.state().shared.look(None).palette.background, egui::Color32::from_rgb(0x2e, 0x34, 0x40));

    harness.get_by_label("Light").click();
    harness.run();
    assert_eq!(saved(harness.state()).color_scheme, ht_core::settings::ColorScheme::Light);

    let file = temp_dir("preset-file").join("Mine.itermcolors");
    std::fs::write(
        &file,
        "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Background Color</key><dict>\
         <key>Red Component</key><real>1</real><key>Green Component</key><real>0</real>\
         <key>Blue Component</key><real>0</real></dict></dict></plist>",
    )
    .unwrap();
    harness.state_mut().shared.chosen_file = Some(file);
    harness.get_by_label("Import iTerm2 Preset…").click();
    harness.run();
    assert_eq!(saved(harness.state()).default_profile().settings.preset, "Mine");
    assert_eq!(harness.state().shared.look(None).palette.background, egui::Color32::from_rgb(255, 0, 0));
    harness.get_by_label("Remove").click();
    harness.run();
    let settings = saved(harness.state());
    assert!(settings.imported_presets.is_empty());
    assert_eq!(settings.default_profile().settings.preset, "");
}

#[test]
fn window_size_is_clamped_reset_and_handed_to_the_windows() {
    let mut harness = settings("grid", 3, true, |_| {});
    harness.run();
    select_all_and_type(&mut harness, "Columns", "150");
    assert_eq!(saved(harness.state()).window_columns, 150);
    harness.get_by_label("Increase Rows").click();
    harness.run();
    assert_eq!(saved(harness.state()).window_rows, ht_core::settings::DEFAULT_GRID.1 + 1);

    let state = harness.state_mut();
    state.ui.set_control(&mut state.shared, "Window", "Columns", &json!(5)).unwrap();
    state.ui.set_control(&mut state.shared, "Window", "Rows", &json!(9999)).unwrap();
    let settings = saved(harness.state());
    assert_eq!((settings.window_columns, settings.window_rows), (20, 500));

    harness.get_by_label("Reset").click();
    harness.get_by_label("Apply to Open Windows").click();
    harness.get_by_label("Use Front Window's Size").click();
    harness.run();
    let settings = saved(harness.state());
    assert_eq!((settings.window_columns, settings.window_rows), ht_core::settings::DEFAULT_GRID);
    assert_eq!(harness.state().ui.actions, [SettingsAction::ApplyToOpenWindows, SettingsAction::UseFrontWindowSize]);

    harness.get_by_label("Show columns × rows while resizing").click();
    harness.run();
    assert!(!saved(harness.state()).show_size_while_resizing);
}

#[test]
fn terminal_page_saves_each_choice() {
    let mut harness = settings("terminal", 2, true, |_| {});
    harness.run();
    harness.get_by_label(herbs_terminal::commands::META_KEY_SETTING).click();
    harness.get_by_label("Ask before closing a tab with running processes").click();
    harness.run();
    let state = harness.state_mut();
    state.ui.set_control(&mut state.shared, "Terminal", "Bell", &json!("Visual (flash)")).unwrap();
    state.ui.set_control(&mut state.shared, "Terminal", "New tabs open in", &json!("Home folder")).unwrap();
    state.ui.set_control(&mut state.shared, "Terminal", "Scrollback", &json!("2,000,000")).unwrap();
    assert!(state.ui.set_control(&mut state.shared, "Terminal", "Bell", &json!("Loud")).is_err());
    let settings = saved(harness.state());
    let profile = &settings.default_profile().settings;
    // The click turns the default over: off on the Mac and the PC, on under Linux.
    let meta = !ht_core::profile::ProfileSettings::default().option_as_meta;
    assert!(profile.option_as_meta == meta && harness.state().shared.look(None).option_as_meta == meta);
    assert_eq!((profile.bell, profile.scrollback_lines), (ht_core::profile::Bell::Visual, 1_000_000));
    assert_eq!(settings.new_tabs_open_in, ht_core::settings::NewTabFolder::Home);
    assert!(!settings.ask_before_closing);
}

#[test]
fn every_page_lists_the_macs_controls() {
    let mac: [(&str, &[(&str, &str)]); 5] = [
        ("Profiles", &[("choice", "Profiles"), ("button", "New Profile"), ("button", "Duplicate"), ("button", "Delete Profile"),
            ("text", "Name"), ("text", "Run command"), ("text", "Start in"), ("button", "Use as Default")]),
        ("Text", &[("choice", "Font"), ("number", "Size"), ("choice", "Cursor"), ("slider", "Background opacity"),
            ("toggle", "Blur behind the terminal"), ("toggle", "Blinking cursor"), ("display", "Preview"), ("button", "Restore Defaults")]),
        ("Terminal", &[("toggle", herbs_terminal::commands::META_KEY_SETTING), ("number", "Scrollback"), ("choice", "Bell"), ("choice", "When the shell exits"), ("choice", "New tabs open in"),
            ("toggle", "Restore windows and tabs when Herb's Terminal opens"), ("toggle", "Ask before closing a tab with running processes"),
            ("text", "Except for"), ("toggle", "Copy text when it's selected"), ("toggle", "Right-click pastes"), ("toggle", "Ask before pasting several lines")]),
        ("Window", &[("toggle", "Show columns × rows while resizing"), ("number", "Columns"), ("number", "Rows"),
            ("button", "Apply to Open Windows"), ("button", "Use Front Window's Size"), ("button", "Reset")]),
        ("Colors", &[("choice", "Color scheme"), ("choice", "Color preset"), ("button", "Import iTerm2 Preset…"), ("button", "Remove")]),
    ];
    let shared = Shared::for_tests(&temp_dir("controls"));
    let ui = SettingsUi::default();
    for (page, expected) in mac {
        let controls = ui.page_controls(&shared, page);
        let found: Vec<(&str, &str)> = controls.iter().map(|c| (c.kind, c.label.as_str())).collect();
        assert_eq!(found, expected, "{page}");
    }
    let colors = ui.page_controls(&shared, "Colors");
    assert_eq!(colors[1].choices, ["macOS Terminal Basic", "Gruvbox Dark", "Nord", "Solarized Dark", "Solarized Light", "Tango Dark", "Tango Light"]);
    let text = ui.page_controls(&shared, "Text");
    assert_eq!(text[0].value, json!("SF Mono Terminal (Basic)"));
    assert_eq!(text[1].range, Some((6.0, 72.0)));
    if cfg!(target_os = "macos") {
        assert!(text[0].choices.iter().any(|f| f == "Menlo"), "installed monospaced fonts are listed: {:?}", text[0].choices);
        assert!(!text[0].choices.iter().any(|f| f == "Helvetica"), "proportional fonts are not");
    }
}

#[test]
fn pictures_of_every_page() {
    let names = ["profiles", "text", "terminal", "window", "colors", "shortcuts"];
    for (page, name) in names.iter().enumerate() {
        let mut harness = settings(&format!("picture-{name}"), page, true, |_| {});
        harness.run();
        picture(&mut harness, &format!("settings-{name}.png"));
    }
    let mut harness = settings("picture-light", 4, false, |_| {});
    harness.run();
    picture(&mut harness, "settings-colors-light.png");
    for (page, name) in names.iter().enumerate() {
        let mut harness = settings(&format!("picture-light-{name}"), page, false, |_| {});
        harness.run();
        picture(&mut harness, &format!("light-settings-{name}.png"));
    }
}

/// The value a shortcut's row (or the line under the list) shows.
fn shortcut_shown(harness: &Harness<'_, State>, label: &str) -> String {
    let state = harness.state();
    state.ui.page_controls(&state.shared, "Shortcuts").into_iter().find(|c| c.label == label).map(|c| c.value.as_str().unwrap_or("").to_string()).expect(label)
}

#[test]
fn a_shortcut_is_changed_by_clicking_its_row_and_pressing_keys() {
    let ctrl_shift = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
    let mac = cfg!(target_os = "macos");
    let with = if mac { egui::Modifiers { shift: true, ..egui::Modifiers::COMMAND } } else { ctrl_shift };
    let shown = |key: &str| if mac { format!("⇧⌘{key}") } else { format!("Ctrl+Shift+{key}") };
    let mut harness = settings("shortcuts", 5, true, |_| {});
    harness.run();
    let old = shortcut_shown(&harness, "Main Menu ▸ New Tab");
    assert!(!old.is_empty());
    harness.get_by_label("Main Menu ▸ New Tab").click();
    harness.run();
    assert!(shortcut_shown(&harness, "Note").starts_with("Press the new keys"));

    // Typing, and keys another command has, aren't taken: the window says why and goes on listening.
    harness.key_press(egui::Key::A);
    harness.run();
    assert!(shortcut_shown(&harness, "Note").contains("can't be used"), "{}", shortcut_shown(&harness, "Note"));
    harness.key_press_modifiers(with, egui::Key::O);
    harness.run();
    assert_eq!(shortcut_shown(&harness, "Note"), format!("{} already belongs to Tab Overview. Clear or change that one first.", shown("O")));
    assert_eq!(shortcut_shown(&harness, "Main Menu ▸ New Tab"), old);

    harness.key_press_modifiers(with, egui::Key::Y);
    harness.run();
    assert_eq!(shortcut_shown(&harness, "Main Menu ▸ New Tab"), shown("Y"));
    assert_eq!(saved(harness.state()).shortcuts.len(), 1);

    // Esc keeps what was there.
    harness.get_by_label("Main Menu ▸ New Window").click();
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.key_press_modifiers(with, egui::Key::U);
    harness.run();
    assert_ne!(shortcut_shown(&harness, "Main Menu ▸ New Window"), shown("U"), "nothing listens after Esc");

    // Clear, Use Default, and Restore Defaults, which asks with Cancel first.
    harness.get_by_label("Clear").click();
    harness.run();
    assert_eq!(shortcut_shown(&harness, "Main Menu ▸ New Window"), "");
    harness.get_by_label("Use Default").click();
    harness.run();
    assert_ne!(shortcut_shown(&harness, "Main Menu ▸ New Window"), "");
    harness.get_by_label("Restore Defaults").click();
    harness.run();
    harness.get_by_label("Put every shortcut back?");
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(shortcut_shown(&harness, "Main Menu ▸ New Tab"), shown("Y"), "Return is Cancel");
    harness.get_by_label("Restore Defaults").click();
    harness.run();
    harness.get_by_label("Restore").click();
    harness.run();
    assert_eq!(shortcut_shown(&harness, "Main Menu ▸ New Tab"), old);
    assert!(saved(harness.state()).shortcuts.is_empty());
}

#[test]
fn a_default_whose_keys_were_given_away_says_so() {
    let mut harness = settings("shortcuts-default", 5, true, |_| {});
    harness.run();
    let state = harness.state_mut();
    let print = herbs_terminal::commands::shortcut(&herbs_terminal::commands::Command::Print).unwrap();
    state.shared.settings.shortcuts.insert("Print".into(), String::new());
    state.shared.settings.shortcuts.insert("PinTab".into(), herbs_terminal::shortcuts::text(&print));
    herbs_terminal::shortcuts::apply(&state.shared.settings.shortcuts);
    state.ui.set_control(&mut state.shared, "Shortcuts", "Shell ▸ Print…", &json!(null)).unwrap();
    state.ui.set_control(&mut state.shared, "Shortcuts", "Use Default", &json!(null)).unwrap();
    assert!(shortcut_shown(&harness, "Note").contains("belongs to Pin Tab now"), "{}", shortcut_shown(&harness, "Note"));
    assert_eq!(shortcut_shown(&harness, "Shell ▸ Print…"), "");
    let state = harness.state_mut();
    state.shared.settings.shortcuts.clear();
    herbs_terminal::shortcuts::apply(&state.shared.settings.shortcuts);
}

#[test]
fn pictures_of_the_shortcuts_page_listening_refusing_and_asking() {
    let mac = cfg!(target_os = "macos");
    let with = if mac { egui::Modifiers { shift: true, ..egui::Modifiers::COMMAND } } else { egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE } };
    for dark in [true, false] {
        let prefix = if dark { "" } else { "light-" };
        let mut harness = settings(&format!("shortcut-pictures-{dark}"), 5, dark, |s| {
            s.shared.settings.shortcuts.insert("NewWindow".into(), "ctrl+alt+N".into());
            herbs_terminal::shortcuts::apply(&s.shared.settings.shortcuts);
        });
        harness.run();
        harness.get_by_label("Main Menu ▸ New Tab").click();
        harness.run();
        picture(&mut harness, &format!("{prefix}settings-shortcuts-recording.png"));
        harness.key_press_modifiers(with, egui::Key::O);
        harness.run();
        picture(&mut harness, &format!("{prefix}settings-shortcuts-taken.png"));
        harness.get_by_label("Restore Defaults").click();
        harness.run();
        picture(&mut harness, &format!("{prefix}settings-shortcuts-restore.png"));
        harness.key_press(egui::Key::Escape);
        harness.run();
        harness.event(egui::Event::PointerMoved(egui::pos2(280.0, 250.0)));
        harness.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -420.0), modifiers: egui::Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel });
        harness.run_steps(12);
        picture(&mut harness, &format!("{prefix}settings-shortcuts-scrolled.png"));
    }
    herbs_terminal::shortcuts::apply(&Default::default());
}
