//! The Settings window (⌘,): Profiles, Text, Terminal, Window, Colors and Shortcuts.
//!
//! Every change goes straight into `shared.settings` and is saved, so open windows follow it on their next frame.
//! The two window-size buttons that need the terminal windows come back to the caller as `SettingsAction`s.
//! `SettingsUi::page_controls` and `SettingsUi::set_control` let the test bridge read and change the controls the
//! way a person would.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Align, Align2, Color32, FontFamily, FontId, Id, Layout, Pos2, Rect, Sense, Stroke, UiBuilder, Vec2, pos2, vec2};
use ht_core::presets::{self, BASIC_TITLE, Rgba};
use ht_core::profile::{Bell, CursorShape, OPACITY_RANGE, ProfileSettings, SCROLLBACK_RANGE, SIZE_RANGE, ShellExit};
use ht_core::settings::{COLUMNS_RANGE, ColorScheme, DEFAULT_GRID, NewTabFolder, ROWS_RANGE, parse_program_list, program_list};
use serde_json::{Value, json};

use crate::theme::Chrome;
use crate::window::Shared;

/// The pages, in toolbar order.
pub const PAGES: [&str; 6] = ["Profiles", "Text", "Terminal", "Window", "Colors", "Shortcuts"];
const SHORTCUTS: usize = 5;
/// The window's width in points.
pub const WIDTH: f32 = 560.0;
/// Each page's window height on macOS, title bar included.
const MAC_HEIGHTS: [f32; 6] = [380.0, 380.0, 435.0, 238.0, 479.0, 479.0];
/// The macOS title bar, which the Settings toolbar sits under. Elsewhere the system title bar is outside the window.
const MAC_TITLE_BAR: f32 = 32.0;
// Linux draws the window's frame itself, with a title bar as tall as the Mac's.
const TITLE_BAR: f32 = if cfg!(target_os = "macos") || crate::titlebar::OWN_FRAME { MAC_TITLE_BAR } else { 0.0 };

const PAGE_ICONS: [&str; 6] = ["\u{E6F6}", "\u{E6EE}", "\u{EAE8}", "\u{E5DA}", "\u{E6C8}", "\u{E2D8}"];
const PAGE_WIDTHS: [f32; 6] = [55.0, 55.0, 57.0, 55.0, 55.0, 60.0];
const PAGE_HINTS: [&str; 6] = [
    "Profiles\nAdd, duplicate, rename and delete profiles, and pick the one the other pages edit.",
    "Text\nThe profile's font, size, cursor and transparency.",
    "Terminal\nKeyboard, scrollback, bell, new tabs and closing.",
    "Window\nThe size of new windows and the size badge.",
    "Colors\nThe color scheme and the profile's color preset.",
    "Shortcuts\nThe keys that run each command.",
];
const ICON_PLUS: &str = "\u{E3D4}";
const ICON_MINUS: &str = "\u{E32A}";

/// How the stock face shows in the Font menu; it stands for an empty font family.
pub const BASIC_FONT: &str = "SF Mono Terminal (Basic)";
const NEW_TABS: [(&str, NewTabFolder); 2] =
    [("Same folder as the current tab", NewTabFolder::SameFolder), ("Home folder", NewTabFolder::Home)];
const SCHEMES: [(&str, ColorScheme); 3] =
    [("System", ColorScheme::System), ("Light", ColorScheme::Light), ("Dark", ColorScheme::Dark)];
/// Where the stock face (Terminal's SF Mono Terminal) is read from, as `fonts.rs` does.
const TERMINAL_FONT_PATHS: [&str; 2] =
    ["/System/Applications/Utilities/Terminal.app/Contents/Resources/Fonts/SFMono-Terminal.ttf", "/System/Library/Fonts/SFNSMono.ttf"];
const PREVIEW_TEXT: &str = "user@host ~ % ls -la\nThe quick brown fox — 0O 1lI {}[]";

const EDITING_HINT: &str = "Editing profile\nChoose another profile on the Profiles page.";
const SIZE_HINT: &str = "Font size\nPoints, 6–72. The Zoom menu changes it too.";
const SCROLLBACK_HINT: &str = "Scrollback\nHow many lines each tab keeps above the screen (100–1,000,000).";
const COLUMNS_HINT: &str = "Columns\nCharacters per line in new windows: the first number the size badge shows.";
const ROWS_HINT: &str = "Rows\nLines of text in new windows: the second number the size badge shows.";

/// What the window must do for a Settings button: resizing needs the terminal windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    /// Resize every open window to `settings.window_columns` × `settings.window_rows`.
    ApplyToOpenWindows,
    /// Copy the front window's columns and rows into the settings (and save them).
    UseFrontWindowSize,
}

/// One control on a page, as the test bridge reports it (names and kinds from `parity/tests/BRIDGE.md`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ControlInfo {
    /// toggle, text, number, slider, choice, button or display.
    pub kind: &'static str,
    pub label: String,
    pub value: Value,
    #[serde(rename = "options", skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// A number's or slider's lowest and highest value; reported to the bridge as `min` and `max`.
    #[serde(skip)]
    pub range: Option<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<f64>,
    pub enabled: bool,
}

impl ControlInfo {
    fn new(kind: &'static str, label: &str, value: Value) -> ControlInfo {
        ControlInfo { kind, label: label.to_string(), value, choices: Vec::new(), range: None, min: None, max: None, enabled: true }
    }

    fn button(label: &str, enabled: bool) -> ControlInfo {
        ControlInfo { enabled, ..ControlInfo::new("button", label, Value::Null) }
    }

    fn choice(label: &str, value: &str, choices: Vec<String>) -> ControlInfo {
        ControlInfo { choices, ..ControlInfo::new("choice", label, json!(value)) }
    }

    fn number(kind: &'static str, label: &str, value: Value, range: (f64, f64)) -> ControlInfo {
        ControlInfo { range: Some(range), min: Some(range.0), max: Some(range.1), ..ControlInfo::new(kind, label, value) }
    }
}

/// The Settings window's own state: the page, the profile being edited, and questions it is asking.
#[derive(Default)]
pub struct SettingsUi {
    pub page: usize,
    /// The profile the Profiles, Text, Terminal and Colors pages edit; `None` (or a deleted one) means the default.
    pub editing: Option<String>,
    /// Buttons the window must carry out; the caller takes them after `show`.
    pub actions: Vec<SettingsAction>,
    /// The profile Delete Profile is asking about.
    confirm_delete: Option<String>,
    /// A message to show (title, text), such as a preset that couldn't be imported.
    message: Option<(String, String)>,
    /// The Name field's text while it is edited, with the profile it belongs to.
    name_edit: Option<(String, String)>,
    /// Font families already handed to egui for the preview.
    loaded_fonts: HashSet<String>,
    /// Shortcuts: the command selected in the list, whether the next keys pressed become its shortcut, and what the
    /// line under the list says about the last change.
    shortcut: Option<crate::commands::Command>,
    recording: bool,
    shortcut_note: String,
    /// Restore Defaults is asking.
    confirm_shortcuts: bool,
    /// Keys the test bridge presses in this window, added to its next frame's input.
    pub injected: Vec<egui::Event>,
}

/// Shows the Settings window; returns false once it is closed.
pub fn show(ctx: &egui::Context, state: &mut SettingsUi, shared: &mut Shared) -> bool {
    let mut open = true;
    let page = state.page.min(PAGES.len() - 1);
    let mut builder = egui::ViewportBuilder::default()
        .with_title(PAGES[page])
        .with_inner_size([WIDTH, page_height(page)])
        .with_resizable(false)
        .with_minimize_button(false)
        .with_maximize_button(false);
    if cfg!(target_os = "macos") {
        // The page's name is drawn by `contents`, centred; the system would put it at the left.
        builder = builder.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    } else {
        builder = builder.with_decorations(!crate::titlebar::OWN_FRAME);
    }
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("settings"), builder, |ui, _| {
        crate::theme::follow_scheme(ui.ctx());
        if !state.injected.is_empty() {
            let events = std::mem::take(&mut state.injected);
            ui.ctx().input_mut(|i| i.events.extend(events));
        }
        record(ui.ctx(), state, shared);
        let close_key = ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W));
        if ui.ctx().input(|i| i.viewport().close_requested()) || close_key {
            open = false;
        }
        window(ui, state, shared);
    });
    state.recording &= open;
    open
}

/// The whole window: its pages, and on Linux the title band's buttons and the window's outline. Tests call it too.
pub fn window(ui: &mut egui::Ui, state: &mut SettingsUi, shared: &mut Shared) {
    record(ui.ctx(), state, shared);
    contents(ui, state, shared);
    let chrome = Chrome::of(shared.dark);
    crate::titlebar::title_band(ui, None, false, &chrome);
    crate::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), false, &chrome);
}

/// The window's inner height for a page.
pub fn page_height(page: usize) -> f32 {
    MAC_HEIGHTS[page.min(PAGES.len() - 1)] - MAC_TITLE_BAR + TITLE_BAR
}

/// Draws the toolbar and the current page into `ui` (the whole window). Tests call it directly.
pub fn contents(ui: &mut egui::Ui, state: &mut SettingsUi, shared: &mut Shared) {
    let chrome = Chrome::of(shared.dark);
    let full = ui.max_rect();
    // Positions below are in points from the top of the window (title bar included).
    let o = full.min + vec2(0.0, TITLE_BAR - MAC_TITLE_BAR);
    ui.painter().rect_filled(full, 0.0, chrome.panel);
    let band = Rect::from_min_max(full.min, pos2(full.max.x, o.y + 88.0));
    // The title and page buttons sit on a band a shade lighter than the page in dark, as in the original.
    ui.painter().rect_filled(band, 0.0, if chrome.dark { Color32::from_gray(0x26) } else { chrome.bar });
    // A faint line under the page buttons; the Colors page has none, as in the original.
    if state.page.min(PAGES.len() - 1) != 4 {
        ui.painter().hline(full.x_range(), band.max.y - 0.5, Stroke::new(1.0, chrome.separator));
    }
    // The title is the page's name, centred in the title bar, as the original shows it.
    if cfg!(target_os = "macos") || crate::titlebar::OWN_FRAME {
        let title = PAGES[state.page.min(PAGES.len() - 1)];
        ui.painter().text(pos2(full.center().x, full.top() + MAC_TITLE_BAR / 2.0), Align2::CENTER_CENTER, title, FontId::new(13.0, FontFamily::Name(crate::fonts::UI_TITLE.into())), chrome.text);
    }
    toolbar(ui, o, state, &chrome);
    ui.style_mut().spacing.interact_size.y = 24.0;
    ui.style_mut().spacing.icon_width = 16.0;
    ui.style_mut().spacing.icon_width_inner = 10.0;
    ui.style_mut().spacing.icon_spacing = 6.0;
    match state.page.min(PAGES.len() - 1) {
        0 => profiles_page(ui, o, state, shared, &chrome),
        1 => text_page(ui, o, state, shared, &chrome),
        2 => terminal_page(ui, o, state, shared, &chrome),
        3 => window_page(ui, o, state, shared, &chrome),
        SHORTCUTS => shortcuts_page(ui, o, state, shared, &chrome),
        _ => colors_page(ui, o, state, shared, &chrome),
    }
    questions(ui.ctx(), state, shared, &chrome);
}

