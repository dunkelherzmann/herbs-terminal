//! The file explorer: navigating, selecting, copy and paste, renaming, undo, Find, transfers and remote folders over
//! the system SFTP server. Everything happens in private temporary folders.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{picture, remote_path, sftp_server, shared_in, style, temp_dir};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::explorer::{Explorer, ExplorerAction};
use herbs_terminal::theme::Chrome;
use herbs_terminal::window::Shared;

struct State {
    shared: Shared,
    explorer: Explorer,
    actions: Vec<ExplorerAction>,
    dark: bool,
}

/// A small home folder: two folders and two text files.
fn scene(dir: &Path) {
    std::fs::create_dir_all(dir.join("Documents")).unwrap();
    std::fs::create_dir_all(dir.join("projects")).unwrap();
    std::fs::write(dir.join("notes.txt"), "Hello from Herb's Terminal.\nSecond line.\n").unwrap();
    std::fs::write(dir.join("readme.md"), "# Read me\nNothing yet.\n").unwrap();
}

/// A Trash in the test's own folder, the same on every system: items move into `.trash`, and back on Undo.
struct FolderTrash(std::path::PathBuf);

impl ht_core::fileops::Trash for FolderTrash {
    fn trash(&self, item: &Path) -> Result<std::path::PathBuf, ht_core::fileops::FileIssue> {
        let name = item.file_name().ok_or_else(|| ht_core::fileops::FileIssue("no name".into()))?;
        std::fs::create_dir_all(&self.0).map_err(|e| ht_core::fileops::FileIssue(e.to_string()))?;
        let to = self.0.join(name);
        std::fs::rename(item, &to).map_err(|e| ht_core::fileops::FileIssue(e.to_string()))?;
        Ok(to)
    }
}

fn trash_in(dir: &Path) -> Arc<dyn ht_core::fileops::Trash> {
    Arc::new(FolderTrash(dir.join(".trash")))
}

fn harness(dir: &Path, explorer: Explorer, dark: bool) -> Harness<'static, State> {
    sized(dir, explorer, dark, [826.0, 487.0])
}

fn sized(dir: &Path, explorer: Explorer, dark: bool, size: [f32; 2]) -> Harness<'static, State> {
    sized_at(dir, explorer, dark, size, 2.0)
}

/// `sized` at a given scale: 2 is a Retina Mac's, 1 the 100% scale Linux and Windows often run at.
fn sized_at(dir: &Path, explorer: Explorer, dark: bool, size: [f32; 2], ppp: f32) -> Harness<'static, State> {
    let state = State { shared: shared_in(dir), explorer, actions: Vec::new(), dark };
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(ppp)
        .with_step_dt(1.0 / 60.0)
        .renderer(common::gpu())
        .build_ui_state(
            |ui, state: &mut State| {
                // The whole window, as in the app: kittest draws a test's ui 8 points inside its edges.
                let full = ui.ctx().content_rect();
                let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(full));
                ui.set_clip_rect(full);
                style(ui.ctx(), state.dark);
                let chrome = Chrome::of(state.dark);
                let actions = state.explorer.ui(ui, &mut state.shared, &chrome);
                state.actions.extend(actions);
            },
            state,
        );
    harness.state_mut().explorer.wait_idle();
    harness.run();
    harness
}

fn local(name: &str) -> (PathBuf, Harness<'static, State>) {
    let dir = temp_dir(name);
    scene(&dir);
    let mut explorer = Explorer::new(dir.display().to_string());
    explorer.set_trash(trash_in(&dir));
    let harness = harness(&dir, explorer, true);
    (dir, harness)
}

fn names(state: &State) -> Vec<String> {
    state.explorer.entries().into_iter().map(|(name, _, _)| name).collect()
}

/// Two clicks in quick succession on the same row.
fn double_click(harness: &mut Harness<'static, State>, label: &str) {
    row(harness, label).click();
    harness.step();
    row(harness, label).click();
    harness.run();
}

/// A row of the file list (the side pane may have a place of the same name).
fn row<'h>(harness: &'h Harness<'static, State>, name: &'h str) -> egui_kittest::Node<'h> {
    harness.get_by_role_and_label(egui::accesskit::Role::Row, name)
}

fn settle(harness: &mut Harness<'static, State>) {
    harness.state_mut().explorer.wait_idle();
    harness.run();
}

