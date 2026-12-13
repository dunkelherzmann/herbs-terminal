//! A tab: its terminal panes (a split tree), its title, its connection and its explorer.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{Rect, Vec2};
use ht_core::title::{Foreground, Observed, TitleState};

use crate::term::{Launch, Session, SessionEvent};
use crate::termview::{PaneUi, cell_size};

pub type PaneId = u64;

impl Pane {
    /// The folder the pane's shell is in: read from the process where the system allows (Mac, Linux), otherwise
    /// the folder the shell last reported (Windows shells report it in their prompt).
    pub fn folder(&self) -> Option<String> {
        self.session.shell_directory().or_else(|| {
            let reported = self.reported_dir.as_deref()?;
            is_folder_here(reported, cfg!(windows)).then(|| reported.to_string())
        })
    }
}

/// Whether a folder a program reported is one here. A network path isn't even looked at: any program can print one.
fn is_folder_here(reported: &str, windows: bool) -> bool {
    !ht_core::links::leaves_this_computer(reported, windows) && std::path::Path::new(reported).is_dir()
}

pub struct Pane {
    pub id: PaneId,
    /// The id its scrollback and shell history are kept under (`ht_core::keep`).
    pub keep: String,
    pub session: Session,
    pub ui: PaneUi,
    pub profile: Option<String>,
    /// What the shell reported: OSC 7 folder, OSC 6 document.
    pub reported_dir: Option<String>,
    pub reported_doc: Option<String>,
    pub osc_title: Option<String>,
    /// What an elevated Windows console puts before every title ("Administrator: " in the system's language),
    /// learned from the first title that names the console's own program.
    pub console_prefix: Option<String>,
    pub exited: bool,
    pub last_rect: Rect,
}

/// Whether what `pane` shows comes from another computer: its tab is connected to one (`local` is false), or ssh runs
/// in it.
pub fn shows_host(local: bool, pane: &Pane) -> bool {
    !local || pane.session.foreground().is_some_and(|(_, program)| program == "ssh")
}

/// How words typed into `pane` are quoted; `local` is false while its tab is connected to a host.
pub fn quoting(local: bool, pane: &Pane) -> ht_core::quote::Shell {
    let program = pane.session.foreground().map(|(_, program)| program);
    if !local || program.as_deref() == Some("ssh") {
        return ht_core::quote::Shell::Posix;
    }
    pane.session.shell.running(program.as_deref())
}

/// The panes' arrangement: side by side (`vertical` splits) or stacked.
#[derive(Clone, Debug)]
pub enum Node {
    Leaf(PaneId),
    Split { side_by_side: bool, children: Vec<Node> },
}

