//! The saved session: what reopens at launch. Each window's tabs with their name, folder, split panes (each pane's
//! folder and profile), whether the explorer shows and its folder, like Terminal's window restoration and Ptyxis's
//! saved sessions.
//!
//! Only local state is kept: a remote tab is saved as a local shell in the home folder, and logins are never
//! replayed (there is no field for them, so they can't be written by mistake). Each pane has an id, which names its
//! scrollback and its shell history (`keep.rs`).

use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// Which way a split lays out its panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// Side by side, from Split Vertically.
    Horizontal,
    /// Stacked, from Split Horizontally.
    Vertical,
}

/// A tab's split panes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SavedPane {
    Split { axis: Axis, children: Vec<SavedPane> },
    Pane {
        #[serde(default, rename = "directory")]
        folder: String,
        /// The pane's profile id; `None` uses the tab's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
        /// The pane's id in `keep.rs`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
}

impl SavedPane {
    /// The panes in order, first to last, as `(folder, profile)`.
    pub fn leaves(&self) -> Vec<(&str, Option<&str>)> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<(&'a str, Option<&'a str>)>) {
        match self {
            SavedPane::Pane { folder, profile, .. } => out.push((folder, profile.as_deref())),
            SavedPane::Split { children, .. } => children.iter().for_each(|c| c.collect(out)),
        }
    }

    /// The panes' ids, in the same order.
    pub fn sessions(&self) -> Vec<Option<&str>> {
        match self {
            SavedPane::Pane { session, .. } => vec![session.as_deref()],
            SavedPane::Split { children, .. } => children.iter().flat_map(SavedPane::sessions).collect(),
        }
    }

    /// Drops empty splits and collapses one-child splits; `None` when nothing is left.
    fn simplified(self) -> Option<SavedPane> {
        match self {
            SavedPane::Pane { .. } => Some(self),
            SavedPane::Split { axis, children } => {
                let mut children: Vec<SavedPane> = children.into_iter().filter_map(SavedPane::simplified).collect();
                match children.len() {
                    0 => None,
                    1 => children.pop(),
                    _ => Some(SavedPane::Split { axis, children }),
                }
            }
        }
    }
}

/// What the tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    #[default]
    Terminal,
    Explorer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedTab {
    /// The name the user gave it; `None` for the automatic "Terminal N".
    #[serde(default, rename = "title", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The first pane's folder.
    #[serde(rename = "directory")]
    pub folder: String,
    #[serde(default)]
    pub layout: Layout,
    #[serde(default, rename = "explorerPath")]
    pub explorer_folder: String,
    /// The tab's profile id; `None` uses the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The split panes; `None` for a single pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panes: Option<SavedPane>,
    /// The id of a tab's only pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The tab's own zoom in points (Linux keeps it per tab, as Ptyxis does).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub zoom: f64,
    /// Pinned tabs come back even with session restore off, as in Ptyxis.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub selected: usize,
}

/// A live tab as the window knows it, for `SavedTab::capture`.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveTab {
    pub name: Option<String>,
    /// The first pane's current folder (or its start folder when the shell hasn't said).
    pub folder: String,
    /// True while the tab is connected to another machine.
    pub remote: bool,
    pub explorer_shown: bool,
    pub explorer_folder: String,
    pub profile: Option<String>,
    /// The tab's panes, when it has more than one.
    pub panes: Option<SavedPane>,
    pub zoom: f64,
    pub pinned: bool,
}

impl SavedTab {
    /// What session restore keeps of a live tab. A remote tab becomes a local shell in `home` (its folders are
    /// on the other machine), with its explorer on `home` too; its panes keep only their profiles.
    pub fn capture(tab: &LiveTab, home: &Path) -> SavedTab {
        let home = home.to_string_lossy().into_owned();
        let mut panes = tab.panes.clone().and_then(SavedPane::simplified);
        let session = match &panes {
            Some(SavedPane::Pane { session, .. }) => session.clone(),
            _ => None,
        };
        if matches!(panes, Some(SavedPane::Pane { .. })) {
            panes = None;
        }
        if tab.remote && let Some(tree) = &mut panes {
            relocate(tree, &home);
        }
        SavedTab {
            name: tab.name.clone().filter(|n| !n.is_empty()),
            folder: if tab.remote { home.clone() } else { tab.folder.clone() },
            layout: if tab.explorer_shown { Layout::Explorer } else { Layout::Terminal },
            explorer_folder: if tab.remote { home } else { tab.explorer_folder.clone() },
            profile: tab.profile.clone(),
            panes,
            session,
            zoom: tab.zoom,
            pinned: tab.pinned,
        }
    }
}

