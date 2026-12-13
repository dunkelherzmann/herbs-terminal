//! A named profile's look and behavior, like a Terminal or Ptyxis profile. Tabs pick a profile; Bigger and Smaller
//! change its zoom, which is saved, so text keeps its size across sessions.

use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// Font sizes a profile allows, in points.
pub const SIZE_RANGE: RangeInclusive<f64> = 6.0..=72.0;
/// Scrollback lengths a profile allows.
pub const SCROLLBACK_RANGE: RangeInclusive<u32> = 100..=1_000_000;
/// Background opacity a profile allows (20–100%).
pub const OPACITY_RANGE: RangeInclusive<f64> = 0.2..=1.0;
/// Points one Bigger or Smaller step adds or takes away.
pub const ZOOM_STEP: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

impl CursorShape {
    pub const ALL: [CursorShape; 3] = [CursorShape::Block, CursorShape::Underline, CursorShape::Bar];

    pub fn title(self) -> &'static str {
        match self {
            CursorShape::Block => "Block",
            CursorShape::Underline => "Underline",
            CursorShape::Bar => "Bar",
        }
    }
}

/// What the bell does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bell {
    /// A sound.
    Audible,
    /// A flash.
    Visual,
    /// A sound and a flash, the default (as in Ptyxis).
    #[default]
    Both,
    None,
}

impl Bell {
    pub const ALL: [Bell; 4] = [Bell::Audible, Bell::Visual, Bell::Both, Bell::None];

    pub fn title(self) -> &'static str {
        match self {
            Bell::Audible => "Audible",
            Bell::Visual => "Visual (flash)",
            Bell::Both => "Audible and visual",
            Bell::None => "Off",
        }
    }
}

/// What happens to a pane when its shell exits, as Terminal's "When the shell exits" asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellExit {
    /// The pane closes (then the tab, then the window), the default.
    #[default]
    Close,
    /// The pane closes when the shell's exit code is 0; otherwise it stays, saying how the shell ended.
    CloseIfClean,
    /// The pane stays, saying the shell has ended, until it's closed.
    KeepOpen,
}

impl ShellExit {
    pub const ALL: [ShellExit; 3] = [ShellExit::Close, ShellExit::CloseIfClean, ShellExit::KeepOpen];

    pub fn title(self) -> &'static str {
        match self {
            ShellExit::Close => "Close the tab",
            ShellExit::CloseIfClean => "Close if the shell exited cleanly",
            ShellExit::KeepOpen => "Keep the tab open",
        }
    }

    /// Whether a pane whose shell ended with `code` (None when it isn't known) closes.
    pub fn closes(self, code: Option<i32>) -> bool {
        match self {
            ShellExit::Close => true,
            ShellExit::CloseIfClean => code.is_none_or(|c| c == 0),
            ShellExit::KeepOpen => false,
        }
    }
}

/// View ▸ Bigger (⌘+), Smaller (⌘−) and Default (⌘0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomStep {
    Bigger,
    Smaller,
    Default,
}

/// One profile's settings and their defaults. Missing fields in a saved file take their defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileSettings {
    /// Empty means the stock Terminal Basic face (SF Mono Terminal on the Mac).
    pub font_family: String,
    /// 13 pt in every version.
    pub font_size: f64,
    /// Points added by Bigger / Smaller; Default sets it back to 0.
    pub zoom: f64,
    pub cursor: CursorShape,
    pub cursor_blinks: bool,
    /// A color preset's name; empty means macOS Terminal Basic.
    #[serde(rename = "theme")]
    pub preset: String,
    /// 0.2–1.
    pub background_opacity: f64,
    pub blur_background: bool,
    /// Off by default on the Mac, as in Terminal: Option types special characters unless this is on. On by
    /// default on Linux, as in Ptyxis, so Alt+b and Alt+f move by words at a shell prompt.
    pub option_as_meta: bool,
    pub scrollback_lines: u32,
    pub bell: Bell,
    /// Typed into the shell when a tab with this profile starts; empty for none.
    pub startup_command: String,
    /// Where new tabs with this profile start; empty follows Settings ▸ New tabs open in.
    #[serde(rename = "startDirectory")]
    pub start_folder: String,
    /// When the shell exits: close the tab (the default), close it only after a clean exit, or keep it open.
    pub when_shell_exits: ShellExit,
}

impl Default for ProfileSettings {
    fn default() -> Self {
        ProfileSettings {
            font_family: String::new(),
            font_size: 13.0,
            zoom: 0.0,
            cursor: CursorShape::Block,
            cursor_blinks: true,
            preset: String::new(),
            background_opacity: 1.0,
            blur_background: false,
            option_as_meta: cfg!(target_os = "linux"),
            scrollback_lines: 10_000,
            bell: Bell::Both,
            startup_command: String::new(),
            start_folder: String::new(),
            when_shell_exits: ShellExit::Close,
        }
    }
}

