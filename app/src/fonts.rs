//! The faces the window uses: the terminal's (macOS Terminal's own SF Mono Terminal when it's there), the system UI
//! face, and the Phosphor icons.

use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

pub const ICONS: &str = "icons";
/// The system face at medium weight (buttons that stand out a little, as AppKit draws them).
pub const UI_MEDIUM: &str = "ui-medium";
/// The window title's face: semibold at the system face's own (display) optical size, a little narrower than body
/// text, as macOS draws titles.
pub const UI_TITLE: &str = "ui-title";

#[cfg(target_os = "macos")]
fn read_first(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

/// The first of `names` (file-name beginnings, in order of preference) found among the system's fonts: the host's
/// folders, and inside the Flatpak the runtime's and the host's (shared at /run/host).
#[cfg(all(not(target_os = "macos"), not(windows)))]
fn linux_font(names: &[&str]) -> Option<Vec<u8>> {
    use std::path::{Path, PathBuf};
    fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth > 0 {
                    walk(&path, depth - 1, out);
                }
            } else {
                out.push(path);
            }
        }
    }
    static FILES: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    let files = FILES.get_or_init(|| {
        let mut roots: Vec<PathBuf> = ["/usr/share/fonts", "/usr/local/share/fonts", "/run/host/fonts", "/run/host/local-fonts", "/run/host/user-fonts"]
            .iter()
            .map(PathBuf::from)
            .collect();
        if let Some(home) = dirs_home() {
            roots.push(home.join(".local/share/fonts"));
        }
        let mut out = Vec::new();
        for root in roots {
            walk(&root, 4, &mut out);
        }
        out
    });
    names.iter().find_map(|name| {
        files
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "ttf" || e == "otf" || e == "ttc"))
            .find(|p| p.file_name().and_then(|f| f.to_str()).is_some_and(|f| f.starts_with(name)))
            .and_then(|p| std::fs::read(p).ok())
    })
}

#[cfg(all(not(target_os = "macos"), not(windows)))]
fn dirs_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

/// Whether a font file has variation axes (an `fvar` table), so one file draws every weight.
fn is_variable(data: &[u8]) -> bool {
    let count = data.get(4..6).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize);
    (0..count).any(|i| data.get(12 + i * 16..16 + i * 16) == Some(b"fvar".as_slice()))
}

/// A font Windows ships, from its Fonts folder.
#[cfg(windows)]
fn windows_font(name: &str) -> Option<Vec<u8>> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    std::fs::read(std::path::Path::new(&root).join("Fonts").join(name)).ok()
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    install_into(&mut fonts);
    *DEFINITIONS.lock() = Some(fonts.clone());
    ctx.set_fonts(fonts);
}