impl Node {
    pub fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { children, .. } => children.iter().for_each(|c| c.leaves(out)),
        }
    }

    /// Splits the leaf `target`, putting `new` after it.
    pub fn split(&mut self, target: PaneId, new: PaneId, side_by_side: bool) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split { side_by_side, children: vec![Node::Leaf(target), Node::Leaf(new)] };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { side_by_side: s, children } => {
                if let Some(i) = children.iter().position(|c| matches!(c, Node::Leaf(id) if *id == target))
                    && *s == side_by_side {
                        children.insert(i + 1, Node::Leaf(new));
                        return true;
                    }
                children.iter_mut().any(|c| c.split(target, new, side_by_side))
            }
        }
    }

    /// Removes a leaf; returns false when it was the last one.
    pub fn remove(&mut self, target: PaneId) -> bool {
        match self {
            Node::Leaf(id) => *id != target,
            Node::Split { children, .. } => {
                children.retain(|c| !matches!(c, Node::Leaf(id) if *id == target));
                for c in children.iter_mut() {
                    c.remove(target);
                }
                children.retain(|c| !matches!(c, Node::Split { children, .. } if children.is_empty()));
                if children.len() == 1 {
                    let only = children.remove(0);
                    *self = only;
                }
                true
            }
        }
    }

    /// Each pane's rectangle: equal shares, with a one-point line between panes.
    pub fn layout(&self, rect: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, rect)),
            Node::Split { side_by_side, children } => {
                let n = children.len() as f32;
                let gap = 1.0;
                for (i, child) in children.iter().enumerate() {
                    let r = if *side_by_side {
                        let w = (rect.width() - gap * (n - 1.0)) / n;
                        Rect::from_min_size(rect.min + Vec2::new(i as f32 * (w + gap), 0.0), Vec2::new(w, rect.height()))
                    } else {
                        let h = (rect.height() - gap * (n - 1.0)) / n;
                        Rect::from_min_size(rect.min + Vec2::new(0.0, i as f32 * (h + gap)), Vec2::new(rect.width(), h))
                    };
                    child.layout(r, out);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Local,
    Connecting { target: String },
    Connected { user: String, host: String, port: u16, connected_at: std::time::SystemTime, socket: Option<PathBuf>, home: String },
    Failed { target: String, reason: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Terminal,
    Explorer,
}

/// Linux keeps the zoom per tab, as Ptyxis does; the Mac and Windows keep it in the profile, as before.
pub const ZOOM_PER_TAB: bool = cfg!(target_os = "linux");

pub struct Tab {
    pub id: u64,
    pub number: u32,
    pub custom_name: Option<String>,
    pub panes: Vec<Pane>,
    pub layout: Node,
    pub focused: PaneId,
    pub view: View,
    pub connection: Connection,
    pub title: TitleState,
    pub explorer: Option<crate::explorer::Explorer>,
    pub editor: Option<crate::editor::Editor>,
    /// The SSH session the first pane is running, while there is one.
    pub ssh: Option<crate::connection::Tracker>,
    /// Programs in this tab may set the clipboard (OSC 52) without asking: "Always Allow in This Tab".
    pub clipboard_allowed: bool,
    /// The tab's own zoom in points on Linux, where Ptyxis keeps the zoom per tab; always 0 elsewhere, where it's
    /// the profile's.
    pub zoom: f64,
    /// Pinned, as in Ptyxis: kept at the start of the strip, with a pin in place of its close box.
    pub pinned: bool,
    /// The remote shell's folder the explorer last followed, and the question on its way to the host.
    pub followed: Option<String>,
    pub following: Option<std::sync::mpsc::Receiver<Option<String>>>,
}

impl Tab {
    pub fn name(&self) -> String {
        if let Some(editor) = &self.editor {
            return editor.tab_name();
        }
        self.custom_name.clone().or_else(|| self.shell_title()).unwrap_or_else(|| format!("Terminal {}", self.number))
    }

    /// The title the focused pane's shell reported (OSC 0 or 2), as Ptyxis names its tabs; none while it reported
    /// nothing, so a plain shell's tab stays "Terminal N".
    fn shell_title(&self) -> Option<String> {
        let pane = self.focused_pane()?;
        let title = pane.osc_title.as_deref()?;
        let title = pane.console_prefix.as_deref().and_then(|p| title.strip_prefix(p)).unwrap_or(title);
        tab_title(title)
    }

    pub fn is_terminal(&self) -> bool {
        self.editor.is_none()
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    pub fn focused_pane(&self) -> Option<&Pane> {
        self.pane(self.focused).or(self.panes.first())
    }

    pub fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.focused;
        if self.panes.iter().any(|p| p.id == id) { self.pane_mut(id) } else { self.panes.first_mut() }
    }

    /// The first pane owns the tab's connection and explorer.
    pub fn first_pane(&self) -> Option<&Pane> {
        let mut ids = Vec::new();
        self.layout.leaves(&mut ids);
        ids.first().and_then(|id| self.pane(*id))
    }

    pub fn pane_order(&self) -> Vec<PaneId> {
        let mut ids = Vec::new();
        self.layout.leaves(&mut ids);
        ids
    }

    /// Reads what each pane reported since the last frame; returns panes whose shell ended.
    pub fn drain_events(&mut self, mut on_event: impl FnMut(PaneId, &SessionEvent)) -> Vec<PaneId> {
        let mut ended = Vec::new();
        for pane in &mut self.panes {
            while let Ok(event) = pane.session.events.try_recv() {
                match &event {
                    SessionEvent::Title(t) => {
                        if let Some(prefix) = console_prefix(t) {
                            pane.console_prefix = Some(prefix);
                        }
                        pane.osc_title = Some(t.clone());
                    }
                    SessionEvent::ResetTitle => pane.osc_title = None,
                    SessionEvent::Osc(code, payload) if code == "7" => pane.reported_dir = Some(payload.clone()),
                    // Windows shells report their folder as OSC 9;9 (Windows Terminal's form), set in their prompt.
                    SessionEvent::Osc(code, payload) if code == "9" && payload.starts_with("9;") => {
                        pane.reported_dir = Some(payload[2..].trim_matches('"').to_string());
                    }
                    SessionEvent::Osc(code, payload) if code == "6" => pane.reported_doc = Some(payload.clone()),
                    SessionEvent::Exited
                        if !pane.exited => {
                            pane.exited = true;
                            ended.push(pane.id);
                        }
                    _ => {}
                }
                on_event(pane.id, &event);
            }
        }
        ended
    }

    /// How words typed into `pane` are quoted: for the host's POSIX shell while the tab is connected or ssh runs in
    /// it, otherwise for the pane's own shell.
    pub fn quoting(&self, pane: &Pane) -> ht_core::quote::Shell {
        quoting(matches!(self.connection, Connection::Local), pane)
    }

    /// Recomputes the toolbar title from the focused pane.
    pub fn refresh_title(&mut self, home: &std::path::Path, host: &str) {
        let Some(pane) = self.focused_pane() else { return };
        let foreground = pane.session.foreground().map(|(pid, program)| Foreground {
            command_line: pane.session.foreground_arguments(pid).map(|a| a.join(" ")),
            program,
        });
        let observed = Observed {
            document: pane.reported_doc.clone(),
            directory: pane.reported_dir.clone(),
            working_directory: pane.session.shell_directory(),
            foreground,
        };
        let reported = pane.osc_title.clone();
        if let Some(t) = reported {
            self.title.set_reported_title(&t);
        }
        self.title.refresh(&observed, home, host);
    }

    /// The folder the focused pane's shell is in.
    pub fn current_folder(&self) -> Option<String> {
        self.focused_pane().and_then(|p| p.folder())
    }
}

/// A reported title as a tab shows it: trimmed, secrets in a command line hidden, and none when it's empty. A
/// Windows console reports its program's path as the title (`C:\Windows\System32\cmd.exe`, maybe after
/// "Administrator: " in the system's language), which names nothing: that counts as no title, and a command it
/// runs (`…\cmd.exe - ping host`) is shown on its own.
pub fn tab_title(title: &str) -> Option<String> {
    let title = title.trim();
    let title = match console_program_end(title) {
        Some(end) => title[end..].trim_start().strip_prefix('-').unwrap_or(&title[end..]).trim(),
        None => title,
    };
    (!title.is_empty()).then(|| ht_core::title::redact_credentials(title))
}

/// Where a console title's path to cmd, PowerShell or pwsh ends, when the title names one.
fn console_program_end(title: &str) -> Option<usize> {
    let lower = title.to_ascii_lowercase();
    ["cmd.exe", "powershell.exe", "pwsh.exe"].iter().find_map(|shell| {
        let end = lower.find(shell)? + shell.len();
        let program = &lower[..end];
        (program == *shell || program.contains(":\\")).then_some(end)
    })
}

/// The words an elevated console puts before a title that names its program by its full path
/// ("Administrador: " before `C:\Windows\System32\cmd.exe`); none when nothing comes before the path.
pub fn console_prefix(title: &str) -> Option<String> {
    console_program_end(title)?;
    let drive = title.find(":\\")?.checked_sub(1)?;
    let prefix = &title[..drive];
    (!prefix.trim().is_empty()).then(|| prefix.to_string())
}

/// Starts a pane's shell.
pub fn start_pane(
    id: PaneId,
    launch: Launch,
    profile: Option<String>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Pane> {
    let keep = launch.keep.clone();
    let session = Session::start(launch, wake)?;
    Ok(Pane {
        id,
        keep,
        session,
        ui: PaneUi::default(),
        profile,
        reported_dir: None,
        reported_doc: None,
        osc_title: None,
        console_prefix: None,
        exited: false,
        last_rect: Rect::NOTHING,
    })
}

/// The grid size that fits `size` points of terminal area.
pub fn grid_for(ctx: &egui::Context, font: &egui::FontId, size: Vec2) -> (u16, u16) {
    let cell = cell_size(ctx, font);
    let cols = ((size.x - crate::termview::PAD_X - crate::termview::PAD_RIGHT) / cell.x).floor().max(2.0) as u16;
    let rows = ((size.y - 2.0 * crate::termview::PAD_Y) / cell.y).floor().max(1.0) as u16;
    (cols, rows)
}

#[cfg(test)]
mod tests {
    use super::{Node, console_prefix, is_folder_here, tab_title};

    #[test]
    fn a_reported_network_folder_is_not_looked_at_on_windows() {
        let folder = env!("CARGO_MANIFEST_DIR");
        assert!(is_folder_here(folder, true));
        // With one slash more it's still that folder on Unix, so only the check can refuse it.
        assert!(!is_folder_here(&format!("/{folder}"), cfg!(unix)));
        assert!(!is_folder_here(r"\\evil\share", true));
    }

    #[test]
    fn a_reported_title_names_the_tab_unless_it_names_only_the_console() {
        assert_eq!(tab_title("Build Logs").as_deref(), Some("Build Logs"));
        assert_eq!(tab_title("  "), None);
        assert_eq!(tab_title("C:\\WINDOWS\\system32\\cmd.exe"), None);
        assert_eq!(tab_title("Administrator: C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"), None);
        assert_eq!(tab_title("Administrador: C:\\Windows\\System32\\cmd.exe"), None);
        assert_eq!(tab_title("C:\\Windows\\System32\\cmd.exe - ping host").as_deref(), Some("ping host"));
        assert_eq!(tab_title("me@host: ~/notes on cmd.exe").as_deref(), Some("me@host: ~/notes on cmd.exe"));
        assert!(!tab_title("curl https://bob:hunter2@example.com").unwrap().contains("hunter2"));
        assert_eq!(console_prefix("Administrador: C:\\Windows\\System32\\cmd.exe").as_deref(), Some("Administrador: "));
        assert_eq!(console_prefix("C:\\Windows\\System32\\cmd.exe"), None);
        assert_eq!(console_prefix("Build Logs"), None);
    }

    #[test]
    fn splitting_and_closing_keeps_the_tree_flat() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, true));
        assert!(n.split(2, 3, true));
        let mut ids = Vec::new();
        n.leaves(&mut ids);
        assert_eq!(ids, vec![1, 2, 3]);
        assert!(n.split(3, 4, false));
        n.remove(2);
        n.remove(4);
        let mut ids = Vec::new();
        n.leaves(&mut ids);
        assert_eq!(ids, vec![1, 3]);
        assert!(matches!(n, Node::Split { side_by_side: true, ref children } if children.len() == 2));
        n.remove(3);
        assert!(matches!(n, Node::Leaf(1)));
        assert!(!n.remove(1));
    }
}
