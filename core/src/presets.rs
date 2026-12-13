//! Color presets: macOS Terminal Basic (light and dark), the built-in classics, and iTerm2 `.itermcolors` imports.
//!
//! A preset may leave colors out (an imported file often does); what's missing comes from Basic in the current
//! color scheme.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// One color, components 0–1 in sRGB.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    #[serde(default = "opaque")]
    pub a: f64,
}

fn opaque() -> f64 {
    1.0
}

impl Rgba {
    /// `0xRRGGBB`, opaque.
    pub const fn hex(value: u32) -> Rgba {
        Rgba::rgb8((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    pub const fn rgb8(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r: r as f64 / 255.0, g: g as f64 / 255.0, b: b as f64 / 255.0, a: 1.0 }
    }

    /// 8-bit channels, rounded.
    pub fn to_rgba8(self) -> [u8; 4] {
        let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [channel(self.r), channel(self.g), channel(self.b), channel(self.a)]
    }

    /// 16-bit channels, rounded.
    pub fn to_rgb16(self) -> [u16; 3] {
        let channel = |v: f64| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
        [channel(self.r), channel(self.g), channel(self.b)]
    }

    /// The same color with its alpha multiplied (background opacity).
    pub fn with_opacity(self, opacity: f64) -> Rgba {
        Rgba { a: self.a * opacity, ..self }
    }
}

/// A preset's colors; `None` means "Basic's, for the current scheme".
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PresetColors {
    pub foreground: Option<Rgba>,
    pub background: Option<Rgba>,
    pub cursor: Option<Rgba>,
    pub cursor_text: Option<Rgba>,
    pub selection: Option<Rgba>,
    pub selected_text: Option<Rgba>,
    pub ansi: [Option<Rgba>; 16],
}

/// Every color a terminal needs, nothing left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Colors {
    pub foreground: Rgba,
    pub background: Rgba,
    pub cursor: Rgba,
    pub cursor_text: Rgba,
    pub selection: Rgba,
    pub selected_text: Rgba,
    pub ansi: [Rgba; 16],
}

/// The name a profile uses for macOS Terminal Basic.
pub const BASIC: &str = "";
/// How the Basic choice is shown.
pub const BASIC_TITLE: &str = "macOS Terminal Basic";

/// Terminal.app's ANSI palette , used by Basic and for any color a preset leaves out.
pub const BASIC_ANSI: [Rgba; 16] = [
    Rgba::rgb8(0, 0, 0),
    Rgba::rgb8(194, 54, 33),
    Rgba::rgb8(37, 188, 36),
    Rgba::rgb8(173, 173, 39),
    Rgba::rgb8(73, 46, 225),
    Rgba::rgb8(211, 56, 211),
    Rgba::rgb8(51, 187, 200),
    Rgba::rgb8(203, 204, 205),
    Rgba::rgb8(129, 131, 131),
    Rgba::rgb8(252, 57, 31),
    Rgba::rgb8(49, 231, 34),
    Rgba::rgb8(234, 236, 35),
    Rgba::rgb8(88, 51, 255),
    Rgba::rgb8(249, 53, 248),
    Rgba::rgb8(20, 240, 240),
    Rgba::rgb8(233, 235, 235),
];

/// macOS's selected-text background (`selectedTextBackgroundColor`), light and dark.
const SELECTION_LIGHT: Rgba = Rgba::hex(0xB3D7FF);
const SELECTION_DARK: Rgba = Rgba::hex(0x3F638B);

/// macOS Terminal Basic: black on white in Light, white on black in Dark; the cursor and selected text in the
/// text color, the system selection color, and Terminal's ANSI palette.
pub fn basic(dark: bool) -> Colors {
    let (foreground, background) =
        if dark { (Rgba::hex(0xFFFFFF), Rgba::hex(0x000000)) } else { (Rgba::hex(0x000000), Rgba::hex(0xFFFFFF)) };
    Colors {
        foreground,
        background,
        cursor: foreground,
        cursor_text: background,
        selection: if dark { SELECTION_DARK } else { SELECTION_LIGHT },
        selected_text: foreground,
        ansi: BASIC_ANSI,
    }
}

impl PresetColors {
    /// The colors to draw with: each missing one comes from Basic, the cursor and selected text from this
    /// preset's foreground, the cursor text from its background.
    pub fn resolve(&self, dark: bool) -> Colors {
        let stock = basic(dark);
        let foreground = self.foreground.unwrap_or(stock.foreground);
        let background = self.background.unwrap_or(stock.background);
        let mut ansi = BASIC_ANSI;
        for (slot, color) in ansi.iter_mut().zip(self.ansi.iter()) {
            if let Some(color) = color {
                *slot = *color;
            }
        }
        Colors {
            foreground,
            background,
            cursor: self.cursor.unwrap_or(foreground),
            cursor_text: self.cursor_text.unwrap_or(background),
            selection: self.selection.unwrap_or(stock.selection),
            selected_text: self.selected_text.unwrap_or(foreground),
            ansi,
        }
    }
}

/// The colors for a profile's preset name: an imported preset first, then a built-in one, else Basic.
pub fn colors_for(name: &str, imported: &ImportedPresets, dark: bool) -> Colors {
    match lookup(name, imported) {
        Some(preset) => preset.resolve(dark),
        None => basic(dark),
    }
}

fn built(fg: u32, bg: u32, cursor: u32, selection: u32, ansi: &str) -> PresetColors {
    let mut colors = PresetColors {
        foreground: Some(Rgba::hex(fg)),
        background: Some(Rgba::hex(bg)),
        cursor: Some(Rgba::hex(cursor)),
        cursor_text: Some(Rgba::hex(bg)),
        selection: Some(Rgba::hex(selection)),
        selected_text: Some(Rgba::hex(fg)),
        ansi: [None; 16],
    };
    for (slot, hex) in colors.ansi.iter_mut().zip(ansi.split(' ')) {
        *slot = u32::from_str_radix(hex, 16).ok().map(Rgba::hex);
    }
    colors
}

const SOLARIZED: &str =
    "073642 dc322f 859900 b58900 268bd2 d33682 2aa198 eee8d5 002b36 cb4b16 586e75 657b83 839496 6c71c4 93a1a1 fdf6e3";
const TANGO: &str =
    "2e3436 cc0000 4e9a06 c4a000 3465a4 75507b 06989a d3d7cf 555753 ef2929 8ae234 fce94f 729fcf ad7fa8 34e2e2 eeeeec";
const GRUVBOX: &str =
    "282828 cc241d 98971a d79921 458588 b16286 689d6a a89984 928374 fb4934 b8bb26 fabd2f 83a598 d3869b 8ec07c ebdbb2";
const NORD: &str =
    "3b4252 bf616a a3be8c ebcb8b 81a1c1 b48ead 88c0d0 e5e9f0 4c566a bf616a a3be8c ebcb8b 81a1c1 b48ead 8fbcbb eceff4";

/// The names of the presets shipped with the app (besides Basic).
pub const BUILT_IN_NAMES: [&str; 6] =
    ["Gruvbox Dark", "Nord", "Solarized Dark", "Solarized Light", "Tango Dark", "Tango Light"];

/// A preset shipped with the app.
pub fn built_in(name: &str) -> Option<PresetColors> {
    Some(match name {
        "Solarized Dark" => built(0x839496, 0x002b36, 0x93a1a1, 0x073642, SOLARIZED),
        "Solarized Light" => built(0x657b83, 0xfdf6e3, 0x586e75, 0xeee8d5, SOLARIZED),
        "Tango Dark" => built(0xd3d7cf, 0x2e3436, 0xd3d7cf, 0x555753, TANGO),
        "Tango Light" => built(0x2e3436, 0xeeeeec, 0x2e3436, 0xd3d7cf, TANGO),
        "Gruvbox Dark" => built(0xebdbb2, 0x282828, 0xebdbb2, 0x504945, GRUVBOX),
        "Nord" => built(0xd8dee9, 0x2e3440, 0xd8dee9, 0x434c5e, NORD),
        _ => return None,
    })
}

/// Imported presets by name, kept in the settings.
pub type ImportedPresets = BTreeMap<String, PresetColors>;

/// A preset by name; an imported preset with a built-in's name takes precedence.
pub fn lookup(name: &str, imported: &ImportedPresets) -> Option<PresetColors> {
    imported.get(name).cloned().or_else(|| built_in(name))
}

/// Every preset name (built-in and imported), sorted, without Basic.
pub fn all_names(imported: &ImportedPresets) -> Vec<String> {
    let mut names: Vec<String> = BUILT_IN_NAMES.iter().map(|n| n.to_string()).collect();
    names.extend(imported.keys().filter(|n| built_in(n).is_none()).cloned());
    names.sort();
    names
}

/// Why an `.itermcolors` file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidPreset(pub String);

impl fmt::Display for InvalidPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidPreset {}

/// Reads an iTerm2 color preset (an XML or binary plist). Every listed color must have red, green and blue (and
/// optionally alpha) between 0 and 1; Display P3 colors are converted to sRGB. At least one terminal color is needed.
pub fn parse_itermcolors(data: &[u8]) -> Result<PresetColors, InvalidPreset> {
    let value = plist::Value::from_reader(std::io::Cursor::new(data))
        .map_err(|_| InvalidPreset("Expected an iTerm2 color preset.".into()))?;
    let fields = value.as_dictionary().ok_or_else(|| InvalidPreset("Expected an iTerm2 color preset.".into()))?;
    let mut colors = PresetColors::default();
    let mut found = false;
    let mut read = |key: &str| -> Result<Option<Rgba>, InvalidPreset> {
        let Some(field) = fields.get(key) else { return Ok(None) };
        let invalid = || InvalidPreset(format!("Invalid RGB components in {key}."));
        let entry = field.as_dictionary().ok_or_else(invalid)?;
        let number = |name: &str| entry.get(name).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
        let (Some(r), Some(g), Some(b)) = (number("Red Component"), number("Green Component"), number("Blue Component"))
        else {
            return Err(invalid());
        };
        let a = match entry.get("Alpha Component") {
            None => 1.0,
            Some(_) => number("Alpha Component").ok_or_else(invalid)?,
        };
        if ![r, g, b, a].iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(InvalidPreset(format!("Color components in {key} must be between 0 and 1.")));
        }
        let space = entry.get("Color Space").and_then(|v| v.as_string()).unwrap_or("");
        let color = if space == "P3" || space == "Display P3" { p3_to_srgb(r, g, b, a) } else { Rgba { r, g, b, a } };
        found = true;
        Ok(Some(color))
    };
    for (index, slot) in colors.ansi.iter_mut().enumerate() {
        *slot = read(&format!("Ansi {index} Color"))?;
    }
    colors.foreground = read("Foreground Color")?;
    colors.background = read("Background Color")?;
    colors.cursor = read("Cursor Color")?;
    colors.cursor_text = read("Cursor Text Color")?;
    colors.selection = read("Selection Color")?;
    colors.selected_text = read("Selected Text Color")?;
    if !found {
        return Err(InvalidPreset("The file contains no supported terminal colors.".into()));
    }
    Ok(colors)
}