fn relocate(pane: &mut SavedPane, home: &str) {
    match pane {
        SavedPane::Pane { folder, .. } => *folder = home.to_string(),
        SavedPane::Split { children, .. } => children.iter_mut().for_each(|c| relocate(c, home)),
    }
}

/// Every window of the last session.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SavedSession {
    pub windows: Vec<SavedWindow>,
}

impl SavedSession {
    /// The windows to reopen: a missing or unreadable file gives none; windows without tabs are dropped and each
    /// window's selection stays within its tabs.
    pub fn load(path: &Path) -> SavedSession {
        let Ok(data) = std::fs::read(path) else { return SavedSession::default() };
        let Ok(mut session) = serde_json::from_slice::<SavedSession>(&data) else {
            return SavedSession::default();
        };
        session.windows.retain(|w| !w.tabs.is_empty());
        for window in &mut session.windows {
            window.selected = window.selected.min(window.tabs.len() - 1);
        }
        session
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let data = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        crate::settings::write_atomically(path, &data)
    }

    /// Every pane's id.
    pub fn sessions(&self) -> std::collections::HashSet<String> {
        let tabs = self.windows.iter().flat_map(|w| &w.tabs);
        tabs.flat_map(|t| match &t.panes {
            Some(tree) => tree.sessions(),
            None => vec![t.session.as_deref()],
        })
        .flatten()
        .map(str::to_string)
        .collect()
    }

    /// With session restore off only the pinned tabs are kept, as in Ptyxis; windows left without tabs go.
    pub fn pinned_only(mut self) -> SavedSession {
        for window in &mut self.windows {
            let selected = window.tabs.get(window.selected).filter(|t| t.pinned).cloned();
            window.tabs.retain(|t| t.pinned);
            window.selected = selected.and_then(|s| window.tabs.iter().position(|t| *t == s)).unwrap_or(0);
        }
        self.windows.retain(|w| !w.tabs.is_empty());
        self
    }

    /// With session restore off and no pinned tab, nothing is kept.
    pub fn clear(path: &Path) -> io::Result<()> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/herb";

    fn live(folder: &str) -> LiveTab {
        LiveTab {
            name: None,
            folder: folder.into(),
            remote: false,
            explorer_shown: false,
            explorer_folder: folder.into(),
            profile: None,
            panes: None,
            zoom: 0.0,
            pinned: false,
        }
    }

    fn pane(folder: &str, profile: Option<&str>) -> SavedPane {
        SavedPane::Pane { folder: folder.into(), profile: profile.map(str::to_string), session: None }
    }

    #[test]
    fn sessions_save_and_reopen_tabs_folders_layouts_names_and_panes() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = dir.path().join("session.json");
        let home = Path::new(HOME);
        let mut builds = live("/srv/builds");
        builds.name = Some("Builds".into());
        builds.explorer_shown = true;
        builds.explorer_folder = "/srv/builds/out".into();
        builds.profile = Some("P1".into());
        builds.panes = Some(SavedPane::Split {
            axis: Axis::Horizontal,
            children: vec![
                pane("/srv/builds", None),
                SavedPane::Split { axis: Axis::Vertical, children: vec![pane("/tmp", Some("P2")), pane("/var", None)] },
            ],
        });
        let session = SavedSession {
            windows: vec![
                SavedWindow { tabs: vec![SavedTab::capture(&builds, home), SavedTab::capture(&live("/tmp"), home)], selected: 1 },
                SavedWindow { tabs: vec![], selected: 0 },
            ],
        };
        session.save(&path).unwrap_or_else(|e| panic!("{e}"));

