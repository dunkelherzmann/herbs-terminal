//! Manage Macros off screen, and the Macros menu: names, what each types, renaming, deleting and locking.

mod common;

use common::{picture, shared, style};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::commands::{Command, MenuContext, main_menu};
use herbs_terminal::macros_ui::MacrosWindow;
use herbs_terminal::theme::Chrome;
use herbs_terminal::window::Shared;
use ht_core::macros::{Step, to_text};
use serde_json::json;

struct State {
    window: MacrosWindow,
    shared: Shared,
}

fn saved(name: &str, password: bool) -> Shared {
    let (mut shared, _) = shared(name);
    if password {
        shared.vault.set_admin_password("test-password", None).unwrap();
    } else {
        shared.vault.choose_plain_text().unwrap();
    }
    let step = |wait_ms, text: &str| Step { wait_ms, text: text.into() };
    shared.vault.save_macro("Deploy web", &to_text(&[step(0, "cd /srv/web\r"), step(1500, "git pull\r"), step(2000, "make deploy\r")])).unwrap();
    shared.vault.save_macro("Answer yes", &to_text(&[step(0, "y")])).unwrap();
    shared
}

fn harness<'a>(shared: Shared, dark: bool) -> Harness<'a, State> {
    let window = MacrosWindow::open(&shared);
    Harness::builder().with_size([520.0, 320.0]).with_pixels_per_point(2.0).renderer(common::gpu()).build_ui_state(
        move |ui, state: &mut State| {
            style(ui.ctx(), dark);
            let full = ui.ctx().content_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(full));
            state.window.window(&mut child, &mut state.shared, &Chrome::of(dark));
        },
        State { window, shared },
    )
}

fn names(h: &Harness<'_, State>) -> Vec<String> {
    h.state().shared.vault.macro_names().unwrap()
}

#[test]
fn macros_are_listed_renamed_and_deleted_after_asking() {
    for dark in [true, false] {
        let prefix = if dark { "" } else { "light-" };
        let mut h = harness(saved(&format!("macros-{dark}"), true), dark);
        h.run();
        h.get_by_label("Answer yes, 1 character, Encrypted");
        h.get_by_label("Deploy web, 3 lines, 4 seconds, Encrypted").click();
        h.run();
        picture(&mut h, &format!("{prefix}macros.png"));
        h.get_by_label("Rename").click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.get_by_label("Name").type_text("answer YES");
        h.key_press(egui::Key::Enter);
        h.run();
        h.get_by_label("A macro is already called “answer YES”.");
        picture(&mut h, &format!("{prefix}macros-rename.png"));
        h.key_press(egui::Key::Escape);
        h.run();
        assert_eq!(names(&h), ["Answer yes", "Deploy web"]);
        let state = h.state_mut();
        state.window.run(&mut state.shared, "rename", &json!(null));
        state.window.run(&mut state.shared, "name", &json!("Publish"));
        state.window.run(&mut state.shared, "save", &json!(null));
        h.run();
        assert_eq!(names(&h), ["Answer yes", "Publish"]);
        h.get_by_label("Delete").click();
        h.run();
        picture(&mut h, &format!("{prefix}macros-delete.png"));
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(names(&h).len(), 2, "Return is Cancel");
        h.get_by_label("Delete").click();
        h.run();
        h.get_all_by_label("Delete").last().unwrap().click();
        h.run();
        assert_eq!(names(&h), ["Answer yes"]);
    }
}

#[test]
fn locked_macros_show_their_names_and_ask_for_the_password() {
    for dark in [true, false] {
        let prefix = if dark { "" } else { "light-" };
        let mut shared = saved(&format!("macros-locked-{dark}"), true);
        shared.vault.lock();
        let mut h = harness(shared, dark);
        h.run();
        h.get_by_label("Skip").click();
        h.run();
        h.get_by_label("Deploy web, Locked, Encrypted");
        h.get_by_label("2 macros are locked until you enter the Administrator Password.");
        picture(&mut h, &format!("{prefix}macros-locked.png"));
    }
}

#[test]
fn an_empty_list_says_how_to_record_one() {
    for dark in [true, false] {
        let (mut empty, _) = shared(&format!("macros-empty-{dark}"));
        empty.vault.choose_plain_text().unwrap();
        let mut h = harness(empty, dark);
        h.run();
        h.get_by_label("No macros. Record one with Shell ▸ Macros ▸ Start Recording.");
        picture(&mut h, &format!("{}macros-empty.png", if dark { "" } else { "light-" }));
    }
}

#[test]
fn the_menu_follows_the_recording_the_lock_and_the_list() {
    let find = |c: &MenuContext, path: &str| herbs_terminal::menu::find(&main_menu(c), path);
    let mut c = MenuContext::default();
    assert_eq!(find(&c, "Shell ▸ Macros ▸ Start Recording"), Some(Command::RecordMacro));
    assert_eq!(find(&c, "Shell ▸ Macros ▸ No Macros"), None, "greyed out");
    c.macros = vec!["Deploy".into()];
    c.recording = true;
    assert_eq!(find(&c, "Shell ▸ Macros ▸ Stop Recording…"), Some(Command::RecordMacro));
    assert_eq!(find(&c, "Shell ▸ Macros ▸ Deploy"), Some(Command::PlayMacro("Deploy".into())));
    c.macros_locked = true;
    assert_eq!(find(&c, "Shell ▸ Macros ▸ Deploy"), None);
    assert_eq!(find(&c, "Shell ▸ Macros ▸ Unlock…"), Some(Command::UnlockMacros));
}
