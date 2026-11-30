//! About says what this build is, and nothing copied by hand.

mod common;

use egui_kittest::kittest::Queryable;
use herbs_terminal::window::{Dialog, Window};
use std::process::Command;

/// The version the repository gives, worked out here again (`scripts/version.sh`); None without git's history.
fn repository_version() -> Option<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let git = |a: &[&str]| {
        let out = Command::new("git").args(a).current_dir(&root).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
    };
    let since = git(&["log", "-1", "--format=%H", "--", "VERSION"])?;
    let patch = git(&["rev-list", "--count", &format!("{since}..HEAD")])?;
    Some(format!("{}.{patch}", std::fs::read_to_string(root.join("VERSION")).ok()?.trim()))
}

#[test]
fn about_shows_the_version_this_was_built_as() {
    let version = herbs_terminal::version::version();
    let base = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../VERSION")).unwrap();
    assert!(version.starts_with(&format!("{}.", base.trim())), "{version} isn't VERSION's {}", base.trim());
    if let Some(wanted) = repository_version().filter(|_| std::env::var_os("HT_VERSION").is_none()) {
        assert_eq!(version, wanted, "the version shown isn't the repository's");
    }
    for dark in [true, false] {
        let (shared, _dir) = common::shared("about");
        let mut window = Window::new(1, egui::ViewportId::ROOT);
        window.dialog = Some(Dialog::About);
        let mut h = common::harness_in([826.0, 519.0], dark, (window, shared), move |ui, (window, shared)| {
            let ctx = ui.ctx().clone();
            let chrome = herbs_terminal::theme::Chrome::of(dark);
            herbs_terminal::theme::apply(&ctx, &chrome);
            ui.painter().rect_filled(ui.max_rect(), 0.0, chrome.panel);
            window.dialogs(&ctx, shared, &chrome);
        });
        h.run();
        for text in ["Herb's Terminal", &format!("Version {version}"), "A terminal for administrators", "By dunkelherzmann"] {
            h.get_by_label(text);
        }
        common::picture(&mut h, if dark { "about.png" } else { "light-about.png" });
    }
}

/// What `scripts/release.sh` looks for in the built files. Its end keeps 1.1.4 from being found in 1.1.40.
#[test]
fn the_built_program_carries_the_version_with_an_end() {
    let said = format!("app-version:{};", herbs_terminal::version::version());
    let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    assert!(program.windows(said.len()).any(|bytes| bytes == said.as_bytes()), "the built program doesn't carry {said}");
}