// ------------------------------------------------------------------------------------------------ state helpers

impl SettingsUi {
    /// The profile the pages edit: the chosen one while it exists, otherwise the default.
    pub fn editing_id(&self, shared: &Shared) -> String {
        self.editing
            .as_ref()
            .filter(|id| shared.settings.profiles.iter().any(|p| &p.id == *id))
            .cloned()
            .unwrap_or_else(|| shared.settings.default_profile_id.clone())
    }

    fn editing_name(&self, shared: &Shared) -> String {
        shared.settings.profile(Some(&self.editing_id(shared))).name.clone()
    }

    fn profile<'a>(&self, shared: &'a Shared) -> &'a ProfileSettings {
        shared.settings.settings_for(Some(&self.editing_id(shared)))
    }

    /// Changes the edited profile and saves.
    fn change(&self, shared: &mut Shared, change: impl FnOnce(&mut ProfileSettings)) {
        let id = self.editing_id(shared);
        shared.settings.update(Some(&id), change);
        shared.save_settings();
    }

    fn new_profile(&mut self, shared: &mut Shared) {
        self.editing = Some(shared.settings.add_profile("New Profile", None));
        shared.save_settings();
    }

    fn duplicate_profile(&mut self, shared: &mut Shared) {
        let id = self.editing_id(shared);
        self.editing = Some(shared.settings.duplicate_profile(&id));
        shared.save_settings();
    }

    /// Delete Profile asks first; nothing happens until Delete is chosen.
    fn ask_delete(&mut self, shared: &Shared) {
        if shared.settings.profiles.len() > 1 {
            self.confirm_delete = Some(self.editing_id(shared));
        }
    }

    /// The question Settings is asking, for the test bridge: heading, text and buttons (default first).
    pub fn bridge_dialog(&self, shared: &Shared) -> Option<(String, String, Vec<String>)> {
        if let Some(id) = &self.confirm_delete {
            let name = &shared.settings.profile(Some(id)).name;
            let text = "Tabs using it switch to the default profile. This can't be undone.".to_string();
            return Some((format!("Delete the profile “{name}”?"), text, vec!["Cancel".into(), "Delete".into()]));
        }
        if self.confirm_shortcuts {
            return Some((RESTORE_SHORTCUTS.0.into(), RESTORE_SHORTCUTS.1.into(), vec!["Cancel".into(), "Restore".into()]));
        }
        self.message.as_ref().map(|(title, text)| (title.clone(), text.clone(), vec!["OK".to_string()]))
    }

    /// Presses a button of that question by its title (any case); false if there's no such button.
    pub fn bridge_answer(&mut self, shared: &mut Shared, response: &str) -> bool {
        match response.to_lowercase().as_str() {
            "delete" if self.confirm_delete.is_some() => self.delete_confirmed(shared),
            "cancel" if self.confirm_delete.is_some() => self.confirm_delete = None,
            "restore" if self.confirm_shortcuts => self.restore_shortcuts(shared),
            "cancel" if self.confirm_shortcuts => self.confirm_shortcuts = false,
            "ok" if self.confirm_delete.is_none() && self.message.is_some() => self.message = None,
            _ => return false,
        }
        true
    }

    fn delete_confirmed(&mut self, shared: &mut Shared) {
        if let Some(id) = self.confirm_delete.take()
            && shared.settings.delete_profile(&id)
        {
            self.editing = None;
            shared.save_settings();
        }
    }

    fn use_as_default(&self, shared: &mut Shared) {
        let id = self.editing_id(shared);
        if shared.settings.set_default_profile(&id) {
            shared.save_settings();
        }
    }

    fn rename(&self, shared: &mut Shared, name: &str) {
        let id = self.editing_id(shared);
        if shared.settings.rename_profile(&id, name) {
            shared.save_settings();
        }
    }

    fn set_font_size(&self, shared: &mut Shared, size: f64) {
        self.change(shared, |p| p.font_size = size);
    }

    fn set_columns(shared: &mut Shared, columns: f64) {
        shared.settings.window_columns = clamp_u32(columns, *COLUMNS_RANGE.start(), *COLUMNS_RANGE.end());
        shared.save_settings();
    }

    fn set_rows(shared: &mut Shared, rows: f64) {
        shared.settings.window_rows = clamp_u32(rows, *ROWS_RANGE.start(), *ROWS_RANGE.end());
        shared.save_settings();
    }

    fn reset_size(shared: &mut Shared) {
        (shared.settings.window_columns, shared.settings.window_rows) = DEFAULT_GRID;
        shared.save_settings();
    }

    fn set_scheme(shared: &mut Shared, scheme: ColorScheme) {
        shared.settings.color_scheme = scheme;
        shared.save_settings();
    }

    fn import_preset(&mut self, shared: &mut Shared) {
        let path = shared.chosen_file.take().or_else(|| {
            rfd::FileDialog::new()
                .add_filter("iTerm2 Color Preset", &["itermcolors"])
                .set_title("Import iTerm2 Color Preset")
                .pick_file()
        });
        let Some(path) = path else { return };
        match shared.settings.import_preset(&path) {
            Ok(name) => self.change(shared, |p| p.preset = name),
            Err(e) => self.message = Some(("The preset couldn't be imported".into(), e.to_string())),
        }
    }

    fn remove_preset(&self, shared: &mut Shared, name: &str) {
        if shared.settings.remove_preset(name) {
            let id = self.editing_id(shared);
            if shared.settings.settings_for(Some(&id)).preset == name {
                shared.settings.update(Some(&id), |p| p.preset = presets::BASIC.into());
            }
            shared.save_settings();
        }
    }

    // Shortcuts.

    fn start_recording(&mut self, command: crate::commands::Command) {
        self.shortcut = Some(command);
        self.recording = true;
        self.shortcut_note.clear();
    }

    /// Keeps `keys` ("" for none, nothing for the default) as the selected command's shortcut.
    fn keep_shortcut(&mut self, shared: &mut Shared, keys: Option<String>) {
        let Some(command) = &self.shortcut else { return };
        let name = format!("{command:?}");
        match keys {
            Some(keys) => shared.settings.shortcuts.insert(name, keys),
            None => shared.settings.shortcuts.remove(&name),
        };
        shared.save_settings();
        crate::shortcuts::apply(&shared.settings.shortcuts);
    }

    /// Gives the selected command these keys, unless they're needed or taken; the line under the list then says why
    /// and the window goes on listening.
    fn take_keys(&mut self, shared: &mut Shared, keys: egui::KeyboardShortcut) {
        let Some(command) = self.shortcut.clone() else { return };
        let shown = crate::commands::format_shortcut(&keys);
        if let Some(why) = crate::shortcuts::needed_elsewhere(&keys) {
            self.shortcut_note = format!("{shown} can't be used. {why}");
            return;
        }
        if let Some(other) = crate::shortcuts::taken(&keys, &command) {
            self.shortcut_note = format!("{shown} already belongs to {other}. Clear or change that one first.");
            return;
        }
        let default = crate::commands::default_shortcut(&command).map(|s| crate::shortcuts::normal(s.modifiers, s.logical_key));
        self.keep_shortcut(shared, (default != Some(keys)).then(|| crate::shortcuts::text(&keys)));
        self.recording = false;
        self.shortcut_note.clear();
    }

    fn clear_shortcut(&mut self, shared: &mut Shared) {
        self.recording = false;
        self.shortcut_note.clear();
        let Some(command) = &self.shortcut else { return };
        // A command that never had a shortcut has nothing to keep.
        let keys = crate::commands::default_shortcut(command).map(|_| String::new());
        self.keep_shortcut(shared, keys);
    }

    fn use_default_shortcut(&mut self, shared: &mut Shared) {
        self.recording = false;
        self.shortcut_note.clear();
        let Some(command) = self.shortcut.clone() else { return };
        if let Some(keys) = crate::commands::default_shortcut(&command).map(|s| crate::shortcuts::normal(s.modifiers, s.logical_key))
            && let Some(other) = crate::shortcuts::taken(&keys, &command)
        {
            self.shortcut_note = format!("{} belongs to {other} now. Clear or change that one first.", crate::commands::format_shortcut(&keys));
            return;
        }
        self.keep_shortcut(shared, None);
    }

    fn restore_shortcuts(&mut self, shared: &mut Shared) {
        self.confirm_shortcuts = false;
        self.recording = false;
        self.shortcut_note.clear();
        shared.settings.shortcuts.clear();
        shared.save_settings();
        crate::shortcuts::apply(&shared.settings.shortcuts);
    }

    fn can_clear(&self) -> bool {
        self.shortcut.as_ref().is_some_and(|c| crate::commands::shortcut(c).is_some())
    }

    fn can_use_default(&self) -> bool {
        self.shortcut.as_ref().is_some_and(|c| crate::shortcuts::changed(c).is_some())
    }

    /// The line under the list: why keys weren't taken, or what to do.
    fn shortcut_line(&self) -> String {
        if !self.shortcut_note.is_empty() {
            self.shortcut_note.clone()
        } else if self.recording {
            "Press the new keys. Esc keeps the old ones.".into()
        } else {
            "Click a command, then press its new keys.".into()
        }
    }

    fn is_imported(shared: &Shared, name: &str) -> bool {
        shared.settings.imported_presets.contains_key(name)
    }
}

fn clamp_u32(value: f64, low: u32, high: u32) -> u32 {
    if value.is_nan() { low } else { value.round().clamp(low as f64, high as f64) as u32 }
}

fn preset_choices(shared: &Shared) -> Vec<(String, String)> {
    let mut list = vec![(BASIC_TITLE.to_string(), presets::BASIC.to_string())];
    list.extend(shared.settings.preset_names().into_iter().map(|n| (n.clone(), n)));
    list
}

fn font_choices() -> Vec<(String, String)> {
    let mut list = vec![(BASIC_FONT.to_string(), String::new())];
    list.extend(monospaced_families().iter().map(|f| (f.family.clone(), f.family.clone())));
    list
}

fn font_title(family: &str) -> String {
    if family.is_empty() { BASIC_FONT.to_string() } else { family.to_string() }
}