fn install_into(fonts: &mut FontDefinitions) {
    let add = |fonts: &mut FontDefinitions, name: &str, data: Vec<u8>| {
        fonts.font_data.insert(name.to_string(), Arc::new(FontData::from_owned(data)));
    };

    #[cfg(target_os = "macos")]
    let (mono, mono_bold, ui) = (
        read_first(&["/System/Applications/Utilities/Terminal.app/Contents/Resources/Fonts/SFMono-Terminal.ttf",
                     "/System/Library/Fonts/SFNSMono.ttf"]),
        read_first(&["/System/Applications/Utilities/Terminal.app/Contents/Resources/Fonts/SF-Mono-Bold.otf"]),
        read_first(&["/System/Library/Fonts/SFNS.ttf"]),
    );
    // Windows' own faces: Consolas, its console font, and Segoe UI Variable, its system face.
    #[cfg(windows)]
    let (mono, mono_bold, ui) = (windows_font("consola.ttf"), windows_font("consolab.ttf"), windows_font("SegUIVar.ttf"));
    // GNOME's own faces where they're installed (Adwaita Sans and Mono), else Ubuntu's (Ubuntu Sans and Ubuntu Sans
    // Mono), else the faces every distribution has. The variable faces carry their bold weights.
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    let (mono, mono_bold, ui) = {
        // Each regular face with its bold; a variable face draws its own bold (below).
        let pairs = [("UbuntuSansMono[wght]", ""), ("AdwaitaMono-Regular", "AdwaitaMono-Bold"), ("DejaVuSansMono.ttf", "DejaVuSansMono-Bold.ttf")];
        let (mono, mono_bold) = pairs
            .iter()
            .find_map(|(regular, bold)| linux_font(&[regular]).map(|data| (Some(data), if bold.is_empty() { None } else { linux_font(&[bold]) })))
            .unwrap_or((None, None));
        (mono, mono_bold, linux_font(&["AdwaitaSans[", "UbuntuSans[wdth,wght]", "Cantarell[", "NotoSans-Regular.ttf", "DejaVuSans.ttf"]))
    };

    if let Some(data) = mono {
        // A variable face without a separate bold file draws its own bold weight.
        if mono_bold.is_none() && is_variable(&data) {
            let coords = egui::epaint::text::VariationCoords::new(vec![(*b"wght", 700.0)]);
            fonts.font_data.insert("terminal-bold".into(), Arc::new(FontData::from_owned(data.clone()).tweak(egui::FontTweak { coords, ..Default::default() })));
        }
        add(fonts, "terminal", data);
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "terminal".into());
    }
    if let Some(data) = mono_bold {
        add(fonts, "terminal-bold", data);
    }
    let mut bold_family = Vec::new();
    if fonts.font_data.contains_key("terminal-bold") {
        bold_family.push("terminal-bold".to_string());
    }
    bold_family.extend(fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name("mono-bold".into()), bold_family);

    if let Some(data) = ui {
        // The system face is a variable font: the bold family is the same face at semibold weight. On the Mac it
        // is drawn at its text optical size, as macOS draws it at 11 to 17 pt (the face's own default is the
        // narrower display size).
        let text_size: &[([u8; 4], f32)] = if cfg!(target_os = "macos") { &[(*b"opsz", 17.0)] } else { &[] };
        let coords = |weight: f32| {
            let mut all = vec![(*b"wght", weight)];
            all.extend_from_slice(text_size);
            egui::epaint::text::VariationCoords::new(all)
        };
        let semibold = FontData::from_owned(data.clone()).tweak(egui::FontTweak { coords: coords(590.0), ..Default::default() });
        fonts.font_data.insert("system-semibold".into(), Arc::new(semibold));
        let title = FontData::from_owned(data.clone()).tweak(egui::FontTweak {
            coords: egui::epaint::text::VariationCoords::new(vec![(*b"wght", 590.0)]),
            ..Default::default()
        });
        fonts.font_data.insert("system-title".into(), Arc::new(title));
        let medium = FontData::from_owned(data.clone()).tweak(egui::FontTweak { coords: coords(510.0), ..Default::default() });
        fonts.font_data.insert("system-medium".into(), Arc::new(medium));
        let regular = FontData::from_owned(data).tweak(egui::FontTweak { coords: coords(400.0), ..Default::default() });
        fonts.font_data.insert("system".into(), Arc::new(regular));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
        let mut bold = vec!["system-semibold".to_string()];
        bold.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(FontFamily::Name("ui-bold".into()), bold);
        let mut medium = vec!["system-medium".to_string()];
        medium.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(FontFamily::Name(UI_MEDIUM.into()), medium);
        let mut title = vec!["system-title".to_string()];
        title.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(FontFamily::Name(UI_TITLE.into()), title);
    } else {
        let regular = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
        fonts.families.insert(FontFamily::Name("ui-bold".into()), regular.clone());
        fonts.families.insert(FontFamily::Name(UI_MEDIUM.into()), regular.clone());
        fonts.families.insert(FontFamily::Name(UI_TITLE.into()), regular);
    }
    // The caption buttons' glyphs: Segoe Fluent Icons on Windows 11, Segoe MDL2 Assets on Windows 10.
    #[cfg(windows)]
    if let Some(data) = windows_font("SegoeIcons.ttf").or_else(|| windows_font("segmdl2.ttf")) {
        add(fonts, "caption", data);
        fonts.families.insert(FontFamily::Name(crate::titlebar::GLYPHS.into()), vec!["caption".into()]);
    }
    #[cfg(not(windows))]
    fonts.families.insert(FontFamily::Name(crate::titlebar::GLYPHS.into()), fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    // Faces for what the system face lacks, drawn in every family after it: ▸, ⚠, ⌘, ✗ and the arrows (Segoe UI
    // Variable and some Linux faces have none), then Chinese, Japanese and Korean from the system's own fallback
    // faces.
    #[cfg(target_os = "macos")]
    let fallbacks = [
        ("cjk", read_first(&["/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc"])),
        ("cjk2", read_first(&["/System/Library/Fonts/Supplemental/Arial Unicode.ttf"])),
    ];
    #[cfg(windows)]
    let fallbacks = [("symbols", windows_font("seguisym.ttf")), ("cjk", windows_font("msyh.ttc")), ("hangul", windows_font("malgun.ttf"))];
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    let fallbacks = [
        ("symbols", linux_font(&["DejaVuSans.ttf"])),
        ("symbols2", linux_font(&["NotoSansSymbols2-Regular", "NotoSansSymbols-Regular"])),
        // Noto Sans CJK has all three; Droid Sans Fallback, on older systems, has no Korean.
        ("cjk", linux_font(&["NotoSansCJK-Regular", "NotoSansCJKjp-Regular", "DroidSansFallbackFull", "DroidSansFallback"])),
    ];
    for (key, data) in fallbacks {
        let Some(data) = data else { continue };
        add(fonts, key, data);
        for family in [FontFamily::Proportional, FontFamily::Monospace, FontFamily::Name("ui-bold".into()), FontFamily::Name(UI_MEDIUM.into()), FontFamily::Name(UI_TITLE.into()), FontFamily::Name("mono-bold".into())] {
            fonts.families.entry(family).or_default().push(key.into());
        }
    }
    add(fonts, "phosphor", include_bytes!("../assets/Phosphor.ttf").to_vec());
    add(fonts, "phosphor-light", include_bytes!("../assets/Phosphor-Light.ttf").to_vec());
    fonts.families.insert(FontFamily::Name(ICONS.into()), vec!["phosphor".into()]);
    fonts.families.insert(FontFamily::Name("icons-light".into()), vec!["phosphor-light".into()]);
    // Icons can also appear inside ordinary text (menus).
    fonts.families.entry(FontFamily::Proportional).or_default().push("phosphor".into());
}

