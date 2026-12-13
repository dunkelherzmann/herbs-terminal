//! The text editor: typing, undo, Find, Wrap Lines, the status line, and saving that keeps the encoding, the line
//! endings and the permissions, on this computer and over SFTP.

mod common;

use std::path::Path;

use common::{picture, remote_path, sftp_server, shared_in, style, temp_dir};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::editor::Editor;
use herbs_terminal::explorer::Channel;
use herbs_terminal::theme::Chrome;
use herbs_terminal::window::Shared;

struct State {
    shared: Shared,
    editor: Editor,
}

fn harness(dir: &Path, editor: Editor) -> Harness<'static, State> {
    let mut harness = Harness::builder().with_size([826.0, 459.0]).with_pixels_per_point(2.0).with_step_dt(1.0 / 60.0).renderer(common::gpu()).build_ui_state(
        |ui, state: &mut State| {
            style(ui.ctx(), true);
            let chrome = Chrome::of(true);
            let _ = state.editor.ui(ui, &mut state.shared, &chrome);
        },
        State { shared: shared_in(dir), editor },
    );
    harness.run();
    harness
}

#[test]
fn typing_saving_and_undo() {
    let dir = temp_dir("editor");
    let file = dir.join("notes.txt");
    std::fs::write(&file, "Hello from Herb's Terminal.\nSecond line.\n").unwrap();
    let mut harness = harness(&dir, Editor::open_local(&file).unwrap());
    harness.get_by_label("Line 1, Column 1 · 3 lines · UTF-8 · LF");
    assert!(!harness.state().editor.modified);
    picture(&mut harness, "editor-tab.png");

    let editor = &mut harness.state_mut().editor;
    editor.type_text("Hi. ");
    assert!(editor.modified);
    assert_eq!(editor.tab_name(), "notes.txt •");
    assert_eq!(editor.status_line(), "Line 1, Column 5 · 3 lines · UTF-8 · LF");
    harness.run();
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Hi. Hello from Herb's Terminal.\nSecond line.\n");
    assert!(!harness.state().editor.modified);

    // Undo goes back a burst of typing at a time: a pause of a second marks a step.
    for _ in 0..80 {
        harness.step();
    }
    harness.state_mut().editor.type_text("x");
    harness.run();
    harness.state_mut().editor.undo();
    assert_eq!(harness.state().editor.text(), "Hi. Hello from Herb's Terminal.\nSecond line.\n");

    // Find selects a match and counts them; Wrap Lines is remembered.
    assert_eq!(harness.state_mut().editor.find("line"), 1);
    harness.run();
    harness.get_by_label("1 of 1");
    picture(&mut harness, "editor-find.png");
    harness.state_mut().editor.set_wrap(false);
    let again = Editor::open_local(&file).unwrap();
    assert!(!again.wraps());
}

#[test]
fn encodings_line_endings_and_permissions_are_kept() {
    let dir = temp_dir("encoding");
    let file = dir.join("legacy.txt");
    // Latin-1 with CRLF line endings, readable by its owner only.
    std::fs::write(&file, b"caf\xe9\r\nna\xefve\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut editor = Editor::open_local(&file).unwrap();
    assert_eq!(editor.text(), "café\nnaïve\n");
    assert!(editor.status_line().ends_with("Latin-1 · CRLF"));
    editor.type_text("à ");
    assert!(editor.save());
    assert_eq!(std::fs::read(&file).unwrap(), b"\xe0 caf\xe9\r\nna\xefve\r\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // Changed elsewhere: Save asks first.
    std::fs::write(&file, b"someone else\r\n").unwrap();
    editor.type_text("!");
    assert!(!editor.save());
    assert!(editor.alert_text().unwrap().contains("changed since you opened it"));
    editor.confirm(true);
    assert_eq!(std::fs::read(&file).unwrap(), b"\xe0 !caf\xe9\r\nna\xefve\r\n");

    // Binary and oversized files are refused with a reason.
    std::fs::write(dir.join("blob"), [0u8, 1, 2, 3]).unwrap();
    assert!(Editor::open_local(&dir.join("blob")).err().unwrap().contains("doesn't look like a text file"));
}

#[test]
fn remote_files_save_through_sftp() {
    let dir = temp_dir("editor-remote");
    let file = dir.join("remote.conf");
    std::fs::write(&file, "a = 1\n").unwrap();
    let channel = Channel::new(sftp_server());
    let mut editor = Editor::open_remote(channel, remote_path(&file), format!("tester@sftp:{}", remote_path(&file))).unwrap();
    assert_eq!(editor.location(), format!("tester@sftp:{}", remote_path(&file)));
    editor.type_text("b = 2\n");
    assert!(editor.save());
    editor.wait_idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "b = 2\na = 1\n");
    assert!(!editor.modified);
    let harness = harness(&dir, editor);
    harness.get_by_label("Wrap Lines");
}
