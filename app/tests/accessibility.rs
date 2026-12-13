//! Assistive technology and the feature tests find the toolbar's buttons by their identifiers, and read a dimmed
//! button's hint; the window's own move and resize areas are no stop for the keyboard.

mod common;

use egui_kittest::kittest::{NodeT, Queryable};
use herbs_terminal::widgets;

#[test]
fn toolbar_buttons_carry_their_identifiers_and_a_dimmed_one_its_hint() {
    let chrome = common::chrome();
    let mut harness = common::harness([200.0, 60.0], (), move |ui, _| {
        ui.horizontal(|ui| {
            widgets::tool_button(ui, &chrome, herbs_terminal::icons::PUSH_PIN, "New Tab", "New Tab (Ctrl+Shift+T)\nOpen another local terminal.", false, "toolbar.newTab");
            widgets::tool_button_unavailable(ui, &chrome, herbs_terminal::icons::PUSH_PIN, "Keep on Top", "Keep on Top\nUse the window menu.", "toolbar.keepOnTop");
        });
    });
    harness.run();
    let new_tab = harness.get_by_label("New Tab");
    assert_eq!(new_tab.accesskit_node().author_id(), Some("toolbar.newTab"));
    // The hint's first line names the button again: screen readers get the rest, and the shortcut on its own.
    // UI Automation has nowhere AccessKit puts the shortcut, so on Windows the description names it.
    let description = if cfg!(windows) { "Open another local terminal. Shortcut: Ctrl+Shift+T." } else { "Open another local terminal." };
    assert_eq!(new_tab.accesskit_node().description().as_deref(), Some(description));
    assert_eq!(new_tab.accesskit_node().data().keyboard_shortcut(), Some("Ctrl+Shift+T"));
    let keep = harness.get_by_label("Keep on Top");
    assert_eq!(keep.accesskit_node().author_id(), Some("toolbar.keepOnTop"));
    assert!(keep.accesskit_node().is_disabled());
    assert_eq!(keep.accesskit_node().description().as_deref(), Some("Use the window menu."));
}

#[test]
fn the_title_band_and_window_edges_take_no_keyboard_focus() {
    let mut harness = common::window_harness_in([300.0, 200.0], true, (), |ui, _| {
        herbs_terminal::titlebar::title_band(ui, Some("Settings"), true, &common::chrome());
        herbs_terminal::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), true, &common::chrome());
    });
    harness.run();
    let focusable: Vec<String> = harness
        .query_all(egui_kittest::kittest::by())
        .filter(|n| n.accesskit_node().data().supports_action(egui::accesskit::Action::Focus) && n.accesskit_node().label().is_none_or(|l| l.is_empty()))
        .map(|n| format!("{:?} {:?}", n.accesskit_node().role(), n.accesskit_node().bounding_box()))
        .collect();
    assert!(focusable.is_empty(), "unnamed controls the keyboard stops on: {focusable:?}");
}