static DEFINITIONS: parking_lot::Mutex<Option<FontDefinitions>> = parking_lot::Mutex::new(None);
static LOADED: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
static WANTED: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());

/// The egui family for a profile's font ("" is the stock face). A family not loaded yet is queued for
/// [`load_wanted`] and shows in the stock face until then.
pub fn terminal_family(name: &str) -> FontFamily {
    if name.is_empty() {
        return FontFamily::Monospace;
    }
    if LOADED.lock().iter().any(|n| n == name) {
        return FontFamily::Name(format!("term:{name}").into());
    }
    let mut wanted = WANTED.lock();
    if !wanted.iter().any(|n| n == name) {
        wanted.push(name.to_string());
    }
    FontFamily::Monospace
}

/// Loads the fonts profiles asked for (once each), with the stock face behind them for missing glyphs.
pub fn load_wanted(ctx: &egui::Context) {
    let wanted: Vec<String> = std::mem::take(&mut *WANTED.lock());
    if wanted.is_empty() {
        return;
    }
    let Some(mut definitions) = DEFINITIONS.lock().clone() else { return };
    let faces = crate::settings_ui::monospaced_families();
    let mut changed = false;
    for name in wanted {
        let mut loaded = LOADED.lock();
        if loaded.contains(&name) {
            continue;
        }
        loaded.push(name.clone());
        let Some(face) = faces.iter().find(|f| f.family == name) else { continue };
        let Ok(bytes) = std::fs::read(&face.path) else { continue };
        let mut data = FontData::from_owned(bytes);
        data.index = face.index;
        let key = format!("term:{name}");
        definitions.font_data.insert(key.clone(), Arc::new(data));
        let mut chain = vec![key.clone()];
        chain.extend(definitions.families.get(&FontFamily::Monospace).cloned().unwrap_or_default());
        definitions.families.insert(FontFamily::Name(key.into()), chain);
        changed = true;
    }
    if changed {
        *DEFINITIONS.lock() = Some(definitions.clone());
        ctx.set_fonts(definitions);
    }
}

#[cfg(test)]
mod tests {
    use egui::{FontFamily, FontId};

    /// Chinese, Japanese and Korean text, in the terminal and in the window's own text, draws in a real face, not as
    /// empty boxes.
    #[test]
    fn chinese_japanese_and_korean_have_a_face() {
        let ctx = egui::Context::default();
        super::install(&ctx);
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        for family in [FontFamily::Monospace, FontFamily::Proportional, FontFamily::Name("mono-bold".into())] {
            for text in ["漢字", "简体中文", "ひらがなカタカナ", "한글"] {
                assert!(ctx.fonts_mut(|f| f.has_glyphs(&FontId::new(13.0, family.clone()), text)), "{text} in {family:?}");
            }
        }
    }
}