fn color(rgba: Rgba) -> Color32 {
    let [r, g, b, a] = rgba.to_rgba8();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

// ------------------------------------------------------------------------------------------------ the test bridge

impl SettingsUi {
    /// Every control on `page` (one of `PAGES`), with its label, kind, value and choices.
    pub fn page_controls(&self, shared: &Shared, page: &str) -> Vec<ControlInfo> {
        let p = self.profile(shared);
        let s = &shared.settings;
        match page {
            "Profiles" => {
                let names: Vec<String> = s.profiles.iter().map(|p| p.name.clone()).collect();
                let editing = self.editing_id(shared);
                let mut list = vec![
                    ControlInfo::choice("Profiles", &self.editing_name(shared), names),
                    ControlInfo::button("New Profile", true),
                    ControlInfo::button("Duplicate", true),
                    ControlInfo::button("Delete Profile", s.profiles.len() > 1),
                    ControlInfo::new("text", "Name", json!(self.editing_name(shared))),
                    ControlInfo::new("text", "Run command", json!(p.startup_command)),
                    ControlInfo::new("text", "Start in", json!(p.start_folder)),
                    ControlInfo::button("Use as Default", s.default_profile_id != editing),
                ];
                if self.confirm_delete.is_some() {
                    list.push(ControlInfo::button("Delete", true));
                    list.push(ControlInfo::button("Cancel", true));
                }
                list
            }
            "Text" => vec![
                ControlInfo::choice("Font", &font_title(&p.font_family), font_choices().into_iter().map(|c| c.0).collect()),
                ControlInfo::number("number", "Size", json!(p.font_size), (*SIZE_RANGE.start(), *SIZE_RANGE.end())),
                ControlInfo::choice("Cursor", p.cursor.title(), CursorShape::ALL.iter().map(|c| c.title().to_string()).collect()),
                ControlInfo::number("slider", "Background opacity", json!(p.background_opacity), (*OPACITY_RANGE.start(), *OPACITY_RANGE.end())),
                ControlInfo::new("toggle", "Blur behind the terminal", json!(p.blur_background)),
                ControlInfo::new("toggle", "Blinking cursor", json!(p.cursor_blinks)),
                ControlInfo::new("display", "Preview", json!(format!("{} {} pt", postscript_name(&p.font_family), p.effective_size() as i64))),
                ControlInfo::button("Restore Defaults", true),
            ],
            "Terminal" => vec![
                ControlInfo::new("toggle", crate::commands::META_KEY_SETTING, json!(p.option_as_meta)),
                ControlInfo::number("number", "Scrollback", json!(p.scrollback_lines), (*SCROLLBACK_RANGE.start() as f64, *SCROLLBACK_RANGE.end() as f64)),
                ControlInfo::choice("Bell", p.bell.title(), Bell::ALL.iter().map(|b| b.title().to_string()).collect()),
                ControlInfo::choice("When the shell exits", p.when_shell_exits.title(), ShellExit::ALL.iter().map(|e| e.title().to_string()).collect()),
                ControlInfo::choice(
                    "New tabs open in",
                    NEW_TABS.iter().find(|n| n.1 == s.new_tabs_open_in).map_or("", |n| n.0),
                    NEW_TABS.iter().map(|n| n.0.to_string()).collect(),
                ),
                ControlInfo::new("toggle", "Restore windows and tabs when Herb's Terminal opens", json!(s.restore_session)),
                ControlInfo::new("toggle", "Ask before closing a tab with running processes", json!(s.ask_before_closing)),
                ControlInfo::new("text", CLOSE_EXCEPT, json!(program_list(&s.ask_before_closing_except))),
                ControlInfo::new("toggle", "Copy text when it's selected", json!(s.copy_on_select)),
                ControlInfo::new("toggle", "Right-click pastes", json!(s.right_click_pastes)),
                ControlInfo::new("toggle", ASK_BEFORE_PASTE, json!(s.ask_before_multiline_paste)),
            ],
            "Window" => vec![
                ControlInfo::new("toggle", "Show columns × rows while resizing", json!(s.show_size_while_resizing)),
                ControlInfo::number("number", "Columns", json!(s.window_columns), (*COLUMNS_RANGE.start() as f64, *COLUMNS_RANGE.end() as f64)),
                ControlInfo::number("number", "Rows", json!(s.window_rows), (*ROWS_RANGE.start() as f64, *ROWS_RANGE.end() as f64)),
                ControlInfo::button("Apply to Open Windows", true),
                ControlInfo::button("Use Front Window's Size", true),
                ControlInfo::button("Reset", true),
            ],
            "Colors" => {
                let presets = preset_choices(shared);
                let current = presets.iter().find(|c| c.1 == p.preset).map_or(BASIC_TITLE.to_string(), |c| c.0.clone());
                vec![
                    ControlInfo::choice(
                        "Color scheme",
                        SCHEMES.iter().find(|c| c.1 == s.color_scheme).map_or("System", |c| c.0),
                        SCHEMES.iter().map(|c| c.0.to_string()).collect(),
                    ),
                    ControlInfo::choice("Color preset", &current, presets.into_iter().map(|c| c.0).collect()),
                    ControlInfo::button("Import iTerm2 Preset…", true),
                    ControlInfo::button("Remove", SettingsUi::is_imported(shared, &p.preset)),
                ]
            }
            "Shortcuts" => {
                let mut list: Vec<ControlInfo> = crate::shortcuts::entries()
                    .iter()
                    .map(|e| ControlInfo::new("shortcut", &e.path(), json!(crate::commands::shortcut_text(&e.command))))
                    .collect();
                list.push(ControlInfo::new("display", "Note", json!(self.shortcut_line())));
                list.push(ControlInfo::button("Clear", self.can_clear()));
                list.push(ControlInfo::button("Use Default", self.can_use_default()));
                list.push(ControlInfo::button("Restore Defaults", !s.shortcuts.is_empty()));
                list
            }
            _ => Vec::new(),
        }
    }

    /// Changes one control on `page` as a person would: a toggle takes true/false (or null to flip it), a text
    /// field a string, a number or slider a number, a choice one of its titles; a button is pressed.
    pub fn set_control(&mut self, shared: &mut Shared, page: &str, label: &str, value: &Value) -> Result<(), String> {
        let info = self
            .page_controls(shared, page)
            .into_iter()
            .find(|c| c.label == label)
            .ok_or_else(|| format!("no control {label:?} on the {page} page"))?;
        if !info.enabled {
            return Err(format!("{label} is disabled"));
        }
        let toggle = |current: &Value| value.as_bool().unwrap_or(!current.as_bool().unwrap_or(false));
        let number = || -> Result<f64, String> {
            value
                .as_f64()
                .or_else(|| value.as_str().and_then(parse_number))
                .ok_or_else(|| format!("{label} needs a number, not {value}"))
        };
        let text = || value.as_str().map(str::to_string).unwrap_or_else(|| if value.is_null() { String::new() } else { value.to_string() });
        let choice = |choices: &[String]| -> Result<usize, String> {
            let title = value.as_str().unwrap_or_default();
            choices.iter().position(|c| c == title).ok_or_else(|| format!("no item {title:?} in {label} (there are: {choices:?})"))
        };
        match (page, label) {
            ("Profiles", "Profiles") => {
                let i = choice(&info.choices)?;
                self.editing = Some(shared.settings.profiles[i].id.clone());
                self.name_edit = None;
            }
            ("Profiles", "New Profile") => self.new_profile(shared),
            ("Profiles", "Duplicate") => self.duplicate_profile(shared),
            ("Profiles", "Delete Profile") => self.ask_delete(shared),
            ("Profiles", "Delete") => self.delete_confirmed(shared),
            ("Profiles", "Cancel") => self.confirm_delete = None,
            ("Profiles", "Name") => {
                self.rename(shared, &text());
                self.name_edit = None;
            }
            ("Profiles", "Run command") => {
                let t = text();
                self.change(shared, |p| p.startup_command = t);
            }
            ("Profiles", "Start in") => {
                let t = text();
                self.change(shared, |p| p.start_folder = t);
            }
            ("Profiles", "Use as Default") => self.use_as_default(shared),
            ("Text", "Font") => {
                let family = font_choices()[choice(&info.choices)?].1.clone();
                self.change(shared, |p| p.font_family = family);
            }
            ("Text", "Size") => {
                let size = number()?;
                self.set_font_size(shared, size);
            }
            ("Text", "Cursor") => {
                let shape = CursorShape::ALL[choice(&info.choices)?];
                self.change(shared, |p| p.cursor = shape);
            }
            ("Text", "Background opacity") => {
                let opacity = number()?;
                self.change(shared, |p| p.background_opacity = opacity);
            }
            ("Text", "Blur behind the terminal") => {
                let on = toggle(&info.value);
                self.change(shared, |p| p.blur_background = on);
            }
            ("Text", "Blinking cursor") => {
                let on = toggle(&info.value);
                self.change(shared, |p| p.cursor_blinks = on);
            }
            ("Text", "Restore Defaults") => self.change(shared, ProfileSettings::reset_text),
            ("Terminal", l) if l == crate::commands::META_KEY_SETTING => {
                let on = toggle(&info.value);
                self.change(shared, |p| p.option_as_meta = on);
            }
            ("Terminal", "Scrollback") => {
                let lines = clamp_u32(number()?, *SCROLLBACK_RANGE.start(), *SCROLLBACK_RANGE.end());
                self.change(shared, |p| p.scrollback_lines = lines);
            }
            ("Terminal", "Bell") => {
                let bell = Bell::ALL[choice(&info.choices)?];
                self.change(shared, |p| p.bell = bell);
            }
            ("Terminal", "When the shell exits") => {
                let i = choice(&info.choices)?;
                self.change(shared, |p| p.when_shell_exits = ShellExit::ALL[i]);
            }
            ("Terminal", CLOSE_EXCEPT) => {
                shared.settings.ask_before_closing_except = parse_program_list(&text());
                shared.save_settings();
            }
            ("Terminal", "New tabs open in") => {
                shared.settings.new_tabs_open_in = NEW_TABS[choice(&info.choices)?].1;
                shared.save_settings();
            }
            ("Terminal", "Restore windows and tabs when Herb's Terminal opens") => {
                shared.settings.restore_session = toggle(&info.value);
                shared.save_settings();
            }
            ("Terminal", "Ask before closing a tab with running processes") => {
                shared.settings.ask_before_closing = toggle(&info.value);
                shared.save_settings();
            }
            ("Terminal", "Copy text when it's selected") => {
                shared.settings.copy_on_select = toggle(&info.value);
                shared.save_settings();
            }
            ("Terminal", "Right-click pastes") => {
                shared.settings.right_click_pastes = toggle(&info.value);
                shared.save_settings();
            }
            ("Terminal", ASK_BEFORE_PASTE) => {
                shared.settings.ask_before_multiline_paste = toggle(&info.value);
                shared.save_settings();
            }
            ("Window", "Show columns × rows while resizing") => {
                shared.settings.show_size_while_resizing = toggle(&info.value);
                shared.save_settings();
            }
            ("Window", "Columns") => SettingsUi::set_columns(shared, number()?),
            ("Window", "Rows") => SettingsUi::set_rows(shared, number()?),
            ("Window", "Apply to Open Windows") => self.actions.push(SettingsAction::ApplyToOpenWindows),
            ("Window", "Use Front Window's Size") => self.actions.push(SettingsAction::UseFrontWindowSize),
            ("Window", "Reset") => SettingsUi::reset_size(shared),
            ("Colors", "Color scheme") => SettingsUi::set_scheme(shared, SCHEMES[choice(&info.choices)?].1),
            ("Colors", "Color preset") => {
                let name = preset_choices(shared)[choice(&info.choices)?].1.clone();
                self.change(shared, |p| p.preset = name);
            }
            ("Colors", "Import iTerm2 Preset…") => self.import_preset(shared),
            ("Colors", "Remove") => {
                let name = self.profile(shared).preset.clone();
                self.remove_preset(shared, &name);
            }
            ("Shortcuts", "Clear") => self.clear_shortcut(shared),
            ("Shortcuts", "Use Default") => self.use_default_shortcut(shared),
            ("Shortcuts", "Restore Defaults") => self.confirm_shortcuts = true,
            ("Shortcuts", path) if info.kind == "shortcut" => {
                // A click on the row: the keys pressed next (the bridge's `keys` with window "settings") are taken.
                if let Some(e) = crate::shortcuts::entries().into_iter().find(|e| e.path() == path) {
                    self.start_recording(e.command);
                }
            }
            _ => return Err(format!("{label} can't be changed")),
        }
        Ok(())
    }
}

fn parse_number(text: &str) -> Option<f64> {
    let cleaned: String = text.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    cleaned.parse().ok()
}

// ------------------------------------------------------------------------------------------------ drawing helpers

fn at(o: Pos2, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(o + vec2(x, y), vec2(w, h))
}

/// Lays out `add` left to right inside `rect`, centered vertically.
fn place<R>(ui: &mut egui::Ui, rect: Rect, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)), add).inner
}