#[test]
fn lists_folders_first_and_navigates() {
    let (dir, mut harness) = local("navigate");
    assert_eq!(names(harness.state()), ["Documents", "projects", "notes.txt", "readme.md"]);
    let entries = harness.state().explorer.entries();
    assert!(entries[0].1 && !entries[2].1);
    assert_eq!(entries[2].2, Some(41));
    harness.get_by_label("Places");
    harness.get_by_label("Back");
    harness.get_by_label("File actions");
    harness.get_by_label("4 items");
    picture(&mut harness, "explorer-local.png");

    // Double-click a folder, then Back, Forward, Up and the location field's rules.
    double_click(&mut harness, "projects");
    settle(&mut harness);
    assert_eq!(harness.state().explorer.folder(), dir.join("projects").display().to_string());
    assert!(names(harness.state()).is_empty());
    harness.get_by_label("This folder is empty.");
    harness.get_by_label("Back").click();
    settle(&mut harness);
    assert_eq!(harness.state().explorer.folder(), dir.display().to_string());
    harness.get_by_label("Forward").click();
    settle(&mut harness);
    assert_eq!(harness.state().explorer.folder(), dir.join("projects").display().to_string());
    harness.get_by_label("Parent folder").click();
    settle(&mut harness);
    assert_eq!(harness.state().explorer.folder(), dir.display().to_string());
    harness.state_mut().explorer.go("Documents/../projects");
    settle(&mut harness);
    assert_eq!(harness.state().explorer.folder(), dir.join("projects").display().to_string());
    harness.state_mut().explorer.go("~");
    settle(&mut harness);
    // The breadcrumb's segments open their folder.
    std::fs::create_dir_all(dir.join("Documents").join("a").join("b")).unwrap();
    harness.state_mut().explorer.go(&dir.join("Documents").join("a").join("b").display().to_string());
    settle(&mut harness);
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "a").click();
    settle(&mut harness);
    assert_eq!(harness.state().explorer.folder(), dir.join("Documents").join("a").display().to_string());
}

#[test]
fn open_location_selects_the_path_so_typing_replaces_it() {
    for dark in [false, true] {
        let dir = temp_dir(if dark { "location-dark" } else { "location-light" });
        scene(&dir);
        let mut harness = harness(&dir, Explorer::new(dir.display().to_string()), dark);
        harness.get_by_label("Edit location").click();
        harness.run();
        harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Location");
        picture(&mut harness, if dark { "explorer-location-dark.png" } else { "explorer-location-light.png" });
        // The whole path is selected: what is typed replaces it.
        harness.event(egui::Event::Text("projects".into()));
        harness.key_press(egui::Key::Enter);
        settle(&mut harness);
        assert_eq!(harness.state().explorer.folder(), dir.join("projects").display().to_string());
    }
}

#[test]
fn selects_with_command_and_shift_and_filters() {
    let (_dir, mut harness) = local("select");
    row(&harness, "Documents").click();
    harness.run();
    assert_eq!(harness.state().explorer.selection(), ["Documents"]);
    row(&harness, "readme.md").click_modifiers(egui::Modifiers::SHIFT);
    harness.run();
    assert_eq!(harness.state().explorer.selection(), ["Documents", "projects", "notes.txt", "readme.md"]);
    row(&harness, "projects").click_modifiers(egui::Modifiers::COMMAND);
    harness.run();
    assert_eq!(harness.state().explorer.selection(), ["Documents", "notes.txt", "readme.md"]);
    harness.get_by_label("3 of 4 items selected");

    harness.state_mut().explorer.select(&["notes.txt"]);
    harness.run();
    picture(&mut harness, "explorer-local-selected.png");

    let state = harness.state_mut();
    state.explorer.set_filter("READ");
    assert_eq!(names(state), ["readme.md"]);
    harness.run();
    harness.get_by_label("Filter by name");
    picture(&mut harness, "explorer-find.png");
}

#[test]
fn copy_paste_rename_trash_and_undo_name_the_action() {
    let (dir, mut harness) = local("change");
    let state = harness.state_mut();
    state.explorer.select(&["notes.txt"]);
    assert_eq!(state.explorer.run_action("copy", &mut state.shared), "ran");
    assert_eq!(state.shared.clipboard.files(), [dir.join("notes.txt")]);
    assert_eq!(state.explorer.run_action("paste", &mut state.shared), "ran");
    settle(&mut harness);
    assert!(dir.join("notes copy.txt").exists());
    assert_eq!(harness.state().explorer.selection(), ["notes copy.txt"]);
    assert_eq!(harness.state().explorer.undo_titles().0, "Undo Copy");

    harness.state_mut().explorer.rename("notes copy.txt", "later.txt");
    settle(&mut harness);
    assert!(dir.join("later.txt").exists() && !dir.join("notes copy.txt").exists());
    assert_eq!(harness.state().explorer.undo_titles().0, "Undo Rename");
    let state = harness.state_mut();
    assert_eq!(state.explorer.run_action("undo", &mut state.shared), "ran");
    settle(&mut harness);
    assert!(dir.join("notes copy.txt").exists());
    assert_eq!(harness.state().explorer.undo_titles().1, "Redo Rename");

    // Cut then paste into a folder moves; Delete moves to the (test's own) Trash and Undo puts it back.
    let state = harness.state_mut();
    state.explorer.select(&["readme.md"]);
    state.explorer.run_action("cut", &mut state.shared);
    state.explorer.go("projects");
    settle(&mut harness);
    let state = harness.state_mut();
    state.explorer.run_action("paste", &mut state.shared);
    settle(&mut harness);
    assert!(dir.join("projects/readme.md").exists() && !dir.join("readme.md").exists());
    let state = harness.state_mut();
    state.explorer.select(&["readme.md"]);
    assert_eq!(state.explorer.run_action("delete", &mut state.shared), "ran");
    settle(&mut harness);
    assert!(!dir.join("projects/readme.md").exists());
    assert_eq!(harness.state().explorer.undo_titles().0, format!("Undo {}", ht_core::fileops::MOVE_TO_TRASH));
    let state = harness.state_mut();
    state.explorer.run_action("undo", &mut state.shared);
    settle(&mut harness);
    assert!(dir.join("projects/readme.md").exists());

    // New Folder asks for the name, offering "untitled folder"; OK makes it.
    let state = harness.state_mut();
    state.explorer.run_action("new-folder", &mut state.shared);
    harness.run();
    let (heading, buttons, fields) = harness.state().explorer.bridge_dialog().expect("the name question");
    assert_eq!((heading.as_str(), buttons, fields), ("New Folder", vec!["OK".to_string(), "Cancel".to_string()], 1));
    harness.get_by_label("Name");
    picture(&mut harness, "explorer-new-folder.png");
    assert!(harness.state_mut().explorer.bridge_answer("OK", &["made here".to_string()]));
    settle(&mut harness);
    assert!(dir.join("projects/made here").is_dir());
}