fn clamp(value: f64, range: &RangeInclusive<f64>) -> f64 {
    if value.is_nan() { *range.start() } else { value.clamp(*range.start(), *range.end()) }
}

impl ProfileSettings {
    /// The size text is drawn at: the font size plus the zoom, within 6–72 pt.
    pub fn effective_size(&self) -> f64 {
        clamp(self.font_size + self.zoom, &SIZE_RANGE)
    }

    /// A see-through terminal needs a see-through window.
    pub fn is_translucent(&self) -> bool {
        self.background_opacity < 1.0 || self.blur_background
    }

    /// Every value in range; applied on each change. The zoom is kept so the size stays within 6–72 pt.
    pub fn normalized(&self) -> ProfileSettings {
        let mut copy = self.clone();
        copy.font_size = clamp(self.font_size, &SIZE_RANGE);
        let zoom = if self.zoom.is_nan() { 0.0 } else { self.zoom };
        copy.zoom = zoom.clamp(SIZE_RANGE.start() - copy.font_size, SIZE_RANGE.end() - copy.font_size);
        copy.scrollback_lines = self.scrollback_lines.clamp(*SCROLLBACK_RANGE.start(), *SCROLLBACK_RANGE.end());
        copy.background_opacity = clamp(self.background_opacity, &OPACITY_RANGE);
        copy
    }

    /// Bigger and Smaller change the zoom by a point; Default clears it.
    pub fn zoom(&mut self, step: ZoomStep) {
        match step {
            ZoomStep::Bigger => self.zoom += ZOOM_STEP,
            ZoomStep::Smaller => self.zoom -= ZOOM_STEP,
            ZoomStep::Default => self.zoom = 0.0,
        }
        *self = self.normalized();
    }

    /// The title's right-click "Make Current Size the Default": the zoomed size becomes the font size.
    pub fn keep_zoomed_size(&mut self) {
        self.font_size = self.effective_size();
        self.zoom = 0.0;
    }

    /// Main Menu ▸ Appearance ▸ Restore Defaults: font, size, zoom, cursor, colors and transparency go back to
    /// Basic; behavior (Option as Meta, scrollback, bell, startup command, start folder) stays.
    pub fn restore_theming(&mut self) {
        let stock = ProfileSettings::default();
        self.font_family = stock.font_family;
        self.font_size = stock.font_size;
        self.zoom = stock.zoom;
        self.cursor = stock.cursor;
        self.cursor_blinks = stock.cursor_blinks;
        self.preset = stock.preset;
        self.background_opacity = stock.background_opacity;
        self.blur_background = stock.blur_background;
    }

    /// Settings ▸ Text ▸ Restore Defaults: the font, size, zoom and cursor only.
    pub fn reset_text(&mut self) {
        let stock = ProfileSettings::default();
        self.font_family = stock.font_family;
        self.font_size = stock.font_size;
        self.zoom = 0.0;
        self.cursor = stock.cursor;
        self.cursor_blinks = stock.cursor_blinks;
    }
}

/// A profile with its name and a stable id (a UUID).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub settings: ProfileSettings,
}

impl NamedProfile {
    pub fn new(name: &str, settings: ProfileSettings) -> NamedProfile {
        NamedProfile { id: new_id(), name: name.to_string(), settings }
    }
}

