//! Get Info: what it shows, and Apply changing only what was edited, here and over SFTP.
//! Unix only: they check Unix permission bits, on files the system sftp-server serves.
#![cfg(unix)]

mod common;

use std::path::Path;

use common::{picture, sftp_server, shared_in, style, temp_dir};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::explorer::Channel;
use herbs_terminal::info_ui::{InfoSource, InfoWindow};
use herbs_terminal::theme::Chrome;
use herbs_terminal::window::Shared;

struct State {
    shared: Shared,
    info: InfoWindow,
}

fn harness(dir: &Path, info: InfoWindow) -> Harness<'static, State> {
    harness_in(dir, info, true)
}

/// The Get Info window, the whole of the harness's area, in the dark or the light colors.
fn harness_in(dir: &Path, info: InfoWindow, dark: bool) -> Harness<'static, State> {
    // The Mac's picture includes its system title bar; elsewhere the window's own size.
    let size = if cfg!(target_os = "macos") { [420.0, 485.0] } else { info.size() };
    let mut harness = Harness::builder().with_size(size).with_pixels_per_point(2.0).with_step_dt(1.0 / 60.0).renderer(common::gpu()).build_ui_state(
        move |ui, state: &mut State| {
            style(ui.ctx(), dark);
            let _ = &state.shared;
            let full = ui.ctx().content_rect();
            let mut window = ui.new_child(egui::UiBuilder::new().max_rect(full));
            state.info.window(&mut window, &Chrome::of(dark));
        },
        State { shared: shared_in(dir), info },
    );
    harness.run();
    harness
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn field(info: &InfoWindow, name: &str) -> String {
    info.fields().into_iter().find(|(n, _)| n == name).map(|(_, v)| v).unwrap_or_default()
}

#[test]
fn shows_the_item_and_applies_a_new_mode() {
    let dir = temp_dir("info");
    let file = dir.join("notes.txt");
    std::fs::write(&file, "Hello from Herb's Terminal.\nSecond line.\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let info = InfoWindow::open(InfoSource::Local { paths: vec![file.clone()] });
    assert_eq!(info.title(), "notes.txt Info");
    let mut harness = harness(&dir, info);
    harness.get_by_label("notes.txt");
    harness.get_by_label("rw-r--r--  (644)");
    harness.get_by_label("41 bytes (41 bytes)");
    assert_eq!(field(&harness.state().info, "Owner Read"), "on");
    assert_eq!(field(&harness.state().info, "Others Write"), "off");
    picture(&mut harness, "get-info.png");

    // A checkbox moves the octal field in step; Apply changes the mode, and only the mode.
    harness.get_by_label("Owner Execute").click();
    harness.run();
    assert_eq!(field(&harness.state().info, "Octal"), "744");
    harness.get_by_label("Apply").click();
    // One frame takes the click and starts the work; its spinner keeps the window drawing until it's done.
    harness.step();
    harness.state_mut().info.wait_idle();
    harness.run();
    assert_eq!(mode(&file), 0o744);
    assert_eq!(field(&harness.state().info, "Permissions"), "rwxr--r--  (744)");

    let info = &mut harness.state_mut().info;
    assert!(info.set_field("Octal", "600"));
    info.apply();
    info.wait_idle();
    assert_eq!(mode(&file), 0o600);
    assert!(info.set_field("Group Read", "on"));
    info.revert();
    assert_eq!(field(info, "Octal"), "600");
}

#[test]
fn folders_read_open_and_apply_to_enclosed_items_over_sftp() {
    let dir = temp_dir("info-remote");
    let folder = dir.join("shared");
    std::fs::create_dir_all(folder.join("inner")).unwrap();
    std::fs::write(folder.join("inner/a.txt"), "a").unwrap();
    let mut info = InfoWindow::open(InfoSource::Remote {
        channel: Channel::new(sftp_server()),
        folder: dir.display().to_string(),
        names: vec!["shared".into()],
        local_accounts: false,
    });
    info.wait_idle();
    assert!(info.fields().iter().any(|(n, _)| n == "Apply to enclosed items"));
    assert_eq!(field(&info, "Kind"), "Folder");
    assert!(info.set_field("Octal", "750"));
    assert!(info.set_field("Apply to enclosed items", "on"));
    info.apply();
    info.wait_idle();
    assert_eq!(info.error(), None);
    assert_eq!(mode(&folder), 0o750);
    // Folders inside stay openable; files get the mode as it is.
    assert_eq!(mode(&folder.join("inner")), 0o750);
    assert_eq!(mode(&folder.join("inner/a.txt")), 0o750);
    let mut harness = harness(&dir, info);
    harness.get_by_label("Owner Open");
    picture(&mut harness, "get-info-folder.png");
}

#[test]
fn pictures_in_light_and_dark() {
    for dark in [true, false] {
        let dir = temp_dir(if dark { "info-dark" } else { "info-light" });
        let file = dir.join("notes.txt");
        std::fs::write(&file, "Hello from Herb's Terminal.\nSecond line.\n").unwrap();
        let info = InfoWindow::open(InfoSource::Local { paths: vec![file] });
        let mut harness = harness_in(&dir, info, dark);
        harness.get_by_label("notes.txt");
        picture(&mut harness, if dark { "get-info-window.png" } else { "light-get-info-window.png" });
    }
}