#[test]
fn right_click_menus_and_file_actions() {
    let (_dir, mut harness) = local("menus");
    row(&harness, "notes.txt").click_secondary();
    harness.run();
    for entry in ["Open", "Open in Text Editor", "Rename", "Get Info…", "Copy Path", "Cut", "Copy", ht_core::fileops::MOVE_TO_TRASH] {
        harness.get_by_label(entry);
    }
    picture(&mut harness, "explorer-menu.png");
    harness.get_by_label("Get Info…").click();
    harness.run();
    assert!(matches!(harness.state().actions.as_slice(), [ExplorerAction::GetInfo(_)]));

    harness.get_by_label("File actions").click();
    harness.run();
    for entry in ["Upload File/Folder…", "Undo", "Paste", "Select All", "Find"] {
        harness.get_by_label(entry);
    }
    picture(&mut harness, "explorer-file-actions.png");
    harness.get_by_label("Select All").click();
    harness.run();
    assert_eq!(harness.state().explorer.selection().len(), 4);
}

#[test]
fn text_files_open_in_the_editor_and_bookmarks_stay() {
    let (dir, mut harness) = local("open");
    double_click(&mut harness, "notes.txt");
    settle(&mut harness);
    harness.run();
    let editor = match harness.state_mut().actions.pop() {
        Some(ExplorerAction::OpenEditor(editor)) => editor,
        _ => panic!("no editor opened"),
    };
    assert_eq!(editor.text(), "Hello from Herb's Terminal.\nSecond line.\n");
    assert_eq!(editor.location(), dir.join("notes.txt").display().to_string());

    let state = harness.state_mut();
    state.explorer.go("projects");
    state.explorer.run_action("bookmark", &mut state.shared);
    settle(&mut harness);
    harness.get_by_label("Bookmarks");
    let again = Explorer::new(dir.display().to_string());
    drop(again);
    let saved = std::fs::read_to_string(dir.join(".data/bookmarks.json")).unwrap();
    assert!(saved.contains("projects"));
}

