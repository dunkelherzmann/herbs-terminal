//! Session restore: each window's tabs, with their folder, panes, explorer and name, saved at quit and reopened at
//! the next launch, each pane with its scrollback and its shell's own history (`ht_core::keep`). Remote tabs come back
//! as local shells; logins are never replayed.

use ht_core::session::{Axis, LiveTab, Layout, SavedPane, SavedSession, SavedTab, SavedWindow};

use crate::tab::{Connection, Node, Tab, View};
use crate::window::{Shared, Window};

fn pane_tree(tab: &Tab, node: &Node) -> SavedPane {
    match node {
        Node::Leaf(id) => {
            let pane = tab.pane(*id);
            SavedPane::Pane {
                folder: pane.and_then(|p| p.folder()).unwrap_or_default(),
                profile: pane.and_then(|p| p.profile.clone()),
                session: pane.map(|p| p.keep.clone()).filter(|k| !k.is_empty()),
            }
        }
        Node::Split { side_by_side, children } => SavedPane::Split {
            axis: if *side_by_side { Axis::Horizontal } else { Axis::Vertical },
            children: children.iter().map(|c| pane_tree(tab, c)).collect(),
        },
    }
}

/// What would be saved now.
pub fn snapshot(windows: &[Window], shared: &Shared) -> SavedSession {
    SavedSession {
        windows: windows
            .iter()
            .map(|w| {
                let terminals: Vec<(usize, &Tab)> = w.tabs.iter().enumerate().filter(|(_, t)| t.is_terminal()).collect();
                let tabs = terminals.iter().map(|(_, t)| capture(t, &shared.home)).collect();
                let selected = terminals.iter().position(|(i, _)| *i == w.active).unwrap_or(0);
                SavedWindow { tabs, selected }
            })
            .filter(|w| !w.tabs.is_empty())
            .collect(),
    }
}

/// What session restore (and Undo Close Tab) keeps of a terminal tab.
pub fn capture(t: &Tab, home: &std::path::Path) -> SavedTab {
    let live = LiveTab {
        name: t.custom_name.clone(),
        folder: t.first_pane().and_then(|p| p.folder()).unwrap_or_default(),
        remote: !matches!(t.connection, Connection::Local),
        explorer_shown: t.view == View::Explorer,
        explorer_folder: t.explorer.as_ref().map(|e| e.folder().to_string()).unwrap_or_default(),
        profile: t.first_pane().and_then(|p| p.profile.clone()),
        panes: Some(pane_tree(t, &t.layout)),
        zoom: t.zoom,
        pinned: t.pinned,
    };
    SavedTab::capture(&live, home)
}

/// Opens a saved window's tabs in `window`.
pub fn open(window: &mut Window, ctx: &egui::Context, shared: &mut Shared, saved: &SavedWindow) {
    for tab in &saved.tabs {
        window.open_saved_tab(ctx, shared, tab);
    }
    window.active = saved.selected.min(window.tabs.len().saturating_sub(1));
}

/// Whether this copy keeps its session between launches: a test copy only when its test asks for it.
fn keeps_session(shared: &Shared) -> bool {
    shared.scene.is_none() || ht_core::paths::data_dir().join(TEST_MARK).exists()
}

/// The file that lets a test copy keep its session (the test bridge's `keep-session`).
pub const TEST_MARK: &str = "keep-session";

/// Saves the session at quit (or forgets it when restore is off).
pub fn save(windows: &[Window], shared: &Shared) {
    if !keeps_session(shared) {
        return;
    }
    let path = ht_core::paths::session_file();
    let session = if shared.settings.restore_session { snapshot(windows, shared) } else { snapshot(windows, shared).pinned_only() };
    // With restore off nothing that was shown or typed is kept, not even for pinned tabs.
    let kept = if shared.settings.restore_session { session.sessions() } else { Default::default() };
    for pane in windows.iter().flat_map(|w| &w.tabs).flat_map(|t| &t.panes).filter(|p| kept.contains(&p.keep)) {
        // A pane never shown since it was reopened keeps what it had.
        if pane.session.restoring.is_some() {
            continue;
        }
        {
            // A full-screen program is ending: what's kept is the screen behind it.
            let mut term = pane.session.term.lock();
            if term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN) {
                term.swap_alt();
            }
        }
        let _ = ht_core::keep::save_scrollback(&pane.keep, &crate::termview::restorable(&pane.session, ht_core::keep::SCROLLBACK_LINES));
    }
    ht_core::keep::clean(&kept);
    if session.windows.is_empty() && !shared.settings.restore_session {
        let _ = SavedSession::clear(&path);
    } else {
        let _ = session.save(&path);
    }
}

/// The session to reopen at launch: only the pinned tabs with restore off, as in Ptyxis.
pub fn load(shared: &Shared) -> SavedSession {
    if !keeps_session(shared) {
        return SavedSession::default();
    }
    let session = SavedSession::load(&ht_core::paths::session_file());
    if shared.settings.restore_session { session } else { session.pinned_only() }
}

/// What a reopened pane shows above its new prompt: its scrollback and when it was brought back, as Terminal.app does.
pub fn scrollback(id: &str) -> Option<Vec<u8>> {
    let mut text = ht_core::keep::scrollback(id).filter(|t| !t.is_empty())?;
    text.extend_from_slice(format!("\x1b[0;2m[Restored {}]\x1b[0m\r\n", crate::info_ui::format_date(std::time::SystemTime::now())).as_bytes());
    Some(text)
}

/// Each pane's id, in the order of [`leaves`].
pub fn sessions(tab: &SavedTab) -> Vec<Option<String>> {
    match &tab.panes {
        Some(tree) => tree.sessions().into_iter().map(|s| s.map(String::from)).collect(),
        None => vec![tab.session.clone()],
    }
}

/// The tab's layout as a split tree of (folder, profile) leaves.
pub fn leaves(tab: &SavedTab) -> (Vec<(String, Option<String>)>, Option<SavedPane>) {
    match &tab.panes {
        Some(tree) => (tree.leaves().into_iter().map(|(f, p)| (f.to_string(), p.map(String::from))).collect(), Some(tree.clone())),
        None => (vec![(tab.folder.clone(), tab.profile.clone())], None),
    }
}

pub fn shows_explorer(tab: &SavedTab) -> bool {
    tab.layout == Layout::Explorer
}