        let reopened = SavedSession::load(&path);
        assert_eq!(reopened.windows.len(), 1, "windows without tabs aren't reopened");
        let window = &reopened.windows[0];
        assert_eq!(window.selected, 1);
        let tab = &window.tabs[0];
        assert_eq!(tab.name.as_deref(), Some("Builds"));
        assert_eq!((tab.folder.as_str(), tab.layout, tab.explorer_folder.as_str()), ("/srv/builds", Layout::Explorer, "/srv/builds/out"));
        assert_eq!(tab.profile.as_deref(), Some("P1"));
        let leaves = tab.panes.as_ref().map(SavedPane::leaves).unwrap_or_default();
        assert_eq!(leaves, [("/srv/builds", None), ("/tmp", Some("P2")), ("/var", None)]);
        assert_eq!(window.tabs[1].name, None);
        assert_eq!(window.tabs[1].layout, Layout::Terminal);
        assert_eq!(window.tabs[1].panes, None);
    }

    #[test]
    fn remote_tabs_are_saved_as_local_shells_in_home() {
        let mut remote = live("/home/admin/www");
        remote.remote = true;
        remote.explorer_shown = true;
        remote.panes = Some(SavedPane::Split {
            axis: Axis::Vertical,
            children: vec![pane("/home/admin", Some("P")), pane("/etc", None)],
        });
        let saved = SavedTab::capture(&remote, Path::new(HOME));
        assert_eq!((saved.folder.as_str(), saved.explorer_folder.as_str()), (HOME, HOME));
        let leaves = saved.panes.as_ref().map(SavedPane::leaves).unwrap_or_default();
        assert_eq!(leaves, [(HOME, Some("P")), (HOME, None)]);
    }

    #[test]
    fn a_single_pane_is_not_saved_as_a_split() {
        let mut tab = live("/tmp");
        tab.panes = Some(SavedPane::Split { axis: Axis::Horizontal, children: vec![pane("/tmp", None)] });
        assert_eq!(SavedTab::capture(&tab, Path::new(HOME)).panes, None);
        tab.name = Some(String::new());
        assert_eq!(SavedTab::capture(&tab, Path::new(HOME)).name, None, "an empty name is the automatic one");
    }

    #[test]
    fn nothing_but_layout_is_written() {
        let mut tab = live("/tmp");
        tab.remote = true;
        let json = serde_json::to_string(&SavedSession {
            windows: vec![SavedWindow { tabs: vec![SavedTab::capture(&tab, Path::new(HOME))], selected: 0 }],
        })
        .unwrap_or_default();
        assert_eq!(
            json,
            r#"{"windows":[{"tabs":[{"directory":"/Users/herb","layout":"terminal","explorerPath":"/Users/herb"}],"selected":0}]}"#
        );
    }

    #[test]
    fn saved_sessions_and_damaged_files_load() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = dir.path().join("session.json");
        assert_eq!(SavedSession::load(&path), SavedSession::default());
        std::fs::write(&path, "{broken").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(SavedSession::load(&path), SavedSession::default());
        let json = r#"{"windows":[{"tabs":[{"directory":"/a","layout":"explorer","explorerPath":"/a","title":"X",
            "panes":{"axis":"horizontal","children":[{"directory":"/a"},{"directory":"/b"}]},"future":1}],"selected":7}]}"#;
        std::fs::write(&path, json).unwrap_or_else(|e| panic!("{e}"));
        let session = SavedSession::load(&path);
        let window = &session.windows[0];
        assert_eq!(window.selected, 0);
        assert_eq!(window.tabs[0].name.as_deref(), Some("X"));
        let leaves = window.tabs[0].panes.as_ref().map(SavedPane::leaves).unwrap_or_default();
        assert_eq!(leaves, [("/a", None), ("/b", None)]);
        SavedSession::clear(&path).unwrap_or_else(|e| panic!("{e}"));
        assert!(!path.exists());
        SavedSession::clear(&path).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn with_restore_off_only_pinned_tabs_are_kept() {
        let tab = |folder: &str, pinned: bool| SavedTab { pinned, ..SavedTab::capture(&live(folder), Path::new(HOME)) };
        let session = SavedSession {
            windows: vec![
                SavedWindow { tabs: vec![tab("/a", false), tab("/b", true), tab("/c", true)], selected: 2 },
                SavedWindow { tabs: vec![tab("/d", false)], selected: 0 },
            ],
        };
        let kept = session.pinned_only();
        assert_eq!(kept.windows.len(), 1, "a window without pinned tabs goes");
        let folders: Vec<&str> = kept.windows[0].tabs.iter().map(|t| t.folder.as_str()).collect();
        assert_eq!(folders, ["/b", "/c"]);
        assert_eq!(kept.windows[0].selected, 1, "the selected pinned tab stays selected");
        let json = serde_json::to_string(&kept).unwrap();
        assert_eq!(json.matches("\"pinned\":true").count(), 2);
        assert!(!serde_json::to_string(&tab("/a", false)).unwrap().contains("pinned"), "an unpinned tab writes no field");
    }

}