/// A form label, right-aligned against its control as macOS forms do.
fn form_label(ui: &egui::Ui, o: Pos2, right: f32, y: f32, text: &str, chrome: &Chrome) {
    ui.painter().text(o + vec2(right, y + 12.0), Align2::RIGHT_CENTER, text, FontId::proportional(13.0), chrome.text);
}

fn secondary_text(ui: &egui::Ui, pos: Pos2, align: Align2, text: &str, size: f32, chrome: &Chrome) -> Rect {
    ui.painter().text(pos, align, text, FontId::proportional(size), chrome.secondary)
}

/// "Editing profile: Basic", the caption over the Text, Terminal and Colors pages.
fn editing_caption(ui: &mut egui::Ui, rect: Rect, name: &str, chrome: &Chrome) {
    let text = egui::RichText::new(format!("Editing profile: {name}")).size(11.0).color(chrome.secondary);
    place(ui, rect, |ui| ui.add(egui::Label::new(text).selectable(false))).on_hover_text(EDITING_HINT);
}

fn push_button(ui: &mut egui::Ui, rect: Rect, text: &str, hint: &str, enabled: bool, chrome: &Chrome) -> bool {
    let button = egui::Button::new(text).min_size(rect.size()).corner_radius(6.0).fill(chrome.button_fill).stroke(Stroke::NONE);
    let response = place(ui, rect, |ui| ui.add_enabled(enabled, button));
    let hint = crate::commands::keys(hint);
    response.on_hover_text(&hint).on_disabled_hover_text(&hint).clicked()
}

fn checkbox(ui: &mut egui::Ui, rect: Rect, value: bool, text: &str, hint: &str) -> Option<bool> {
    let mut on = value;
    let response = place(ui, rect, |ui| ui.add(crate::widgets::Check::new(&mut on, text))).on_hover_text(hint);
    response.changed().then_some(on)
}

/// A one-line text field; returns its response with the hint and the screen-reader name set.
fn text_field(ui: &mut egui::Ui, rect: Rect, id: Id, text: &mut String, placeholder: &str, name: &str, hint: &str) -> egui::Response {
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(placeholder)
        .align(Align2::LEFT_CENTER)
        .margin(vec2(8.0, 4.0))
        .min_size(rect.size())
        .desired_width(rect.width() - 16.0);
    place(ui, rect, |ui| ui.add(edit)).on_hover_text(crate::commands::keys(hint)).accessible_name(name)
}

/// A number field that commits on Return or when it loses focus.
fn number_field(ui: &mut egui::Ui, rect: Rect, id: Id, value: f64, shown: String, name: &str, hint: &str) -> Option<f64> {
    let stored = ui.data(|d| d.get_temp::<String>(id));
    let mut text = stored.unwrap_or(shown);
    let response = text_field(ui, rect, id.with("edit"), &mut text, "", name, hint);
    if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
        return parse_number(&text).filter(|v| *v != value);
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    None
}

/// The up/down arrows beside a number field: +1 or −1 when clicked.
fn stepper(ui: &mut egui::Ui, rect: Rect, id: Id, name: &str, hint: &str, chrome: &Chrome) -> i32 {
    ui.painter().rect_filled(rect, 5.0, chrome.button_fill);
    let mut step = 0;
    for (i, (delta, verb)) in [(1, "Increase"), (-1, "Decrease")].into_iter().enumerate() {
        let half = Rect::from_min_size(rect.min + vec2(0.0, i as f32 * rect.height() / 2.0), vec2(rect.width(), rect.height() / 2.0));
        let response = ui.interact(half, id.with(i), Sense::click()).on_hover_text(crate::commands::keys(hint));
        if response.is_pointer_button_down_on() {
            ui.painter().rect_filled(half, 5.0, chrome.button_hover);
        }
        let c = half.center();
        let dy = if delta > 0 { 1.5 } else { -1.5 };
        let stroke = Stroke::new(1.3, chrome.text);
        ui.painter().line_segment([c + vec2(-4.0, dy), c + vec2(0.0, -dy)], stroke);
        ui.painter().line_segment([c + vec2(0.0, -dy), c + vec2(4.0, dy)], stroke);
        let label = format!("{verb} {name}");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if response.clicked() {
            step = delta;
        }
    }
    step
}

/// A segmented control (Cursor, Appearance): returns the segment clicked.
fn segmented(ui: &mut egui::Ui, rect: Rect, id: Id, titles: &[&str], selected: usize, hint: &str, chrome: &Chrome) -> Option<usize> {
    ui.painter().rect_filled(rect, 6.0, chrome.button_fill);
    let width = rect.width() / titles.len() as f32;
    let mut chosen = None;
    for (i, title) in titles.iter().enumerate() {
        let segment = Rect::from_min_size(rect.min + vec2(width * i as f32, 0.0), vec2(width, rect.height()));
        let response = ui.interact(segment, id.with(i), Sense::click()).on_hover_text(hint);
        if i == selected {
            ui.painter().rect_filled(segment, 6.0, chrome.button_hover.gamma_multiply(1.8));
        } else if response.hovered() {
            ui.painter().rect_filled(segment, 6.0, chrome.button_fill);
        }
        if i > 0 && i != selected && i - 1 != selected {
            let x = segment.min.x;
            ui.painter().vline(x, segment.y_range().shrink(6.0), Stroke::new(1.0, chrome.separator));
        }
        ui.painter().text(segment.center(), Align2::CENTER_CENTER, *title, FontId::proportional(13.0), chrome.text);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, i == selected, *title));
        if response.clicked() && i != selected {
            chosen = Some(i);
        }
    }
    chosen
}

/// A pop-up menu of titles; returns the index chosen.
fn popup(ui: &mut egui::Ui, rect: Rect, id: &str, selected: &str, items: &[String], name: &str, hint: &str) -> Option<usize> {
    // The Font menu keeps the stock face apart from the rest.
    let divider_after_first = items.first().is_some_and(|i| i == BASIC_FONT);
    let mut chosen = None;
    let response = place(ui, rect, |ui| {
        // The chosen item starts 12.5 points inside the button and the arrows end 7 points from its edge, as in a
        // macOS pop-up button: 7 points of padding, and 5.5 more before the text.
        ui.spacing_mut().button_padding.x = 7.0;
        egui::ComboBox::from_id_salt(("settings-popup", id))
            .width(rect.width())
            .height(320.0)
            .selected_text({
                let mut job = egui::text::LayoutJob::default();
                job.append(selected, 5.5, egui::TextFormat { font_id: FontId::proportional(13.0), color: ui.visuals().text_color(), ..Default::default() });
                job
            })
            .icon(|ui, rect, visuals, _| {
                // A macOS pop-up button's up and down chevrons.
                let c = rect.center();
                let stroke = Stroke::new(1.3, visuals.fg_stroke.color);
                for dy in [-1.0f32, 1.0] {
                    let tip = c + vec2(0.0, dy * 5.5);
                    let base = c + vec2(0.0, dy * 1.5);
                    ui.painter().line_segment([pos2(c.x - 3.5, base.y), tip], stroke);
                    ui.painter().line_segment([tip, pos2(c.x + 3.5, base.y)], stroke);
                }
            })
            .show_ui(ui, |ui| {
                for (i, item) in items.iter().enumerate() {
                    if ui.selectable_label(item == selected, item).clicked() {
                        chosen = Some(i);
                    }
                    if i == 0 && divider_after_first {
                        ui.separator();
                    }
                }
            })
            .response
    });
    let _ = response.on_hover_text(hint).accessible_name(name);
    chosen
}

// ------------------------------------------------------------------------------------------------ toolbar

fn toolbar(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, chrome: &Chrome) {
    let mut x = (WIDTH - PAGE_WIDTHS.iter().sum::<f32>() - (PAGES.len() - 1) as f32) / 2.0;
    for (i, page) in PAGES.iter().enumerate() {
        let rect = at(o, x, 32.0, PAGE_WIDTHS[i], 56.0);
        x += PAGE_WIDTHS[i] + 1.0;
        let response = ui.interact(rect, Id::unique(("settings-page", i)), Sense::click()).on_hover_text(PAGE_HINTS[i]);
        let active = state.page == i;
        let tile = Rect::from_min_size(rect.min, vec2(rect.width(), 48.0));
        if active {
            ui.painter().rect_filled(tile, 8.0, chrome.button_hover);
        } else if response.hovered() {
            ui.painter().rect_filled(tile, 8.0, chrome.button_fill);
        }
        let color = if active { chrome.text } else { chrome.secondary };
        ui.painter().text(rect.center_top() + vec2(0.0, 16.0), Align2::CENTER_CENTER, PAGE_ICONS[i], FontId::new(24.0, FontFamily::Name(crate::fonts::ICONS.into())), color);
        ui.painter().text(rect.center_top() + vec2(0.0, 37.0), Align2::CENTER_CENTER, *page, FontId::proportional(11.0), color);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, active, *page));
        if response.clicked() {
            state.page = i;
        }
    }
}

// ------------------------------------------------------------------------------------------------ pages

