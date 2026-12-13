//! The question a link with an unusual scheme brings up, drawn off screen.

mod common;

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::window::{Dialog, Shared, Window};

const TARGET: &str = "ms-msdt:/id PCWDiagnostic /skip force /param a-very-long-parameter-that-has-to-wrap-inside-the-box-and-still-show-whole";

fn asking(name: &str, dark: bool) -> Harness<'static, (Window, Shared)> {
    let (mut shared, dir) = common::shared(name);
    // Links are noted, as in a test copy, never opened.
    shared.scene = Some(herbs_terminal::scene::Scene { name: "main".into(), home: dir.clone(), app_folder: dir, test_bridge: true, test_desktop: false, shell: None });
    let mut window = Window::new(1, egui::ViewportId::ROOT);
    window.dialog = Some(Dialog::OpenLink { target: TARGET.into() });
    let mut h = common::harness_in([826.0, 519.0], dark, (window, shared), move |ui, (window, shared)| {
        let chrome = herbs_terminal::theme::Chrome::of(dark);
        ui.painter().rect_filled(ui.max_rect(), 0.0, chrome.panel);
        window.dialogs(&ui.ctx().clone(), shared, &chrome);
    });
    h.run();
    h
}

#[test]
fn the_whole_address_is_shown_and_return_cancels() {
    for dark in [true, false] {
        let mut h = asking("link-return", dark);
        h.get_by_label("Open this link?");
        h.get_by_label(TARGET);
        common::picture(&mut h, if dark { "link-question.png" } else { "link-question-light.png" });
        h.key_press(Key::Enter);
        h.run();
        assert!(h.state().0.dialog.is_none() && h.state().1.opened.is_empty());
    }
    let mut h = asking("link-cancel", true);
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.state().0.dialog.is_none() && h.state().1.opened.is_empty());
}

#[test]
fn open_opens_exactly_what_was_shown() {
    let mut h = asking("link-open", true);
    h.get_by_label("Open").click();
    h.run();
    assert!(h.state().0.dialog.is_none());
    assert_eq!(h.state().1.opened, [TARGET]);
}