/// A random (version 4) UUID in upper case, like Foundation's `uuidString`.
pub fn new_id() -> String {
    let mut bytes: [u8; 16] = rand::random();
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_terminal_basic() {
        let stock = ProfileSettings::default();
        assert_eq!(stock.font_family, "");
        assert_eq!(stock.font_size, 13.0);
        assert_eq!(stock.zoom, 0.0);
        assert_eq!((stock.cursor, stock.cursor_blinks), (CursorShape::Block, true));
        assert_eq!(stock.preset, "");
        assert_eq!((stock.background_opacity, stock.blur_background), (1.0, false));
        // Alt is Meta by default on Linux, as in Ptyxis; Option types special characters on the Mac.
        assert_eq!(stock.option_as_meta, cfg!(target_os = "linux"));
        assert_eq!(stock.scrollback_lines, 10_000);
        // The bell sounds and flashes, as in Ptyxis.
        assert_eq!(stock.bell, Bell::Both);
        assert!(stock.startup_command.is_empty() && stock.start_folder.is_empty());
        assert!(!stock.is_translucent());
    }

    #[test]
    fn background_opacity_is_clamped_and_makes_windows_translucent() {
        let mut settings = ProfileSettings { background_opacity: 0.05, ..Default::default() }.normalized();
        assert_eq!(settings.background_opacity, 0.2);
        assert!(settings.is_translucent());
        settings.background_opacity = 1.0;
        assert!(!settings.is_translucent());
        settings.blur_background = true;
        assert!(settings.is_translucent());
    }

    #[test]
    fn values_are_kept_in_range() {
        let wild = ProfileSettings { font_size: 200.0, scrollback_lines: 5, ..Default::default() }.normalized();
        assert_eq!((wild.font_size, wild.scrollback_lines), (72.0, 100));
        let tiny = ProfileSettings { font_size: 1.0, scrollback_lines: 9_000_000, ..Default::default() }.normalized();
        assert_eq!((tiny.font_size, tiny.scrollback_lines), (6.0, 1_000_000));
        let nan = ProfileSettings { font_size: f64::NAN, zoom: f64::NAN, ..Default::default() }.normalized();
        assert_eq!((nan.font_size, nan.zoom), (6.0, 0.0));
    }

    #[test]
    fn zoom_steps_by_a_point_and_stays_within_the_size_range() {
        let mut settings = ProfileSettings::default();
        for _ in 0..3 {
            settings.zoom(ZoomStep::Bigger);
        }
        assert_eq!((settings.zoom, settings.effective_size()), (3.0, 16.0));
        settings.zoom += 100.0;
        settings = settings.normalized();
        assert_eq!((settings.zoom, settings.effective_size()), (59.0, 72.0));
        settings.zoom(ZoomStep::Bigger);
        assert_eq!(settings.effective_size(), 72.0);
        settings.zoom(ZoomStep::Default);
        assert_eq!(settings.effective_size(), 13.0);
        for _ in 0..20 {
            settings.zoom(ZoomStep::Smaller);
        }
        assert_eq!((settings.zoom, settings.effective_size()), (-7.0, 6.0));
        settings.zoom(ZoomStep::Bigger);
        assert_eq!(settings.effective_size(), 7.0);
        settings.keep_zoomed_size();
        assert_eq!((settings.font_size, settings.zoom), (7.0, 0.0));
    }

    #[test]
    fn restore_defaults_resets_the_look_but_keeps_behavior() {
        let mut settings = ProfileSettings {
            zoom: 3.0,
            preset: "Nord".into(),
            background_opacity: 0.5,
            blur_background: true,
            font_family: "Menlo".into(),
            cursor: CursorShape::Bar,
            option_as_meta: true,
            scrollback_lines: 500,
            startup_command: "ls".into(),
            ..Default::default()
        };
        settings.restore_theming();
        assert_eq!((settings.zoom, settings.preset.as_str(), settings.background_opacity), (0.0, "", 1.0));
        assert_eq!((settings.font_family.as_str(), settings.cursor, settings.blur_background), ("", CursorShape::Block, false));
        assert!(settings.option_as_meta);
        assert_eq!((settings.scrollback_lines, settings.startup_command.as_str()), (500, "ls"));

        let mut text = ProfileSettings { font_size: 20.0, zoom: 2.0, preset: "Nord".into(), ..Default::default() };
        text.reset_text();
        assert_eq!((text.font_size, text.zoom, text.preset.as_str()), (13.0, 0.0, "Nord"));
    }

    #[test]
    fn saved_profiles_keep_their_field_names_and_tolerate_gaps() {
        let json = r#"{"id":"A","name":"Work","settings":{"fontSize":18,"theme":"Nord","bell":"visual",
                       "cursor":"underline","startDirectory":"/tmp","futureField":1}}"#;
        let profile: NamedProfile = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(profile.settings.font_size, 18.0);
        assert_eq!(profile.settings.preset, "Nord");
        assert_eq!(profile.settings.bell, Bell::Visual);
        assert_eq!(profile.settings.cursor, CursorShape::Underline);
        assert_eq!(profile.settings.start_folder, "/tmp");
        assert_eq!(profile.settings.scrollback_lines, 10_000);
        let back = serde_json::to_string(&profile).unwrap_or_else(|e| panic!("{e}"));
        assert!(back.contains("\"backgroundOpacity\":1.0") && back.contains("\"theme\":\"Nord\""));
    }

    #[test]
    fn ids_are_uuids() {
        let id = new_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, new_id());
    }

    #[test]
    fn when_the_shell_exits() {
        assert!(ShellExit::Close.closes(Some(1)));
        assert!(ShellExit::CloseIfClean.closes(Some(0)) && !ShellExit::CloseIfClean.closes(Some(2)));
        assert!(ShellExit::CloseIfClean.closes(None), "an unknown exit code counts as clean");
        assert!(!ShellExit::KeepOpen.closes(Some(0)));
        assert_eq!(ProfileSettings::default().when_shell_exits, ShellExit::Close);
        let saved: ProfileSettings = serde_json::from_str(r#"{"whenShellExits":"keepOpen"}"#).unwrap();
        assert_eq!(saved.when_shell_exits, ShellExit::KeepOpen);
    }

}