fn profiles_page(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    let editing = state.editing_id(shared);
    // The list of profiles, the default one marked.
    let list = at(o, 20.0, 108.5, 170.0, 230.0);
    let mut picked = None;
    place(ui, list, |ui| {
        egui::ScrollArea::vertical().id_salt("settings-profiles").max_height(list.height()).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.vertical(|ui| {
                ui.add_space(10.0);
                for profile in &shared.settings.profiles {
                    let (row, response) = ui.allocate_exact_size(vec2(list.width(), 24.0), Sense::click());
                    let cell = row.shrink2(vec2(10.0, 0.0));
                    let selected = profile.id == editing;
                    if selected {
                        ui.painter().rect_filled(cell, 6.0, chrome.button_hover.gamma_multiply(1.8));
                    }
                    let name = ui.painter().text(cell.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, &profile.name, FontId::proportional(13.0), chrome.text);
                    let is_default = profile.id == shared.settings.default_profile_id;
                    if is_default {
                        secondary_text(ui, pos2(name.max.x + 8.0, cell.center().y + 0.5), Align2::LEFT_CENTER, "Default", 11.0, chrome);
                    }
                    let response = response.on_hover_text("Profiles\nSelect a profile to edit it here and on the Text, Terminal and Colors pages.");
                    response.widget_info(|| {
                        let mut info = egui::WidgetInfo::selected(egui::Role::Row, true, selected, &profile.name);
                        info.current_text_value = is_default.then(|| "Default".to_string());
                        info
                    });
                    if response.clicked() {
                        picked = Some(profile.id.clone());
                    }
                }
            });
        });
    });
    if let Some(id) = picked {
        state.editing = Some(id);
        state.name_edit = None;
    }

    // +, duplicate and − under the list.
    let more_than_one = shared.settings.profiles.len() > 1;
    let icons = [
        (86.25, "New Profile", "New Profile\nAdd a profile with the stock Terminal Basic settings.", true),
        (105.25, "Duplicate", "Duplicate\nCopy the selected profile.", true),
        (124.25, "Delete Profile", "Delete Profile\nRemove the selected profile; tabs using it switch to the default.", more_than_one),
    ];
    for (i, (x, name, hint, enabled)) in icons.into_iter().enumerate() {
        let rect = Rect::from_center_size(o + vec2(x, 352.25), vec2(18.0, 18.0));
        let response = ui.interact(rect, Id::unique(("settings-profile-button", i)), if enabled { Sense::click() } else { Sense::hover() }).on_hover_text(hint);
        if enabled && response.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, 4.0, chrome.button_hover);
        }
        let color = if enabled { chrome.text } else { chrome.secondary.gamma_multiply(0.6) };
        if i == 1 {
            duplicate_glyph(ui, rect.center(), color);
        } else {
            let glyph = if i == 0 { ICON_PLUS } else { ICON_MINUS };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::new(15.0, FontFamily::Name(crate::fonts::ICONS.into())), color);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
        if enabled && response.clicked() {
            match i {
                0 => state.new_profile(shared),
                1 => state.duplicate_profile(shared),
                _ => state.ask_delete(shared),
            }
        }
    }

    // The form: name, startup command, start folder, Use as Default.
    let editing = state.editing_id(shared);
    let current_name = shared.settings.profile(Some(&editing)).name.clone();
    form_label(ui, o, 297.0, 108.5, "Name:", chrome);
    let mut name = match &state.name_edit {
        Some((id, text)) if *id == editing => text.clone(),
        _ => current_name,
    };
    let response = text_field(ui, at(o, 305.0, 108.5, 235.0, 24.0), Id::unique("settings-name"), &mut name, "", "Name", "Name\nHow this profile appears in Shell ▸ New Tab with Profile.");
    if response.changed() {
        state.rename(shared, &name);
    }
    state.name_edit = response.has_focus().then(|| (editing.clone(), name));

    form_label(ui, o, 297.0, 140.5, "Run command:", chrome);
    let mut command = state.profile(shared).startup_command.clone();
    let response = text_field(ui, at(o, 305.0, 140.5, 235.0, 24.0), Id::unique("settings-command"), &mut command, "none", "Run command",
        "Startup command\nTyped into the shell when a tab with this profile opens, for example ssh build-box or cd ~/src.");
    if response.changed() {
        state.change(shared, |p| p.startup_command = command);
    }

    form_label(ui, o, 297.0, 172.5, "Start in:", chrome);
    let mut folder = state.profile(shared).start_folder.clone();
    let response = text_field(ui, at(o, 305.0, 172.5, 235.0, 24.0), Id::unique("settings-folder"), &mut folder, "Settings ▸ Terminal ▸ New tabs open in", "Start in",
        "Start folder\nWhere new tabs with this profile start, for example ~/Projects. Leave it empty to use the New tabs setting.");
    if response.changed() {
        state.change(shared, |p| p.start_folder = folder);
    }

    let not_default = shared.settings.default_profile_id != editing;
    if push_button(ui, at(o, 305.0, 204.5, 112.5, 24.0), "Use as Default", "Use as Default\nNew windows, and new tabs from the New Tab button, start with this profile.", not_default, chrome) {
        state.use_as_default(shared);
    }
}

/// plus.square.on.square: a back square, a front square and a plus in it.
fn duplicate_glyph(ui: &egui::Ui, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    let back = Rect::from_min_size(c + vec2(-6.0, -6.0), vec2(9.0, 9.0));
    let front = Rect::from_min_size(c + vec2(-3.0, -3.0), vec2(9.5, 9.5));
    ui.painter().rect_stroke(back, 2.0, stroke, egui::StrokeKind::Middle);
    ui.painter().rect_filled(front, 2.0, Color32::TRANSPARENT);
    ui.painter().rect_stroke(front, 2.0, stroke, egui::StrokeKind::Middle);
    let p = front.center();
    ui.painter().line_segment([p - vec2(2.5, 0.0), p + vec2(2.5, 0.0)], stroke);
    ui.painter().line_segment([p - vec2(0.0, 2.5), p + vec2(0.0, 2.5)], stroke);
}

fn text_page(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    let p = state.profile(shared).clone();
    editing_caption(ui, at(o, 152.5, 104.0, 300.0, 20.0), &state.editing_name(shared), chrome);

    // Font.
    form_label(ui, o, 144.5, 127.0, "Font:", chrome);
    let fonts = families_ready(&shared.wake);
    let mut titles = vec![BASIC_FONT.to_string()];
    match fonts {
        Some(list) => titles.extend(list.iter().map(|f| f.family.clone())),
        None if !p.font_family.is_empty() => titles.push(p.font_family.clone()),
        None => {}
    }
    if let Some(i) = popup(ui, at(o, 152.5, 127.0, 202.0, 24.0), "font", &font_title(&p.font_family), &titles, "Font",
        "Font\nThe monospaced typeface used by every terminal tab.")
    {
        let family = if i == 0 { String::new() } else { titles[i].clone() };
        state.change(shared, |p| p.font_family = family);
    }

    // Size, with the zoom kept for the profile.
    form_label(ui, o, 144.5, 159.0, "Size:", chrome);
    let shown = format_size(p.font_size);
    if let Some(size) = number_field(ui, at(o, 152.5, 159.0, 102.5, 24.0), Id::unique("settings-size"), p.font_size, shown, "Size", SIZE_HINT) {
        state.set_font_size(shared, size);
    }
    let step = stepper(ui, at(o, 263.0, 159.0, 20.0, 24.0), Id::unique("settings-size-step"), "Size", SIZE_HINT, chrome);
    if step != 0 {
        state.set_font_size(shared, p.font_size + step as f64);
    }
    let pt = secondary_text(ui, o + vec2(291.0, 171.0), Align2::LEFT_CENTER, "pt", 13.0, chrome);
    if p.zoom != 0.0 {
        let zoomed = format!("zoomed {}{} pt", if p.zoom > 0.0 { "+" } else { "" }, p.zoom as i64);
        let z = secondary_text(ui, pos2(pt.max.x + 8.0, o.y + 171.0), Align2::LEFT_CENTER, &zoomed, 13.0, chrome);
        let reset = Rect::from_min_size(pos2(z.max.x + 8.0, o.y + 159.0), vec2(52.0, 24.0));
        if push_button(ui, reset, "Reset", "Reset zoom\nClear the zoom kept for this profile, as Zoom ▸ Default does.", true, chrome) {
            state.change(shared, |p| p.zoom = 0.0);
        }
    }

    // Cursor shape.
    form_label(ui, o, 144.5, 191.0, "Cursor:", chrome);
    let shapes: Vec<&str> = CursorShape::ALL.iter().map(|c| c.title()).collect();
    let selected = CursorShape::ALL.iter().position(|c| *c == p.cursor).unwrap_or(0);
    if let Some(i) = segmented(ui, at(o, 152.5, 191.0, 247.5, 24.0), Id::unique("settings-cursor"), &shapes, selected, "Cursor shape\nHow the text cursor is drawn in the terminal.", chrome) {
        state.change(shared, |p| p.cursor = CursorShape::ALL[i]);
    }

    // Background opacity.
    form_label(ui, o, 144.5, 219.5, "Background opacity:", chrome);
    let hint = "Background opacity\nMake the terminal background see-through.";
    let mut opacity = p.background_opacity;
    let response = mac_slider(ui, at(o, 152.5, 223.5, 339.5, 16.0), Id::unique("settings-opacity"), &mut opacity, OPACITY_RANGE, chrome);
    let response = response
    .on_hover_text(hint)
    .accessible_name("Background opacity");
    if response.changed() {
        let id = state.editing_id(shared);
        shared.settings.update(Some(&id), |p| p.background_opacity = opacity);
    }
    if response.drag_stopped() || (response.changed() && !response.dragged()) {
        shared.save_settings();
    }
    ui.painter().text(o + vec2(540.0, 231.8), Align2::RIGHT_CENTER, format!("{}%", (opacity * 100.0).round() as i64), FontId::proportional(13.0), chrome.text);

    if let Some(on) = checkbox(ui, at(o, 152.5, 247.0, 300.0, 20.0), p.blur_background, "Blur behind the terminal", "Blur\nBlur what's behind a see-through terminal so text stays readable.") {
        state.change(shared, |p| p.blur_background = on);
    }
    if let Some(on) = checkbox(ui, at(o, 152.5, 269.5, 300.0, 20.0), p.cursor_blinks, "Blinking cursor", "Blinking cursor\nBlink the cursor while the terminal has focus.") {
        state.change(shared, |p| p.cursor_blinks = on);
    }

    // The live preview, in the profile's font, size and colors.
    let preview = at(o, 152.5, 293.5, 387.5, 35.0);
    let colors = presets::colors_for(&p.preset, &shared.settings.imported_presets, true);
    ui.painter().rect_filled(preview, 6.0, color(colors.background));
    let font = FontId::new(p.effective_size() as f32, preview_family(ui.ctx(), state, &p.font_family));
    // As many lines as fit, the last one cut short with "…" when some don't.
    let row = ui.ctx().fonts_mut(|f| f.row_height(&font));
    let lines: Vec<&str> = PREVIEW_TEXT.lines().collect();
    let fit = (((preview.height() - 20.0) / row).floor().max(1.0) as usize).min(lines.len());
    let mut sample = lines[..fit].join("\n");
    if fit < lines.len() {
        sample.push('…');
    }
    let top = ((preview.height() - fit as f32 * row) / 2.0).max(4.0);
    ui.painter()
        .with_clip_rect(preview.shrink(1.0))
        .text(preview.min + vec2(10.0, top), Align2::LEFT_TOP, sample, font, color(colors.foreground));
    let response = ui.interact(preview, Id::unique("settings-preview"), Sense::hover()).on_hover_text("Preview\nHow terminal text looks with this font and color preset.");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Preview"));

    if push_button(ui, at(o, 152.5, 336.5, 124.5, 24.0), "Restore Defaults", "Restore Defaults\nGo back to the stock Terminal Basic font, size and cursor.", true, chrome) {
        state.change(shared, ProfileSettings::reset_text);
    }
}