#[test]
fn remote_folders_upload_download_and_paste_as_real_files() {
    let dir = temp_dir("remote");
    let host = dir.join("host");
    let here = dir.join("here");
    std::fs::create_dir_all(&host).unwrap();
    std::fs::create_dir_all(&here).unwrap();
    scene(&host);
    std::fs::write(here.join("upload.txt"), "up").unwrap();
    let explorer = Explorer::with_connector("tester@sftp", "tester@sftp:22", remote_path(&host), sftp_server());
    let mut harness = harness(&dir, explorer, true);
    assert_eq!(names(harness.state()), ["Documents", "projects", "notes.txt", "readme.md"]);
    harness.get_by_label("tester@sftp");
    harness.get_by_label("File System");
    picture(&mut harness, "explorer-remote.png");

    // Upload, download, a copy on the host, and a rename that Undo reverses.
    let state = harness.state_mut();
    state.explorer.upload(vec![here.join("upload.txt")], &remote_path(&host));
    state.explorer.download(&["notes.txt"], here.clone());
    settle(&mut harness);
    assert_eq!(std::fs::read_to_string(host.join("upload.txt")).unwrap(), "up");
    assert!(here.join("notes.txt").exists());
    assert!(names(harness.state()).contains(&"upload.txt".to_string()));
    picture(&mut harness, "explorer-transfers.png");
    harness.get_by_label("Transfers");

    let state = harness.state_mut();
    state.explorer.select(&["readme.md"]);
    state.explorer.run_action("copy", &mut state.shared);
    state.explorer.run_action("paste", &mut state.shared);
    settle(&mut harness);
    assert!(host.join("readme copy.md").exists());
    harness.state_mut().explorer.rename("readme copy.md", "renamed.md");
    settle(&mut harness);
    assert!(host.join("renamed.md").exists());
    let state = harness.state_mut();
    state.explorer.run_action("undo", &mut state.shared);
    settle(&mut harness);
    assert!(host.join("readme copy.md").exists() && !host.join("renamed.md").exists());

    // Copied on the host, pasted in a local explorer: downloaded as a real file.
    let state = harness.state_mut();
    state.explorer.select(&["Documents"]);
    std::fs::write(host.join("Documents/inside.txt"), "in").unwrap();
    state.explorer.run_action("copy", &mut state.shared);
    let mut local = Explorer::new(here.display().to_string());
    local.wait_idle();
    local.run_action("paste", &mut state.shared);
    local.wait_idle();
    assert_eq!(std::fs::read_to_string(here.join("Documents/inside.txt")).unwrap(), "in");

    // Local files pasted into the host folder upload; deleting there asks first, Cancel being the default.
    std::fs::write(here.join("second.txt"), "2").unwrap();
    state.shared.clipboard.set_files(&[here.join("second.txt")]);
    state.explorer.run_action("paste", &mut state.shared);
    settle(&mut harness);
    assert!(host.join("second.txt").exists());
    let state = harness.state_mut();
    state.explorer.select(&["second.txt"]);
    state.explorer.run_action("delete", &mut state.shared);
    harness.run();
    harness.get_by_label("Delete “second.txt” permanently?");
    picture(&mut harness, "explorer-delete.png");
    harness.state_mut().explorer.confirm(true);
    settle(&mut harness);
    assert!(!host.join("second.txt").exists());
}

#[test]
fn light_look() {
    let dir = temp_dir("light");
    scene(&dir);
    let mut harness = harness(&dir, Explorer::new(dir.display().to_string()), false);
    harness.run();
    picture(&mut harness, "light-explorer.png");
}

/// Saves NAME.png and, beside it, NAME.controls.json: every named control's place in points and, for the path's
/// folders, where their text's ink sits, so the spacing in the picture can be measured.
/// The least gap between a hover text's frame and the window's edges: the side pane's inset (HI1b).
const EDGE: f32 = 8.0;

/// Whether a hover text's frame (its text `shown` plus the frame's `margin`) keeps `EDGE` points from every edge of a
/// `width` by `height` window.
fn inset(shown: egui::Rect, margin: egui::Margin, width: f32, height: f32) -> bool {
    let frame = shown + margin;
    frame.left() >= EDGE - 0.5 && frame.top() >= EDGE - 0.5 && frame.right() <= width - EDGE + 0.5 && frame.bottom() <= height - EDGE + 0.5
}

/// Rests the pointer on the "…" button near its bottom right corner: the drawn arrow then points at the button from below
/// and leaves its dots in view, so the pictures show the hover tint behind them.
fn hover_folded(harness: &mut Harness<'static, State>) {
    let button = harness.get_by_label("Earlier folders").rect();
    harness.hover_at(button.right_bottom() - egui::vec2(2.0, 2.0));
}

