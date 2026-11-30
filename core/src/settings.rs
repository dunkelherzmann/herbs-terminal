//! App settings: the profiles and the default one, the color scheme, where new tabs open, session restore, closing
//! questions, the new-window size and the size badge, and imported color presets. Kept as JSON in one file.
//!
//! A file that can't be read is set aside (renamed with an `.unreadable-<time>` suffix) and the app starts from the
//! defaults; it is never overwritten. Fields this version doesn't know are ignored.

use crate::presets::{self, ImportedPresets, InvalidPreset};
use crate::profile::{NamedProfile, ProfileSettings};
use serde::{Deserialize, Serialize};
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// New windows' size in columns × rows, as the resize badge shows it: Ptyxis's 80 × 24 on Linux.
pub const DEFAULT_GRID: (u32, u32) = if cfg!(target_os = "linux") { (80, 24) } else { (100, 30) };
pub const COLUMNS_RANGE: RangeInclusive<u32> = 20..=1000;
pub const ROWS_RANGE: RangeInclusive<u32> = 5..=500;
/// Terminal's list of programs that closing a tab doesn't ask about.
pub const CLOSE_WITHOUT_ASKING: [&str; 10] = ["screen", "tmux", "less", "more", "view", "mandoc", "tail", "log", "top", "htop"];

/// A list of program names as Settings shows it: "screen, tmux, less".
pub fn program_list(programs: &[String]) -> String {
    programs.join(", ")
}

/// The program names typed in Settings: split at commas and spaces, empty ones dropped, each kept once.
pub fn parse_program_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in text.split([',', ' ', '\t', '\n']).map(str::trim).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// The first profile's name.
pub const FIRST_PROFILE: &str = "Basic";

/// Settings ▸ Colors ▸ Appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

/// Settings ▸ Terminal ▸ New tabs open in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NewTabFolder {
    /// The current tab's folder (Terminal's "Same working directory").
    #[default]
    SameFolder,
    Home,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub profiles: Vec<NamedProfile>,
    #[serde(rename = "defaultProfileID")]
    pub default_profile_id: String,
    pub color_scheme: ColorScheme,
    pub new_tabs_open_in: NewTabFolder,
    /// Reopen windows and tabs, with their folders and layouts, at launch.
    pub restore_session: bool,
    /// Ask before closing a tab whose shell runs another program or a remote session.
    pub ask_before_closing: bool,
    /// Programs that don't count for that question, as in Terminal: closing them loses nothing.
    pub ask_before_closing_except: Vec<String>,
    pub window_columns: u32,
    pub window_rows: u32,
    /// Show columns × rows while the window is resized.
    pub show_size_while_resizing: bool,
    /// Selecting text with the mouse copies it (off by default, as in Hyper).
    pub copy_on_select: bool,
    /// A right-click pastes instead of opening the menu, which Shift+right-click still opens (off by default).
    pub right_click_pastes: bool,
    /// Pasting text with line breaks shows it first, to check or change before it's typed (on by default, as in
    /// MobaXterm).
    pub ask_before_multiline_paste: bool,
    /// Shell ▸ Secure Keyboard Entry (Mac): kept between launches, as in Terminal.app.
    pub secure_keyboard_entry: bool,
    pub imported_presets: ImportedPresets,
    /// Settings ▸ Shortcuts: the changed ones only, a command's name to its keys ("" for none).
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        let first = NamedProfile::new(FIRST_PROFILE, ProfileSettings::default());
        Settings {
            default_profile_id: first.id.clone(),
            profiles: vec![first],
            color_scheme: ColorScheme::System,
            new_tabs_open_in: NewTabFolder::SameFolder,
            restore_session: true,
            ask_before_closing: true,
            ask_before_closing_except: CLOSE_WITHOUT_ASKING.iter().map(|p| p.to_string()).collect(),
            window_columns: DEFAULT_GRID.0,
            window_rows: DEFAULT_GRID.1,
            show_size_while_resizing: true,
            copy_on_select: false,
            right_click_pastes: false,
            ask_before_multiline_paste: true,
            secure_keyboard_entry: false,
            imported_presets: ImportedPresets::new(),
            shortcuts: Default::default(),
        }
    }
}