fn format_size(size: f64) -> String {
    if size.fract() == 0.0 { format!("{}", size as i64) } else { format!("{size:.1}") }
}

/// 10000 → "10,000".
fn grouped(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn terminal_page(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    let p = state.profile(shared).clone();
    editing_caption(ui, at(o, 161.0, 104.0, 300.0, 20.0), &state.editing_name(shared), chrome);
    let hint = if cfg!(target_os = "macos") {
        "Option as Meta\nOption+key sends Esc+key (for Emacs and shell word movement) instead of typing special characters."
    } else {
        "Alt as Meta\nAlt+key sends Esc+key (for Emacs and shell word movement)."
    };
    if let Some(on) = checkbox(ui, at(o, 161.0, 125.0, 340.0, 20.0), p.option_as_meta, crate::commands::META_KEY_SETTING, hint)
    {
        state.change(shared, |p| p.option_as_meta = on);
    }

    form_label(ui, o, 153.0, 148.0, "Scrollback:", chrome);
    if let Some(lines) = number_field(ui, at(o, 161.0, 148.0, 104.5, 24.0), Id::unique("settings-scrollback"), p.scrollback_lines as f64, grouped(p.scrollback_lines), "Scrollback", SCROLLBACK_HINT) {
        let lines = clamp_u32(lines, *SCROLLBACK_RANGE.start(), *SCROLLBACK_RANGE.end());
        state.change(shared, |p| p.scrollback_lines = lines);
    }
    secondary_text(ui, o + vec2(273.5, 160.0), Align2::LEFT_CENTER, "lines", 13.0, chrome);

    form_label(ui, o, 153.0, 180.0, "Bell:", chrome);
    let bells: Vec<String> = Bell::ALL.iter().map(|b| b.title().to_string()).collect();
    if let Some(i) = popup(ui, at(o, 161.0, 180.0, 157.5, 24.0), "bell", p.bell.title(), &bells, "Bell", "Bell\nWhat happens when a program rings the terminal bell.") {
        state.change(shared, |p| p.bell = Bell::ALL[i]);
    }

    form_label(ui, o, 153.0, 212.5, "When the shell exits:", chrome);
    let exits: Vec<String> = ShellExit::ALL.iter().map(|e| e.title().to_string()).collect();
    if let Some(i) = popup(ui, at(o, 161.0, 212.5, 262.0, 24.0), "shell-exits", p.when_shell_exits.title(), &exits, "When the shell exits",
        "When the shell exits\nWhat happens to a tab when its shell ends: it closes, it closes only when the shell ended without an error, or it stays open.")
    {
        state.change(shared, |p| p.when_shell_exits = ShellExit::ALL[i]);
    }

    form_label(ui, o, 153.0, 245.0, "New tabs open in:", chrome);
    let places: Vec<String> = NEW_TABS.iter().map(|n| n.0.to_string()).collect();
    let current = NEW_TABS.iter().find(|n| n.1 == shared.settings.new_tabs_open_in).map_or("", |n| n.0);
    if let Some(i) = popup(ui, at(o, 161.0, 245.0, 232.0, 24.0), "new-tabs", current, &places, "New tabs open in", "New tabs\nWhere a new local tab's shell starts.") {
        shared.settings.new_tabs_open_in = NEW_TABS[i].1;
        shared.save_settings();
    }

    if let Some(on) = checkbox(ui, at(o, 161.0, 275.0, 370.0, 20.0), shared.settings.restore_session, "Restore windows and tabs when Herb's Terminal opens",
        "Restore session\nReopen your windows and tabs, with their folders, layouts and names, at launch.")
    {
        shared.settings.restore_session = on;
        shared.save_settings();
    }
    if let Some(on) = checkbox(ui, at(o, 161.0, 297.5, 370.0, 20.0), shared.settings.ask_before_closing, "Ask before closing a tab with running processes",
        "Ask before closing\nConfirm before ending a program or SSH session by closing its tab.")
    {
        shared.settings.ask_before_closing = on;
        shared.save_settings();
    }
    form_label(ui, o, 153.0, 320.0, "Except for:", chrome);
    let id = Id::unique("settings-close-except");
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| program_list(&shared.settings.ask_before_closing_except));
    let response = text_field(ui, at(o, 161.0, 320.0, 370.0, 24.0), id.with("edit"), &mut text, "no programs", CLOSE_EXCEPT,
        "Except for\nPrograms that closing a tab doesn't ask about, as their work isn't lost (tmux and screen keep running), separated by commas.");
    if response.changed() {
        shared.settings.ask_before_closing_except = parse_program_list(&text);
        shared.save_settings();
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove_temp::<String>(id));
    }
    if let Some(on) = checkbox(ui, at(o, 161.0, 352.0, 370.0, 20.0), shared.settings.copy_on_select, "Copy text when it's selected",
        "Copy on select\nSelecting text with the mouse also copies it to the clipboard.")
    {
        shared.settings.copy_on_select = on;
        shared.save_settings();
    }
    if let Some(on) = checkbox(ui, at(o, 161.0, 374.5, 370.0, 20.0), shared.settings.right_click_pastes, "Right-click pastes",
        "Right-click pastes\nA right-click pastes the clipboard; Shift+right-click opens the menu.")
    {
        shared.settings.right_click_pastes = on;
        shared.save_settings();
    }
    if let Some(on) = checkbox(ui, at(o, 161.0, 397.0, 370.0, 20.0), shared.settings.ask_before_multiline_paste, ASK_BEFORE_PASTE,
        "Ask before pasting several lines\nShow pasted text with line breaks first, to check or change it before the shell runs it.")
    {
        shared.settings.ask_before_multiline_paste = on;
        shared.save_settings();
    }
}

const CLOSE_EXCEPT: &str = "Except for";
const ASK_BEFORE_PASTE: &str = "Ask before pasting several lines";

fn window_page(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    if let Some(on) = checkbox(ui, at(o, 103.5, 106.0, 300.0, 20.0), shared.settings.show_size_while_resizing, "Show columns × rows while resizing",
        "Size while resizing\nShow the terminal's size, like 100 × 30, while you resize the window.")
    {
        shared.settings.show_size_while_resizing = on;
        shared.save_settings();
    }

    let (columns, rows) = (shared.settings.window_columns, shared.settings.window_rows);
    form_label(ui, o, 95.2, 130.0, "Columns:", chrome);
    if let Some(v) = number_field(ui, at(o, 103.5, 130.0, 95.0, 24.0), Id::unique("settings-columns"), columns as f64, columns.to_string(), "Columns", COLUMNS_HINT) {
        SettingsUi::set_columns(shared, v);
    }
    let step = stepper(ui, at(o, 206.5, 130.0, 20.0, 24.0), Id::unique("settings-columns-step"), "Columns", COLUMNS_HINT, chrome);
    if step != 0 {
        SettingsUi::set_columns(shared, columns as f64 + step as f64);
    }

    form_label(ui, o, 95.2, 162.0, "Rows:", chrome);
    if let Some(v) = number_field(ui, at(o, 103.5, 162.0, 116.0, 24.0), Id::unique("settings-rows"), rows as f64, rows.to_string(), "Rows", ROWS_HINT) {
        SettingsUi::set_rows(shared, v);
    }
    let step = stepper(ui, at(o, 227.5, 162.0, 20.0, 24.0), Id::unique("settings-rows-step"), "Rows", ROWS_HINT, chrome);
    if step != 0 {
        SettingsUi::set_rows(shared, rows as f64 + step as f64);
    }

    if push_button(ui, at(o, 103.5, 194.0, 169.5, 24.0), "Apply to Open Windows", "Apply to Open Windows\nResize every open terminal window to this many columns and rows now.", true, chrome) {
        state.actions.push(SettingsAction::ApplyToOpenWindows);
    }
    if push_button(ui, at(o, 281.0, 194.0, 174.5, 24.0), "Use Front Window's Size", "Use Front Window's Size\nCopy the columns and rows of the most recently used terminal window.", true, chrome) {
        state.actions.push(SettingsAction::UseFrontWindowSize);
    }
    let reset_hint = format!("Reset\nGo back to {} × {}.", DEFAULT_GRID.0, DEFAULT_GRID.1);
    if push_button(ui, at(o, 463.5, 194.0, 58.5, 24.0), "Reset", &reset_hint, true, chrome) {
        SettingsUi::reset_size(shared);
    }
}

/// A macOS slider: a thin grey track, the part before the knob in the accent colour, and a white 20 × 16 pill knob.
fn mac_slider(ui: &mut egui::Ui, rect: Rect, id: Id, value: &mut f64, range: std::ops::RangeInclusive<f64>, chrome: &Chrome) -> egui::Response {
    let mut response = ui.interact(rect, id, Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let knob_w = 20.0;
    let (left, right) = (rect.left() + knob_w / 2.0, rect.right() - knob_w / 2.0);
    if let Some(p) = response.interact_pointer_pos() {
        let t = f64::from(((p.x - left) / (right - left)).clamp(0.0, 1.0));
        let v = lo + t * (hi - lo);
        if (v - *value).abs() > f64::EPSILON {
            *value = v;
            response.mark_changed();
        }
    }
    let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
    let x = left + t * (right - left);
    let y = rect.center().y;
    let track = if chrome.dark { Color32::from_gray(0x55) } else { Color32::from_gray(0xd0) };
    let painter = ui.painter();
    painter.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 2.0), pos2(rect.right(), y + 2.0)), 2.0, track);
    painter.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 2.0), pos2(x, y + 2.0)), 2.0, chrome.accent);
    let knob = Rect::from_center_size(pos2(x, y), vec2(knob_w, 16.0));
    painter.rect_filled(knob.translate(vec2(0.0, 0.5)), 8.0, Color32::from_black_alpha(50));
    painter.rect_filled(knob, 8.0, Color32::WHITE);
    response.widget_info(|| egui::WidgetInfo::slider(true, *value, ""));
    response
}