fn p3_to_srgb(r: f64, g: f64, b: f64, a: f64) -> Rgba {
    let linear = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let encode = |v: f64| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    };
    let (r, g, b) = (linear(r), linear(g), linear(b));
    Rgba {
        r: encode(1.224_940_2 * r - 0.224_940_2 * g),
        g: encode(-0.042_056_9 * r + 1.042_056_9 * g),
        b: encode(-0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_7 * b),
        a,
    }
}

/// Imports an `.itermcolors` file into `imported` under the file's name (without the extension) and returns that
/// name, for the caller to give a profile. A file that can't be read or is damaged changes nothing.
pub fn import_file(path: &Path, imported: &mut ImportedPresets) -> Result<String, InvalidPreset> {
    let data = std::fs::read(path).map_err(|e| InvalidPreset(format!("The file couldn't be read: {e}.")))?;
    let colors = parse_itermcolors(&data)?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| InvalidPreset("The file has no name.".into()))?;
    imported.insert(name.clone(), colors);
    Ok(name)
}

/// Removes an imported preset; built-in presets stay. True when one was removed.
pub fn remove_imported(name: &str, imported: &mut ImportedPresets) -> bool {
    imported.remove(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn itermcolors(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>",
        );
        for (key, body) in entries {
            xml.push_str(&format!("<key>{key}</key><dict>{body}</dict>"));
        }
        xml.push_str("</dict></plist>");
        xml.into_bytes()
    }

    const RGB: &str = "<key>Color Space</key><string>sRGB</string><key>Red Component</key><real>0.25</real>\
                       <key>Green Component</key><real>0.5</real><key>Blue Component</key><real>0.75</real>";

    #[test]
    fn basic_matches_terminal_in_light_and_dark() {
        let light = basic(false);
        let dark = basic(true);
        assert_eq!(light.foreground.to_rgba8(), [0, 0, 0, 255]);
        assert_eq!(light.background.to_rgba8(), [255, 255, 255, 255]);
        assert_eq!(dark.foreground.to_rgba8(), [255, 255, 255, 255]);
        assert_eq!(dark.background.to_rgba8(), [0, 0, 0, 255]);
        assert_eq!(dark.cursor, dark.foreground);
        assert_eq!(light.ansi[1].to_rgba8(), [194, 54, 33, 255]);
        assert_eq!(light.ansi[15].to_rgba8(), [233, 235, 235, 255]);
        assert_eq!(colors_for(BASIC, &ImportedPresets::new(), true), dark);
        assert_eq!(colors_for("No such preset", &ImportedPresets::new(), false), light);
    }

    #[test]
    fn built_in_presets_carry_their_palettes() {
        let none = ImportedPresets::new();
        assert_eq!(
            all_names(&none),
            ["Gruvbox Dark", "Nord", "Solarized Dark", "Solarized Light", "Tango Dark", "Tango Light"]
        );
        let solarized = colors_for("Solarized Dark", &none, false);
        assert_eq!(solarized.background.to_rgba8(), [0x00, 0x2b, 0x36, 255]);
        assert_eq!(solarized.foreground.to_rgba8(), [0x83, 0x94, 0x96, 255]);
        assert_eq!(solarized.cursor_text, solarized.background);
        assert_eq!(solarized.selected_text, solarized.foreground);
        assert_eq!(solarized.ansi[15].to_rgba8(), [0xfd, 0xf6, 0xe3, 255]);
        let nord = colors_for("Nord", &none, true);
        assert_eq!(nord.selection.to_rgba8(), [0x43, 0x4c, 0x5e, 255]);
        assert_eq!(nord.ansi[14].to_rgba8(), [0x8f, 0xbc, 0xbb, 255]);
        for name in BUILT_IN_NAMES {
            assert!(built_in(name).is_some_and(|p| p.ansi.iter().all(Option::is_some)), "{name}");
        }
    }

    #[test]
    fn imported_preset_is_kept_and_missing_colors_come_from_basic() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = dir.path().join("Ocean Breeze.itermcolors");
        let file = itermcolors(&[("Background Color", RGB), ("Ansi 3 Color", RGB), ("Cursor Text Color", RGB)]);
        std::fs::write(&path, file).unwrap_or_else(|e| panic!("{e}"));
        let mut imported = ImportedPresets::new();
        let name = import_file(&path, &mut imported).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(name, "Ocean Breeze");
        assert!(all_names(&imported).contains(&name));
        let colors = colors_for(&name, &imported, true);
        assert_eq!(colors.ansi[3].to_rgb16()[1], 32768);
        assert_eq!(colors.ansi[3].to_rgba8(), [64, 128, 191, 255]);
        assert_eq!(colors.ansi[0], BASIC_ANSI[0]);
        assert_eq!(colors.background.to_rgba8(), [64, 128, 191, 255]);
        assert_eq!(colors.cursor_text, colors.background);
        assert_eq!(colors.foreground, basic(true).foreground);

        // A damaged file is refused and the imported preset stays as it was.
        std::fs::write(&path, b"broken").unwrap_or_else(|e| panic!("{e}"));
        let before = imported.clone();
        assert!(import_file(&path, &mut imported).is_err());
        assert_eq!(imported, before);

        assert!(remove_imported(&name, &mut imported));
        assert!(!remove_imported(&name, &mut imported));
        assert_eq!(colors_for(&name, &imported, true), basic(true));
        assert!(!remove_imported("Nord", &mut imported));
        assert!(built_in("Nord").is_some());
    }

    #[test]
    fn damaged_presets_are_refused() {
        assert!(parse_itermcolors(b"not a plist").is_err());
        assert!(parse_itermcolors(&itermcolors(&[])).is_err(), "no colors");
        let missing_blue = "<key>Red Component</key><real>0.1</real><key>Green Component</key><real>0.1</real>";
        assert!(parse_itermcolors(&itermcolors(&[("Foreground Color", missing_blue)])).is_err());
        let too_bright = "<key>Red Component</key><real>1.5</real><key>Green Component</key><real>0</real>\
                          <key>Blue Component</key><real>0</real>";
        let error = parse_itermcolors(&itermcolors(&[("Foreground Color", too_bright)]));
        assert_eq!(error, Err(InvalidPreset("Color components in Foreground Color must be between 0 and 1.".into())));
        let bad_alpha = format!("{RGB}<key>Alpha Component</key><string>x</string>");
        assert!(parse_itermcolors(&itermcolors(&[("Foreground Color", &bad_alpha)])).is_err());
    }

    #[test]
    fn integers_alpha_and_display_p3_are_read() {
        let ints = "<key>Red Component</key><integer>1</integer><key>Green Component</key><integer>0</integer>\
                    <key>Blue Component</key><integer>0</integer><key>Alpha Component</key><real>0.5</real>";
        let colors = parse_itermcolors(&itermcolors(&[("Selection Color", ints)])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(colors.selection.map(Rgba::to_rgba8), Some([255, 0, 0, 128]));
        let p3 = "<key>Color Space</key><string>P3</string><key>Red Component</key><real>1</real>\
                  <key>Green Component</key><real>1</real><key>Blue Component</key><real>1</real>";
        let colors = parse_itermcolors(&itermcolors(&[("Foreground Color", p3)])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(colors.foreground.map(Rgba::to_rgba8), Some([255, 255, 255, 255]));
        let p3_red = "<key>Color Space</key><string>Display P3</string><key>Red Component</key><real>1</real>\
                      <key>Green Component</key><real>0</real><key>Blue Component</key><real>0</real>";
        let colors = parse_itermcolors(&itermcolors(&[("Foreground Color", p3_red)])).unwrap_or_else(|e| panic!("{e}"));
        // P3 red is outside sRGB: it clips to full red.
        assert_eq!(colors.foreground.map(Rgba::to_rgba8), Some([255, 0, 0, 255]));
    }

    #[test]
    fn imported_presets_round_trip_through_json() {
        let colors = built_in("Tango Dark").unwrap_or_default();
        let json = serde_json::to_string(&colors).unwrap_or_else(|e| panic!("{e}"));
        let back: PresetColors = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
        // JSON keeps each component to within a rounding step, so the drawn colors are the same.
        let eight = |c: &PresetColors| c.resolve(true).ansi.map(Rgba::to_rgba8);
        assert_eq!(eight(&back), eight(&colors));
        assert_eq!(back.background.map(Rgba::to_rgba8), colors.background.map(Rgba::to_rgba8));
    }
}