/// What `Settings::load` found.
#[derive(Debug)]
pub struct Loaded {
    pub settings: Settings,
    /// Where an unreadable file was moved, if there was one.
    pub set_aside: Option<PathBuf>,
}

/// Moves an unreadable file out of the way, so saving never overwrites what couldn't be read.
pub(crate) fn set_aside(path: &Path) -> Option<PathBuf> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name()?.to_string_lossy().into_owned();
    let mut target = path.with_file_name(format!("{name}.unreadable-{seconds}"));
    let mut n = 2;
    while target.exists() {
        target = path.with_file_name(format!("{name}.unreadable-{seconds}-{n}"));
        n += 1;
    }
    std::fs::rename(path, &target).ok().map(|()| target)
}

/// Writes through a temporary file and a rename, so a crash never leaves half a file.
pub(crate) fn write_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.saving"));
    std::fs::write(&temp, data)?;
    std::fs::rename(&temp, path)
}

impl Settings {
    /// Reads the settings at `path`. A missing file gives the defaults; an unreadable one is set aside first.
    pub fn load(path: &Path) -> Loaded {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Loaded { settings: Settings::default(), set_aside: None };
            }
            Err(_) => return Loaded { settings: Settings::default(), set_aside: set_aside(path) },
        };
        match serde_json::from_slice::<Settings>(&data) {
            Ok(settings) => Loaded { settings: settings.normalized(), set_aside: None },
            Err(_) => Loaded { settings: Settings::default(), set_aside: set_aside(path) },
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let data = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_atomically(path, &data)
    }

    /// At least one profile, a default that exists, and every value in range.
    pub fn normalized(mut self) -> Settings {
        if self.profiles.is_empty() {
            self.profiles.push(NamedProfile::new(FIRST_PROFILE, ProfileSettings::default()));
        }
        for profile in &mut self.profiles {
            profile.settings = profile.settings.normalized();
            if profile.id.is_empty() {
                profile.id = crate::profile::new_id();
            }
        }
        if !self.profiles.iter().any(|p| p.id == self.default_profile_id) {
            self.default_profile_id = self.profiles[0].id.clone();
        }
        self.window_columns = self.window_columns.clamp(*COLUMNS_RANGE.start(), *COLUMNS_RANGE.end());
        self.window_rows = self.window_rows.clamp(*ROWS_RANGE.start(), *ROWS_RANGE.end());
        self
    }

    /// Whether closing a tab that runs `program` asks first: Ask before closing is on and the program isn't one
    /// of the exceptions (compared by name, without its folder or a login shell's "-").
    pub fn asks_before_closing(&self, program: &str) -> bool {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_start_matches('-');
        let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".com")).unwrap_or(name);
        self.ask_before_closing && !self.ask_before_closing_except.iter().any(|p| p.eq_ignore_ascii_case(name))
    }

    // MARK: Profiles

    pub fn default_profile(&self) -> &NamedProfile {
        self.profiles.iter().find(|p| p.id == self.default_profile_id).unwrap_or(&self.profiles[0])
    }

    /// A tab's profile; a missing or deleted one falls back to the default.
    pub fn profile(&self, id: Option<&str>) -> &NamedProfile {
        id.and_then(|id| self.profiles.iter().find(|p| p.id == id)).unwrap_or_else(|| self.default_profile())
    }

    pub fn settings_for(&self, id: Option<&str>) -> &ProfileSettings {
        &self.profile(id).settings
    }

    /// Changes a profile (the default for `None`), keeping its values in range. False if there's no such profile.
    pub fn update(&mut self, id: Option<&str>, change: impl FnOnce(&mut ProfileSettings)) -> bool {
        let target = id.unwrap_or(&self.default_profile_id).to_string();
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == target) else { return false };
        change(&mut profile.settings);
        profile.settings = profile.settings.normalized();
        true
    }

    /// Adds a profile with the stock settings, or a copy of `copying`'s, under a name no other profile has
    /// (`Work`, `Work 2`, …). Returns its id.
    pub fn add_profile(&mut self, name: &str, copying: Option<&str>) -> String {
        let base = copying.map(|id| self.settings_for(Some(id)).clone()).unwrap_or_default();
        let profile = NamedProfile::new(&self.unique_name(name), base);
        let id = profile.id.clone();
        self.profiles.push(profile);
        id
    }

    /// Settings ▸ Profiles ▸ Duplicate: a copy named "<name> copy".
    pub fn duplicate_profile(&mut self, id: &str) -> String {
        let name = format!("{} copy", self.profile(Some(id)).name);
        self.add_profile(&name, Some(id))
    }

    /// Renames a profile; an empty name (after trimming spaces) is ignored. True when renamed.
    pub fn rename_profile(&mut self, id: &str, name: &str) -> bool {
        let trimmed = name.trim_matches(|c: char| c.is_whitespace() && c != '\n' && c != '\r');
        if trimmed.is_empty() {
            return false;
        }
        match self.profiles.iter_mut().find(|p| p.id == id) {
            Some(profile) => {
                profile.name = trimmed.to_string();
                true
            }
            None => false,
        }
    }

    /// Deletes a profile; the last one can't be. Tabs using it fall back to the default (see `profile`), and if
    /// it was the default, the first profile becomes the default. True when deleted.
    pub fn delete_profile(&mut self, id: &str) -> bool {
        if self.profiles.len() <= 1 || !self.profiles.iter().any(|p| p.id == id) {
            return false;
        }
        self.profiles.retain(|p| p.id != id);
        if self.default_profile_id == id {
            self.default_profile_id = self.profiles[0].id.clone();
        }
        true
    }

    /// True when `id` is a profile and is now the default.
    pub fn set_default_profile(&mut self, id: &str) -> bool {
        let known = self.profiles.iter().any(|p| p.id == id);
        if known {
            self.default_profile_id = id.to_string();
        }
        known
    }

    fn unique_name(&self, name: &str) -> String {
        let mut candidate = name.to_string();
        let mut index = 2;
        while self.profiles.iter().any(|p| p.name == candidate) {
            candidate = format!("{name} {index}");
            index += 1;
        }
        candidate
    }

    // MARK: Color presets

    /// Imports an `.itermcolors` file; a damaged file changes nothing. Returns the preset's name.
    pub fn import_preset(&mut self, path: &Path) -> Result<String, InvalidPreset> {
        presets::import_file(path, &mut self.imported_presets)
    }

    /// Removes an imported preset. Profiles that used it show Basic until another is chosen.
    pub fn remove_preset(&mut self, name: &str) -> bool {
        presets::remove_imported(name, &mut self.imported_presets)
    }

    pub fn preset_names(&self) -> Vec<String> {
        presets::all_names(&self.imported_presets)
    }

    /// The colors for a profile in the current scheme.
    pub fn colors(&self, profile: Option<&str>, dark: bool) -> presets::Colors {
        presets::colors_for(&self.settings_for(profile).preset, &self.imported_presets, dark)
    }

    /// Main Menu ▸ Appearance ▸ Restore Defaults: the profile's look and the app's color scheme go back to Basic.
    pub fn restore_appearance(&mut self, profile: Option<&str>) {
        self.update(profile, ProfileSettings::restore_theming);
        self.color_scheme = ColorScheme::System;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"))
    }

    fn contents(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{e}"))
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn closing_asks_except_for_the_listed_programs() {
        let mut settings = Settings::default();
        assert!(settings.asks_before_closing("vim"));
        assert!(!settings.asks_before_closing("tmux"), "Terminal's list doesn't ask for tmux");
        assert!(!settings.asks_before_closing("/usr/bin/less"), "compared by name, without the folder");
        settings.ask_before_closing_except = parse_program_list("vim,  tmux vim");
        assert_eq!(settings.ask_before_closing_except, ["vim", "tmux"], "split at commas and spaces, kept once");
        assert_eq!(program_list(&settings.ask_before_closing_except), "vim, tmux");
        assert!(!settings.asks_before_closing("VIM.exe"));
        assert!(settings.asks_before_closing("less"));
        settings.ask_before_closing = false;
        assert!(!settings.asks_before_closing("ssh"));
    }

    #[test]
    fn defaults() {
        let settings = Settings::default();
        assert_eq!(settings.profiles.len(), 1);
        assert_eq!(settings.default_profile().name, "Basic");
        assert_eq!(settings.color_scheme, ColorScheme::System);
        assert_eq!(settings.new_tabs_open_in, NewTabFolder::SameFolder);
        assert!(settings.restore_session && settings.ask_before_closing && settings.show_size_while_resizing);
        assert!(!settings.copy_on_select && !settings.right_click_pastes);
        // Ptyxis's 80 × 24 on Linux, 100 × 30 elsewhere.
        let grid = if cfg!(target_os = "linux") { (80, 24) } else { (100, 30) };
        assert_eq!((settings.window_columns, settings.window_rows), grid);
        assert!(settings.imported_presets.is_empty());
    }

    #[test]
    fn missing_file_gives_defaults_and_saving_round_trips() {
        let dir = temp();
        let path = dir.path().join("nested").join("settings.json");
        let loaded = Settings::load(&path);
        assert!(loaded.set_aside.is_none());
        let mut settings = loaded.settings;
        settings.color_scheme = ColorScheme::Dark;
        settings.new_tabs_open_in = NewTabFolder::Home;
        settings.window_columns = 120;
        settings.save(&path).unwrap_or_else(|e| panic!("{e}"));
        let again = Settings::load(&path);
        assert_eq!(again.settings, settings);
        assert_eq!(contents(path.parent().unwrap_or(dir.path())), ["settings.json"]);
    }

    #[test]
    fn unreadable_settings_are_set_aside_instead_of_overwritten() {
        let dir = temp();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "not json").unwrap_or_else(|e| panic!("{e}"));
        let loaded = Settings::load(&path);
        assert_eq!(loaded.settings.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Basic"]);
        let aside = loaded.set_aside.unwrap_or_else(|| panic!("not set aside"));
        assert_eq!(std::fs::read_to_string(&aside).unwrap_or_default(), "not json");
        assert!(!path.exists());
        loaded.settings.save(&path).unwrap_or_else(|e| panic!("{e}"));
        let names = contents(dir.path());
        assert_eq!(names.len(), 2);
        assert!(names.iter().any(|n| n.starts_with("settings.json.unreadable-")));
    }

    #[test]
    fn unknown_fields_are_tolerated_and_values_normalized() {
        let dir = temp();
        let path = dir.path().join("settings.json");
        let json = r#"{"colorScheme":"Light","someday":{"x":1},"windowColumns":5,"windowRows":9999,
                       "defaultProfileID":"gone",
                       "profiles":[{"id":"P1","name":"Mine","settings":{"fontSize":500,"extra":true}}]}"#;
        std::fs::write(&path, json).unwrap_or_else(|e| panic!("{e}"));
        let loaded = Settings::load(&path);
        assert!(loaded.set_aside.is_none());
        let settings = loaded.settings;
        assert_eq!(settings.color_scheme, ColorScheme::Light);
        assert_eq!((settings.window_columns, settings.window_rows), (20, 500));
        assert_eq!(settings.default_profile().name, "Mine");
        assert_eq!(settings.default_profile().settings.font_size, 72.0);
        assert!(settings.restore_session, "a missing field takes its default");
    }

    #[test]
    fn profiles_are_named_saved_and_used_per_tab() {
        let dir = temp();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::default();
        settings.update(None, |s| s.font_family = "Menlo".into());
        let basic = settings.default_profile_id.clone();
        let work = settings.add_profile("Work", Some(&basic));
        let dupe = settings.add_profile("Work", None);
        assert_eq!(settings.profile(Some(&dupe)).name, "Work 2");
        assert_eq!(settings.settings_for(Some(&dupe)).font_family, "");
        settings.update(Some(&work), |s| {
            s.startup_command = "cd /tmp".into();
            s.font_size = 18.0;
        });
        assert!(settings.rename_profile(&work, "  Builds "));
        assert!(!settings.rename_profile(&work, "   "));
        assert!(settings.set_default_profile(&work));
        assert!(!settings.set_default_profile("nope"));
        settings.save(&path).unwrap_or_else(|e| panic!("{e}"));

        let mut reopened = Settings::load(&path).settings;
        let names: Vec<&str> = reopened.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Basic", "Builds", "Work 2"]);
        assert_eq!(reopened.default_profile().name, "Builds");
        assert_eq!(reopened.settings_for(Some(&work)).font_size, 18.0);
        assert_eq!(reopened.settings_for(Some(&work)).font_family, "Menlo");
        assert_eq!(reopened.settings_for(Some("unknown")).startup_command, "cd /tmp");

        let copy = reopened.duplicate_profile(&work);
        assert_eq!(reopened.profile(Some(&copy)).name, "Builds copy");
        assert_eq!(reopened.settings_for(Some(&copy)).font_size, 18.0);

        // A tab on a deleted profile falls back to the default; deleting the default picks the first.
        assert!(reopened.delete_profile(&work));
        assert_eq!(reopened.default_profile().name, "Basic");
        assert_eq!(reopened.profile(Some(&work)).name, "Basic");
        while reopened.profiles.len() > 1 {
            let id = reopened.profiles[0].id.clone();
            assert!(reopened.delete_profile(&id));
        }
        let last = reopened.profiles[0].id.clone();
        assert!(!reopened.delete_profile(&last), "the last profile stays");
        assert_eq!(reopened.profiles.len(), 1);
    }

    #[test]
    fn zoom_persists_in_the_profile_and_restore_defaults_clears_it() {
        let dir = temp();
        let path = dir.path().join("settings.json");
        let mut settings = Settings { color_scheme: ColorScheme::Dark, ..Default::default() };
        settings.update(None, |s| {
            s.zoom += 3.0;
            s.preset = "Nord".into();
            s.background_opacity = 0.5;
            s.option_as_meta = true;
        });
        settings.save(&path).unwrap_or_else(|e| panic!("{e}"));
        let mut reopened = Settings::load(&path).settings;
        assert_eq!(reopened.settings_for(None).effective_size(), 16.0);
        reopened.update(None, |s| s.zoom += 100.0);
        assert_eq!(reopened.settings_for(None).effective_size(), 72.0);
        reopened.restore_appearance(None);
        let restored = reopened.settings_for(None);
        assert_eq!((restored.zoom, restored.preset.as_str(), restored.background_opacity), (0.0, "", 1.0));
        assert!(restored.option_as_meta);
        assert_eq!(reopened.color_scheme, ColorScheme::System);
    }

    #[test]
    fn imported_presets_are_saved_with_the_settings_and_can_be_removed() {
        let dir = temp();
        let path = dir.path().join("settings.json");
        let preset = dir.path().join("Mine.itermcolors");
        std::fs::write(
            &preset,
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Background Color</key><dict>\
             <key>Red Component</key><real>1</real><key>Green Component</key><real>0</real>\
             <key>Blue Component</key><real>0</real></dict></dict></plist>",
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let mut settings = Settings::default();
        let name = settings.import_preset(&preset).unwrap_or_else(|e| panic!("{e}"));
        settings.update(None, |s| s.preset = name.clone());
        settings.save(&path).unwrap_or_else(|e| panic!("{e}"));
        let mut reopened = Settings::load(&path).settings;
        assert!(reopened.preset_names().contains(&name));
        assert_eq!(reopened.colors(None, false).background.to_rgba8(), [255, 0, 0, 255]);
        std::fs::write(&preset, "broken").unwrap_or_else(|e| panic!("{e}"));
        assert!(reopened.import_preset(&preset).is_err());
        assert_eq!(reopened.colors(None, false).background.to_rgba8(), [255, 0, 0, 255]);
        assert!(reopened.remove_preset(&name));
        assert_eq!(reopened.colors(None, false), presets::basic(false));
    }
}