fn narrow_picture(harness: &mut Harness<'static, State>, name: &str) {
    picture(harness, &format!("{name}.png"));
    fn walk(node: egui_kittest::kittest::AccessKitNode<'_>, ppp: f64, out: &mut Vec<serde_json::Value>) {
        let label = node.label().filter(|l| !l.is_empty()).or_else(|| node.value()).unwrap_or_default();
        if let (false, Some(r)) = (label.is_empty(), node.bounding_box()) {
            let rect = [r.x0 / ppp, r.y0 / ppp, (r.x1 - r.x0) / ppp, (r.y1 - r.y0) / ppp];
            out.push(serde_json::json!({"role": format!("{:?}", node.role()), "label": label, "rect": rect}));
        }
        for child in node.children() {
            walk(child, ppp, out);
        }
    }
    let mut controls = Vec::new();
    let ppp = harness.ctx.pixels_per_point() as f64;
    walk(egui_kittest::kittest::NodeT::accesskit_node(&harness.root()), ppp, &mut controls);
    let state = harness.state_mut().explorer.bridge_state();
    let crumbs = state["crumbs"].clone();
    centred_on_letters(&crumbs, name, ppp as f32);
    // The folded folders' "…" has no capitals to line up with: its dots are centred in their button.
    if let Some(fold) = state["fold"].as_object() {
        let rect = |key: &str| -> Vec<f32> { fold[key].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect() };
        let (button, dots) = (rect("rect"), rect("ink"));
        let (above, below) = (dots[1] - button[1], button[1] + button[3] - dots[1] - dots[3]);
        assert!((above - below).abs() <= 1.0 / ppp as f32, "the \"…\" button's dots sit {above} below its top and {below} above its bottom in {name}");
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    let json = serde_json::json!({"controls": controls, "crumbs": crumbs});
    std::fs::write(dir.join(format!("{name}.controls.json")), serde_json::to_string_pretty(&json).unwrap()).unwrap();
}

/// Each folder name sits on its letters in its button: a capital's height is centred (to one pixel: half a point at
/// 2x, a point at 1x), every name shares one baseline, and a whole name with a tall letter and nothing below the
/// baseline has as much room above its letters as below, give or take an ascender's overshoot of the capitals (a
/// quarter point) and one pixel.
fn centred_on_letters(crumbs: &serde_json::Value, picture: &str, ppp: f32) {
    let pixel = 1.0 / ppp;
    let rect = |c: &serde_json::Value, key: &str| -> Vec<f32> { c[key].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect() };
    let mut baselines = Vec::new();
    for crumb in crumbs.as_array().unwrap() {
        let (button, ink, cap) = (rect(crumb, "rect"), rect(crumb, "ink"), rect(crumb, "cap"));
        let shown = crumb["shown"].as_str().unwrap();
        let (above, below) = (cap[1] - button[1], button[1] + button[3] - cap[1] - cap[3]);
        assert!((above - below).abs() <= pixel, "{shown:?}'s capitals sit {above} below its button's top and {below} above its bottom in {picture}");
        baselines.push(cap[1] + cap[3]);
        // A name of short letters ("src") has no ink up at the capitals' height, and a shortened one's "…" can dip
        // below the baseline (Linux's font), so only the capitals and the shared baseline hold for those.
        let tall = shown.chars().any(|c| c.is_uppercase() || c.is_ascii_digit() || "bdfhkl".contains(c));
        if tall && !shown.contains(['g', 'j', 'p', 'q', 'y', ',', ';', '_', '…']) {
            let (above, below) = (ink[1] - button[1], button[1] + button[3] - ink[1] - ink[3]);
            assert!((above - below).abs() <= 0.25 + pixel, "{shown:?}'s letters sit {above} below its button's top and {below} above its bottom in {picture}");
        }
    }
    assert!(baselines.windows(2).all(|b| (b[0] - b[1]).abs() < 0.01), "the path's names sit on different baselines in {picture}: {baselines:?}");
}

/// A narrow window (Linux opens at 80 x 24, 605 points wide, and the window can be made narrower still) keeps every
/// toolbar control inside it: the buttons that don't fit move into File Actions, and the path shows each folder.
#[test]
fn narrow_window_keeps_every_control_and_the_path() {
    let parent = "terminal";
    // 605: Linux's default window; 502 by 300: Linux's smallest; then this system's own smallest.
    let smallest = herbs_terminal::titlebar::min_window_width();
    let mut sizes = vec![(605.0, 423.0), (502.0, 300.0)];
    if smallest != 502.0 && smallest != 605.0 {
        sizes.push((smallest, 423.0));
    }
    // One folder tree per size, shared by the dark and light runs, so both looks show the same path, "…" menu and hover
    // texts. A long folder name ahead of Projects, so the hover text's path needs two lines on every system (Linux's
    // temporary folder alone is short).
    let trees: Vec<(f32, f32, PathBuf, PathBuf)> = sizes
        .into_iter()
        .map(|(width, height)| {
            let dir = temp_dir(&format!("narrow-{}", width as u32)).join("a-folder-whose-long-name-makes-the-path-wrap");
            let deep = dir.join("Projects").join("terminal").join("sub");
            std::fs::create_dir_all(&deep).unwrap();
            (width, height, dir, deep)
        })
        .collect();
    // Each run remembers its choices (Show Hidden Files) in a data folder of its own, beside its tree.
    let data = |dir: &Path, look: &str| herbs_terminal::explorer::use_data_dir(dir.parent().unwrap().join(format!(".data-{look}")));
    for (width, height, dir, deep) in &trees {
        let (width, height) = (*width, *height);
        data(dir, "dark");
        let mut harness = sized(dir, Explorer::new(deep.display().to_string()), true, [width, height]);
        harness.run();
        // Every folder that shows is whole: inside the window and at least its first letter and "…" wide; the ones
        // with no room sit behind the "…" button, whose menu lists them.
        let crumbs = harness.state_mut().explorer.bridge_state()["crumbs"].as_array().unwrap().clone();
        for crumb in &crumbs {
            let r: Vec<f32> = crumb["rect"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
            assert!(r[0] >= 0.0 && r[0] + r[2] <= width && r[2] >= 18.0, "{} drawn at {r:?} in a window {width} points wide", crumb["name"]);
            let shown = crumb["shown"].as_str().unwrap();
            assert!(shown != "…" && !shown.is_empty(), "{} shows as {shown:?} at {width} points: at least its first letter shows", crumb["name"]);
        }
        // The farthest folders fold before every folder ahead of the current one is down to one letter: the nearest,
        // terminal, keeps its name unless it is the only one shown.
        let shown_of = |name: &str| crumbs.iter().find(|c| c["name"] == name).and_then(|c| c["shown"].as_str()).map(str::to_string);
        if crumbs.len() >= 3 {
            assert_ne!(shown_of(parent).as_deref(), Some("t…"), "every folder before sub is one letter at {width} points: {crumbs:?}");
        }
        if width == 605.0 {
            assert_eq!(shown_of(parent).as_deref(), Some(parent), "terminal isn't whole at 605 points: {crumbs:?}");
        }
        // Once terminal reads whole, a farther folder down to its first letter folds into "…" instead, so every system
        // shows the same path.
        if shown_of(parent).as_deref() == Some(parent) {
            for crumb in &crumbs {
                let (name, shown) = (crumb["name"].as_str().unwrap(), crumb["shown"].as_str().unwrap());
                let first: String = name.chars().take(1).collect();
                assert!(name.chars().count() <= 1 || shown != format!("{first}…"), "{name} shows as {shown:?} beside a whole {parent} at {width} points: {crumbs:?}");
            }
        }
        let all = deep.components().count();
        if crumbs.len() < all {
            let folded = harness.get_by_label("Earlier folders").rect();
            assert!(folded.left() >= 0.0, "the folded folders' button at {folded:?}");
            harness.get_by_label("Earlier folders").click();
            harness.run();
            assert!(harness.query_by_label("Projects").is_some() || crumbs.iter().any(|c| c["name"] == "Projects"), "Projects is neither shown nor in the folded menu at {width} points");
            narrow_picture(&mut harness, &format!("explorer-narrow-{}-folded", width as u32));
            harness.key_press(egui::Key::Escape);
            harness.run();
        }
        // The resting picture has no pointer over the path, as the light ones don't.
        harness.event(egui::Event::PointerGone);
        harness.run();
        for label in ["Back", "Forward", "Parent folder", "Home folder", "File actions"] {
            let found = harness.get_by_label(label).rect();
            assert!(found.left() >= 0.0 && found.right() <= width, "{label} at {found:?} isn't inside a window {width} points wide");
        }
        // The parent folder's segment shows, so a click can open it (the path isn't cut down to its last folder).
        let crumb = harness.query_by_label(parent).unwrap_or_else(|| panic!("no {parent} segment at {width} points: {crumbs:?}")).rect();
        assert!(crumb.width() >= 12.0 && crumb.left() >= 0.0 && crumb.right() <= width, "{parent}'s segment at {crumb:?} at {width} points");
        narrow_picture(&mut harness, &format!("explorer-narrow-{}", width as u32));
        // The hover texts at every size, as the light run takes them: the folded folders' list, and a shortened
        // folder's full path.
        for (label, name) in [("Earlier folders", "folded"), (parent, "crumb")] {
            if harness.query_by_label(label).is_none() {
                assert!(width != 605.0, "no {label} at 605 points: {crumbs:?}");
                continue;
            }
            if name == "folded" {
                hover_folded(&mut harness);
            } else {
                harness.get_by_label(label).hover();
            }
            for _ in 0..40 {
                harness.step();
            }
            harness.run();
            let hint = if name == "folded" { "Click to open one of these folders." } else { "Click to open this folder." };
            let tip = harness.get_by_label_contains(hint);
            let shown = tip.rect();
            // Its frame too: the text plus the hover frame's margin.
            let margin = harness.ctx.global_style().spacing.menu_margin;
            // Its frame keeps the side pane's inset from the window's edges (HI1b).
            assert!(inset(shown, margin, width, height), "{label}'s hover text at {shown:?} comes within {EDGE} points of a window {width} by {height} points");
            let node = egui_kittest::kittest::NodeT::accesskit_node(&tip);
            let text = node.label().filter(|l| !l.is_empty()).or_else(|| node.value()).unwrap_or_default();
            // Each line, blank ones too, is exactly one row of the hover text's font (none wraps again), and a long
            // path breaks only after a separator, never inside a folder's name.
            let font = egui::TextStyle::Body.resolve(&harness.ctx.global_style());
            let row = harness.ctx.fonts_mut(|f| f.row_height(&font));
            let rows = text.lines().count() as f32;
            assert!((shown.height() - rows * row).abs() < row / 2.0, "{label}'s hover text wraps inside a line: {text:?} is {} points high, {rows} rows of {row}", shown.height());
            if name == "crumb" {
                let lines: Vec<&str> = text.lines().collect();
                assert!(lines.len() >= 4 && lines[lines.len() - 2].is_empty(), "the test's path needs two lines at {width} points, then a blank line before the hint: {text:?}");
                assert!(lines[..lines.len() - 3].iter().all(|l| l.ends_with('/') || l.ends_with('\\')), "the path breaks inside a folder name: {text:?}");
            }
            if name == "folded" {
                // The hover text names the folded folders, as the menu does, not their whole paths, and a blank
                // line sets the hint apart from them.
                let lines: Vec<&str> = text.lines().collect();
                assert!(lines.len() >= 3 && lines[lines.len() - 2].is_empty(), "no blank line before the hint in the folded folders' hover text: {text:?}");
                assert!(lines[..lines.len() - 2].iter().all(|l| *l == "/" || (!l.is_empty() && !l.contains('/') && !l.contains('\\'))), "the folded folders' hover text lists paths: {text:?}");
            }
            narrow_picture(&mut harness, &format!("explorer-narrow-{}-hover-{name}", width as u32));
            harness.hover_at(egui::pos2(width / 2.0, 300.0));
            harness.run();
        }
        // What the toolbar has no room for is in File Actions.
        harness.get_by_label("File actions").click();
        harness.run();
        // Each of these is either a button inside the window or an entry in File Actions; at Linux's default width
        // they have all moved into the menu.
        for (button, entry) in [("Edit location", "Open Location…"), ("Reload", "Reload"), ("Show hidden files", "Show Hidden Files")] {
            let in_menu = harness.query_by_label(entry).is_some();
            let shown = harness.query_by_label(button).is_some_and(|b| b.rect().left() >= 0.0 && b.rect().right() <= width);
            assert!(in_menu || shown, "{button} is neither in the toolbar nor in File Actions at {width} points");
            assert!(width != 605.0 || in_menu, "File Actions has no {entry} at 605 points");
        }
        // The menu opens below its button and never covers it, however short the window.
        let button = harness.get_by_label("File actions").rect();
        let first = harness.get_by_label("Upload File/Folder…").rect();
        assert!(first.top() >= button.bottom() - 1.0, "File Actions' menu at {first:?} covers its button at {button:?} in a {width} by {height} window");
        // Bookmark shows whether this folder is bookmarked, so it stays in the toolbar at Linux's default width.
        // (Below 560 points the side pane hides, which gives the toolbar more room again.)
        let in_menu = harness.query_by_label("Bookmark This Folder").is_some();
        let button = harness.query_by_label("Bookmark").map(|b| b.rect());
        assert!(in_menu || button.is_some_and(|b| b.right() <= width), "Bookmark is neither in the toolbar nor in File Actions at {width} points");
        assert!(width != 605.0 || !in_menu, "Bookmark left the toolbar at 605 points");
        narrow_picture(&mut harness, &format!("explorer-narrow-{}-actions", width as u32));
        if harness.query_by_label("Show Hidden Files").is_some() {
            harness.get_by_label("Show Hidden Files").click();
        } else {
            harness.key_press(egui::Key::Escape);
            harness.run();
            harness.get_by_label("Show hidden files").click();
        }
        harness.run();
        assert!(harness.state().explorer.show_hidden(), "Show Hidden Files didn't show them at {width} points");
    }
    // The light look at Linux's default and smallest windows and this system's smallest, with the "…" menu, the hover
    // texts and File Actions open too, in the dark run's folders.
    for (width, height, dir, deep) in &trees {
        let (width, height) = (*width, *height);
        data(dir, "light");
        let mut harness = sized(dir, Explorer::new(deep.display().to_string()), false, [width, height]);
        harness.run();
        narrow_picture(&mut harness, &format!("explorer-narrow-{}-light", width as u32));
        if harness.query_by_label("Earlier folders").is_some() {
            harness.get_by_label("Earlier folders").click();
            harness.run();
            narrow_picture(&mut harness, &format!("explorer-narrow-{}-folded-light", width as u32));
            harness.key_press(egui::Key::Escape);
            harness.run();
            hover_folded(&mut harness);
            for _ in 0..40 {
                harness.step();
            }
            harness.run();
            narrow_picture(&mut harness, &format!("explorer-narrow-{}-hover-folded-light", width as u32));
            harness.event(egui::Event::PointerGone);
            harness.run();
        }
        harness.get_by_label(parent).hover();
        for _ in 0..40 {
            harness.step();
        }
        harness.run();
        narrow_picture(&mut harness, &format!("explorer-narrow-{}-hover-crumb-light", width as u32));
        harness.event(egui::Event::PointerGone);
        harness.run();
        harness.get_by_label("File actions").click();
        harness.run();
        narrow_picture(&mut harness, &format!("explorer-narrow-{}-actions-light", width as u32));
    }
}

/// At 100% scale (Linux and Windows often run at it) a half-point offset becomes a whole pixel: the path at Linux's
/// default and smallest windows, dark and light, folded and not, keeps its capitals centred, one baseline and the
/// "…" button's dots centred, each within one pixel (NE6).
#[test]
fn path_bar_centred_at_1x() {
    for (width, height) in [(605.0, 423.0), (502.0, 300.0)] {
        for dark in [true, false] {
            let look = if dark { "" } else { "-light" };
            let dir = temp_dir(&format!("narrow-1x-{}{look}", width as u32)).join("a-folder-whose-long-name-makes-the-path-wrap");
            let deep = dir.join("Projects").join("terminal").join("sub");
            std::fs::create_dir_all(&deep).unwrap();
            let mut harness = sized_at(&dir, Explorer::new(deep.display().to_string()), dark, [width, height], 1.0);
            harness.event(egui::Event::PointerGone);
            harness.run();
            assert!(harness.state_mut().explorer.bridge_state()["fold"].is_object(), "no folded folders at {width} points: the \"…\" dots go unchecked");
            narrow_picture(&mut harness, &format!("explorer-narrow-{}{look}-1x", width as u32));
        }
    }
}

/// A drive whose name is too long for the side pane ends in "…" there; its hover text has the whole name on a line of
/// its own, then the path broken after its separators, inside Linux's default window, dark and light, and screen
/// readers get both unbroken (NE8b).
#[test]
fn long_device_name_reads_whole_in_its_hover_text() {
    let name = "ubuntu-upgrade-2026-12-19-backup";
    let width = 605.0;
    for dark in [true, false] {
        let look = if dark { "" } else { "-light" };
        // One folder name for both looks, so their paths break alike.
        let dir = temp_dir("device-hover").join("a-folder-whose-long-name-makes-the-path-wrap");
        // Kept out of the folder shown, so the file list has no row of the same name.
        let (shown_folder, drive) = (dir.join("home"), dir.join("mnt").join(name));
        std::fs::create_dir_all(&drive).unwrap();
        std::fs::create_dir_all(&shown_folder).unwrap();
        let mut explorer = Explorer::new(shown_folder.display().to_string());
        explorer.set_devices(vec![ht_core::fileops::Place { name: name.into(), icon: "drive", path: drive.clone() }]);
        let mut harness = sized(&dir, explorer, dark, [width, 423.0]);
        harness.run();
        // The pane leaves a name 112 points (170 less the icon's 46 and the 12 after it); this one is wider.
        let wide = harness.ctx.fonts_mut(|f| f.layout_no_wrap(name.into(), egui::FontId::proportional(13.0), egui::Color32::WHITE).size().x);
        assert!(wide > 112.0, "{name} is {wide} points wide and fits the side pane: nothing is cut");
        let full = format!("{name}\nOpen {}", drive.display());
        let row = harness.get_by_label(name);
        let node = egui_kittest::kittest::NodeT::accesskit_node(&row);
        assert_eq!(node.description().as_deref(), Some(full.as_str()), "the drive's row doesn't describe itself to screen readers");
        row.hover();
        for _ in 0..40 {
            harness.step();
        }
        harness.run();
        let start = format!("{name}\nOpen");
        let tip = harness.get_by_label_contains(&start);
        let shown = tip.rect();
        let margin = harness.ctx.global_style().spacing.menu_margin;
        // Its frame keeps the side pane's inset from the window's edges, not the row's left edge at the window's (HI1b).
        assert!(inset(shown, margin, width, 423.0), "the drive's hover text at {shown:?} comes within {EDGE} points of a window {width} by 423 points");
        let node = egui_kittest::kittest::NodeT::accesskit_node(&tip);
        let text = node.label().filter(|l| !l.is_empty()).or_else(|| node.value()).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], name, "the hover text's first line isn't the drive's whole name: {text:?}");
        assert!(lines.len() >= 3, "the test's path needs two lines at {width} points: {text:?}");
        assert!(lines[1..lines.len() - 1].iter().all(|l| l.ends_with('/') || l.ends_with('\\')), "the path breaks inside a folder name: {text:?}");
        assert_eq!(lines[1..].concat(), format!("Open {}", drive.display()), "the hover text's path isn't the drive's: {text:?}");
        // Each line is one row of the hover text's font: none wraps again.
        let font = egui::TextStyle::Body.resolve(&harness.ctx.global_style());
        let row = harness.ctx.fonts_mut(|f| f.row_height(&font));
        let rows = lines.len() as f32;
        assert!((shown.height() - rows * row).abs() < row / 2.0, "the drive's hover text wraps inside a line: {text:?} is {} points high, {rows} rows of {row}", shown.height());
        narrow_picture(&mut harness, &format!("explorer-narrow-605-hover-device{look}"));
    }
}

/// Another test run's folders stay while it runs: Windows took every other process for gone, so a run starting beside
/// this one swept its folders away and the explorer's file tests failed together (WF1).
#[test]
fn a_running_test_run_keeps_its_folders() {
    let mut child = if cfg!(windows) {
        std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn()
    } else {
        std::process::Command::new("sleep").arg("30").spawn()
    }
    .unwrap();
    let folder = std::env::temp_dir().join(format!("{}{}", common::PREFIX, child.id()));
    std::fs::create_dir_all(&folder).unwrap();
    common::sweep();
    let kept = folder.exists();
    child.kill().unwrap();
    child.wait().unwrap();
    common::sweep();
    let swept = !folder.exists();
    let _ = std::fs::remove_dir_all(&folder);
    assert!(kept, "a running test run's folder was swept away");
    assert!(swept, "a finished test run's folder was left behind");
}