fn colors_page(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    editing_caption(ui, at(o, 20.0, 104.5, 300.0, 20.0), &state.editing_name(shared), chrome);
    let label = ui.painter().text(o + vec2(20.0, 143.0), Align2::LEFT_CENTER, "Color scheme:", FontId::proportional(13.0), chrome.text);
    // The control starts 9 points after the label, as in the original.
    let control_x = (label.right() - o.x + 9.0).max(105.0);
    let titles: Vec<&str> = SCHEMES.iter().map(|s| s.0).collect();
    let selected = SCHEMES.iter().position(|s| s.1 == shared.settings.color_scheme).unwrap_or(0);
    if let Some(i) = segmented(ui, at(o, control_x, 131.0, 207.0, 24.0), Id::unique("settings-appearance"), &titles, selected, "Color scheme\nLight or dark windows; System follows macOS.", chrome) {
        SettingsUi::set_scheme(shared, SCHEMES[i].1);
    }

    // The presets, each with its background and text, its first eight colors, and a Built-in tag.
    let current = state.profile(shared).preset.clone();
    let list = at(o, 20.0, 165.0, 520.0, 260.0);
    let rows = preset_choices(shared);
    let mut picked = None;
    let mut remove = None;
    place(ui, list, |ui| {
        egui::ScrollArea::vertical().id_salt("settings-presets").max_height(list.height()).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.vertical(|ui| {
                ui.add_space(10.0);
                let count = rows.len();
                for (i, (title, name)) in rows.iter().enumerate() {
                    let (row, response) = ui.allocate_exact_size(vec2(list.width(), 28.0), Sense::click());
                    let cell = row.shrink2(vec2(10.0, 0.0));
                    let selected = *name == current;
                    let next_selected = rows.get(i + 1).is_some_and(|n| n.1 == current);
                    if selected {
                        ui.painter().rect_filled(cell, 6.0, chrome.button_hover.gamma_multiply(1.8));
                    } else if i + 1 < count && !next_selected {
                        ui.painter().hline(cell.min.x + 15.0..=cell.max.x - 7.0, cell.max.y - 0.5, Stroke::new(1.0, chrome.separator));
                    }
                    preset_row(ui, cell, title, name, shared, chrome);
                    let imported = SettingsUi::is_imported(shared, name);
                    let response = response.on_hover_text("Color preset\nClick a preset to use it in this profile; every tab with the profile follows.");
                    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Row, true, selected, title.as_str()));
                    if response.clicked() {
                        picked = Some(name.clone());
                    }
                    if imported {
                        response.context_menu(|ui| {
                            if ui.button("Remove Imported Preset").on_hover_text("Delete this imported preset.").clicked() {
                                remove = Some(name.clone());
                                ui.close();
                            }
                        });
                    }
                }
            });
        });
    });
    if let Some(name) = picked {
        state.change(shared, |p| p.preset = name);
    }
    if let Some(name) = remove {
        state.remove_preset(shared, &name);
    }

    if push_button(ui, at(o, 20.0, 435.0, 161.5, 24.0), "Import iTerm2 Preset…", "Import iTerm2 Preset\nAdd colors from an .itermcolors file.", true, chrome) {
        state.import_preset(shared);
    }
    let removable = SettingsUi::is_imported(shared, &current);
    if push_button(ui, at(o, 189.5, 435.0, 72.5, 24.0), "Remove", "Remove\nDelete the selected imported preset. Built-in presets can't be removed.", removable, chrome) {
        state.remove_preset(shared, &current);
    }
}

/// While Shortcuts listens, the keys pressed in the window become the selected command's shortcut and reach nothing
/// else: ⌘W doesn't close the window then, and Tab doesn't move on.
fn record(ctx: &egui::Context, state: &mut SettingsUi, shared: &mut Shared) {
    if state.page != SHORTCUTS || state.confirm_shortcuts {
        state.recording = false;
    }
    if !state.recording {
        return;
    }
    let pressed: Vec<egui::KeyboardShortcut> = ctx.input_mut(|i| {
        let held = i.modifiers;
        let mut out = Vec::new();
        i.events.retain(|e| match e {
            egui::Event::Key { key, modifiers, pressed: true, repeat, .. } => {
                if !repeat {
                    out.push(crate::shortcuts::normal(*modifiers, *key));
                }
                false
            }
            // The toolkit reports these three as what they usually do.
            egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => {
                let key = match e {
                    egui::Event::Copy => egui::Key::C,
                    egui::Event::Cut => egui::Key::X,
                    _ if held.shift => egui::Key::Insert,
                    _ => egui::Key::V,
                };
                let held = if held.shift { held } else { held | egui::Modifiers::COMMAND };
                out.push(crate::shortcuts::normal(held, key));
                false
            }
            egui::Event::Text(_) => false,
            _ => true,
        });
        out
    });
    for keys in pressed {
        if !state.recording {
            break;
        }
        match keys.logical_key {
            egui::Key::Escape if keys.modifiers.is_none() => {
                state.recording = false;
                state.shortcut_note.clear();
            }
            _ => state.take_keys(shared, keys),
        }
    }
}

/// Restore Defaults' question on the Shortcuts page.
const RESTORE_SHORTCUTS: (&str, &str) = ("Put every shortcut back?", "The shortcuts you changed or cleared go back to the ones the app came with.");

fn shortcuts_page(ui: &mut egui::Ui, o: Pos2, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    let list = at(o, 20.0, 98.0, 520.0, 303.0);
    let entries = crate::shortcuts::entries();
    let mut picked = None;
    place(ui, list, |ui| {
        // The list is always longer than the window: its scroll bar stays in view.
        ui.spacing_mut().scroll.dormant_handle_opacity = 0.5;
        egui::ScrollArea::vertical().id_salt("settings-shortcuts").max_height(list.height()).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.vertical(|ui| {
                for (i, entry) in entries.iter().enumerate() {
                    if i == 0 || entries[i - 1].group != entry.group {
                        let (row, _) = ui.allocate_exact_size(vec2(list.width(), 30.0), Sense::hover());
                        secondary_text(ui, row.left_bottom() + vec2(16.0, -6.0), Align2::LEFT_BOTTOM, &entry.group, 11.0, chrome);
                    }
                    let (row, response) = ui.allocate_exact_size(vec2(list.width(), 26.0), Sense::click());
                    let cell = row.shrink2(vec2(10.0, 0.0));
                    let selected = state.shortcut.as_ref() == Some(&entry.command);
                    let listening = selected && state.recording;
                    if selected {
                        ui.painter().rect_filled(cell, 6.0, chrome.button_hover.gamma_multiply(1.8));
                    } else if response.hovered() {
                        ui.painter().rect_filled(cell, 6.0, chrome.button_fill);
                    }
                    ui.painter().text(cell.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, &entry.title, FontId::proportional(13.0), chrome.text);
                    let keys = crate::commands::shortcut_text(&entry.command);
                    // A changed shortcut stands out from the ones the app came with.
                    let changed = crate::shortcuts::changed(&entry.command).is_some();
                    let (shown, color) = match () {
                        _ if listening => ("Press keys…".to_string(), Color32::WHITE),
                        _ if keys.is_empty() && changed => ("None".to_string(), chrome.text),
                        _ if keys.is_empty() => ("–".to_string(), chrome.secondary),
                        _ => (keys.clone(), if changed { chrome.text } else { chrome.secondary }),
                    };
                    let at = cell.right_center() - vec2(14.0, 0.0);
                    if listening {
                        let width = ui.painter().layout_no_wrap(shown.clone(), FontId::proportional(13.0), color).size().x;
                        ui.painter().rect_filled(Rect::from_min_max(at - vec2(width + 8.0, 9.0), at + vec2(8.0, 9.0)), 9.0, chrome.accent);
                    }
                    ui.painter().text(at - vec2(0.0, if listening { 1.0 } else { 0.0 }), Align2::RIGHT_CENTER, shown, FontId::proportional(13.0), color);
                    let response = response.on_hover_text(format!("{}\n{}\nClick to change its shortcut.", entry.title.trim_end_matches('…'), entry.hint));
                    response.widget_info(|| {
                        let mut info = egui::WidgetInfo::selected(egui::Role::Row, true, selected, entry.path());
                        info.current_text_value = Some(if listening { "Press keys".into() } else { keys.clone() });
                        info
                    });
                    if response.clicked() {
                        picked = Some(entry.command.clone());
                    }
                }
                ui.add_space(8.0);
            });
        });
    });
    if let Some(command) = picked {
        state.start_recording(command);
    }
    ui.painter().hline(list.x_range(), list.max.y + 1.0, Stroke::new(1.0, chrome.separator));
    let color = if state.shortcut_note.is_empty() { chrome.secondary } else { chrome.orange };
    let line = egui::RichText::new(state.shortcut_line()).size(12.0).color(color);
    place(ui, at(o, 20.0, 407.0, 520.0, 22.0), |ui| ui.add(egui::Label::new(line).selectable(false)));

    if push_button(ui, at(o, 20.0, 435.0, 62.0, 24.0), "Clear", "Clear\nLeave the selected command without a shortcut.", state.can_clear(), chrome) {
        state.clear_shortcut(shared);
    }
    if push_button(ui, at(o, 90.0, 435.0, 96.0, 24.0), "Use Default", "Use Default\nGive the selected command the shortcut the app came with.", state.can_use_default(), chrome) {
        state.use_default_shortcut(shared);
    }
    if push_button(ui, at(o, 415.5, 435.0, 124.5, 24.0), "Restore Defaults", "Restore Defaults\nPut every shortcut back, after asking.", !shared.settings.shortcuts.is_empty(), chrome) {
        state.recording = false;
        state.shortcut_note.clear();
        state.confirm_shortcuts = true;
    }
}

fn preset_row(ui: &egui::Ui, cell: Rect, title: &str, name: &str, shared: &Shared, chrome: &Chrome) {
    let colors = presets::colors_for(name, &shared.settings.imported_presets, true);
    let y = cell.center().y;
    let swatch = Rect::from_min_size(pos2(cell.min.x + 6.0, y - 10.0), vec2(34.0, 20.0));
    ui.painter().rect_filled(swatch, 4.0, color(colors.background));
    ui.painter().text(swatch.center(), Align2::CENTER_CENTER, "Aa", FontId::monospace(13.0), color(colors.foreground));
    for (i, ansi) in colors.ansi.iter().take(8).enumerate() {
        ui.painter().circle_filled(pos2(swatch.max.x + 12.5 + 11.0 * i as f32, y), 4.5, color(*ansi));
    }
    let text = ui.painter().text(pos2(cell.min.x + 142.0, y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), chrome.text);
    let built_in = !name.is_empty() && presets::built_in(name).is_some() && !SettingsUi::is_imported(shared, name);
    if built_in {
        secondary_text(ui, pos2(text.max.x + 8.0, y + 0.5), Align2::LEFT_CENTER, "Built-in", 11.0, chrome);
    }
}

// ------------------------------------------------------------------------------------------------ questions

fn questions(ctx: &egui::Context, state: &mut SettingsUi, shared: &mut Shared, chrome: &Chrome) {
    if let Some(id) = state.confirm_delete.clone() {
        let name = shared.settings.profile(Some(&id)).name.clone();
        let mut answer = None;
        egui::Modal::new(Id::unique("settings-delete-profile"))
            .area(crate::logins_ui::sheet_area(Id::unique("settings-delete-profile"), TITLE_BAR + 72.0))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18).fill(chrome.panel))
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.label(egui::RichText::new(format!("Delete the profile “{name}”?")).strong().size(14.0));
                ui.add_space(6.0);
                ui.label("Tabs using it switch to the default profile. This can't be undone.");
                ui.add_space(12.0);
                // Cancel is the default: Return and Escape both cancel.
                if ui.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)) {
                    answer = Some(false);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancel = egui::Button::new(egui::RichText::new("Cancel").color(Color32::WHITE)).fill(chrome.accent).min_size(vec2(72.0, 24.0));
                    if ui.add(cancel).on_hover_text(crate::commands::keys("Cancel\nKeep the profile (Return).")).clicked() {
                        answer = Some(false);
                    }
                    let delete = egui::Button::new("Delete").fill(chrome.button_fill).min_size(vec2(72.0, 24.0));
                    if ui.add(delete).on_hover_text("Delete\nRemove the profile for good.").clicked() {
                        answer = Some(true);
                    }
                });
            });
        match answer {
            Some(true) => state.delete_confirmed(shared),
            Some(false) => state.confirm_delete = None,
            None => {}
        }
    }
    if state.confirm_shortcuts {
        let mut answer = None;
        egui::Modal::new(Id::unique("settings-restore-shortcuts"))
            .area(crate::logins_ui::sheet_area(Id::unique("settings-restore-shortcuts"), TITLE_BAR + 72.0))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18).fill(chrome.panel))
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.label(egui::RichText::new(RESTORE_SHORTCUTS.0).strong().size(14.0));
                ui.add_space(6.0);
                ui.label(RESTORE_SHORTCUTS.1);
                ui.add_space(12.0);
                if ui.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)) {
                    answer = Some(false);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancel = egui::Button::new(egui::RichText::new("Cancel").color(Color32::WHITE)).fill(chrome.accent).min_size(vec2(72.0, 24.0));
                    if ui.add(cancel).on_hover_text(crate::commands::keys("Cancel\nKeep your shortcuts (Return).")).clicked() {
                        answer = Some(false);
                    }
                    let restore = egui::Button::new("Restore").fill(chrome.button_fill).min_size(vec2(72.0, 24.0));
                    if ui.add(restore).on_hover_text("Restore\nPut every shortcut back.").clicked() {
                        answer = Some(true);
                    }
                });
            });
        match answer {
            Some(true) => state.restore_shortcuts(shared),
            Some(false) => state.confirm_shortcuts = false,
            None => {}
        }
    }
    if let Some((title, text)) = state.message.clone() {
        let mut done = false;
        egui::Modal::new(Id::unique("settings-message"))
            .area(crate::logins_ui::sheet_area(Id::unique("settings-message"), TITLE_BAR + 72.0))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18).fill(chrome.panel))
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.label(egui::RichText::new(title).strong().size(14.0));
                ui.add_space(6.0);
                ui.label(text);
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = egui::Button::new(egui::RichText::new("OK").color(Color32::WHITE)).fill(chrome.accent).min_size(vec2(72.0, 24.0));
                    done = ui.add(ok).on_hover_text("OK\nClose this message.").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                });
            });
        if done {
            state.message = None;
        }
    }
}

// ------------------------------------------------------------------------------------------------ fonts

/// One installed monospaced family, with the file (and face in a collection) used to show it.
#[derive(Debug, Clone)]
pub struct FontFace {
    pub family: String,
    pub postscript: String,
    pub path: PathBuf,
    pub index: u32,
}

static FAMILIES: OnceLock<Vec<FontFace>> = OnceLock::new();
static SCANNING: AtomicBool = AtomicBool::new(false);

/// Every installed monospaced family, sorted by name; scanned once (waits for the scan if it is running).
pub fn monospaced_families() -> &'static [FontFace] {
    FAMILIES.get_or_init(scan_fonts)
}

/// The families if they are known; otherwise starts the scan on a thread and wakes the window when it's done.
fn families_ready(wake: &std::sync::Arc<dyn Fn() + Send + Sync>) -> Option<&'static [FontFace]> {
    if let Some(list) = FAMILIES.get() {
        return Some(list);
    }
    if !SCANNING.swap(true, Ordering::SeqCst) {
        let wake = wake.clone();
        std::thread::spawn(move || {
            FAMILIES.get_or_init(scan_fonts);
            wake();
        });
    }
    None
}

/// The folders fonts are installed in.
fn font_folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut folders: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        folders.extend(["/System/Library/Fonts", "/Library/Fonts"].map(PathBuf::from));
        folders.extend(home.map(|h| h.join("Library/Fonts")));
    } else if cfg!(windows) {
        folders.extend(std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")));
        folders.extend(std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Microsoft/Windows/Fonts")));
    } else {
        folders.extend(["/usr/share/fonts", "/usr/local/share/fonts"].map(PathBuf::from));
        if let Some(h) = home {
            folders.push(h.join(".local/share/fonts"));
            folders.push(h.join(".fonts"));
        }
    }
    folders
}

fn scan_fonts() -> Vec<FontFace> {
    let mut files = Vec::new();
    for folder in font_folders() {
        collect_font_files(&folder, 0, &mut files);
    }
    let mut families: BTreeMap<String, (FontFace, bool)> = BTreeMap::new();
    for path in files {
        for face in read_faces(&path) {
            if !face.fixed || face.family.is_empty() || face.family.starts_with('.') {
                continue;
            }
            let regular = face.subfamily.eq_ignore_ascii_case("Regular");
            let key = face.family.to_lowercase();
            let better = families.get(&key).is_none_or(|(_, had_regular)| regular && !had_regular);
            if better {
                let entry = FontFace { family: face.family, postscript: face.postscript, path: path.clone(), index: face.index };
                families.insert(key, (entry, regular));
            }
        }
    }
    families.into_values().map(|(face, _)| face).collect()
}

fn collect_font_files(folder: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 4 {
                collect_font_files(&path, depth + 1, files);
            }
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["ttf", "otf", "ttc", "otc"].contains(&e.to_ascii_lowercase().as_str())) {
            files.push(path);
        }
    }
}

/// The PostScript name the preview reports (what macOS calls the font).
fn postscript_name(family: &str) -> String {
    if family.is_empty() {
        static BASIC: OnceLock<String> = OnceLock::new();
        return BASIC
            .get_or_init(|| {
                TERMINAL_FONT_PATHS
                    .iter()
                    .find_map(|p| read_faces(Path::new(p)).into_iter().next().map(|f| f.postscript))
                    .unwrap_or_else(|| "SF Mono Terminal".into())
            })
            .clone();
    }
    monospaced_families().iter().find(|f| f.family == family).map_or_else(|| family.to_string(), |f| f.postscript.clone())
}

/// The egui family that shows `family` in the preview, loading the font the first time; the stock face until then.
fn preview_family(ctx: &egui::Context, state: &mut SettingsUi, family: &str) -> FontFamily {
    if family.is_empty() {
        return FontFamily::Monospace;
    }
    let key = format!("settings-font:{family}");
    let egui_family = FontFamily::Name(key.as_str().into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&egui_family)) {
        return egui_family;
    }
    if state.loaded_fonts.insert(family.to_string())
        && let Some(face) = FAMILIES.get().and_then(|list| list.iter().find(|f| f.family == family))
        && let Ok(data) = std::fs::read(&face.path)
    {
        let mut font = egui::FontData::from_owned(data);
        font.index = face.index;
        let families = vec![egui::epaint::text::InsertFontFamily { family: egui_family, priority: egui::epaint::text::FontPriority::Highest }];
        ctx.add_font(egui::epaint::text::FontInsert::new(&key, font, families));
        ctx.request_repaint();
    }
    FontFamily::Monospace
}

struct Face {
    family: String,
    subfamily: String,
    postscript: String,
    fixed: bool,
    index: u32,
}

fn read_at(file: &mut File, offset: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0; len];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// The faces in a font file (several in a collection), reading only the table directory, `name` and `post`.
fn read_faces(path: &Path) -> Vec<Face> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let Some(head) = read_at(&mut file, 0, 12) else { return Vec::new() };
    let offsets: Vec<u32> = if &head[0..4] == b"ttcf" {
        let count = be32(&head, 8).unwrap_or(0).min(64) as usize;
        let Some(table) = read_at(&mut file, 12, count * 4) else { return Vec::new() };
        (0..count).filter_map(|i| be32(&table, i * 4)).collect()
    } else {
        vec![0]
    };
    offsets
        .into_iter()
        .enumerate()
        .filter_map(|(index, offset)| read_face(&mut file, offset as u64).map(|face| Face { index: index as u32, ..face }))
        .collect()
}

fn read_face(file: &mut File, offset: u64) -> Option<Face> {
    let directory = read_at(file, offset, 12)?;
    let tables = be16(&directory, 4)?.min(256) as usize;
    let records = read_at(file, offset + 12, tables * 16)?;
    let find = |tag: &[u8; 4]| {
        (0..tables).find_map(|i| {
            let r = &records[i * 16..i * 16 + 16];
            (&r[0..4] == tag).then(|| (be32(r, 8).unwrap_or(0) as u64, be32(r, 12).unwrap_or(0) as usize))
        })
    };
    let (post_at, _) = find(b"post")?;
    let (name_at, name_len) = find(b"name")?;
    let post = read_at(file, post_at, 16)?;
    let names = read_at(file, name_at, name_len.min(1 << 20))?;
    let name = |ids: &[u16]| ids.iter().find_map(|id| name_string(&names, *id)).unwrap_or_default();
    Some(Face { family: name(&[16, 1]), subfamily: name(&[17, 2]), postscript: name(&[6]), fixed: be32(&post, 12)? != 0, index: 0 })
}

/// A string from the `name` table: Windows English first, then any Windows or Unicode string, then Mac Roman.
fn name_string(table: &[u8], wanted: u16) -> Option<String> {
    let count = be16(table, 2)? as usize;
    let storage = be16(table, 4)? as usize;
    let mut best: Option<(u8, String)> = None;
    for i in 0..count {
        let r = 6 + i * 12;
        let (platform, language, id) = (be16(table, r)?, be16(table, r + 4)?, be16(table, r + 6)?);
        if id != wanted {
            continue;
        }
        let (len, at) = (be16(table, r + 8)? as usize, be16(table, r + 10)? as usize);
        let Some(bytes) = table.get(storage + at..storage + at + len) else { continue };
        let (rank, text) = match platform {
            0 | 3 => {
                let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
                (if platform == 3 && language == 0x409 { 0 } else { 1 }, String::from_utf16_lossy(&units))
            }
            1 => (2, bytes.iter().map(|b| *b as char).collect()),
            _ => continue,
        };
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((rank, text));
        }
    }
    best.map(|(_, text)| text)
}
