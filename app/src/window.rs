//! One Herb's Terminal window: toolbar, tab strip, the active tab's panes (or explorer or editor), and its dialogs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, FontId, Key, Rect, Sense, Vec2};
use ht_core::links::{Opening, Target, opening};
use ht_core::settings::{NewTabFolder, Settings};
use ht_core::title::TitleState;

use crate::clipboard::Clipboard;
use crate::commands::{self, Command, MenuContext};
use crate::icons;
use crate::scene::Scene;
use crate::tab::{Connection, Node, PaneId, Tab, View, grid_for, start_pane};
use crate::term::Launch;
use crate::termview::{self, FindState, Look, Palette};
use crate::theme::Chrome;
use crate::widgets;

pub const TOOLBAR_HEIGHT: f32 = 32.0;
pub const TAB_STRIP_HEIGHT: f32 = 28.0;

/// What windows ask of the app.
#[derive(Debug, Clone, PartialEq)]
pub enum AppRequest {
    NewWindow,
    CloseWindow(u64),
    Quit,
    QuitConfirmed,
    Settings,
    About,
    Hide,
    /// Open Manage Logins (Connect via SSH's Manage Logins… button).
    ManageLogins,
    /// Open Manage Snippets (the Snippets menu's last entry).
    ManageSnippets,
    /// Open Manage Macros (Shell ▸ Macros).
    ManageMacros,
    /// Open a window for a tab moved out of another (Move Tab to New Window).
    MovedTab { from: u64 },
}

/// Everything the windows share.
pub struct Shared {
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub clipboard: Clipboard,
    pub wake: Arc<dyn Fn() + Send + Sync>,
    pub next_id: u64,
    pub scene: Option<Scene>,
    pub requests: Vec<AppRequest>,
    pub dark: bool,
    pub home: PathBuf,
    pub user: String,
    pub host: String,
    pub keep_on_top: bool,
    /// The test bridge's answer for the next open or save dialog.
    pub chosen_file: Option<PathBuf>,
    /// The last file Export Text As wrote, for the test bridge.
    pub last_export: Option<PathBuf>,
    /// Saved logins and snippets (locked until the Administrator Password is entered).
    pub vault: ht_core::vault::Vault,
    /// Links a test copy was asked to open: it lists them for the test bridge instead of opening them.
    pub opened: Vec<String>,
}

// MARK: For tests

impl Shared {
    /// A Shared that keeps everything in `dir`: its own settings file, a private clipboard and a vault with a low
    /// round count. Tests use it so they never touch the user's files.
    pub fn for_tests(dir: &Path) -> Shared {
        Shared {
            settings: Settings::default(),
            settings_path: dir.join("settings.json"),
            clipboard: Clipboard::new(true),
            wake: Arc::new(|| {}),
            next_id: 1,
            scene: None,
            requests: Vec::new(),
            dark: true,
            home: dir.to_path_buf(),
            user: "parity".into(),
            host: "scene".into(),
            keep_on_top: false,
            chosen_file: None,
            last_export: None,
            vault: ht_core::vault::Vault::open_with_rounds(&dir.join("logins.sqlite3"), 1000),
            opened: Vec::new(),
        }
    }
}

// MARK: -

impl Shared {
    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn save_settings(&self) {
        let _ = self.settings.save(&self.settings_path);
    }

    pub fn look(&self, profile: Option<&str>) -> Look {
        self.look_in(profile, 0.0)
    }

    /// The look of a pane in a tab zoomed by `tab_zoom` points; on Linux the tab's zoom takes the place of the
    /// profile's.
    pub fn look_in(&self, profile: Option<&str>, tab_zoom: f64) -> Look {
        let p = self.settings.settings_for(profile);
        let size = if crate::tab::ZOOM_PER_TAB {
            (p.font_size + tab_zoom).clamp(*ht_core::profile::SIZE_RANGE.start(), *ht_core::profile::SIZE_RANGE.end())
        } else {
            p.effective_size()
        };
        let colors = self.settings.colors(profile, self.dark);
        let c = |rgba: ht_core::presets::Rgba| {
            let [r, g, b, a] = rgba.to_rgba8();
            Color32::from_rgba_unmultiplied(r, g, b, a)
        };
        let mut ansi = [Color32::BLACK; 16];
        for (i, color) in colors.ansi.iter().enumerate() {
            ansi[i] = c(*color);
        }
        Look {
            palette: Palette {
                foreground: c(colors.foreground),
                background: c(colors.background),
                cursor: c(colors.cursor),
                cursor_text: Some(c(colors.cursor_text)),
                selection: c(colors.selection),
                selected_text: Some(c(colors.selected_text)),
                ansi,
            },
            font_size: size as f32,
            font_family: crate::fonts::terminal_family(&p.font_family),
            cursor_shape: match p.cursor {
                ht_core::profile::CursorShape::Block => alacritty_terminal::vte::ansi::CursorShape::Block,
                ht_core::profile::CursorShape::Underline => alacritty_terminal::vte::ansi::CursorShape::Underline,
                ht_core::profile::CursorShape::Bar => alacritty_terminal::vte::ansi::CursorShape::Beam,
            },
            cursor_blink: crate::motion::cursor_blinks(p.cursor_blinks),
            background_opacity: p.background_opacity as f32,
            option_as_meta: p.option_as_meta,
        }
    }
}

/// What a dialog's button does once the dialog has closed.
type AfterDialog = Box<dyn FnOnce(&mut Window, &mut Shared)>;

/// A question or form shown over the window.
pub enum Dialog {
    RenameTab { tab: u64, text: String },
    /// Stop Recording: the macro's name, and why the last one wasn't taken. The recording goes on until it's saved
    /// or thrown away.
    SaveMacro { text: String, error: Option<String> },
    ConfirmClose { target: CloseTarget, message: String, detail: String },
    About,
    Message { title: String, text: String },
    /// A program asked to set the clipboard (OSC 52), as xterm can ask: `text` is what it would copy.
    ClipboardWrite { tab: u64, text: String },
    /// Text about to be pasted, shown to check or change first: for a paste with line breaks (`warning`, as
    /// MobaXterm asks) or for Advanced Paste.
    Paste { text: String, warning: bool },
    /// A link in the terminal with a scheme that isn't opened without asking.
    OpenLink { target: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum CloseTarget {
    Pane(u64, PaneId),
    Tab(u64),
    /// Every tab of the window but this one.
    OtherTabs(u64),
    Window,
    App,
    CloseAllMultiExec,
}

/// A macro on its way to the terminals it was started in: switching tabs doesn't send the rest elsewhere.
pub struct Playing {
    pub name: String,
    player: ht_core::macros::Player,
    panes: Vec<PaneId>,
}

pub struct Window {
    pub id: u64,
    pub viewport: egui::ViewportId,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub multiexec: bool,
    pub excluded: HashSet<PaneId>,
    pub dialog: Option<Dialog>,
    /// A short notice at the bottom of the terminal ("Copied to clipboard"), and when it appeared.
    pub notice: Option<(String, Instant)>,
    pub focused: bool,
    pub terminal_area: Vec2,
    /// Set while the app's first window gets its size (`HerbsApp::keep_first_size`). Its terminal was started at that
    /// size already; following the sizes on the way there would make Windows' console scroll a line off.
    pub settling: bool,
    pub screenshot_done_at: Option<Instant>,
    /// The picture Take Screenshot is drawing on a background thread: width, height and pixels.
    screenshot: Option<std::sync::mpsc::Receiver<(usize, usize, Vec<u8>)>>,
    pub close_requested: bool,
    pub closing_confirmed: bool,
    pub last_inner: Option<Vec2>,
    pub renaming_inline: Option<(u64, String)>,
    pub dragging_tab: Option<usize>,
    pub open_main_menu: bool,
    pub multiexec_active: Option<PaneId>,
    pub bridge_context_menu: Option<PaneId>,
    title_refreshed: Option<Instant>,
    pub pending_new_tab: bool,
    /// Get Info windows opened from the explorers.
    pub infos: Vec<crate::info_ui::InfoWindow>,
    /// The Connect via SSH sheet.
    pub connect_sheet: Option<crate::ssh_ui::ConnectDialog>,
    /// The connection details, shown by the SSH button while the tab is connected.
    pub details: Option<crate::ssh_ui::DetailsPanel>,
    /// Run Command on Hosts.
    pub hosts: Option<crate::hosts_ui::HostsWindow>,
    /// The Snippets menu's Administrator Password question.
    pub snippet_prompts: crate::logins_ui::VaultPrompts,
    open_snippets_menu: bool,
    /// The terminal a macro is being recorded in.
    pub recording: Option<PaneId>,
    /// The macro being played.
    pub playing: Option<Playing>,
    /// Files dropped on the window that the toolkit didn't deliver itself (Wayland, the test bridge).
    pub pending_drop: Option<FileDrop>,
    /// When the window last had the keyboard: a Wayland drop on a window other than the first goes to the newest.
    pub focused_at: Option<Instant>,
    /// Tabs closed in this window, the latest last, for Undo Close Tab.
    pub closed_tabs: Vec<ClosedTab>,
    /// Panes whose shell has ended, waiting for its exit code to decide whether they close (When the shell exits).
    exited_panes: Vec<(u64, PaneId, Instant)>,
    /// The tab leaving for a window of its own, until the app opens it.
    pub moving_tab: Option<Tab>,
    /// The size to open at, when it isn't the standard one (a moved tab's window is as big as the one it left).
    pub opening_size: Option<Vec2>,
    /// The tab overview, while it's showing.
    pub overview: Option<crate::overview::Overview>,
    /// The terminal inspector, while it's open.
    pub inspector: Option<crate::inspector_ui::Inspector>,
    /// The page drawing and printing in progress, with the job's title and where it goes.
    printing: Option<(std::sync::mpsc::Receiver<crate::print::Outcome>, String, crate::print::To)>,
    /// The number of pages the last print job had (the test bridge reports it).
    pub printed_pages: Option<usize>,
}

/// A closed tab Undo Close Tab can bring back: what session restore keeps of it, the host it was connected to and
/// where it stood in the strip.
pub struct ClosedTab {
    pub saved: ht_core::session::SavedTab,
    pub endpoint: Option<ht_core::ssh::Endpoint>,
    pub index: usize,
}

/// How many closed tabs a window remembers.
const CLOSED_TABS_KEPT: usize = 10;

/// Files dropped on a window: where, in points, when known, and their paths.
#[derive(Debug, Clone, Default)]
pub struct FileDrop {
    pub at: Option<egui::Pos2>,
    pub paths: Vec<std::path::PathBuf>,
}

/// A question's buttons, right-aligned on one row of their own height. `with_layout` would take the rest of the
/// question's height and centre the buttons in it, leaving space above and below them (seen on the PC).
fn button_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 0.0), egui::Layout::right_to_left(egui::Align::Center), add);
}

/// The heading of the question a program's request to set the clipboard brings up.
pub const CLIPBOARD_QUESTION: &str = "Let a program set the clipboard?";

/// The line under that heading: which tab asks, and how much it would copy.
pub fn clipboard_detail(tab: &str, text: &str) -> String {
    let n = text.chars().count();
    format!("A program in “{tab}” wants to copy {n} character{} to the clipboard:", if n == 1 { "" } else { "s" })
}

/// The question a link with an unusual scheme brings up, and the line under it.
pub const LINK_QUESTION: &str = "Open this link?";
pub const LINK_DETAIL: &str = "It opens in the app this computer uses for links of this kind. Open it only if you trust where it came from:";

pub const ADVANCED_PASTE: &str = "Advanced Paste";
pub const ADVANCED_PASTE_DETAIL: &str = "Change the text if you need to, then paste it.";
pub const PASTE_WARNING: &str = "The text has line breaks, so the shell may run each line as it's pasted. Check it, or change it, first.";

/// How many lines pasting `text` gives (a last line break doesn't start another).
pub fn paste_lines(text: &str) -> usize {
    text.trim_end_matches(['\n', '\r']).split('\n').count()
}

/// The widest a tab's label gets before it ends in "…".
const TAB_LABEL_MAX: f32 = 200.0;

impl Window {
    pub fn new(id: u64, viewport: egui::ViewportId) -> Window {
        Window {
            id,
            viewport,
            tabs: Vec::new(),
            active: 0,
            multiexec: false,
            excluded: HashSet::new(),
            dialog: None,
            notice: None,
            focused: true,
            terminal_area: Vec2::new(800.0, 480.0),
            settling: false,
            screenshot_done_at: None,
            screenshot: None,
            close_requested: false,
            closing_confirmed: false,
            last_inner: None,
            renaming_inline: None,
            dragging_tab: None,
            open_main_menu: false,
            multiexec_active: None,
            bridge_context_menu: None,
            title_refreshed: None,
            pending_new_tab: false,
            closed_tabs: Vec::new(),
            exited_panes: Vec::new(),
            moving_tab: None,
            opening_size: None,
            overview: None,
            inspector: None,
            printing: None,
            printed_pages: None,
            infos: Vec::new(),
            connect_sheet: None,
            details: None,
            hosts: None,
            snippet_prompts: crate::logins_ui::VaultPrompts::new(&format!("snippets-{id}")),
            open_snippets_menu: false,
            recording: None,
            playing: None,
            pending_drop: None,
            focused_at: None,
        }
    }

    /// A sheet or question is over the window: the terminal doesn't take the keyboard.
    pub fn sheet_open(&self) -> bool {
        self.dialog.is_some() || self.connect_sheet.is_some() || self.details.is_some() || self.hosts.is_some() || self.snippet_prompts.is_open()
    }

    /// The toolbar's SSH button: the connection details while the tab is connected, Connect via SSH otherwise.
    pub fn connect_button(&mut self) {
        let details = self.active_tab().and_then(|t| match &t.connection {
            Connection::Connected { user, host, port, home, connected_at, .. } => {
                Some(crate::ssh_ui::DetailsPanel::new(ht_core::ssh::Endpoint::new(host.clone(), *port, user.clone()), home.clone(), Some(*connected_at)))
            }
            _ => None,
        });
        match details {
            Some(d) => self.details = Some(d),
            None => self.connect_sheet = Some(crate::ssh_ui::ConnectDialog::new()),
        }
    }

    /// Runs what the Snippets menu chose.
    fn snippet_action(&mut self, shared: &mut Shared, action: crate::logins_ui::SnippetAction) {
        use crate::logins_ui::SnippetAction;
        match action {
            SnippetAction::Type(text) => self.type_text(text.as_bytes()),
            SnippetAction::Manage => shared.requests.push(AppRequest::ManageSnippets),
            SnippetAction::Unlock => self.snippet_prompts.unlock(crate::logins_ui::Then::Snippets, "Cancel", Some("Enter the Administrator Password to use your snippets.")),
        }
    }

    /// The test bridge's Snippets menu choice.
    pub fn choose_snippet(&mut self, shared: &mut Shared, action: &str) {
        if let Some(a) = crate::logins_ui::snippet_choose(shared, action) {
            self.snippet_action(shared, a);
        }
    }

    // ---------------------------------------------------------------- macros

    fn pane_by_id(&self, id: PaneId) -> Option<&crate::tab::Pane> {
        self.tabs.iter().find_map(|t| t.pane(id))
    }

    fn say(&mut self, text: &str) {
        self.notice = Some((text.to_string(), Instant::now()));
    }

    /// Starts recording in the terminal that has the keyboard.
    fn start_recording(&mut self) {
        let target = if self.multiexec { self.multiexec_active } else { self.active_tab().filter(|t| t.is_terminal()).map(|t| t.focused) };
        let Some(pane) = target.and_then(|id| self.pane_by_id(id)) else { return };
        if pane.session.read_only {
            self.say("This terminal is read-only: nothing to record");
            return;
        }
        *pane.session.recorder.lock() = Some(Default::default());
        self.recording = target;
    }

    fn recorded(&self) -> Vec<ht_core::macros::Step> {
        self.recording
            .and_then(|id| self.pane_by_id(id))
            .and_then(|p| p.session.recorder.lock().as_ref().map(|r| r.steps().to_vec()))
            .unwrap_or_default()
    }

    /// Stop Recording…: asks for a name; an empty recording just ends.
    fn stop_recording(&mut self) {
        if self.recorded().is_empty() {
            self.discard_recording();
            self.say("Nothing was typed: no macro was recorded");
        } else {
            self.dialog = Some(Dialog::SaveMacro { text: String::new(), error: None });
        }
    }

    pub fn discard_recording(&mut self) {
        if let Some(pane) = self.recording.take().and_then(|id| self.pane_by_id(id)) {
            *pane.session.recorder.lock() = None;
        }
    }

    /// Saves the recording as `name` in the vault, after its first-use explanation or unlocking it where needed.
    pub fn save_recording(&mut self, shared: &mut Shared, name: String) {
        self.dialog = Some(Dialog::SaveMacro { text: name.clone(), error: None });
        if !self.snippet_prompts.ensure_ready(&shared.vault, crate::logins_ui::Then::SaveMacro(name.clone())) {
            return;
        }
        match shared.vault.save_macro(&name, &ht_core::macros::to_text(&self.recorded())) {
            Ok(()) => {
                self.dialog = None;
                self.discard_recording();
                self.say("Macro saved in Shell ▸ Macros");
            }
            Err(e) => self.dialog = Some(Dialog::SaveMacro { text: name, error: Some(e.to_string()) }),
        }
    }

    /// Plays a macro into the terminals that typing reaches now.
    fn play_macro(&mut self, ctx: &egui::Context, shared: &mut Shared, name: &str) {
        let steps = shared.vault.macro_steps(name).ok().flatten().and_then(|text| ht_core::macros::from_text(&text));
        let Some(steps) = steps else {
            self.dialog = Some(Dialog::Message { title: format!("The macro “{name}” can't be played"), text: "Its saved steps can't be read. Delete it in Manage Macros and record it again.".into() });
            return;
        };
        let panes: Vec<PaneId> = self.typing_targets().into_iter().map(|(_, id)| id).filter(|id| self.pane_by_id(*id).is_some_and(|p| !p.session.read_only)).collect();
        if panes.is_empty() {
            self.say("This terminal is read-only: the macro wasn't played");
            return;
        }
        self.playing = Some(Playing { name: name.to_string(), player: ht_core::macros::Player::new(steps, Instant::now()), panes });
        ctx.request_repaint();
    }

    /// What the terminals' badges show: where a macro is recorded, and which one plays into which terminals.
    fn macros_shown(&self) -> (Option<PaneId>, Option<(String, Vec<PaneId>)>) {
        (self.recording, self.playing.as_ref().map(|p| (p.name.clone(), p.panes.clone())))
    }

    /// The badges' clicks.
    fn stop_macros(&mut self, recording: bool, playing: bool) {
        if recording {
            self.stop_recording();
        }
        if playing {
            self.stop_playing();
        }
    }

    pub fn stop_playing(&mut self) {
        if self.playing.take().is_some() {
            self.say("Macro stopped");
        }
    }

    /// Sends what is due of the macro being played, and notices when a recording's or a macro's terminal is gone.
    fn run_macros(&mut self, ctx: &egui::Context) {
        if self.recording.is_some_and(|id| self.pane_by_id(id).is_none()) {
            self.recording = None;
            if matches!(self.dialog, Some(Dialog::SaveMacro { .. })) {
                self.dialog = None;
            }
            self.say("Recording ended: its terminal closed");
        }
        let Some(mut playing) = self.playing.take() else { return };
        playing.panes.retain(|id| self.pane_by_id(*id).is_some());
        if playing.panes.is_empty() {
            self.say("The macro stopped: its terminal closed");
            return;
        }
        let now = Instant::now();
        if let Some(text) = playing.player.next(now) {
            for id in &playing.panes {
                if let Some(pane) = self.pane_by_id(*id) {
                    pane.session.send(text.as_bytes());
                }
            }
        }
        if !playing.player.is_done() {
            ctx.request_repaint_after(playing.player.wait(now));
            self.playing = Some(playing);
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    // ---------------------------------------------------------------- tabs and panes

    fn launch_for(&self, shared: &Shared, folder: Option<String>, profile: Option<&str>, size: (u16, u16), saved: Option<&str>) -> Launch {
        let p = shared.settings.settings_for(profile);
        let mut launch = Launch { columns: size.0, rows: size.1, scrollback: p.scrollback_lines as usize, ..Launch::default() };
        launch.keep = saved.map(String::from).unwrap_or_else(ht_core::keep::new_id);
        // The profile's start folder wins; otherwise the folder asked for (New tabs open in), otherwise home.
        let start = if !p.start_folder.trim().is_empty() {
            Some(expand_tilde(p.start_folder.trim(), &shared.home))
        } else {
            folder
        };
        // Where the shell keeps this session's own history (zsh, bash and PowerShell).
        let history = if shared.settings.restore_session { ht_core::keep::history_file(&launch.keep) } else { None };
        if let Some(scene) = &shared.scene {
            launch.program = Some(crate::scene::SHELL.into());
            launch.args = crate::scene::SHELL_ARGS.iter().map(|a| a.to_string()).collect();
            launch.env = scene.shell_env();
            #[cfg(unix)]
            if let Some(shell) = &scene.shell {
                let mut env = scene.shell_env();
                env.insert("SHELL".into(), shell.clone());
                if let Some(integrated) = ht_core::shellint::launch(shell, &env, &ht_core::shellint::folder(), ht_core::ssh::control_dir()) {
                    launch.program = Some(shell.clone());
                    launch.env = integrated.env;
                    launch.args = if integrated.exec_name.starts_with('-') {
                        std::iter::once("-l".to_string()).chain(integrated.args).collect()
                    } else {
                        integrated.args
                    };
                }
            }
            #[cfg(windows)]
            if let Some(shell) = &scene.shell {
                // PowerShell with none of the user's own startup files, and a history file of the scene's own.
                launch.program = Some(shell.clone());
                let own = format!("Set-PSReadLineOption -HistorySavePath '{}'; {POWERSHELL_PROMPT}", scene.home.join("history.txt").display());
                launch.args = ["-NoLogo", "-NoProfile", "-NoExit", "-Command", &own].map(String::from).to_vec();
            }
            launch.directory = Some(start.map(PathBuf::from).unwrap_or_else(|| scene.home.clone()));
        } else if cfg!(windows) {
            // Windows PowerShell, with the user's own profile and prompt; the prompt also reports the folder
            // (OSC 9;9), so the title, new tabs and new panes follow it.
            launch.program = Some(user_shell());
            launch.args = ["-NoLogo", "-NoExit", "-Command", POWERSHELL_PROMPT].map(String::from).to_vec();
            launch.directory = Some(start.map(PathBuf::from).unwrap_or_else(|| shared.home.clone()));
        } else {
            let shell = user_shell();
            launch.env.insert("SHELL".into(), shell.clone());
            launch.program = Some(shell.clone());
            launch.args = vec!["-l".into()];
            // zsh and bash load the user's startup files, then a small `ssh` function that tells us where it goes.
            let mut env: std::collections::HashMap<String, String> = std::env::vars().collect();
            env.insert("SHELL".into(), shell.clone());
            if let Some(integrated) = ht_core::shellint::launch(&shell, &env, &ht_core::shellint::folder(), ht_core::ssh::control_dir()) {
                launch.env = integrated.env;
                launch.args = if integrated.exec_name.starts_with('-') {
                    std::iter::once("-l".to_string()).chain(integrated.args).collect()
                } else {
                    integrated.args
                };
            }
            launch.directory = Some(start.map(PathBuf::from).unwrap_or_else(|| shared.home.clone()));
        }
        if let Some(history) = history {
            launch.env.insert("HERBS_SESSION_HISTORY".into(), history.display().to_string());
        }
        if let Some(dir) = &launch.directory
            && !dir.is_dir() {
                launch.directory = Some(shared.home.clone());
            }
        launch
    }

    fn next_number(&self) -> u32 {
        let used: HashSet<u32> = self.tabs.iter().filter(|t| t.is_terminal()).map(|t| t.number).collect();
        (1..).find(|n| !used.contains(n)).unwrap_or(1)
    }

    /// Opens a new terminal tab after the current one.
    pub fn new_tab(&mut self, ctx: &egui::Context, shared: &mut Shared, profile: Option<String>, folder: Option<String>) {
        let profile = profile.or_else(|| self.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone()));
        let folder = folder.or_else(|| match shared.settings.new_tabs_open_in {
            NewTabFolder::SameFolder => self.active_tab().filter(|t| matches!(t.connection, Connection::Local)).and_then(|t| t.current_folder()),
            NewTabFolder::Home => None,
        });
        // On Linux a new tab starts at the current tab's zoom.
        let zoom = self.active_tab().map(|t| t.zoom).unwrap_or(0.0);
        let look = shared.look_in(profile.as_deref(), zoom);
        let size = grid_for(ctx, &look.font(), self.terminal_area);
        let launch = self.launch_for(shared, folder, profile.as_deref(), size, None);
        let pane_id = shared.id();
        let pane = match start_pane(pane_id, launch, profile, shared.wake.clone()) {
            Ok(p) => {
                type_startup_command(shared, &p);
                p
            }
            Err(e) => {
                self.dialog = Some(Dialog::Message { title: "The shell couldn't start".into(), text: e.to_string() });
                return;
            }
        };
        let number = self.next_number();
        let tab = Tab {
            id: shared.id(),
            number,
            custom_name: None,
            panes: vec![pane],
            layout: Node::Leaf(pane_id),
            focused: pane_id,
            view: View::Terminal,
            connection: Connection::Local,
            title: TitleState::new(&shared.user, &shared.host),
            explorer: None,
            editor: None,
            ssh: None,
            clipboard_allowed: false,
            zoom,
            pinned: false,
            followed: None,
            following: None,
        };
        // At the end of the strip on Linux, as in Ptyxis; after the current tab elsewhere, as in Terminal.
        let at = if self.tabs.is_empty() || cfg!(target_os = "linux") { self.tabs.len() } else { (self.active + 1).max(self.pinned_count()) };
        self.tabs.insert(at, tab);
        self.active = at;
    }

    /// What an explorer asked for: an editor tab after the current one (or the one already showing that file), a
    /// Get Info window, or a terminal tab in a folder.
    fn explorer_actions(&mut self, ctx: &egui::Context, shared: &mut Shared, actions: Vec<crate::explorer::ExplorerAction>) {
        use crate::explorer::ExplorerAction;
        for action in actions {
            match action {
                ExplorerAction::OpenEditor(editor) => {
                    let location = editor.location();
                    if let Some(i) = self.tabs.iter().position(|t| t.editor.as_ref().is_some_and(|e| e.location() == location)) {
                        self.active = i;
                        continue;
                    }
                    let tab = Tab {
                        id: shared.id(),
                        number: 0,
                        custom_name: None,
                        panes: Vec::new(),
                        layout: Node::Split { side_by_side: true, children: Vec::new() },
                        focused: 0,
                        view: View::Terminal,
                        connection: Connection::Local,
                        title: TitleState::new(&shared.user, &shared.host),
                        explorer: None,
                        editor: Some(*editor),
                        ssh: None,
                        clipboard_allowed: false,
                        zoom: 0.0,
                        pinned: false,
                        followed: None,
                        following: None,
                    };
                    let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
                    self.tabs.insert(at, tab);
                    self.active = at;
                }
                ExplorerAction::GetInfo(info) => self.infos.push(*info),
                ExplorerAction::OpenTerminal(folder) => self.new_tab(ctx, shared, None, Some(folder.display().to_string())),
            }
        }
    }

    pub fn split(&mut self, ctx: &egui::Context, shared: &mut Shared, side_by_side: bool) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if !tab.is_terminal() {
            return;
        }
        let pane = tab.focused_pane();
        let profile = pane.and_then(|p| p.profile.clone());
        let folder = if matches!(tab.connection, Connection::Local) || tab.focused != tab.first_pane().map(|p| p.id).unwrap_or(0) {
            pane.and_then(|p| p.folder())
        } else {
            None
        };
        let look = shared.look_in(profile.as_deref(), self.active_tab().map(|t| t.zoom).unwrap_or(0.0));
        let area = pane.map(|p| p.last_rect.size()).unwrap_or(self.terminal_area);
        let half = if side_by_side { Vec2::new(area.x / 2.0, area.y) } else { Vec2::new(area.x, area.y / 2.0) };
        let size = grid_for(ctx, &look.font(), half);
        let launch = self.launch_for(shared, folder, profile.as_deref(), size, None);
        let id = shared.id();
        match start_pane(id, launch, profile, shared.wake.clone()) {
            Ok(pane) => {
                type_startup_command(shared, &pane);
                let tab = &mut self.tabs[self.active];
                let target = tab.focused;
                tab.layout.split(target, id, side_by_side);
                tab.panes.push(pane);
                tab.focused = id;
            }
            Err(e) => self.dialog = Some(Dialog::Message { title: "The shell couldn't start".into(), text: e.to_string() }),
        }
    }

    /// Closes a pane; the tab goes when its last pane does.
    pub fn close_pane(&mut self, shared: &mut Shared, tab_id: u64, pane: PaneId) {
        let Some(index) = self.tabs.iter().position(|t| t.id == tab_id) else { return };
        let tab = &mut self.tabs[index];
        let order = tab.pane_order();
        let was_first = order.first() == Some(&pane);
        if let Some(i) = tab.panes.iter().position(|p| p.id == pane) {
            let mut removed = tab.panes.remove(i);
            removed.session.close();
        }
        if !tab.layout.remove(pane) || tab.panes.is_empty() {
            self.remove_tab(shared, index);
            return;
        }
        if tab.focused == pane {
            let pos = order.iter().position(|p| *p == pane).unwrap_or(0);
            let remaining = tab.pane_order();
            tab.focused = remaining[pos.min(remaining.len() - 1)];
        }
        if was_first {
            // The next pane takes over the tab's connection; an SSH session belonged to the closed pane.
            tab.connection = Connection::Local;
            tab.explorer = None;
            if tab.view == View::Explorer {
                tab.view = View::Terminal;
            }
        }
    }

    fn remove_tab(&mut self, shared: &mut Shared, index: usize) {
        let mut tab = self.tabs.remove(index);
        if tab.is_terminal() {
            let endpoint = match &tab.connection {
                Connection::Connected { user, host, port, .. } => Some(ht_core::ssh::Endpoint::new(host.clone(), *port, user.clone())),
                _ => None,
            };
            self.closed_tabs.push(ClosedTab { saved: crate::restore::capture(&tab, &shared.home), endpoint, index });
            if self.closed_tabs.len() > CLOSED_TABS_KEPT {
                self.closed_tabs.remove(0);
            }
        }
        for pane in &mut tab.panes {
            pane.session.close();
        }
        if self.active >= self.tabs.len() && !self.tabs.is_empty() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        self.renumber_last();
        if self.tabs.is_empty() {
            self.close_requested = true;
            shared.requests.push(AppRequest::CloseWindow(self.id));
        }
    }

    /// What closing would end, for the "ask before closing" question; None when nothing is running.
    /// The programs on Settings' exception list (screen, tmux, less and the like) don't count, as in Terminal.
    fn busy_reason(&self, settings: &Settings, tabs: &[&Tab]) -> Option<String> {
        for tab in tabs {
            if matches!(tab.connection, Connection::Connected { .. }) && settings.asks_before_closing("ssh") {
                return Some("an SSH session".into());
            }
            for pane in &tab.panes {
                if let Some((_, name)) = pane.session.foreground().filter(|(_, name)| settings.asks_before_closing(name)) {
                    return Some(name);
                }
            }
        }
        None
    }

    pub fn request_close_tab(&mut self, shared: &mut Shared, index: usize) {
        let Some(tab) = self.tabs.get(index) else { return };
        if let Some(editor) = &tab.editor
            && editor.modified {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::Tab(tab.id),
                    message: "Do you want to save the changes?".into(),
                    detail: format!("Your changes to {} will be lost if you don't save them.", editor.name),
                });
                return;
            }
        if shared.settings.ask_before_closing
            && let Some(what) = self.busy_reason(&shared.settings, &[tab]) {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::Tab(tab.id),
                    message: "Do you want to terminate running processes in this tab?".into(),
                    detail: format!("Closing this tab will end {what}."),
                });
                return;
            }
        self.remove_tab(shared, index);
    }

    pub fn request_close_window(&mut self, shared: &mut Shared) -> bool {
        if self.closing_confirmed {
            return true;
        }
        if let Some(question) = self.unsaved_question(CloseTarget::Window, "this window") {
            self.dialog = Some(question);
            return false;
        }
        if shared.settings.ask_before_closing {
            let tabs: Vec<&Tab> = self.tabs.iter().collect();
            if let Some(what) = self.busy_reason(&shared.settings, &tabs) {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::Window,
                    message: "Do you want to terminate running processes in this window?".into(),
                    detail: format!("Closing this window will end {what}."),
                });
                return false;
            }
        }
        true
    }

    /// Editors with unsaved changes always ask before they go, whatever Ask before closing says.
    pub fn unsaved_question(&self, target: CloseTarget, scope: &str) -> Option<Dialog> {
        let names: Vec<String> = self.tabs.iter().filter_map(|t| t.editor.as_ref()).filter(|e| e.modified).map(|e| e.name.clone()).collect();
        let first = names.first()?;
        let what = if names.len() == 1 { format!("Your changes to {first}") } else { format!("Your changes to {} files", names.len()) };
        Some(Dialog::ConfirmClose {
            target,
            message: "Do you want to save the changes?".into(),
            detail: format!("{what} will be lost if you close {scope} without saving."),
        })
    }

    pub fn any_busy(&self, settings: &Settings) -> Option<String> {
        let tabs: Vec<&Tab> = self.tabs.iter().collect();
        self.busy_reason(settings, &tabs)
    }

    pub fn shutdown(&mut self) {
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                pane.session.close();
            }
        }
        self.tabs.clear();
    }

    fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    fn move_tab(&mut self, by: isize) {
        let to = self.active as isize + by;
        if to < 0 || to as usize >= self.tabs.len() {
            return;
        }
        self.tabs.swap(self.active, to as usize);
        self.active = to as usize;
        self.keep_pinned_first();
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.pinned).count()
    }

    /// Pinned tabs stay at the start of the strip, as in Ptyxis; the selected tab stays selected.
    fn keep_pinned_first(&mut self) {
        let selected = self.active_tab().map(|t| t.id);
        self.tabs.sort_by_key(|t| !t.pinned);
        if let Some(i) = selected.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active = i;
        }
    }

    /// Pin Tab and Unpin Tab.
    fn toggle_pin(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else { return };
        tab.pinned = !tab.pinned;
        self.keep_pinned_first();
    }

    /// Every terminal pane of the window, in tab order: (tab index, pane id).
    pub fn all_panes(&self) -> Vec<(usize, PaneId)> {
        let mut out = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            if tab.is_terminal() {
                for id in tab.pane_order() {
                    out.push((i, id));
                }
            }
        }
        out
    }

    // ---------------------------------------------------------------- commands

    pub fn menu_context(&self, shared: &Shared) -> MenuContext {
        let tab = self.active_tab();
        let profile = tab.and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
        MenuContext {
            tabs: self.tabs.iter().map(|t| t.name()).collect(),
            profiles: shared.settings.profiles.iter().map(|p| p.name.clone()).collect(),
            current_profile: shared.settings.profile(profile.as_deref()).name.clone(),
            presets: shared.settings.preset_names(),
            current_preset: shared.settings.settings_for(profile.as_deref()).preset.clone(),
            color_scheme: format!("{:?}", shared.settings.color_scheme),
            multiexec: self.multiexec,
            connected: tab.is_some_and(|t| matches!(t.connection, Connection::Connected { .. })),
            keep_on_top: shared.keep_on_top,
            secure_entry: shared.settings.secure_keyboard_entry,
            can_undo_close: !self.closed_tabs.is_empty(),
            pinned: tab.is_some_and(|t| t.pinned),
            has_selection: self.selected_text().is_some(),
            option_as_meta: shared.settings.settings_for(profile.as_deref()).option_as_meta,
            mouse_reporting: tab.and_then(|t| t.focused_pane()).is_none_or(|p| !p.ui.mouse_reporting_off),
            read_only: tab.and_then(|t| t.focused_pane()).is_some_and(|p| p.session.read_only),
            inspector: self.inspector.is_some(),
            overview: self.overview.is_some(),
            recording: self.recording.is_some(),
            macros: shared.vault.macro_names().unwrap_or_default(),
            macros_locked: shared.vault.is_locked(),
        }
    }

    pub fn run(&mut self, ctx: &egui::Context, shared: &mut Shared, command: Command) {
        use Command::*;
        // Any other command belongs to the tab: the overview steps aside for it.
        if command != TabOverview {
            self.overview = None;
        }
        let profile_of_focus = self.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
        match command {
            NewTab => self.new_tab(ctx, shared, None, None),
            NewWindow => shared.requests.push(AppRequest::NewWindow),
            RecordMacro => match self.recording {
                Some(_) => self.stop_recording(),
                None => self.start_recording(),
            },
            PlayMacro(name) => self.play_macro(ctx, shared, &name),
            UnlockMacros => self.snippet_prompts.unlock(crate::logins_ui::Then::Macros, "Cancel", Some("Enter the Administrator Password to play your macros.")),
            ManageMacros => shared.requests.push(AppRequest::ManageMacros),
            CloseTab => {
                if self.multiexec {
                    if let Some(id) = self.multiexec_active.or_else(|| self.active_tab().map(|t| t.focused))
                        && let Some(tab) = self.tabs.iter().find(|t| t.pane(id).is_some()).map(|t| t.id) {
                            self.close_pane(shared, tab, id);
                        }
                } else if self.active_tab().is_some_and(|t| t.panes.len() > 1) {
                    // ⌘W closes the pane while the tab has several, as in iTerm2.
                    self.run(ctx, shared, ClosePane);
                } else if self.tabs.len() <= 1 {
                    if self.request_close_window(shared) {
                        self.closing_confirmed = true;
                        shared.requests.push(AppRequest::CloseWindow(self.id));
                    }
                } else {
                    self.request_close_tab(shared, self.active);
                }
            }
            CloseWindow => {
                if self.request_close_window(shared) {
                    self.closing_confirmed = true;
                    shared.requests.push(AppRequest::CloseWindow(self.id));
                }
            }
            SelectTab(i) => self.select(i),
            SelectLastTab => self.select(self.tabs.len().saturating_sub(1)),
            PreviousTab => {
                if !self.tabs.is_empty() {
                    self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
                }
            }
            NextTab => {
                if !self.tabs.is_empty() {
                    self.active = (self.active + 1) % self.tabs.len();
                }
            }
            CloseOtherTabs => self.close_other_tabs(shared),
            DuplicateTab => self.duplicate_tab(ctx, shared),
            UndoCloseTab => self.undo_close_tab(ctx, shared),
            PinTab => self.toggle_pin(self.active),
            MoveTabToNewWindow => self.move_tab_out(shared, self.active),
            TabOverview => self.overview = if self.overview.is_some() { None } else { Some(crate::overview::Overview::new(self.active)) },
            Print => self.print(ctx, shared),
            ReadOnly => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    pane.session.read_only = !pane.session.read_only;
                }
            }
            Inspector => self.inspector = if self.inspector.is_some() { None } else { Some(crate::inspector_ui::Inspector::new(self.id)) },
            OptionAsMeta => {
                shared.settings.update(profile_of_focus.as_deref(), |p| p.option_as_meta = !p.option_as_meta);
                shared.save_settings();
            }
            MouseReporting => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    pane.ui.mouse_reporting_off = !pane.ui.mouse_reporting_off;
                }
            }
            SelectNone => {
                if let Some(pane) = self.active_tab().and_then(|t| t.focused_pane()) {
                    pane.session.term.lock().selection = None;
                }
            }
            PasteSelection => {
                if let Some(text) = self.selected_text() {
                    self.paste_checked(shared, text);
                }
            }
            PasteEscapedSelection => {
                if let Some(text) = self.selected_text() {
                    let text = self.quoting().paste_escaped(&text);
                    self.type_paste(&text);
                }
            }
            MoveTabLeft => self.move_tab(-1),
            MoveTabRight => self.move_tab(1),
            RenameTab => {
                if let Some(tab) = self.active_tab() {
                    self.dialog = Some(Dialog::RenameTab { tab: tab.id, text: tab.name() });
                }
            }
            SplitVertically => self.split(ctx, shared, true),
            SplitHorizontally => self.split(ctx, shared, false),
            ClosePane => {
                let Some(tab) = self.active_tab() else { return };
                let (t, p) = (tab.id, tab.focused);
                if tab.panes.len() <= 1 {
                    // The last pane closes the tab, with the tab's own question.
                    self.request_close_tab(shared, self.active);
                    return;
                }
                let running = tab.pane(p).and_then(|pane| pane.session.foreground()).map(|(_, name)| name);
                match running.filter(|_| shared.settings.ask_before_closing) {
                    Some(name) => {
                        self.dialog = Some(Dialog::ConfirmClose {
                            target: CloseTarget::Pane(t, p),
                            message: "Do you want to terminate running processes in this pane?".into(),
                            detail: format!("Closing this pane will end {name}."),
                        })
                    }
                    None => self.close_pane(shared, t, p),
                }
            }
            NextPane | PreviousPane => {
                if let Some(tab) = self.active_tab_mut() {
                    let order = tab.pane_order();
                    if let Some(i) = order.iter().position(|p| *p == tab.focused) {
                        let n = order.len();
                        let j = if command == NextPane { (i + 1) % n } else { (i + n - 1) % n };
                        tab.focused = order[j];
                    }
                }
            }
            FindInTerminal | Search => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.view == View::Explorer {
                        if let Some(explorer) = tab.explorer.as_mut() {
                            explorer.open_find();
                        }
                    } else if let Some(pane) = tab.focused_pane_mut() {
                        pane.ui.find = Some(FindState::open());
                    }
                }
            }
            FindNext | FindPrevious => {
                let backwards = command == FindPrevious;
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    match pane.ui.find.take() {
                        Some(mut state) if !state.query.is_empty() => {
                            termview::find(&pane.session, &mut state, backwards);
                            pane.ui.find = Some(state);
                        }
                        other => pane.ui.find = Some(other.unwrap_or_else(FindState::open)),
                    }
                }
            }
            UseSelectionForFind => {
                let Some(text) = self.selected_text() else { return };
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    // The selection itself is the current match; Find Next and Previous go on from it.
                    let current = {
                        let term = pane.session.term.lock();
                        term.selection.as_ref().and_then(|s| s.to_range(&*term)).map(|r| r.start..=r.end)
                    };
                    pane.ui.find = Some(FindState { query: text, current, ..FindState::default() });
                }
            }
            JumpToSelection => {
                if let Some(pane) = self.active_tab().and_then(|t| t.focused_pane()) {
                    termview::scroll_to_selection(&pane.session);
                }
            }
            PreviousMark | NextMark | SelectLastCommand | ClearToPreviousMark => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    let done = match command {
                        PreviousMark => termview::jump_to_mark(&pane.session, &mut pane.ui, false),
                        NextMark => termview::jump_to_mark(&pane.session, &mut pane.ui, true),
                        SelectLastCommand => termview::select_last_command(&pane.session),
                        _ => termview::clear_to_previous_mark(&pane.session),
                    };
                    // Nothing to go to: the system's beep, as Terminal.app gives.
                    if !done {
                        beep();
                    }
                }
            }
            ZoomBigger | ZoomSmaller | ZoomDefault => {
                let step = match command {
                    ZoomBigger => ht_core::profile::ZoomStep::Bigger,
                    ZoomSmaller => ht_core::profile::ZoomStep::Smaller,
                    _ => ht_core::profile::ZoomStep::Default,
                };
                if crate::tab::ZOOM_PER_TAB {
                    let font_size = shared.settings.settings_for(profile_of_focus.as_deref()).font_size;
                    if let Some(tab) = self.active_tab_mut() {
                        tab.zoom = tab_zoomed(tab.zoom, font_size, step);
                    }
                } else {
                    shared.settings.update(profile_of_focus.as_deref(), |p| p.zoom(step));
                    shared.save_settings();
                }
            }
            ColorScheme(name) => {
                shared.settings.color_scheme = match name.as_str() {
                    "Light" => ht_core::settings::ColorScheme::Light,
                    "Dark" => ht_core::settings::ColorScheme::Dark,
                    _ => ht_core::settings::ColorScheme::System,
                };
                shared.save_settings();
            }
            ColorPreset(name) => {
                shared.settings.update(profile_of_focus.as_deref(), |p| p.preset = name);
                shared.save_settings();
            }
            ImportPreset => {
                let path = shared.chosen_file.take().or_else(|| {
                    rfd::FileDialog::new().add_filter("iTerm2 Color Preset", &["itermcolors"]).set_title("Import iTerm2 Color Preset").pick_file()
                });
                if let Some(path) = path {
                    match shared.settings.import_preset(&path) {
                        Ok(name) => {
                            shared.settings.update(profile_of_focus.as_deref(), |p| p.preset = name);
                            shared.save_settings();
                        }
                        Err(e) => {
                            self.dialog = Some(Dialog::Message { title: "The color preset couldn't be imported".into(), text: e.to_string() })
                        }
                    }
                }
            }
            RestoreDefaults => {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::App,
                    message: "Restore the default appearance?".into(),
                    detail: "RESTORE_DEFAULTS".into(),
                });
            }
            ToggleFullScreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd_to(self.viewport, egui::ViewportCommand::Fullscreen(!full));
            }
            KeepOnTop => {
                if commands::KEEP_ON_TOP_AVAILABLE {
                    shared.keep_on_top = !shared.keep_on_top;
                }
            }
            Copy => self.copy(shared),
            Cut => self.copy(shared),
            Paste => self.paste(shared, false),
            PasteEscaped => self.paste(shared, true),
            AdvancedPaste => {
                let text = shared.clipboard.text();
                self.dialog = Some(Dialog::Paste { text, warning: false });
            }
            CopyAsHtml => {
                if let (Some(text), Some(tab)) = (self.selected_text(), self.active_tab()) && let Some(pane) = tab.focused_pane() {
                    let look = shared.look_in(pane.profile.as_deref(), tab.zoom);
                    let font = shared.settings.settings_for(pane.profile.as_deref()).font_family.clone();
                    if let Some(html) = termview::selection_html(&pane.session, &look.palette, &font) {
                        shared.clipboard.set_html(&html, &text);
                        self.notice = Some(("Copied to clipboard".into(), Instant::now()));
                    }
                }
            }
            SelectAll => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    let mut term = pane.session.term.lock();
                    use alacritty_terminal::grid::Dimensions;
                    let start = alacritty_terminal::index::Point::new(term.topmost_line(), alacritty_terminal::index::Column(0));
                    let end = alacritty_terminal::index::Point::new(term.bottommost_line(), term.last_column());
                    let mut sel = alacritty_terminal::selection::Selection::new(
                        alacritty_terminal::selection::SelectionType::Simple,
                        start,
                        alacritty_terminal::index::Side::Left,
                    );
                    sel.update(end, alacritty_terminal::index::Side::Right);
                    term.selection = Some(sel);
                }
            }
            ClearToStart => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    // Everything above the cursor's line goes, scrollback included; the prompt line moves to the top.
                    use alacritty_terminal::vte::ansi::Handler;
                    let mut term = pane.session.term.lock();
                    let cursor = term.grid().cursor.point;
                    let line = cursor.line.0.max(0) as usize;
                    if line > 0 {
                        term.scroll_up(line);
                    }
                    term.grid_mut().clear_history();
                    term.goto(0, cursor.column.0);
                }
            }
            ClearScrollback => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    pane.session.term.lock().grid_mut().clear_history();
                }
            }
            Reset | HardReset => {
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    use alacritty_terminal::vte::ansi::Handler;
                    let mut term = pane.session.term.lock();
                    term.reset_state();
                    if command == HardReset {
                        term.grid_mut().clear_history();
                        drop(term);
                        pane.session.write(b"\x0c");
                    }
                }
            }
            ExportSession => self.export_session(shared),
            ExportSelectedText => self.export_selected_text(shared),
            TakeScreenshot => self.take_screenshot(ctx, shared, crate::picture::Span::Session),
            TakeScreenshotOfScreen => self.take_screenshot(ctx, shared, crate::picture::Span::Screen),
            MultiExec => {
                self.multiexec = !self.multiexec;
                self.multiexec_active = self.active_tab().map(|t| t.focused);
            }
            SwitchView => {
                let home = shared.home.display().to_string();
                if let Some(tab) = self.active_tab_mut()
                    && tab.is_terminal() {
                        tab.view = if tab.view == View::Terminal { View::Explorer } else { View::Terminal };
                        if tab.view == View::Explorer && tab.explorer.is_none() {
                            tab.explorer = Some(match &tab.connection {
                                Connection::Connected { user, host, port, socket: Some(socket), home: remote_home, .. } => crate::explorer::Explorer::new_remote(
                                    ht_core::ssh::Endpoint::new(host.clone(), *port, user.clone()),
                                    socket.display().to_string(),
                                    remote_home.clone(),
                                ),
                                _ => {
                                    let folder = tab.first_pane().and_then(|p| p.folder()).unwrap_or(home);
                                    crate::explorer::Explorer::new(folder)
                                }
                            });
                        }
                        follow_remote_folder(tab, shared.wake.clone());
                    }
            }
            UseProfile(name) => {
                let id = shared.settings.profiles.iter().find(|p| p.name == name).map(|p| p.id.clone());
                if let Some(pane) = self.active_tab_mut().and_then(|t| t.focused_pane_mut()) {
                    pane.profile = id;
                }
            }
            NewTabWithProfile(name) => {
                let id = shared.settings.profiles.iter().find(|p| p.name == name).map(|p| p.id.clone());
                self.new_tab(ctx, shared, id, None);
            }
            Minimize => ctx.send_viewport_cmd_to(self.viewport, egui::ViewportCommand::Minimized(true)),
            WindowZoom => {
                let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd_to(self.viewport, egui::ViewportCommand::Maximized(!max));
            }
            Settings => shared.requests.push(AppRequest::Settings),
            About => self.dialog = Some(Dialog::About),
            Hide => shared.requests.push(AppRequest::Hide),
            Quit => shared.requests.push(AppRequest::Quit),
            SecureKeyboardEntry => {
                shared.settings.secure_keyboard_entry = !shared.settings.secure_keyboard_entry;
                shared.save_settings();
            }
            RestoreDefaultSize => self.restore_default_size(ctx, shared),
            MakeSizeDefault => {
                if let Some(pane) = self.active_tab().and_then(|t| t.focused_pane()) {
                    shared.settings.window_columns = pane.session.columns as u32;
                    shared.settings.window_rows = pane.session.rows as u32;
                    let tab_zoom = self.active_tab().map(|t| t.zoom).unwrap_or(0.0);
                    shared.settings.update(pane.profile.as_deref(), |p| {
                        p.font_size += tab_zoom;
                        p.keep_zoomed_size();
                    });
                    shared.save_settings();
                    if let Some(tab) = self.active_tab_mut() {
                        tab.zoom = 0.0;
                    }
                }
            }
            Undo | Redo => {}
            Disconnect => {
                if let Some(tab) = self.active_tab_mut() {
                    if let Some(tracker) = tab.ssh.take() {
                        let ssh = tab.first_pane().and_then(|p| p.session.foreground()).filter(|(_, name)| name == "ssh").map(|(pid, _)| pid);
                        crate::connection::disconnect(tracker.endpoint.clone(), ssh);
                    }
                    tab.connection = Connection::Local;
                    tab.title.set_remote(None, None);
                    tab.explorer = None;
                    tab.view = View::Terminal;
                }
            }
            ConnectSsh => {
                self.details = None;
                self.connect_sheet = Some(crate::ssh_ui::ConnectDialog::new());
            }
            RunCommandOnHosts => {
                let live = self.active_tab().and_then(|t| match &t.connection {
                    Connection::Connected { user, host, port, .. } => Some((ht_core::ssh::Endpoint::new(host.clone(), *port, user.clone()), None)),
                    _ => None,
                });
                self.hosts = Some(crate::hosts_ui::HostsWindow::new(shared, live));
            }
            Snippets => self.open_snippets_menu = true,
            ManageLogins => shared.requests.push(AppRequest::ManageLogins),
        }
    }

    fn copy(&mut self, shared: &mut Shared) {
        if let Some(text) = self.selected_text() {
            shared.clipboard.set_text(&text);
            // A short notice, as in Ptyxis.
            self.notice = Some(("Copied to clipboard".into(), Instant::now()));
        }
    }

    fn paste(&mut self, shared: &mut Shared, escaped: bool) {
        let shell = self.quoting();
        let files = shared.clipboard.files();
        let text = if escaped {
            let raw = if files.is_empty() { shared.clipboard.text() } else { String::new() };
            if raw.is_empty() && !files.is_empty() {
                shell.dropped(&files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>())
            } else {
                shell.paste_escaped(&raw)
            }
        } else {
            let t = shared.clipboard.text();
            if t.is_empty() && !files.is_empty() {
                shell.dropped(&files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>())
            } else {
                t
            }
        };
        if escaped {
            self.type_paste(&text);
        } else {
            self.paste_checked(shared, text);
        }
    }

    /// Pastes `text`, first showing it when it has line breaks and Settings asks for that (as MobaXterm warns), since
    /// a shell may run each line as it arrives.
    pub fn paste_checked(&mut self, shared: &Shared, text: String) {
        if shared.settings.ask_before_multiline_paste && paste_lines(&text) > 1 {
            self.dialog = Some(Dialog::Paste { text, warning: true });
        } else {
            self.type_paste(&text);
        }
    }

    /// Types `text` as a paste into wherever typing goes.
    pub fn type_paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let targets = self.typing_targets();
        for (tab_index, pane_id) in targets {
            if let Some(pane) = self.tabs.get(tab_index).and_then(|t| t.pane(pane_id)) {
                let mode = *pane.session.term.lock().mode();
                pane.session.send(&termview::paste_bytes(text, mode));
            }
        }
    }

    /// Where typing goes: the focused terminal, or every included terminal while MultiExec is on.
    pub fn typing_targets(&self) -> Vec<(usize, PaneId)> {
        if self.multiexec {
            let focus = self.multiexec_active;
            let all = self.all_panes();
            if focus.is_some_and(|f| self.excluded.contains(&f)) {
                return all.into_iter().filter(|(_, p)| Some(*p) == focus).collect();
            }
            all.into_iter().filter(|(_, p)| !self.excluded.contains(p)).collect()
        } else {
            self.active_tab().map(|t| vec![(self.active, t.focused)]).unwrap_or_default()
        }
    }

    /// Close Other Tabs, as in Ptyxis: asks first while one of them runs a program, an SSH session or has unsaved
    /// changes.
    fn close_other_tabs(&mut self, shared: &mut Shared) {
        let Some(keep) = self.active_tab().map(|t| t.id) else { return };
        // Pinned tabs stay, as in Ptyxis.
        let others: Vec<&Tab> = self.tabs.iter().filter(|t| t.id != keep && !t.pinned).collect();
        if others.is_empty() {
            return;
        }
        let unsaved = others.iter().filter_map(|t| t.editor.as_ref()).find(|e| e.modified).map(|e| e.name.clone());
        let busy = if shared.settings.ask_before_closing { self.busy_reason(&shared.settings, &others) } else { None };
        match (unsaved, busy) {
            (Some(name), _) => {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::OtherTabs(keep),
                    message: "Close the other tabs without saving?".into(),
                    detail: format!("Your changes to {name} will be lost."),
                })
            }
            (None, Some(what)) => {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::OtherTabs(keep),
                    message: "Do you want to terminate running processes in the other tabs?".into(),
                    detail: format!("Closing them will end {what}."),
                })
            }
            (None, None) => self.confirmed_close(shared, CloseTarget::OtherTabs(keep)),
        }
    }

    /// Duplicate Tab, as in MobaXterm: a new tab after this one with the same profile and folder, connected to the
    /// same host when this one is (asking for the password in the terminal unless a key or agent answers).
    /// Reopens the last closed tab where it was, with its name, folders, splits and zoom, and connects it again to
    /// the host it was connected to.
    fn undo_close_tab(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let Some(closed) = self.closed_tabs.pop() else { return };
        self.open_saved_tab(ctx, shared, &closed.saved);
        let at = closed.index.min(self.tabs.len() - 1);
        let tab = self.tabs.remove(self.active);
        self.tabs.insert(at, tab);
        self.active = at;
        if let Some(endpoint) = closed.endpoint {
            self.connect(ctx, shared, endpoint, None);
        }
    }

    fn duplicate_tab(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let Some(tab) = self.active_tab() else { return };
        if !tab.is_terminal() {
            return;
        }
        let profile = tab.focused_pane().and_then(|p| p.profile.clone());
        let folder = match &tab.connection {
            Connection::Local => tab.current_folder(),
            _ => None,
        };
        let endpoint = match &tab.connection {
            Connection::Connected { user, host, port, .. } => Some(ht_core::ssh::Endpoint::new(host.clone(), *port, user.clone())),
            _ => None,
        };
        let at = self.active + 1;
        self.new_tab(ctx, shared, profile, folder);
        // Beside the original, wherever new tabs go otherwise.
        if self.active != at && self.active < self.tabs.len() {
            let tab = self.tabs.remove(self.active);
            self.tabs.insert(at, tab);
            self.active = at;
        }
        if let Some(endpoint) = endpoint {
            self.connect(ctx, shared, endpoint, None);
        }
    }

    /// The focused terminal's selected text, if any.
    pub fn selected_text(&self) -> Option<String> {
        let pane = self.active_tab().filter(|t| t.view == View::Terminal)?.focused_pane()?;
        pane.session.term.lock().selection_to_string().filter(|t| !t.is_empty())
    }

    fn export_session(&mut self, shared: &mut Shared) {
        let Some(tab) = self.active_tab() else { return };
        let Some(pane) = tab.focused_pane() else { return };
        let text = termview::all_text(&pane.session) + "\n";
        let name = tab.name();
        self.export_text(shared, &name, text, "Export Text As", "The text couldn't be saved");
    }

    /// Export Selected Text As (⇧⌘S), as in Terminal.app: the selection, to a file named like Export Text As's.
    fn export_selected_text(&mut self, shared: &mut Shared) {
        let Some(text) = self.selected_text() else {
            self.dialog = Some(Dialog::Message { title: "No text is selected".into(), text: "Select the text to export first, then choose Export Selected Text As again.".into() });
            return;
        };
        let name = self.active_tab().map(|t| t.name()).unwrap_or_default();
        let text = if text.ends_with('\n') { text } else { text + "\n" };
        self.export_text(shared, &name, text, "Export Selected Text As", "The selected text couldn't be saved");
    }

    fn export_text(&mut self, shared: &mut Shared, tab_name: &str, text: String, title: &str, failed: &str) {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let name = format!("{tab_name} {stamp}.txt");
        let path = shared.chosen_file.take().map(|p| if p.is_dir() { p.join(&name) } else { p }).or_else(|| {
            rfd::FileDialog::new().set_file_name(&name).set_title(title).add_filter("Text", &["txt"]).save_file()
        });
        if let Some(path) = path {
            // What a terminal showed can hold secrets: the file is readable only by this account, made new.
            let written = match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => ht_core::paths::create_private_file(&path).and_then(|mut f| {
                    use std::io::Write;
                    f.write_all(text.as_bytes())
                }),
            };
            match written {
                Ok(()) => shared.last_export = Some(path),
                Err(e) => self.dialog = Some(Dialog::Message { title: failed.into(), text: e.to_string() }),
            }
        }
    }

    fn restore_default_size(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let profile = self.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
        shared.settings.update(profile.as_deref(), |p| p.zoom(ht_core::profile::ZoomStep::Default));
        shared.save_settings();
        if let Some(tab) = self.active_tab_mut() {
            tab.zoom = 0.0;
        }
        let size = self.size_for_grid(ctx, shared, shared.settings.window_columns as u16, shared.settings.window_rows as u16, profile.as_deref());
        ctx.send_viewport_cmd_to(self.viewport, egui::ViewportCommand::InnerSize(size));
    }

    /// The window size that gives exactly `columns` × `rows` in one pane.
    pub fn size_for_grid(&self, ctx: &egui::Context, shared: &Shared, columns: u16, rows: u16, profile: Option<&str>) -> Vec2 {
        let look = shared.look_in(profile, self.active_tab().map(|t| t.zoom).unwrap_or(0.0));
        let cell = termview::cell_size(ctx, &look.font());
        let strip = if self.tabs.len() > 1 { TAB_STRIP_HEIGHT } else { 0.0 };
        Vec2::new(
            (columns as f32 * cell.x + termview::PAD_X + termview::PAD_RIGHT).ceil() + 1.0,
            (rows as f32 * cell.y + 2.0 * termview::PAD_Y).ceil() + TOOLBAR_HEIGHT + strip - crate::titlebar::caption_allowance()
                // Windows sizes the window in whole pixels, which can come out a fraction of a point short of the
                // last row: one point more keeps it.
                + if cfg!(windows) { 1.0 } else { 0.0 },
        )
    }

    // ---------------------------------------------------------------- drawing

    /// What goes on whether or not the window is drawn: what the shells reported, the connection and the title, and
    /// finished work from other threads. `ctx` is the first window's: nothing here reads this window's own input.
    pub fn work(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        // Events from the shells: titles, folders, exits, bells.
        let mut ended: Vec<(u64, PaneId)> = Vec::new();
        let mut bells: Vec<PaneId> = Vec::new();
        let mut clipboard_stores: Vec<(u64, String)> = Vec::new();
        for tab in &mut self.tabs {
            let id = tab.id;
            for pane in tab.drain_events(|pane, event| match event {
                crate::term::SessionEvent::Bell => bells.push(pane),
                crate::term::SessionEvent::ClipboardStore(text) => clipboard_stores.push((id, text.clone())),
                _ => {}
            }) {
                ended.push((id, pane));
            }
        }
        for (tab, text) in clipboard_stores {
            self.clipboard_store(shared, tab, text);
        }
        for pane in bells {
            self.ring_bell(shared, pane);
        }
        for (tab, pane) in ended {
            self.exited_panes.push((tab, pane, Instant::now()));
        }
        // When the shell exits, as the pane's profile says: close the pane, close it after a clean exit, or keep it
        // with a note. The exit code can come a moment after the output ends; a second without it counts as clean.
        for (tab_id, pane_id, since) in std::mem::take(&mut self.exited_panes) {
            let Some(pane) = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.pane(pane_id)) else { continue };
            let rule = shared.settings.settings_for(pane.profile.as_deref()).when_shell_exits;
            let code = pane.session.exit_code();
            if rule != ht_core::profile::ShellExit::Close && code.is_none() && since.elapsed() < Duration::from_secs(1) {
                self.exited_panes.push((tab_id, pane_id, since));
                ctx.request_repaint_after(Duration::from_millis(50));
                continue;
            }
            if rule.closes(code) {
                self.close_pane(shared, tab_id, pane_id);
                if self.tabs.is_empty() {
                    return;
                }
            } else {
                pane.session.show_note(&match code {
                    Some(c) if c != 0 => format!("[Process exited with code {c}]"),
                    _ => "[Process completed]".to_string(),
                });
            }
        }
        if self.tabs.is_empty() {
            return;
        }
        if self.title_refreshed.is_none_or(|t| t.elapsed() > Duration::from_millis(400)) {
            self.title_refreshed = Some(Instant::now());
            let host = shared.host.clone();
            let home = shared.home.clone();
            for tab in &mut self.tabs {
                track_connection(tab, shared.wake.clone());
                tab.refresh_title(&home, &host);
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        self.finish_screenshot(shared);
        self.finish_printing(ctx);
        self.run_macros(ctx);
        for tab in &mut self.tabs {
            if let Some(explorer) = tab.explorer.as_mut() {
                explorer.poll();
            }
        }
    }

    pub fn ui(&mut self, root: &mut egui::Ui, shared: &mut Shared) {
        let ctx = &root.ctx().clone();
        let chrome = Chrome::of(shared.dark);
        self.focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.focused {
            self.focused_at = Some(Instant::now());
        }
        crate::titlebar::frame_edges(ctx, self.viewport, true, &chrome);

        if self.pending_new_tab {
            self.pending_new_tab = false;
            self.new_tab(ctx, shared, None, None);
        }
        if self.tabs.is_empty() {
            return;
        }
        self.handle_shortcuts(ctx, shared);
        if self.tabs.is_empty() {
            return;
        }

        let mut chrome_bottom = egui::Panel::top(egui::Id::unique(("toolbar", self.id)))
            .exact_size(TOOLBAR_HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(chrome.header))
            .show(root, |ui| self.toolbar(ui, ctx, shared, &chrome))
            .response
            .rect;
        if self.tabs.len() > 1 && !self.multiexec {
            let toolbar_bottom = chrome_bottom.bottom() - 0.5;
            root.painter().hline(chrome_bottom.x_range(), toolbar_bottom, egui::Stroke::new(1.0, chrome.bar_border));
            chrome_bottom = egui::Panel::top(egui::Id::unique(("tabs", self.id)))
                .exact_size(TAB_STRIP_HEIGHT)
                .show_separator_line(false)
                // A shade darker than the title bar above it, so the tabs read as their own row.
                .frame(egui::Frame::new().fill(chrome.tab_strip))
                .show(root, |ui| self.tab_strip(ui, ctx, shared, &chrome))
                .response
                .rect;
        }
        if self.multiexec {
            egui::Panel::top(egui::Id::unique(("multiexec-bar", self.id)))
                .exact_size(42.0)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(chrome.multiexec_bar).inner_margin(egui::Margin::symmetric(10, 4)))
                .show(root, |ui| self.multiexec_bar(ui, ctx, shared, &chrome));
        }
        egui::CentralPanel::no_frame().show(root, |ui| {
            if self.overview.is_some() {
                self.show_overview(ui, shared, &chrome);
            } else if self.multiexec {
                self.multiexec_grid(ui, ctx, shared, &chrome);
            } else {
                self.content(ui, ctx, shared, &chrome);
            }
        });
        // A hairline under the title area (the toolbar, or the tab strip under it), so it reads as a finished title
        // bar apart from the content, in light as in dark.
        let y = chrome_bottom.bottom() - 0.5;
        root.painter().hline(chrome_bottom.x_range(), y, egui::Stroke::new(1.0, chrome.bar_border));
        self.dialogs(ctx, shared, &chrome);
        self.sheets(ctx, shared, &chrome);
        // Get Info windows, each its own window.
        self.infos.retain_mut(|info| info.show(ctx, shared, &chrome));
        // The inspector follows the current tab's focused terminal.
        if let Some(mut inspector) = self.inspector.take() {
            inspector.groups = self.active_tab().map(|t| crate::inspector_ui::groups(t, shared)).unwrap_or_default();
            if inspector.show(ctx, &chrome) {
                self.inspector = Some(inspector);
            }
        }
    }

    fn ring_bell(&mut self, shared: &Shared, pane_id: PaneId) {
        use ht_core::profile::Bell;
        let Some(pane) = self.tabs.iter_mut().find_map(|t| t.pane_mut(pane_id)) else { return };
        let bell = shared.settings.settings_for(pane.profile.as_deref()).bell;
        if matches!(bell, Bell::Audible | Bell::Both) && beep() {
            pane.ui.rings += 1;
        }
        if matches!(bell, Bell::Visual | Bell::Both) {
            // At most twice a second; with Reduce Motion a softer flash that fades over half a second.
            let now = Instant::now();
            if pane.ui.flash_started.is_none_or(|started| now >= started + Duration::from_millis(500)) {
                pane.ui.flash_gentle = crate::motion::reduce();
                let length = if pane.ui.flash_gentle { 500 } else { 250 };
                pane.ui.flash_started = Some(now);
                pane.ui.flash_until = Some(now + Duration::from_millis(length));
                pane.ui.flashes += 1;
            }
        }
    }

    /// Copies the focused terminal's lines in view, or its whole session with the scrollback, as one picture.
    fn take_screenshot(&mut self, ctx: &egui::Context, shared: &mut Shared, span: crate::picture::Span) {
        let Some(tab) = self.active_tab() else { return };
        let Some(pane) = tab.focused_pane() else { return };
        let look = shared.look_in(pane.profile.as_deref(), tab.zoom);
        let prepared = crate::picture::prepare(ctx, &pane.session, &look, span);
        let (send, receive) = std::sync::mpsc::channel();
        let wake = shared.wake.clone();
        std::thread::spawn(move || {
            let image = prepared.render();
            let [w, h] = image.resolution();
            let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
            let _ = send.send((w, h, bytes));
            wake();
        });
        self.screenshot = Some(receive);
    }

    /// Prints the focused terminal's whole session; its pages are drawn on a thread of their own.
    fn print(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        if self.printing.is_some() {
            return;
        }
        let Some(tab) = self.active_tab() else { return };
        let Some(pane) = tab.focused_pane() else { return };
        let look = shared.look_in(pane.profile.as_deref(), tab.zoom);
        let title = tab.name();
        let job = crate::print::prepare(ctx, &pane.session, &look, &title);
        // A test copy prints to the file it was given, through the same system calls, without the panel.
        let to = shared.chosen_file.take().map_or(crate::print::To::Panel, crate::print::To::File);
        self.printed_pages = None;
        self.notice = Some(("Preparing to print…".into(), Instant::now()));
        self.printing = Some((crate::print::start(job, to.clone(), shared.wake.clone()), title, to));
    }

    /// Shows the system's print panel once the pages are ready (the Mac), or how the job went.
    fn finish_printing(&mut self, ctx: &egui::Context) {
        use crate::print::Outcome;
        let Some((receive, ..)) = &self.printing else { return };
        let outcome = match receive.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Outcome::Failed("The pages couldn't be drawn.".into()),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
        };
        let Some((_, title, to)) = self.printing.take() else { return };
        self.notice = None;
        let failed = match outcome {
            Outcome::Pdf { data, pages } => {
                #[cfg(target_os = "macos")]
                let shown = crate::print::show_panel(&data, &title, &to);
                #[cfg(not(target_os = "macos"))]
                let shown: Result<(), String> = {
                    let _ = (data, title, to);
                    Ok(())
                };
                self.printed_pages = shown.is_ok().then_some(pages);
                shown.err()
            }
            Outcome::Done { pages } => {
                self.printed_pages = Some(pages);
                None
            }
            Outcome::Canceled => None,
            Outcome::Failed(why) => Some(why),
        };
        if let Some(why) = failed {
            self.dialog = Some(Dialog::Message { title: "The terminal couldn't be printed".into(), text: why });
        }
    }

    /// Move Tab to New Window, as in Ptyxis and MobaXterm: the tab leaves with everything running in it, and the app
    /// opens a window of the same size for it.
    fn move_tab_out(&mut self, shared: &mut Shared, index: usize) {
        if self.tabs.len() < 2 || index >= self.tabs.len() || self.moving_tab.is_some() {
            return;
        }
        let mut tab = self.tabs.remove(index);
        tab.pinned = false;
        for pane in &tab.panes {
            self.excluded.remove(&pane.id);
        }
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        self.moving_tab = Some(tab);
        self.renumber_last();
        shared.requests.push(AppRequest::MovedTab { from: self.id });
    }

    /// The only terminal tab left becomes Terminal 1 again (unless renamed).
    pub fn renumber_last(&mut self) {
        let terminals: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| t.is_terminal()).map(|(i, _)| i).collect();
        if terminals.len() == 1 && self.tabs[terminals[0]].custom_name.is_none() {
            self.tabs[terminals[0]].number = 1;
        }
    }

    /// The Read-Only badge at a pane's top right corner (under the find bar while it's open); true when it was clicked.
    fn read_only_badge(ui: &mut egui::Ui, pane_rect: Rect, id: PaneId, below_find: bool, chrome: &Chrome) -> bool {
        let hint = "Read-only\nWhat you type, paste or drop doesn't reach this terminal's program. Click to turn it off.";
        Window::badge(ui, pane_rect, id, if below_find { 48.0 } else { 0.0 }, (widgets::LOCK_GLYPH, chrome.text), "Read-only", hint, "terminal.readOnly", chrome)
    }

    /// The badge of a terminal whose typing is being recorded, or that a macro is playing into; clicked, it stops.
    fn macro_badge(ui: &mut egui::Ui, pane_rect: Rect, id: PaneId, below: f32, playing: Option<&str>, chrome: &Chrome) -> bool {
        match playing {
            Some(name) => {
                let hint = "Playing a macro\nIts text is being typed here, with its pauses. Click, or press Esc, to stop it.";
                Window::badge(ui, pane_rect, id, below, (icons::PLAY, chrome.accent), &format!("Playing “{name}”"), hint, "terminal.playing", chrome)
            }
            None => {
                let hint = "Recording a macro\nWhat you type, paste and send here is kept, passwords too. Click to stop and name it.";
                Window::badge(ui, pane_rect, id, below, (icons::RECORD, chrome.danger), "Recording", hint, "terminal.recording", chrome)
            }
        }
    }

    /// A small pill at the pane's upper right corner, `below` points further down; true when clicked.
    #[allow(clippy::too_many_arguments, reason = "each says one thing about the badge")]
    fn badge(ui: &mut egui::Ui, pane_rect: Rect, id: PaneId, below: f32, glyph: (&str, Color32), text: &str, hint: &str, name: &str, chrome: &Chrome) -> bool {
        let text = if text.chars().count() > 40 { format!("{}…”", text.chars().take(38).collect::<String>()) } else { text.to_string() };
        let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(11.0), chrome.text);
        let size = Vec2::new(galley.size().x + 34.0, 20.0);
        let rect = Rect::from_min_size(egui::pos2(pane_rect.right() - size.x - 18.0, pane_rect.top() + 8.0 + below), size);
        let response = ui.interact(rect, egui::Id::unique((name.to_string(), id)), Sense::click());
        widgets::describe(ui, &response, hint);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
        widgets::identify(ui, &response, name);
        let painter = ui.painter();
        painter.rect_filled(rect, 10.0, if response.hovered() { chrome.button_hover } else { chrome.panel });
        painter.rect_stroke(rect, 10.0, egui::Stroke::new(1.0, chrome.separator), egui::StrokeKind::Inside);
        painter.text(egui::pos2(rect.left() + 15.0, rect.center().y), egui::Align2::CENTER_CENTER, glyph.0, FontId::new(12.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), glyph.1);
        painter.galley(egui::pos2(rect.left() + 25.0, rect.center().y - galley.size().y / 2.0), galley, chrome.text);
        response.on_hover_text(hint).clicked()
    }

    /// Puts a finished screenshot on the clipboard.
    fn finish_screenshot(&mut self, shared: &mut Shared) {
        let Some(receive) = &self.screenshot else { return };
        match receive.try_recv() {
            Ok((w, h, bytes)) => {
                shared.clipboard.set_image(w, h, bytes);
                self.screenshot_done_at = Some(Instant::now());
                self.screenshot = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.screenshot = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        if self.sheet_open() {
            return;
        }
        // Esc stops a macro on its way.
        if self.playing.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.stop_playing();
        }
        if self.overview.is_some() {
            // Only what makes sense of the window itself: nothing may reach a terminal that isn't in view.
            for command in commands::shortcut_commands() {
                let window = matches!(command, Command::TabOverview | Command::NewTab | Command::NewWindow | Command::SelectTab(_) | Command::SelectLastTab
                    | Command::PreviousTab | Command::NextTab | Command::Settings | Command::Quit | Command::CloseWindow | Command::Minimize | Command::Hide
                    | Command::ToggleFullScreen | Command::KeepOnTop | Command::UndoCloseTab);
                if window && commands::shortcut(&command).is_some_and(|s| ctx.input_mut(|i| crate::shortcuts::consume(i, &s))) {
                    self.run(ctx, shared, command);
                }
            }
            return;
        }
        // The explorer's and the editor's own keys (⌘C, ⌘V, ⌘Z, ⌘S, ⌘F, …) come first.
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if tab.view == View::Explorer {
                if let Some(explorer) = tab.explorer.as_mut() {
                    explorer.shortcuts(ctx, shared);
                }
            } else if let Some(editor) = tab.editor.as_mut() {
                editor.shortcuts(ctx, shared);
            }
        }
        // egui turns ⌘C/⌘X/⌘V into Copy/Cut/Paste events; they act on the terminal unless a text field has focus.
        let text_field_focused = ctx.memory(|m| m.focused()).is_some_and(|id| ctx.data(|d| d.get_temp::<bool>(id.with("is-terminal"))).is_none())
            && ctx.egui_wants_keyboard_input();
        if !text_field_focused {
            let at_once: Vec<Command> = ctx.input_mut(|i| {
                let held = i.modifiers;
                let mut out = Vec::new();
                i.events.retain_mut(|e| match clipboard_press(e, held) {
                    Some(Press::Key(press)) => {
                        *e = press;
                        true
                    }
                    Some(Press::Run(command)) => {
                        out.push(command);
                        false
                    }
                    None => true,
                });
                out
            });
            for c in at_once {
                self.run(ctx, shared, c);
            }
        }
        for command in commands::shortcut_commands() {
            let Some(shortcut) = commands::shortcut(&command) else { continue };
            // A text field keeps its own keys (⌘↑ and ⌘↓ move its cursor, ⌘L is Cocoa's too).
            if text_field_focused && matches!(command, Command::Copy | Command::Paste | Command::SelectAll | Command::Cut | Command::PreviousMark | Command::NextMark | Command::ClearToPreviousMark) {
                continue;
            }
            if ctx.input_mut(|i| crate::shortcuts::consume(i, &shortcut)) {
                let command = match command {
                    Command::Search => Command::FindInTerminal,
                    c => c,
                };
                self.run(ctx, shared, command);
            }
        }
        // MultiExec: ⌘1–⌘9 pick a terminal by number, Esc leaves.
        if self.multiexec && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.multiexec = false;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let rect = ui.max_rect();
        // An empty part of the toolbar moves the window; a double-click there zooms it, as the title bar does.
        let background = ui.interact(rect, egui::Id::unique(("toolbar-bg", self.id)), Sense::CLICK | Sense::DRAG);
        if background.drag_started() {
            ctx.send_viewport_cmd_to(self.viewport, egui::ViewportCommand::StartDrag);
        }
        if background.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd_to(self.viewport, egui::ViewportCommand::Maximized(!max));
        }
        let connected = self.active_tab().and_then(|t| match &t.connection {
            Connection::Connected { user, host, .. } => Some(format!("{user}@{host}")),
            _ => None,
        });
        let explorer = self.active_tab().is_some_and(|t| t.view == View::Explorer);
        let mut command = None;
        let left = crate::titlebar::toolbar_left();
        let gap = 4.0;
        let y = rect.top() + 2.0;
        let at = |x: f32| Rect::from_min_size(egui::pos2(x, y), widgets::BUTTON);

        let mut left_ui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(egui::pos2(rect.left() + left, y), Vec2::new(200.0, 28.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        left_ui.spacing_mut().item_spacing.x = gap;
        if widgets::tool_button(&mut left_ui, chrome, widgets::NEW_TAB_GLYPH, "New Tab", &hint("New Tab", &Command::NewTab, "Open another local terminal in this window."), false, "toolbar.newTab").clicked() {
            command = Some(Command::NewTab);
        }
        let connect = match &connected {
            Some(target) => widgets::tool_button(&mut left_ui, chrome, icons::GLOBE, "Connection", &format!("Connected to {target}\nShow connection details, disconnect, or open a new connection ({}).", commands::shortcut_text(&Command::ConnectSsh)), true, "toolbar.connect"),
            None => widgets::tool_button(&mut left_ui, chrome, icons::GLOBE, "Connect via SSH", &hint("Connect via SSH", &Command::ConnectSsh, "Open a remote shell with a saved or new login; the explorer follows that host."), false, "toolbar.connect"),
        };
        if connect.clicked() {
            self.connect_button();
        }
        let snippets = widgets::tool_button(&mut left_ui, chrome, widgets::LOCK_GLYPH, "Snippets", "Snippets\nType a saved snippet, such as a command or a sudo password, into the terminal.", false, "toolbar.snippets");
        let popup = egui::Popup::menu(&snippets).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let popup = if std::mem::take(&mut self.open_snippets_menu) { popup.open_memory(egui::SetOpenCommand::Bool(true)) } else { popup };
        let mut chosen = None;
        popup.show(|ui| chosen = crate::logins_ui::snippets_menu(ui, shared));
        if let Some(action) = chosen {
            self.snippet_action(shared, action);
        }

        // Right side, from the right edge: Windows' caption buttons, then Main Menu, Search and the group.
        crate::titlebar::caption_buttons(ui, ctx, self.viewport, rect, chrome);
        let right = rect.right() - 10.0 - crate::titlebar::reserved_width();
        let menu_rect = Rect::from_min_size(egui::pos2(right - 22.0, y), Vec2::new(22.0, 28.0));
        let mut menu_ui = ui.new_child(egui::UiBuilder::new().max_rect(menu_rect));
        let menu_response = widgets::menu_glyph(&mut menu_ui, chrome, "Main Menu\nTabs, windows, zoom, colors, the Edit, Shell and Window menus, Settings and Quit.");
        let items = commands::main_menu(&self.menu_context(shared));
        let popup = egui::Popup::menu(&menu_response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let popup = if self.open_main_menu {
            self.open_main_menu = false;
            popup.open_memory(egui::SetOpenCommand::Bool(true))
        } else {
            popup
        };
        if let Some(inner) = popup.show(|ui| crate::menu::show_scrolling(ui, &items))
            && let Some(c) = inner.inner {
                command = Some(c);
            }

        let mut x = menu_rect.left() - gap - widgets::BUTTON.x;
        let search_hint = if explorer { commands::keys("Search (⌘F)\nFilter this folder by name.") } else { hint("Search", &Command::Search, "Find text in this tab's scrollback.") };
        let buttons: Vec<(&str, &str, String, bool, &str, Command)> = vec![
            ("Search", icons::MAGNIFYING_GLASS, search_hint, false, "toolbar.search", Command::Search),
            ("Keep on Top", icons::PUSH_PIN, hint("Keep on Top", &Command::KeepOnTop, "Keep Herb's Terminal above every other app's windows."), shared.keep_on_top, "toolbar.keepOnTop", Command::KeepOnTop),
            ("MultiExec", icons::STACK, if self.multiexec { hint("Exit MultiExec", &Command::MultiExec, "Back to one tab at a time; typing goes to the current tab only.") } else { hint("MultiExec", &Command::MultiExec, "Show every tab side by side and type into all of them at once.") }, self.multiexec, "toolbar.multiExec", Command::MultiExec),
            ("Switch Terminal / Explorer", if explorer { icons::TERMINAL_WINDOW } else { icons::FOLDER }, if explorer { "Show Terminal\nReplace the file explorer with this tab's shell.".into() } else { format!("Show File Explorer\nBrowse files on {}, or on the host this tab is connected to.", crate::explorer::local_label()) }, false, "toolbar.switchView", Command::SwitchView),
            ("Take Screenshot", if self.screenshot_done_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1200)) { icons::CHECK } else { icons::CAMERA }, commands::keys("Take Screenshot\nCopy the lines in view, or the whole session with its scrollback, to the clipboard as a picture, ready to paste."), false, "toolbar.takeScreenshot", Command::TakeScreenshot),
            ("Export Text", icons::EXPORT, hint("Export Text As", &Command::ExportSession, "Save everything in this terminal, scrollback included, to a text file."), false, "toolbar.exportSession", Command::ExportSession),
        ];
        let mut leftmost_right = x;
        for (label, icon, tip, active, id, c) in buttons {
            let r = at(x);
            let mut b = ui.new_child(egui::UiBuilder::new().max_rect(r));
            if c == Command::KeepOnTop && !commands::KEEP_ON_TOP_AVAILABLE {
                widgets::tool_button_unavailable(&mut b, chrome, icon, label, &format!("Keep on Top\n{}", commands::KEEP_ON_TOP_ELSEWHERE), id);
            } else if c == Command::TakeScreenshot {
                // A small menu: the screen in view, or the whole session.
                let button = widgets::tool_button(&mut b, chrome, icon, label, &tip, active, id);
                let popup = egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                if let Some(inner) = popup.show(|ui| crate::menu::show(ui, &commands::screenshot_items()))
                    && let Some(chosen) = inner.inner {
                        command = Some(chosen);
                    }
            } else if widgets::tool_button(&mut b, chrome, icon, label, &tip, active, id).clicked() {
                command = Some(c);
            }
            leftmost_right = x;
            x -= widgets::BUTTON.x + gap;
        }
        if self.screenshot_done_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1300)) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        // The title, centered in the whole window.
        if let Some(tab) = self.active_tab() {
            let (title, subtitle) = match &tab.editor {
                Some(editor) => (editor.name.clone(), ht_core::paths::tilde(&editor.location(), &shared.home.display().to_string())),
                None => (tab.title.title().to_string(), tab.title.subtitle().to_string()),
            };
            // Title and the grey location on one line. When the room between the button groups (with at least 10
            // points on each side) is short, the title gives way first and ends in "…", so the location still shows.
            let free_left = rect.left() + left + 3.0 * 34.0 + 10.0;
            let free_right = leftmost_right - 10.0;
            let max_w = (free_right - free_left).max(40.0);
            let bold = FontId::new(13.0, egui::FontFamily::Name(crate::fonts::UI_TITLE.into()));
            let small = FontId::proportional(11.0);
            let measure = |text: &str, font: &FontId| ui.painter().layout_no_wrap(text.to_string(), font.clone(), chrome.text).size().x;
            let gap_after = if subtitle.is_empty() { 0.0 } else { 5.0 };
            let (title_w, sub_w) = (measure(&title, &bold), if subtitle.is_empty() { 0.0 } else { measure(&subtitle, &small) });
            let (title_room, sub_room) = if title_w + gap_after + sub_w <= max_w {
                (title_w, sub_w)
            } else {
                // The location keeps up to 40% of the room; the title gets the rest.
                let sub_room = sub_w.min(max_w * 0.4);
                ((max_w - gap_after - sub_room).max(0.0), sub_room)
            };
            let elided = |text: &str, font: FontId, color: egui::Color32, room: f32| {
                let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat { font_id: font, color, valign: egui::Align::Center, ..Default::default() });
                job.wrap = egui::text::TextWrapping { max_width: room.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                ui.painter().layout_job(job)
            };
            let title_galley = elided(&title, bold, chrome.text, title_room);
            let sub_galley = (!subtitle.is_empty()).then(|| elided(&subtitle, small, chrome.secondary, sub_room));
            let total = title_galley.size().x + sub_galley.as_ref().map_or(0.0, |g| gap_after + g.size().x);
            // Centred in the window, as on the Mac; on Windows the caption buttons take the right end, so the title
            // is centred in the room between the two groups instead.
            let centre = if cfg!(target_os = "macos") { rect.center().x } else { (free_left + free_right) / 2.0 };
            let start = (centre - total / 2.0).clamp(free_left, (free_right - total).max(free_left));
            let title_end = start + title_galley.size().x;
            ui.painter().galley(egui::pos2(start, rect.center().y - title_galley.size().y / 2.0), title_galley, chrome.text);
            if let Some(g) = sub_galley {
                ui.painter().galley(egui::pos2(title_end + gap_after, rect.center().y - g.size().y / 2.0), g, chrome.secondary);
            }
            let title_rect = Rect::from_min_size(egui::pos2(start, rect.top() + 4.0), Vec2::new(total, 24.0));
            let r = ui
                .interact(title_rect, egui::Id::unique(("title", self.id)), Sense::click())
                .on_hover_text(format!("{title} {subtitle}\nDouble-click to return the window and text to their default size; right-click to make the current size the default."));
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{title} {subtitle}")));
            if r.double_clicked() {
                command = Some(Command::RestoreDefaultSize);
            }
            r.context_menu(|ui| {
                if ui.button("Restore Default Size").clicked() {
                    command = Some(Command::RestoreDefaultSize);
                    ui.close();
                }
                if ui.button("Make Current Size the Default").clicked() {
                    command = Some(Command::MakeSizeDefault);
                    ui.close();
                }
            });
        }
        if let Some(c) = command {
            self.run(ctx, shared, c);
        }
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        // Tabs sized to their names, left-aligned on the toolbar's color, each with its close box; the
        // selected one on a rounded accent-tinted tile in bold.
        let rect = ui.max_rect();
        let n = self.tabs.len();
        let mut action: Option<(usize, &str)> = None;
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        // The first tile starts 4 points in, so it doesn't touch the window's edge.
        let mut x = rect.left() + 4.0;
        let mut slots: Vec<Rect> = Vec::with_capacity(n);
        for i in 0..n {
            let selected = i == self.active;
            let name = self.tabs[i].name();
            let font = if selected { FontId::new(13.0, egui::FontFamily::Name("ui-bold".into())) } else { FontId::proportional(13.0) };
            // A title the shell set can be long: it ends in "…" at 200 points, or where the tabs run out of room.
            let room = (rect.width() / n as f32 - (6.0 + 7.5 + 10.5 + 15.5)).clamp(20.0, TAB_LABEL_MAX);
            let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), font, chrome.text);
            job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let galley = ui.painter().layout_job(job);
            // Label, 7.5 points, the 10.5-point close box, then 15.5 points to the next tab: every 100.5 points for
            // "Terminal 1", as in the original.
            let width = (6.0 + galley.size().x + 7.5 + 10.5 + 15.5).min(rect.width() / n as f32).max(60.0);
            let r = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(width, rect.height()));
            x += width;
            slots.push(r);
            let id = egui::Id::unique(("tab", self.tabs[i].id));
            let response = ui.interact(r, id, Sense::click_and_drag());
            // The tile ends 7.5 points after the close box; the rest of the slot is the gap to the next tab.
            let tile = Rect::from_min_max(r.min, egui::pos2((r.left() + 6.0 + galley.size().x + 7.5 + 10.5 + 7.5).min(r.right()), r.bottom()));
            // Every tab on a tile of its own, so each reads as a tab: the selected one accent-tinted, the others like the
            // toolbar's buttons.
            let tile = tile.shrink2(Vec2::new(0.0, 3.0));
            let fill = if selected {
                chrome.accent_fill
            } else if response.hovered() {
                chrome.button_hover
            } else {
                chrome.button_fill
            };
            ui.painter().rect_filled(tile, 5.0, fill);
            if let Some((tab_id, text)) = &mut self.renaming_inline
                && *tab_id == self.tabs[i].id {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(Vec2::new(4.0, 2.0))));
                    let edit = child.add(egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER));
                    edit.request_focus();
                    if edit.lost_focus() {
                        let accepted = ui.input(|i| !i.key_pressed(Key::Escape));
                        let (tid, t) = self.renaming_inline.take().unwrap();
                        if accepted
                            && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tid) {
                                tab.custom_name = Some(t.trim().to_string()).filter(|s| !s.is_empty());
                            }
                    }
                    continue;
                }
            let clip = ui.painter_at(r);
            clip.galley(egui::pos2(r.left() + 6.0, r.center().y - galley.size().y / 2.0), galley.clone(), chrome.text);
            let close = Rect::from_center_size(egui::pos2((r.left() + 6.0 + galley.size().x + 7.5 + 5.25).min(r.right() - 20.75), r.center().y), Vec2::splat(16.0));
            let pinned = self.tabs[i].pinned;
            let over_close = !pinned && pointer.is_some_and(|p| close.contains(p));
            if over_close {
                ui.painter().rect_filled(close, 4.0, chrome.button_hover);
            }
            if pinned {
                // A pinned tab has a pin where its close box would be, as it can't be closed from the strip: the ✕'s size and
                // colour, so it doesn't look disabled.
                ui.painter().text(close.center(), egui::Align2::CENTER_CENTER, icons::PUSH_PIN, FontId::new(13.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), chrome.text);
            } else {
                // A hairline ✕, 10.5 points across with its stroke, like the original's.
                let stroke = egui::Stroke::new(1.0, chrome.text);
                let c = close.center();
                ui.painter().line_segment([c + Vec2::new(-4.75, -4.75), c + Vec2::new(4.75, 4.75)], stroke);
                ui.painter().line_segment([c + Vec2::new(-4.75, 4.75), c + Vec2::new(4.75, -4.75)], stroke);
            }
            if response.clicked() && over_close {
                action = Some((i, "close"));
                continue;
            }
            let tab_hint = if pinned {
                format!("{name} (pinned)\nClick to show this tab; double-click to rename it. Unpin it from its right-click menu to close it here.")
            } else {
                format!("{name}\nClick to show this tab; double-click to rename it; drag to reorder.")
            };
            widgets::describe(ui, &response, &tab_hint);
            let response = response.on_hover_text(tab_hint);
            response.widget_info(|| {
                let mut info = egui::WidgetInfo::labeled(egui::Role::Tab, true, &name);
                info.selected = Some(selected);
                info
            });
            widgets::identify(ui, &response, &format!("tabStrip.tab.{}", i + 1));
            widgets::mark_selected(ui, &response, selected);
            if response.clicked() {
                action = Some((i, "select"));
            }
            if response.double_clicked() {
                action = Some((i, "rename"));
            }
            if response.middle_clicked() && !pinned {
                action = Some((i, "close"));
            }
            if response.drag_started() {
                self.dragging_tab = Some(i);
            }
            response.context_menu(|ui| {
                if ui.button("Rename Tab…").clicked() {
                    action = Some((i, "rename"));
                    ui.close();
                }
                if ui.add_enabled(i > 0, egui::Button::new("Move Tab Left")).clicked() {
                    action = Some((i, "left"));
                    ui.close();
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("Move Tab Right")).clicked() {
                    action = Some((i, "right"));
                    ui.close();
                }
                if ui.add_enabled(self.tabs[i].is_terminal(), egui::Button::new("Duplicate Tab")).clicked() {
                    action = Some((i, "duplicate"));
                    ui.close();
                }
                if ui.add_enabled(n > 1, egui::Button::new("Move Tab to New Window")).clicked() {
                    action = Some((i, "move-out"));
                    ui.close();
                }
                if ui.button(if pinned { "Unpin Tab" } else { "Pin Tab" }).clicked() {
                    action = Some((i, "pin"));
                    ui.close();
                }
                ui.separator();
                if ui.button("Close Tab").clicked() {
                    action = Some((i, "close"));
                    ui.close();
                }
                if ui.add_enabled(n > 1, egui::Button::new("Close Other Tabs")).clicked() {
                    action = Some((i, "close-others"));
                    ui.close();
                }
            });
        }
        if let (Some(from), Some(p)) = (self.dragging_tab, pointer)
            && ctx.input(|i| i.pointer.primary_down())
                && let Some(over) = slots.iter().position(|r| p.x >= r.left() && p.x <= r.right())
                    && over != from {
                        action = Some((over, "drop"));
                    }
        if ctx.input(|i| i.pointer.any_released()) {
            self.dragging_tab = None;
        }
        match action {
            Some((i, "select")) => self.active = i,
            Some((i, "rename")) => {
                self.active = i;
                self.renaming_inline = Some((self.tabs[i].id, self.tabs[i].name()));
            }
            Some((i, "close")) => self.request_close_tab(shared, i),
            Some((i, "left")) => {
                self.active = i;
                self.move_tab(-1);
            }
            Some((i, "right")) => {
                self.active = i;
                self.move_tab(1);
            }
            Some((i, "duplicate")) => {
                self.active = i;
                self.duplicate_tab(ctx, shared);
            }
            Some((i, "pin")) => self.toggle_pin(i),
            Some((i, "move-out")) => self.move_tab_out(shared, i),
            Some((i, "close-others")) => {
                self.active = i;
                self.close_other_tabs(shared);
            }
            Some((to, "drop")) => {
                if let Some(from) = self.dragging_tab {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.active = to;
                    self.keep_pinned_first();
                    self.dragging_tab = Some(self.active);
                }
            }
            _ => {}
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let rect = ui.max_rect();
        if let Some(tab) = self.tabs.get_mut(self.active) {
            take_remote_folder(tab, &shared.host);
        }
        self.terminal_area = rect.size();
        let settling = self.settling;
        let window_focused = self.focused && !self.sheet_open();
        let show_badge = shared.settings.show_size_while_resizing;
        // Wayland keeps a window's position from it, so it has no inner rect: then the size the window draws at.
        let inner = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())).or_else(|| Some(ctx.content_rect().size()));
        let resizing = inner.is_some() && self.last_inner.is_some() && inner != self.last_inner;
        self.last_inner = inner;
        // A drop from another app carries no pointer position on the Mac or Windows (none is sent while it drags),
        // so it goes to the pane under the last known pointer, or else the focused one.
        let native: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        let mut drop = self.pending_drop.take();
        if !native.is_empty() {
            drop = Some(FileDrop { at: ctx.input(|i| i.pointer.latest_pos()), paths: native });
        }
        let (recording, playing) = self.macros_shown();
        let (mut stop_recording, mut stop_playing) = (false, false);
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if tab.view == View::Explorer {
            let actions = tab.explorer.as_mut().map(|e| e.ui(ui, shared, chrome)).unwrap_or_default();
            self.explorer_actions(ctx, shared, actions);
            return;
        }
        if let Some(editor) = tab.editor.as_mut() {
            let _ = editor.ui(ui, shared, chrome);
            return;
        }
        let mut rects = Vec::new();
        tab.layout.layout(rect, &mut rects);
        let multi = rects.len() > 1;
        if multi {
            ui.painter().rect_filled(rect, 0.0, chrome.separator);
        }
        let connected = tab_connection(&tab.connection);
        let local = matches!(tab.connection, Connection::Local);
        let pane_count = tab.panes.len();
        let tab_name = tab.name();
        let mut clicked = None;
        let mut find_actions: Vec<(PaneId, FindAction)> = Vec::new();
        // Done once the panes are drawn: a zoom by Ctrl+wheel, a copy on select, a paste by right-click.
        let mut zoom: Option<(PaneId, i32)> = None;
        let mut copy_selection = false;
        let mut paste_on = None;
        // Linux's primary selection, as in Ptyxis and xterm: selecting makes it, a middle-click pastes it.
        let mut primary_selection = false;
        let mut primary_paste_on = None;
        let mut open_link = None;
        let right_click_pastes = shared.settings.right_click_pastes && !ctx.input(|i| i.modifiers.shift);
        let dropped_on = drop.as_ref().and_then(|d| d.at).and_then(|at| rects.iter().find(|(_, r)| r.contains(at)).map(|(id, _)| *id));
        if let Some(d) = drop.take().filter(|d| !d.paths.is_empty()) {
            let target = dropped_on.unwrap_or(tab.focused);
            if let Some(pane) = tab.pane(target) {
                let paths: Vec<String> = d.paths.iter().map(|p| p.display().to_string()).collect();
                // A paste, as in Ptyxis: bracketed when the program asked for it, so an editor takes the paths as text.
                let mode = *pane.session.term.lock().mode();
                pane.session.send(&termview::paste_bytes(&crate::tab::quoting(local, pane).dropped(&paths), mode));
            }
        }
        let tab_zoom = tab.zoom;
        for (id, r) in rects {
            let focused_id = tab.focused;
            let Some(pane) = tab.pane_mut(id) else { continue };
            pane.last_rect = r;
            if resizing && show_badge {
                pane.ui.size_badge_until = Some(Instant::now() + Duration::from_millis(1200));
            }
            let look = shared.look_in(pane.profile.as_deref(), tab_zoom);
            pane.ui.settling = settling;
            let out = termview::show(ui, r, egui::Id::unique(("pane", id)), &mut pane.session, &look, &mut pane.ui, termview::Focus { pane: id == focused_id, window: window_focused, name: &tab_name });
            if out.zoom != 0 {
                zoom = Some((id, out.zoom));
            }
            if out.selected && shared.settings.copy_on_select {
                clicked = Some(id);
                copy_selection = true;
            }
            if cfg!(target_os = "linux") && out.selected {
                clicked = Some(id);
                primary_selection = true;
            }
            if cfg!(target_os = "linux") && out.middle_clicked {
                primary_paste_on = Some(id);
            }
            if let Some(link) = out.open_link {
                clicked = Some(id);
                open_link = Some((link, crate::tab::shows_host(local, pane)));
            }
            // A path is a link only when it's on this computer (in a local tab), looked up once per link; a file:
            // address isn't one in a host's text.
            if let Some(target) = pane.ui.link.as_ref().filter(|l| l.path.is_none()).map(|l| l.target.clone()) {
                let found = match &target {
                    Target::Path(text) if !crate::tab::shows_host(local, pane) => {
                        let folder = pane.folder().map(PathBuf::from);
                        Some(ht_core::links::resolve(text, folder.as_deref(), Some(&shared.home)))
                    }
                    Target::Path(_) => Some(None),
                    // Looking at what runs in the pane takes time, so only for an address that a host's text can't open.
                    Target::Url(url) => {
                        let refused = opening(url, true) == Opening::Refused && opening(url, crate::tab::shows_host(local, pane)) == Opening::Refused;
                        refused.then_some(None)
                    }
                };
                if let (Some(link), Some(_)) = (pane.ui.link.as_mut(), &found) {
                    link.path = found;
                    ctx.request_repaint();
                }
            }
            if let Some(resp) = &out.response {
                ctx.data_mut(|d| d.insert_temp(resp.id.with("is-terminal"), true));
                let pane_id = id;
                if right_click_pastes && resp.secondary_clicked() {
                    paste_on = Some(id);
                } else if !right_click_pastes || egui::Popup::is_id_open(ctx, egui::Popup::default_response_id(resp)) {
                    resp.context_menu(|ui| {
                        if let Some(c) = terminal_context_menu(ui, connected.as_deref(), pane_count) {
                            ctx.data_mut(|d| d.insert_temp(egui::Id::unique("pending-context"), (pane_id, format!("{c:?}"))));
                            ui.close();
                        }
                    });
                }
            }
            if out.clicked {
                clicked = Some(id);
            }
            if pane.session.read_only {
                if Window::read_only_badge(ui, r, id, pane.ui.find.is_some(), chrome) {
                    pane.session.read_only = false;
                }
                // Typing that goes nowhere sounds, as the system's alert does for a key with no effect.
                if !out.typed.is_empty() {
                    beep();
                }
            }
            // Under the find bar and the read-only badge, when they're there.
            let mut below = if pane.ui.find.is_some() { 48.0 } else { 0.0 } + if pane.session.read_only { 24.0 } else { 0.0 };
            if recording == Some(id) {
                if Window::macro_badge(ui, r, id, below, None, chrome) {
                    stop_recording = true;
                }
                below += 24.0;
            }
            if let Some((name, _)) = playing.as_ref().filter(|(_, panes)| panes.contains(&id))
                && Window::macro_badge(ui, r, id, below, Some(name), chrome)
            {
                stop_playing = true;
            }
            if multi && id == focused_id {
                // The focused pane's outline covers the dividers next to it, as the original's does.
                let ring = r.expand(1.0).intersect(rect);
                ui.painter().rect_stroke(ring, 0.0, egui::Stroke::new(1.0, chrome.accent), egui::StrokeKind::Inside);
            }
            if pane.ui.find.is_some()
                && let Some(action) = find_bar(ui, ctx, r, pane, chrome) {
                    find_actions.push((id, action));
                }
        }
        if let Some(id) = clicked.or(paste_on).or(primary_paste_on).or(zoom.map(|z| z.0)) {
            tab.focused = id;
        }
        self.stop_macros(stop_recording, stop_playing);
        self.draw_notice(ui, rect, chrome);
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        for (id, action) in find_actions {
            if let Some(pane) = tab.pane_mut(id) {
                match action {
                    FindAction::Close => {
                        pane.ui.find = None;
                        pane.session.term.lock().selection = None;
                    }
                    FindAction::Next | FindAction::Previous | FindAction::Changed => {
                        let mut state = pane.ui.find.take().unwrap();
                        if action == FindAction::Changed {
                            state.current = None;
                        }
                        termview::find(&pane.session, &mut state, action == FindAction::Previous || action == FindAction::Changed);
                        pane.ui.find = Some(state);
                    }
                }
            }
        }
        if let Some((_, steps)) = zoom {
            let command = if steps > 0 { Command::ZoomBigger } else { Command::ZoomSmaller };
            for _ in 0..steps.unsigned_abs().min(8) {
                self.run(ctx, shared, command.clone());
            }
        }
        if copy_selection && let Some(text) = self.selected_text() {
            shared.clipboard.set_text(&text);
        }
        if paste_on.is_some() {
            self.paste(shared, false);
        }
        if primary_selection && let Some(text) = self.selected_text() {
            shared.clipboard.set_primary(&text);
        }
        if primary_paste_on.is_some() {
            let text = shared.clipboard.primary();
            self.paste_checked(shared, text);
        }
        if let Some((link, from_host)) = open_link {
            self.follow_link(shared, &link, from_host);
        }
        // A command picked in a pane's right-click menu.
        if let Some((pane, name)) = ctx.data_mut(|d| d.remove_temp::<(PaneId, String)>(egui::Id::unique("pending-context"))) {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.focused = pane;
            }
            if let Some(c) = context_command(&name) {
                self.run(ctx, shared, c);
            }
        }
    }

    /// A click on a link: a file or folder found here and an everyday address open at once, any other address is
    /// asked about first, and nothing of this computer's opens from a host's text.
    pub fn follow_link(&mut self, shared: &mut Shared, link: &termview::Link, from_host: bool) {
        let target = link.shown_target();
        let opening = match (&link.target, &link.path) {
            (Target::Path(_), Some(Some(_))) if !from_host => Opening::AtOnce,
            (Target::Path(_), _) => Opening::Refused,
            (Target::Url(url), _) => opening(url, from_host),
        };
        match opening {
            Opening::AtOnce => self.open_link(shared, &target),
            Opening::Ask if self.dialog.is_none() => self.dialog = Some(Dialog::OpenLink { target }),
            Opening::Ask | Opening::Refused => {}
        }
    }

    pub fn open_link(&mut self, shared: &mut Shared, target: &str) {
        if shared.scene.is_some() {
            shared.opened.push(target.to_string());
        } else if let Err(e) = crate::explorer::open_with_default_app(target) {
            self.dialog = Some(Dialog::Message { title: "The link couldn't be opened".into(), text: e.to_string() });
        }
    }

    /// A program asked to set the clipboard (OSC 52). A tab whose programs may do so copies at once; otherwise the
    /// window asks first, and while it's asking about something else the request is turned down.
    fn clipboard_store(&mut self, shared: &mut Shared, tab: u64, text: String) {
        if self.tabs.iter().any(|t| t.id == tab && t.clipboard_allowed) {
            shared.clipboard.set_text(&text);
            return;
        }
        match &mut self.dialog {
            None => self.dialog = Some(Dialog::ClipboardWrite { tab, text }),
            // A newer request from the same tab replaces the one being asked about.
            Some(Dialog::ClipboardWrite { tab: asking, text: asked }) if *asking == tab => *asked = text,
            Some(_) => {}
        }
    }

    /// The question's preview of `text`: its first three lines, each at most 60 characters.
    pub fn clipboard_preview(text: &str) -> String {
        let mut lines: Vec<String> = text
            .lines()
            .take(3)
            .map(|l| if l.chars().count() > 60 { l.chars().take(59).collect::<String>() + "…" } else { l.to_string() })
            .collect();
        if text.lines().count() > 3 {
            lines.push("…".into());
        }
        lines.join("\n")
    }

    /// Answers the clipboard question: "allow", "always" (this tab from now on) or anything else to turn it down.
    pub fn answer_clipboard(&mut self, shared: &mut Shared, tab: u64, text: &str, answer: &str) {
        if answer == "always"
            && let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab)
        {
            t.clipboard_allowed = true;
        }
        if matches!(answer, "allow" | "always") {
            shared.clipboard.set_text(text);
        }
    }

    /// The notice at the bottom of the terminal: shown for a second and a half, then fading out over a quarter of a
    /// second (at once with Reduce Motion).
    fn draw_notice(&mut self, ui: &mut egui::Ui, rect: Rect, chrome: &Chrome) {
        const SHOWN: f32 = 1.5;
        const FADE: f32 = 0.25;
        let Some((text, at)) = &self.notice else { return };
        let age = at.elapsed().as_secs_f32();
        let fade = if crate::motion::reduce() { 0.0 } else { FADE };
        if age >= SHOWN + fade {
            self.notice = None;
            return;
        }
        let alpha = if age <= SHOWN { 1.0 } else { 1.0 - (age - SHOWN) / FADE };
        let font = FontId::proportional(13.0);
        let galley = ui.painter().layout_no_wrap(text.clone(), font, chrome.text.gamma_multiply(alpha));
        let size = galley.size() + Vec2::new(28.0, 14.0);
        let pill = Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - 18.0 - size.y / 2.0), size);
        let painter = ui.painter();
        painter.rect_filled(pill, size.y / 2.0, chrome.panel.gamma_multiply(alpha));
        painter.rect_stroke(pill, size.y / 2.0, egui::Stroke::new(1.0, chrome.separator.gamma_multiply(alpha)), egui::StrokeKind::Inside);
        painter.galley(pill.center() - galley.size() / 2.0, galley, chrome.text);
        ui.ctx().request_repaint_after(Duration::from_millis(30));
    }

    /// The tab overview in place of the terminal.
    fn show_overview(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        use crate::overview::Choice;
        let Some(mut overview) = self.overview.take() else { return };
        // The terminal gives up the keyboard meanwhile, so nothing typed reaches it.
        ui.ctx().memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        let keys = self.focused && !self.sheet_open();
        match overview.show(ui, &self.tabs, self.active, shared, chrome, keys) {
            Some(Choice::Tab(i)) => self.select(i),
            Some(Choice::Dismiss) => {}
            Some(Choice::Close(i)) => {
                self.request_close_tab(shared, i);
                if !self.tabs.is_empty() {
                    self.overview = Some(overview);
                }
            }
            None => self.overview = Some(overview),
        }
    }

    fn multiexec_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let all = self.all_panes();
        let included = all.iter().filter(|(_, p)| !self.excluded.contains(p)).count();
        let mut command = None;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.spacing_mut().button_padding = Vec2::new(10.5, 3.0);
            let big = |t: &str| {
                egui::Button::new(egui::RichText::new(t).size(13.0).family(egui::FontFamily::Name(crate::fonts::UI_MEDIUM.into())))
                    .min_size(Vec2::new(0.0, 24.0))
                    .corner_radius(6.0)
            };
            if ui.add(big("Exit MultiExec")).on_hover_text("Exit MultiExec (Esc)\nBack to one tab at a time; typing goes to the current tab only.").clicked() {
                command = Some(Command::MultiExec);
            }
            if ui.add(big("Close All")).on_hover_text("Close All\nEnd every terminal in the grid and leave MultiExec with one new terminal.").clicked() {
                self.dialog = Some(Dialog::ConfirmClose {
                    target: CloseTarget::CloseAllMultiExec,
                    message: "Close every terminal?".into(),
                    detail: "Every terminal in the grid ends, and MultiExec leaves you with one new terminal.".into(),
                });
            }
            if ui.add_enabled(!self.excluded.is_empty(), big("Include All")).on_hover_text("Include All\nSend typing to every terminal.").clicked() {
                self.excluded.clear();
            }
            if ui.add(big("Connect via SSH…")).on_hover_text("Connect via SSH\nOpen a remote shell in a new tab.").clicked() {
                command = Some(Command::ConnectSsh);
            }
            if ui.add(big("New Tab")).on_hover_text("New Tab\nOpen another local terminal; it joins the grid.").clicked() {
                command = Some(Command::NewTab);
            }
            // The message takes the room the buttons leave, on two lines when it's short of room.
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(widgets::icon_text(icons::STACK, 17.0).color(chrome.multiexec));
                // The text starts 9 points after the icon (x 36) and wraps at 178 points, as in the original.
                ui.add_space(9.0);
                let height = ui.available_height();
                ui.allocate_ui_with_layout(Vec2::new(178.0, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_max_width(178.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("MultiExec: typing goes to {included} of {} terminals", all.len()))
                                .family(egui::FontFamily::Name(crate::fonts::UI_TITLE.into()))
                                .color(chrome.text),
                        )
                        .wrap(),
                    );
                });
            });
        });
        if let Some(c) = command {
            self.run(ctx, shared, c);
        }
    }

    fn multiexec_grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, chrome.panel);
        self.terminal_area = rect.size();
        let all = self.all_panes();
        if all.is_empty() {
            return;
        }
        let n = all.len();
        let cols = (n as f32).sqrt().ceil() as usize;
        let rows = n.div_ceil(cols);
        let margin = 6.0;
        let inner = rect.shrink(margin);
        let gap = 6.0;
        let cell = Vec2::new((inner.width() - gap * (cols - 1) as f32) / cols as f32, (inner.height() - gap * (rows - 1) as f32) / rows as f32);
        let footer_h = 26.0;
        // ⌘1–⌘9 pick a terminal by its number.
        for i in 0..n.min(9) {
            let key = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9][i];
            if ctx.input_mut(|inp| inp.consume_key(egui::Modifiers::COMMAND, key)) {
                self.multiexec_active = Some(all[i].1);
            }
        }
        if self.multiexec_active.is_none_or(|a| !all.iter().any(|(_, p)| *p == a)) {
            self.multiexec_active = Some(all[0].1);
        }
        let active = self.multiexec_active;
        let sheet = self.sheet_open();
        let (recording, playing) = self.macros_shown();
        let (mut stop_recording, mut stop_playing) = (false, false);
        let mut typed: Vec<(PaneId, Vec<u8>)> = Vec::new();
        let mut clicked = None;
        for (k, (tab_index, pane_id)) in all.iter().enumerate() {
            let r = Rect::from_min_size(inner.min + Vec2::new((k % cols) as f32 * (cell.x + gap), (k / cols) as f32 * (cell.y + gap)), cell);
            let footer = Rect::from_min_max(egui::pos2(r.left(), r.bottom() - footer_h), r.max);
            let tab = &mut self.tabs[*tab_index];
            let tab_name = match &tab.connection {
                Connection::Connected { user, host, .. } => format!("{user}@{host}"),
                _ => tab.title.title().to_string(),
            };
            let pane_count = tab.panes.len();
            let pane_pos = tab.pane_order().iter().position(|p| p == pane_id).unwrap_or(0);
            let label = if pane_count > 1 { format!("{}. {} (pane {})", k + 1, tab_name, pane_pos + 1) } else { format!("{}. {}", k + 1, tab_name) };
            let is_included = !self.excluded.contains(pane_id);
            ui.painter().rect_filled(footer, 0.0, chrome.panel);
            let mut included = is_included;
            let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(footer.shrink2(Vec2::new(8.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let check = foot
                .add(crate::widgets::Check::without_text(&mut included))
                .on_hover_text(format!("Include {label}\nWhat you type goes to every included terminal."));
            check.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, included, &label));
            foot.label(widgets::icon_text(icons::TERMINAL_WINDOW, 13.0).color(chrome.secondary));
            foot.label(egui::RichText::new(label.clone()).size(11.0).color(chrome.text));
            if check.changed() {
                if included {
                    self.excluded.remove(pane_id);
                } else {
                    self.excluded.insert(*pane_id);
                }
            }
            let body = Rect::from_min_max(r.min + Vec2::splat(1.0), egui::pos2(r.right() - 1.0, footer.top()));
            let tab_zoom = tab.zoom;
            let Some(pane) = tab.pane_mut(*pane_id) else { continue };
            let look = shared.look_in(pane.profile.as_deref(), tab_zoom);
            let is_active = active == Some(*pane_id);
            let out = termview::show(ui, body, egui::Id::unique(("me-pane", *pane_id)), &mut pane.session, &look, &mut pane.ui, termview::Focus { pane: is_active, window: self.focused && !sheet, name: &tab_name });
            if pane.session.read_only && Window::read_only_badge(ui, body, *pane_id, false, chrome) {
                pane.session.read_only = false;
            }
            let mut below = if pane.session.read_only { 24.0 } else { 0.0 };
            if recording == Some(*pane_id) {
                stop_recording |= Window::macro_badge(ui, body, *pane_id, below, None, chrome);
                below += 24.0;
            }
            if let Some((name, _)) = playing.as_ref().filter(|(_, panes)| panes.contains(pane_id)) {
                stop_playing |= Window::macro_badge(ui, body, *pane_id, below, Some(name), chrome);
            }
            let (width, color) = if is_active {
                (2.0, chrome.accent)
            } else if is_included {
                (1.0, chrome.multiexec)
            } else {
                (1.0, chrome.separator)
            };
            ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(width, color), egui::StrokeKind::Inside);
            if out.clicked {
                clicked = Some(*pane_id);
            }
            if !out.typed.is_empty() {
                typed.push((*pane_id, out.typed));
            }
        }
        if let Some(id) = clicked {
            self.multiexec_active = Some(id);
        }
        self.stop_macros(stop_recording, stop_playing);
        // Copy what was typed into the focused terminal to every other included one.
        for (source, bytes) in typed {
            if self.excluded.contains(&source) {
                continue;
            }
            for (tab_index, pane_id) in &all {
                if *pane_id != source && !self.excluded.contains(pane_id)
                    && let Some(pane) = self.tabs[*tab_index].pane(*pane_id) {
                        pane.session.send(&bytes);
                    }
            }
        }
    }

    /// Draws the window's open question or form, if there is one.
    pub fn dialogs(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        // The Administrator Password's question over Save the recorded macro? has the keyboard to itself.
        if self.snippet_prompts.is_open() {
            return;
        }
        let Some(dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let mut after: Option<AfterDialog> = None;
        let id = egui::Id::unique(("dialog", self.id));
        // Near the top of the window, under the toolbar and the tab strip, as a sheet sits.
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, TOOLBAR_HEIGHT + TAB_STRIP_HEIGHT + 16.0));
        let modal = egui::Modal::new(id).area(area).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18).fill(chrome.panel));
        let mut dialog = dialog;
        modal.show(ctx, |ui| {
            ui.set_width(360.0);
            match &mut dialog {
                Dialog::RenameTab { tab, text } => {
                    ui.label(egui::RichText::new("Rename Tab").strong().size(14.0));
                    ui.add_space(8.0);
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
                    edit.request_focus();
                    ui.add_space(10.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    button_row(ui, |ui| {
                        if ui.button("Rename").clicked() || enter {
                            let (tab, text) = (*tab, text.trim().to_string());
                            after = Some(Box::new(move |w, _| {
                                if let Some(t) = w.tabs.iter_mut().find(|t| t.id == tab) {
                                    t.custom_name = Some(text).filter(|s| !s.is_empty());
                                }
                            }));
                            keep = false;
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            keep = false;
                        }
                    });
                }
                Dialog::SaveMacro { text, error } => {
                    ui.label(egui::RichText::new(SAVE_MACRO).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label("Name it to find it in Shell ▸ Macros. It holds everything typed, passwords too, and is kept with your snippets.");
                    ui.add_space(8.0);
                    let edit = ui.add(egui::TextEdit::singleline(text).hint_text("Name").desired_width(f32::INFINITY));
                    let edit = edit.accessible_name("Name");
                    edit.request_focus();
                    if let Some(error) = error {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(error.as_str()).size(11.0).color(chrome.danger));
                    }
                    ui.add_space(10.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    button_row(ui, |ui| {
                        let save = egui::Button::new(egui::RichText::new("Save").color(egui::Color32::WHITE)).fill(chrome.accent);
                        if ui.add(save).on_hover_text(commands::keys("Save (Return)\nKeep the macro under this name.")).clicked() || enter {
                            let name = text.clone();
                            after = Some(Box::new(move |w, shared| w.save_recording(shared, name)));
                            keep = false;
                        }
                        if ui.button("Keep Recording").on_hover_text("Keep Recording (Esc)\nGo back and record more.").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            keep = false;
                        }
                        if ui.button("Discard").on_hover_text("Discard\nStop recording and keep nothing.").clicked() {
                            after = Some(Box::new(|w, _| w.discard_recording()));
                            keep = false;
                        }
                    });
                }
                Dialog::ConfirmClose { target, message, detail } => {
                    let restore_defaults = detail == "RESTORE_DEFAULTS";
                    ui.label(egui::RichText::new(message.as_str()).strong().size(14.0));
                    ui.add_space(6.0);
                    if restore_defaults {
                        ui.label("The profile's font, size, zoom, cursor, colors and transparency, and the color scheme, go back to the Basic look.");
                    } else {
                        ui.label(detail.as_str());
                    }
                    ui.add_space(12.0);
                    let confirm_title = if restore_defaults { "Restore Defaults" } else if message.contains("save") { "Don't Save" } else { "Close" };
                    button_row(ui, |ui| {
                        // Cancel is the default: Return and Esc both cancel.
                        let cancel = ui.add(egui::Button::new(egui::RichText::new("Cancel").color(egui::Color32::WHITE)).fill(chrome.accent));
                        if cancel.clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            keep = false;
                        }
                        if ui.button(confirm_title).clicked() {
                            keep = false;
                            let target = target.clone();
                            after = Some(Box::new(move |w, shared| {
                                if restore_defaults {
                                    let profile = w.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
                                    shared.settings.restore_appearance(profile.as_deref());
                                    shared.save_settings();
                                    return;
                                }
                                w.confirmed_close(shared, target)
                            }));
                        }
                    });
                }
                Dialog::About => {
                    ui.vertical_centered(|ui| {
                        crate::logins_ui::app_icon(ui);
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("Herb's Terminal").family(crate::logins_ui::bold()).color(chrome.text).size(16.0));
                        ui.label(format!("Version {}", crate::version::version()));
                        ui.label("A terminal for administrators");
                        ui.add_space(6.0);
                        ui.label("By dunkelherzmann");
                        ui.hyperlink_to("github.com/dunkelherzmann/herbs-terminal", "https://github.com/dunkelherzmann/herbs-terminal").on_hover_text("Open the project's page on GitHub.");
                        ui.add_space(10.0);
                        if ui.button("OK").on_hover_text("OK (Return or Esc)\nClose this.").clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            keep = false;
                        }
                    });
                }
                Dialog::ClipboardWrite { tab, text } => {
                    let name = self.tabs.iter().find(|t| t.id == *tab).map(|t| t.name()).unwrap_or_default();
                    ui.label(egui::RichText::new(CLIPBOARD_QUESTION).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(clipboard_detail(&name, text));
                    ui.add_space(8.0);
                    egui::Frame::new().fill(chrome.field).corner_radius(5.0).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new(Window::clipboard_preview(text)).monospace().size(12.0));
                    });
                    ui.add_space(12.0);
                    let mut answer = None;
                    button_row(ui, |ui| {
                        // Don't Allow is the default: Return and Esc both turn it down.
                        let deny = ui.add(egui::Button::new(egui::RichText::new("Don't Allow").color(egui::Color32::WHITE)).fill(chrome.accent));
                        if deny.clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            answer = Some("deny");
                        }
                        if ui.button("Allow").clicked() {
                            answer = Some("allow");
                        }
                        if ui.button("Always Allow in This Tab").clicked() {
                            answer = Some("always");
                        }
                    });
                    if let Some(answer) = answer {
                        keep = false;
                        let (tab, text) = (*tab, std::mem::take(text));
                        after = Some(Box::new(move |w, shared| w.answer_clipboard(shared, tab, &text, answer)));
                    }
                }
                Dialog::Paste { text, warning } => {
                    ui.set_width(480.0);
                    let heading = if *warning { format!("Paste {} lines?", paste_lines(text)) } else { ADVANCED_PASTE.to_string() };
                    ui.label(egui::RichText::new(heading).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(if *warning { PASTE_WARNING } else { ADVANCED_PASTE_DETAIL });
                    ui.add_space(8.0);
                    // The rows the text takes, a last empty one included, from 3 to 10; more scroll inside the
                    // field, whose border is drawn around the scrolling part so it always shows whole.
                    let rows = text.split('\n').count().clamp(3, 10);
                    let row = ui.text_style_height(&egui::TextStyle::Monospace);
                    let edit = egui::Frame::new()
                        .fill(chrome.field)
                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(4, 2))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical().max_height(rows as f32 * row).show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(text)
                                        .font(egui::TextStyle::Monospace)
                                        .frame(egui::Frame::NONE)
                                        .desired_rows(rows)
                                        .desired_width(f32::INFINITY),
                                )
                            })
                        })
                        .inner;
                    if !*warning {
                        edit.inner.request_focus();
                    }
                    ui.add_space(12.0);
                    let mut answer = None;
                    button_row(ui, |ui| {
                        // Paste is the default (⌘Return; Return makes a new line in the text), Cancel answers Esc.
                        let paste = ui.add(egui::Button::new(egui::RichText::new("Paste").color(egui::Color32::WHITE)).fill(chrome.accent))
                            .on_hover_text(commands::keys("Paste this text (⌘Return)."));
                        let submit = ui.input(|i| i.key_pressed(Key::Enter) && i.modifiers.command) || (*warning && !edit.inner.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                        if paste.clicked() || submit {
                            answer = Some(true);
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            answer = Some(false);
                        }
                    });
                    if let Some(paste) = answer {
                        keep = false;
                        let text = std::mem::take(text);
                        if paste {
                            after = Some(Box::new(move |w, _| w.type_paste(&text)));
                        }
                    }
                }
                Dialog::OpenLink { target } => {
                    ui.label(egui::RichText::new(LINK_QUESTION).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(LINK_DETAIL);
                    ui.add_space(8.0);
                    egui::Frame::new().fill(chrome.field).corner_radius(5.0).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // The whole address, so nothing of it is hidden; a very long one scrolls.
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(target.as_str()).monospace().size(12.0)).wrap());
                        });
                    });
                    ui.add_space(12.0);
                    button_row(ui, |ui| {
                        // Cancel is the default: Return and Esc both cancel.
                        let cancel = ui.add(egui::Button::new(egui::RichText::new("Cancel").color(egui::Color32::WHITE)).fill(chrome.accent));
                        if cancel.clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            keep = false;
                        }
                        if ui.button("Open").clicked() && keep {
                            keep = false;
                            let target = std::mem::take(target);
                            after = Some(Box::new(move |w, shared| w.open_link(shared, &target)));
                        }
                    });
                }
                Dialog::Message { title, text } => {
                    ui.label(egui::RichText::new(title.as_str()).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(text.as_str());
                    ui.add_space(10.0);
                    button_row(ui, |ui| {
                        if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            keep = false;
                        }
                    });
                }
            }
        });
        if keep {
            self.dialog = Some(dialog);
        }
        if let Some(f) = after {
            f(self, shared);
        }
    }

    /// Connect via SSH, the connection details, Run Command on Hosts and the Snippets menu's question.
    fn sheets(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        use crate::ssh_ui::SshAction;
        if let Some(mut sheet) = self.connect_sheet.take() {
            match sheet.show(ctx, shared, chrome) {
                Some(SshAction::Connect { endpoint, password, .. }) => self.connect(ctx, shared, endpoint, password),
                Some(SshAction::Cancel) => {}
                Some(SshAction::ManageLogins) => {
                    shared.requests.push(AppRequest::ManageLogins);
                    self.connect_sheet = Some(sheet);
                }
                _ => self.connect_sheet = Some(sheet),
            }
        }
        if let Some(mut panel) = self.details.take() {
            match panel.show(ctx, chrome) {
                Some(action) => self.details_action(ctx, shared, action),
                None => self.details = Some(panel),
            }
        }
        if let Some(mut hosts) = self.hosts.take()
            && hosts.show(ctx, shared, chrome) {
                self.hosts = Some(hosts);
            }
        use crate::logins_ui::{Outcome, Then};
        match self.snippet_prompts.show(ctx, shared, chrome) {
            Some(Outcome::Done(Then::Snippets, true)) => self.open_snippets_menu = true,
            Some(Outcome::Done(Then::SaveMacro(name), true)) => self.save_recording(shared, name),
            _ => {}
        }
    }

    /// What a button of the connection details does.
    pub fn details_action(&mut self, ctx: &egui::Context, shared: &mut Shared, action: crate::ssh_ui::SshAction) {
        use crate::ssh_ui::SshAction;
        self.details = None;
        match action {
            SshAction::Disconnect => self.run(ctx, shared, Command::Disconnect),
            SshAction::NewConnection => {
                self.new_tab(ctx, shared, None, None);
                self.connect_sheet = Some(crate::ssh_ui::ConnectDialog::new());
            }
            _ => {}
        }
    }

    /// Types bytes as the keyboard does: into the focused terminal, or every included one while MultiExec is on.
    /// How the focused terminal quotes words (see [`Tab::quoting`]).
    pub fn quoting(&self) -> ht_core::quote::Shell {
        self.active_tab()
            .and_then(|t| t.focused_pane().map(|p| t.quoting(p)))
            .unwrap_or(ht_core::quote::Shell::Posix)
    }

    pub fn type_text(&mut self, bytes: &[u8]) {
        for (tab_index, pane_id) in self.typing_targets() {
            if let Some(pane) = self.tabs.get(tab_index).and_then(|t| t.pane(pane_id)) {
                pane.session.send(bytes);
            }
        }
    }

    /// Logs in to `endpoint` in the focused terminal when it's a local shell with nothing running, otherwise in a
    /// new tab: the shell runs a private launcher (it deletes itself) that starts the system ssh as the master of a
    /// shared connection. A saved password reaches ssh only through the askpass helper's one-time token.
    pub fn connect(&mut self, ctx: &egui::Context, shared: &mut Shared, endpoint: ht_core::ssh::Endpoint, password: Option<String>) {
        let idle = self.active_tab().is_some_and(|t| {
            t.is_terminal() && matches!(t.connection, Connection::Local) && t.focused_pane().is_some_and(|p| !p.session.read_only && p.session.foreground().is_none())
        });
        if !idle {
            self.new_tab(ctx, shared, None, None);
        }
        let mut env: Vec<(String, String)> = Vec::new();
        if let Some(password) = password.filter(|p| !p.is_empty())
            && let Some(broker) = ht_core::askpass::Broker::shared() {
                // Windows: the explorer and transfers log in on their own with it (see ssh::side_options).
                ht_core::ssh::remember_session_password(&endpoint, &password);
                let logins = ht_core::ssh::password_logins(&endpoint);
                let token = broker.issue(&password, Some(&logins));
                env = broker.environment(&token);
            }
        let args = ht_core::ssh::master_args(&endpoint);
        let launcher = match ht_core::ssh::write_launcher(&endpoint.label(), &env, &args, ht_core::ssh::control_dir()) {
            Ok(path) => path,
            Err(e) => {
                self.dialog = Some(Dialog::Message { title: "The connection couldn't start".into(), text: e.to_string() });
                return;
            }
        };
        let wake = shared.wake.clone();
        let Some(tab) = self.active_tab_mut() else { return };
        // Only to this terminal, never broadcast by MultiExec.
        if let Some(pane) = tab.focused_pane() {
            pane.session.write(ht_core::ssh::launcher_line(&launcher).as_bytes());
        }
        tab.connection = Connection::Connecting { target: endpoint.label() };
        tab.ssh = Some(crate::connection::Tracker::start(endpoint, wake));
    }

    /// Reopens a saved tab (session restore): its panes in their folders and profiles, its name and explorer.
    pub fn open_saved_tab(&mut self, ctx: &egui::Context, shared: &mut Shared, saved: &ht_core::session::SavedTab) {
        let (leaves, tree) = crate::restore::leaves(saved);
        let mut sessions = crate::restore::sessions(saved).into_iter();
        let look = shared.look_in(saved.profile.as_deref(), saved.zoom);
        let size = grid_for(ctx, &look.font(), self.terminal_area);
        let mut panes = Vec::new();
        let mut ids = Vec::new();
        for (folder, profile) in &leaves {
            let profile = profile.clone().or_else(|| saved.profile.clone());
            let folder = Some(folder.clone()).filter(|f| !f.is_empty() && std::path::Path::new(f).is_dir());
            let kept = sessions.next().flatten();
            let mut launch = self.launch_for(shared, folder, profile.as_deref(), size, kept.as_deref());
            launch.restored = kept.as_deref().filter(|_| shared.settings.restore_session).and_then(crate::restore::scrollback);
            let id = shared.id();
            match start_pane(id, launch, profile, shared.wake.clone()) {
                Ok(p) => {
                    type_startup_command(shared, &p);
                    ids.push(id);
                    panes.push(p);
                }
                Err(e) => {
                    self.dialog = Some(Dialog::Message { title: "The shell couldn't start".into(), text: e.to_string() });
                    return;
                }
            }
        }
        fn build(node: &ht_core::session::SavedPane, ids: &mut std::slice::Iter<'_, PaneId>) -> Node {
            match node {
                ht_core::session::SavedPane::Pane { .. } => Node::Leaf(*ids.next().unwrap_or(&0)),
                ht_core::session::SavedPane::Split { axis, children } => Node::Split {
                    side_by_side: *axis == ht_core::session::Axis::Horizontal,
                    children: children.iter().map(|c| build(c, ids)).collect(),
                },
            }
        }
        let layout = match &tree {
            Some(t) => build(t, &mut ids.iter()),
            None => Node::Leaf(ids[0]),
        };
        let first = ids[0];
        let explorer_folder = Some(saved.explorer_folder.clone()).filter(|f| !f.is_empty()).unwrap_or_else(|| saved.folder.clone());
        let show_explorer = crate::restore::shows_explorer(saved);
        let tab = Tab {
            id: shared.id(),
            number: self.next_number(),
            custom_name: saved.name.clone(),
            panes,
            layout,
            focused: first,
            view: if show_explorer { View::Explorer } else { View::Terminal },
            connection: Connection::Local,
            title: TitleState::new(&shared.user, &shared.host),
            explorer: show_explorer.then(|| crate::explorer::Explorer::new(explorer_folder)),
            editor: None,
            ssh: None,
            clipboard_allowed: false,
            zoom: if crate::tab::ZOOM_PER_TAB { saved.zoom } else { 0.0 },
            pinned: saved.pinned,
            followed: None,
            following: None,
        };
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// Runs what a confirmed question asked for (the test bridge's answer).
    pub fn confirm(&mut self, shared: &mut Shared, target: CloseTarget) {
        self.confirmed_close(shared, target);
    }

    fn confirmed_close(&mut self, shared: &mut Shared, target: CloseTarget) {
        match target {
            CloseTarget::Tab(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.remove_tab(shared, i);
                }
            }
            CloseTarget::Pane(tab, pane) => self.close_pane(shared, tab, pane),
            CloseTarget::OtherTabs(keep) => {
                while let Some(i) = self.tabs.iter().position(|t| t.id != keep && !t.pinned) {
                    self.remove_tab(shared, i);
                }
                self.active = self.tabs.iter().position(|t| t.id == keep).unwrap_or(0);
            }
            CloseTarget::Window => {
                self.closing_confirmed = true;
                shared.requests.push(AppRequest::CloseWindow(self.id));
            }
            CloseTarget::App => shared.requests.push(AppRequest::QuitConfirmed),
            CloseTarget::CloseAllMultiExec => {
                for tab in &mut self.tabs {
                    for pane in &mut tab.panes {
                        pane.session.close();
                    }
                }
                self.tabs.retain(|t| !t.is_terminal());
                self.multiexec = false;
                self.excluded.clear();
                self.pending_new_tab = true;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FindAction {
    Next,
    Previous,
    Changed,
    Close,
}

fn find_bar(ui: &mut egui::Ui, _ctx: &egui::Context, pane_rect: Rect, pane: &mut crate::tab::Pane, chrome: &Chrome) -> Option<FindAction> {
    let state = pane.ui.find.as_mut()?;
    // A borderless panel 8 pt from the right edge: a rounded search field with its magnifier and clear button
    // inside, framed Previous and Next, the three options and a framed Close.
    let bar = Rect::from_min_size(egui::pos2(pane_rect.right() - 528.0, pane_rect.top() + 14.0), Vec2::new(520.0, 36.0));
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(bar.min + Vec2::new(x, y), Vec2::new(w, h));
    let (panel, field_fill, edge) = if chrome.dark {
        (egui::Color32::from_gray(0x1c), egui::Color32::from_gray(0x17), egui::Color32::from_gray(0x29))
    } else {
        (egui::Color32::from_gray(0xf0), egui::Color32::WHITE, egui::Color32::from_gray(0xcf))
    };
    let painter = ui.painter().clone();
    let pointer = ui.input(|i| i.pointer.hover_pos());
    // The panel takes the clicks that miss its controls, so they don't reach the terminal.
    let _ = ui.interact(bar, egui::Id::unique(("find-bar", pane.id)), Sense::click());
    painter.rect_filled(bar, 8.0, panel);
    let mut action = None;

    let field = at(7.0, 5.0, 305.0, 26.0);
    painter.rect_filled(field, 13.0, field_fill);
    painter.rect_stroke(field, 13.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    painter.text(egui::pos2(field.left() + 14.0, field.center().y), egui::Align2::CENTER_CENTER, icons::MAGNIFYING_GLASS, FontId::new(15.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), chrome.secondary);
    // Two points lower than the box's middle by egui's metrics, which centres the text as the Mac draws it.
    let text_rect = Rect::from_min_max(egui::pos2(field.left() + 25.0, field.top() + 5.0), egui::pos2(field.right() - 26.0, field.bottom() - 1.0));
    let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let edit = text_ui.add(egui::TextEdit::singleline(&mut state.query).hint_text("Find").frame(egui::Frame::NONE).margin(Vec2::ZERO).desired_width(text_rect.width()));
    edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Find in Terminal"));
    if state.focus_field {
        edit.request_focus();
        state.focus_field = false;
    }
    if edit.changed() {
        action = Some(FindAction::Changed);
    }
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let shift = ui.input(|i| i.modifiers.shift);
    if enter {
        // Return goes to the next match and Shift+Return to the previous one, as in iTerm2 and Terminal.
        action = Some(if shift { FindAction::Previous } else { FindAction::Next });
        edit.request_focus();
    }
    // The field gives up the keyboard on Esc before this runs, as it does on Return.
    if (edit.has_focus() || edit.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
        action = Some(FindAction::Close);
    }
    if !state.query.is_empty() {
        let clear = Rect::from_center_size(egui::pos2(field.right() - 13.0, field.center().y), Vec2::splat(18.0));
        let r = ui.interact(clear, egui::Id::unique(("find-clear", pane.id)), Sense::click()).on_hover_text("Clear\nEmpty the search field.");
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Clear"));
        let c = clear.center();
        painter.circle_filled(c, 6.5, if r.hovered() { chrome.text } else { chrome.secondary });
        let s = egui::Stroke::new(1.4, field_fill);
        painter.line_segment([c + Vec2::new(-2.6, -2.6), c + Vec2::new(2.6, 2.6)], s);
        painter.line_segment([c + Vec2::new(-2.6, 2.6), c + Vec2::new(2.6, -2.6)], s);
        if r.clicked() {
            state.query.clear();
            state.focus_field = true;
            action = Some(FindAction::Changed);
        }
    }
    // Framed buttons with the glyph in the accent colour.
    let framed = |ui: &mut egui::Ui, rect: Rect, key: &str, icon: &str, name: &str, hint: &str| {
        let hint = crate::commands::keys(hint);
        let r = ui.interact(rect, egui::Id::unique(("find", key, pane.id)), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        widgets::identify(ui, &r, &format!("findBar.{key}"));
        widgets::describe(ui, &r, &hint);
        let r = r.on_hover_text(hint);
        if r.hovered() {
            painter.rect_filled(rect, 4.0, chrome.button_hover);
        }
        painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, icon, FontId::new(13.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), chrome.accent);
        r.clicked()
    };
    if framed(ui, at(318.0, 8.5, 20.0, 19.0), "previous", icons::CARET_UP, "Previous", "Previous (⇧Return)\nFind the match above.") {
        action = Some(FindAction::Previous);
    }
    if framed(ui, at(345.0, 8.5, 20.0, 19.0), "next", icons::CARET_DOWN, "Next", "Next (Return)\nFind the match below.") {
        action = Some(FindAction::Next);
    }
    let _ = pointer;
    for (x, on, label, key, hint) in [
        (371.0, &mut state.case_sensitive, "Aa", "matchCase", "Match Case\nUpper and lower case must match."),
        (409.0, &mut state.regex, ".*", "regularExpression", "Regular Expression\nSearch with a regular expression."),
        (440.5, &mut state.whole_word, "Word", "wholeWord", "Whole Word\nOnly whole words match."),
    ] {
        let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(12.0), chrome.text);
        let rect = at(x, 11.5, 13.0 + 5.0 + galley.size().x, 13.0);
        let r = ui.interact(rect, egui::Id::unique(("find-option", label, pane.id)), Sense::click());
        let name = hint.split('\n').next().unwrap_or(label);
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
        widgets::identify(ui, &r, &format!("findBar.{key}"));
        widgets::describe(ui, &r, hint);
        let r = r.on_hover_text(hint);
        if r.clicked() {
            *on = !*on;
            action = Some(FindAction::Changed);
        }
        widgets::paint_checkbox(&painter, Rect::from_min_size(rect.min, Vec2::splat(13.0)), *on, r.hovered(), chrome);
        painter.galley(egui::pos2(rect.left() + 18.0, rect.center().y - galley.size().y / 2.0), galley, chrome.text);
    }
    if framed(ui, at(493.0, 8.5, 19.0, 19.0), "close", icons::X, "Close", "Close (Esc)\nClose the find bar.") {
        action = Some(FindAction::Close);
    }
    action
}

/// Types a profile's startup command into a new shell (only that shell; MultiExec never copies it).
fn type_startup_command(shared: &Shared, pane: &crate::tab::Pane) {
    let command = shared.settings.settings_for(pane.profile.as_deref()).startup_command.trim().to_string();
    if !command.is_empty() {
        // Enter, as the Return key sends it (a terminal turns it into a new line for the program).
        pane.session.write(format!("{command}\r").as_bytes());
    }
}

/// The account a connected tab is logged in to (`user@host`, with `:port` when it isn't 22), or None.
pub fn tab_connection(connection: &Connection) -> Option<String> {
    match connection {
        Connection::Connected { user, host, port, .. } if *port == 22 => Some(format!("{user}@{host}")),
        Connection::Connected { user, host, port, .. } => Some(format!("{user}@{host}:{port}")),
        _ => None,
    }
}

/// The terminal's right-click menu (spec §2): returns the command picked.
pub fn terminal_context_items(connected: Option<&str>, panes: usize) -> Vec<(String, Command)> {
    use Command::*;
    let mut items = vec![
        ("Copy", Copy),
        ("Paste", Paste),
        ("Paste Escaped Text", PasteEscaped),
        ("Select All", SelectAll),
        ("Select None", SelectNone),
        ("Find…", FindInTerminal),
        ("-", Undo),
        ("Clear to Start", ClearToStart),
        ("Clear Scrollback", ClearScrollback),
        ("Reset", Reset),
        ("-", Undo),
        ("Split Vertically", SplitVertically),
        ("Split Horizontally", SplitHorizontally),
        ("Close Pane", ClosePane),
        ("New Tab", NewTab),
        ("Show File Explorer", SwitchView),
        ("-", Undo),
    ];
    // Close Pane only shows up when there's another pane to fall back on.
    if panes < 2 {
        items.retain(|(_, c)| *c != ClosePane);
    }
    let mut items: Vec<(String, Command)> = items.into_iter().map(|(t, c)| (t.to_string(), c)).collect();
    items.push(match connected {
        Some(account) => (format!("Disconnect from {account}"), Disconnect),
        None => ("Connect via SSH…".into(), ConnectSsh),
    });
    items.extend([("-", Undo), ("Bigger", ZoomBigger), ("Smaller", ZoomSmaller), ("Settings…", Settings)].map(|(t, c)| (t.to_string(), c)));
    items
}

fn terminal_context_menu(ui: &mut egui::Ui, connected: Option<&str>, panes: usize) -> Option<Command> {
    let mut picked = None;
    ui.set_min_width(200.0);
    for (title, command) in terminal_context_items(connected, panes) {
        if title == "-" {
            ui.separator();
            continue;
        }
                let button = egui::Button::new(title).shortcut_text(commands::shortcut_text(&command));
        if ui.add(button).clicked() {
            picked = Some(command);
        }
    }
    picked
}

fn context_command(debug_name: &str) -> Option<Command> {
    terminal_context_items(Some(""), 2).into_iter().chain(terminal_context_items(None, 2)).find(|(_, c)| format!("{c:?}") == debug_name).map(|(_, c)| c)
}

/// Stop Recording's question.
pub const SAVE_MACRO: &str = "Save the recorded macro?";

pub(crate) fn hint(title: &str, command: &Command, text: &str) -> String {
    let s = commands::shortcut_text(command);
    if s.is_empty() { format!("{title}\n{text}") } else { format!("{title} ({s})\n{text}") }
}

/// What a copy, cut or paste event over a terminal stands for.
enum Press {
    Key(egui::Event),
    Run(Command),
}

/// The key press behind a copy, cut or paste event: the window toolkit turns ⌘C, ⌘X and ⌘V (Ctrl+C, Ctrl+X and
/// Ctrl+V elsewhere, and Ctrl+Insert, Shift+Delete and Shift+Insert on Windows) into those. Over a terminal they're
/// keys like any other: the shortcut that has them runs, and on Linux and Windows Ctrl+C and Ctrl+X reach the
/// program. Ctrl+V still pastes there, and Ctrl+Insert copies on Windows.
fn clipboard_press(event: &egui::Event, held: egui::Modifiers) -> Option<Press> {
    let shift_only = cfg!(windows) && held.shift && !held.ctrl;
    let key = match event {
        egui::Event::Copy if insert_key_down() => return Some(Press::Run(Command::Copy)),
        egui::Event::Copy => Key::C,
        egui::Event::Cut if shift_only => Key::Delete,
        egui::Event::Cut => Key::X,
        egui::Event::Paste(_) if shift_only => Key::Insert,
        egui::Event::Paste(_) if !cfg!(target_os = "macos") => return Some(Press::Run(Command::Paste)),
        egui::Event::Paste(_) => Key::V,
        _ => return None,
    };
    // The event doesn't say what was held; a menu's Copy or a key that only copies comes without any.
    let held = if key == Key::Insert || key == Key::Delete { held } else { held | egui::Modifiers::COMMAND | if cfg!(target_os = "macos") { egui::Modifiers::MAC_CMD } else { egui::Modifiers::CTRL } };
    Some(Press::Key(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: held }))
}

/// Windows reports Ctrl+Insert and Ctrl+C as the same copy event: which key it was.
fn insert_key_down() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_INSERT};
        // SAFETY: GetKeyState reads this thread's key state and takes no pointers.
        (unsafe { GetKeyState(VK_INSERT as i32) } as u16) & 0x8000 != 0
    }
    #[cfg(not(windows))]
    false
}

/// Wraps PowerShell's prompt (the user's own, from their profile, or the stock one) so each prompt first reports
/// the current folder as OSC 9;9. It also keeps the session's own history: it's read once the first prompt waits for
/// typing (PowerShell's line editor has no history before that), without adding it to PowerShell's own file, and each command after that is added, unless it looks like it holds a secret, which
/// PowerShell's history leaves out too. The first prompt also takes this command itself out of the history, or ↑
/// would bring it up.
const POWERSHELL_PROMPT: &str = "$global:HerbsPrompt = $function:prompt; $global:HerbsHistory = $env:HERBS_SESSION_HISTORY; \
    Remove-Item Env:HERBS_SESSION_HISTORY -ErrorAction SilentlyContinue; $global:HerbsLast = -1; function global:prompt { \
    $here = $executionContext.SessionState.Path.CurrentLocation; \
    if ($here.Provider.Name -eq 'FileSystem') { [Console]::Write(\"$([char]27)]9;9;$($here.ProviderPath)$([char]27)\\\") }; \
    $last = Get-History -Count 1; $first = $global:HerbsLast -lt 0; \
    if ($first) { $global:HerbsLast = 0; if ($last) { $global:HerbsLast = $last.Id }; Clear-History -ErrorAction SilentlyContinue }; \
    if ($global:HerbsHistory) { try { \
    if ($first) { \
    $null = Register-EngineEvent -SourceIdentifier PowerShell.OnIdle -MaxTriggerCount 1 -Action { \
    $style = (Get-PSReadLineOption).HistorySaveStyle; Set-PSReadLineOption -HistorySaveStyle SaveNothing; \
    [IO.File]::ReadAllLines($global:HerbsHistory) | ForEach-Object { [Microsoft.PowerShell.PSConsoleReadLine]::AddToHistory($_) }; \
    Set-PSReadLineOption -HistorySaveStyle $style } \
    } elseif ($last -and $last.Id -ne $global:HerbsLast) { $global:HerbsLast = $last.Id; $line = $last.CommandLine; \
    if ($line -notmatch 'password|asplaintext|token|apikey|secret') { [IO.File]::AppendAllText($global:HerbsHistory, ($line -replace '\\r?\\n', ' ') + [char]10) } } \
    } catch {} }; \
    & $global:HerbsPrompt }";

fn user_shell() -> String {
    // In the Flatpak, the host's account database (the sandbox's says /bin/sh).
    if let Some(shell) = ht_core::host::login_shell() {
        return shell;
    }
    #[cfg(unix)]
    {
        // The account's login shell, from the user database (not $SHELL, which a parent may have changed).
        // SAFETY: getpwuid returns a pointer into static storage or null; we copy the string out immediately.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if !pw.is_null() && !(*pw).pw_shell.is_null() {
                let shell = std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned();
                if !shell.is_empty() {
                    return shell;
                }
            }
        }
        "/bin/zsh".into()
    }
    #[cfg(not(unix))]
    {
        // Windows PowerShell, which ships with Windows, by its fixed place (never one found on PATH).
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe")
    }
}

fn expand_tilde(path: &str, home: &Path) -> String {
    if path == "~" {
        home.display().to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest).display().to_string()
    } else {
        path.to_string()
    }
}

/// Plays the system's alert sound; false when the system has no way to.
fn beep() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            fn NSBeep();
        }
        // SAFETY: NSBeep takes no arguments and only plays the system alert sound.
        unsafe { NSBeep() };
        true
    }
    #[cfg(windows)]
    // SAFETY: MessageBeep takes a sound type and only plays the system's default sound.
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(windows_sys::Win32::UI::WindowsAndMessaging::MB_OK) != 0
    }
    #[cfg(target_os = "linux")]
    crate::bell::ring()
}

/// Follows the tab's SSH session: a typed `ssh` announces itself; the watcher reports the login and the drop; the
/// session ends when ssh is no longer running in the tab's first shell.
fn track_connection(tab: &mut Tab, wake: Arc<dyn Fn() + Send + Sync>) {
    let Some(first) = tab.first_pane() else { return };
    let shell_pid = first.session.shell_pid();
    let foreground = first.session.foreground();
    let running_ssh = foreground.as_ref().is_some_and(|(_, name)| name == "ssh");
    if tab.ssh.is_none() {
        if running_ssh
            && let Some(endpoint) = ht_core::shellint::take_announcement(ht_core::ssh::control_dir(), shell_pid) {
                tab.connection = Connection::Connecting { target: endpoint.label() };
                let mut tracker = crate::connection::Tracker::start(endpoint, wake);
                tracker.seen_ssh = true;
                tab.ssh = Some(tracker);
                return;
            }
        // Windows' shells have no ssh function to announce it: the tab reads the typed ssh's own command line.
        #[cfg(windows)]
        if running_ssh
            && let Some((pid, endpoint)) = typed_ssh(shell_pid, foreground, wake.clone()) {
                tab.connection = Connection::Connecting { target: endpoint.label() };
                let mut tracker = crate::connection::Tracker::start_typed(endpoint, pid, wake);
                tracker.seen_ssh = true;
                tab.ssh = Some(tracker);
            }
        return;
    }
    let tracker = tab.ssh.as_mut().unwrap();
    if running_ssh {
        tracker.seen_ssh = true;
        // An ssh the tab already follows (Connect's, or a typed one) is never followed a second time as typed, even
        // if the tab has gone back to this computer while it still runs.
        #[cfg(windows)]
        if let Some((pid, _)) = foreground
            && let Ok(mut typed) = TYPED_SSH.lock() {
                typed.insert(shell_pid, (pid, Some(None)));
            }
    }
    let mut ended = false;
    match tracker.poll() {
        Some(crate::connection::Status::Connected { home }) => {
            let e = &tracker.endpoint;
            tab.connection = Connection::Connected {
                user: e.user().to_string(),
                host: e.host.clone(),
                port: e.port,
                connected_at: std::time::SystemTime::now(),
                socket: Some(PathBuf::from(ht_core::ssh::control_path())),
                home: home.clone(),
            };
            let label = tracker.label();
            // The explorer starts in the remote home; a report from before the login is about this computer.
            tab.followed = Some(home.clone());
            tab.following = None;
            tab.title.set_remote(Some(&label), Some(&home));
            // The explorer follows the shell to the host.
            tab.explorer = None;
            let mut order = Vec::new();
            tab.layout.leaves(&mut order);
            if let Some(first) = tab.panes.iter_mut().find(|p| order.first() == Some(&p.id)) {
                first.reported_dir = None;
            }
        }
        Some(crate::connection::Status::Lost) => ended = true,
        None => {}
    }
    // ssh has ended in the shell (exit, a failed login, a dropped link): back to this computer.
    let gone = !running_ssh && (tracker.seen_ssh || tracker.started.elapsed() > Duration::from_secs(20));
    if ended || gone {
        if let Connection::Connecting { target } = &tab.connection
            && !tracker.connected
            && !tracker.typed {
                tab.connection = Connection::Failed { target: target.clone(), reason: "The login didn't complete.".into() };
            }
        ht_core::ssh::forget_session_password(&tracker.endpoint);
        tab.ssh = None;
        if !matches!(tab.connection, Connection::Failed { .. }) {
            tab.connection = Connection::Local;
        }
        tab.title.set_remote(None, None);
        tab.explorer = None;
        if tab.view == View::Explorer {
            tab.view = View::Terminal;
        }
    }
}

/// Each tab shell's newest ssh on Windows (by the shell's id): its id, and where it goes once `ssh -G` has answered
/// (`Some(None)`: not followed, or already handed over).
#[cfg(windows)]
type TypedSsh = std::collections::HashMap<u32, (u32, Option<Option<ht_core::ssh::Endpoint>>)>;
#[cfg(windows)]
static TYPED_SSH: std::sync::LazyLock<std::sync::Mutex<TypedSsh>> = std::sync::LazyLock::new(Default::default);

/// An ssh the user typed in the tab's shell (`shell_pid`) on Windows, and where it goes, once: its command line is
/// read and resolved with `ssh -G` on a thread. An ssh another program started (git, scp, Connect's launcher) isn't
/// the shell's own child and is left alone.
#[cfg(windows)]
fn typed_ssh(shell_pid: u32, foreground: Option<(u32, String)>, wake: Arc<dyn Fn() + Send + Sync>) -> Option<(u32, ht_core::ssh::Endpoint)> {
    let (pid, _) = foreground?;
    let mut typed = TYPED_SSH.lock().ok()?;
    match typed.get_mut(&shell_pid) {
        Some((seen, result)) if *seen == pid => return result.as_mut()?.take().map(|endpoint| (pid, endpoint)),
        _ => {}
    }
    if crate::term::process::parent(pid) != Some(shell_pid) {
        typed.insert(shell_pid, (pid, Some(None)));
        return None;
    }
    typed.insert(shell_pid, (pid, None));
    std::thread::spawn(move || {
        let endpoint = crate::term::process::command_line(pid)
            .and_then(|argv| ht_core::shellint::typed_ssh_arguments(&argv))
            .and_then(|arguments| ht_core::shellint::resolve_typed(&arguments));
        if let Ok(mut typed) = TYPED_SSH.lock()
            && typed.get(&shell_pid).is_some_and(|(seen, _)| *seen == pid) {
                typed.insert(shell_pid, (pid, Some(endpoint)));
            }
        wake();
    });
    None
}

/// Switching a connected tab to its explorer asks the host which folder the shell is in, on a thread.
fn follow_remote_folder(tab: &mut Tab, wake: Arc<dyn Fn() + Send + Sync>) {
    let Connection::Connected { user, host, port, .. } = &tab.connection else { return };
    if tab.view != View::Explorer || tab.following.is_some() {
        return;
    }
    let endpoint = ht_core::ssh::Endpoint::new(host.clone(), *port, user.clone());
    let pid = tab.first_pane().and_then(|p| p.session.foreground()).filter(|(_, name)| name == "ssh").map(|(pid, _)| pid);
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(ht_core::remote_cwd::ask(&endpoint, pid));
        wake();
    });
    tab.following = Some(receive);
}

/// Takes the host's answer: after a `cd` since the last look, the explorer goes there. A host that can't say is
/// asked through its shell's own report (OSC 7), where it sends one.
fn take_remote_folder(tab: &mut Tab, local_host: &str) {
    let Some(receive) = &tab.following else { return };
    let answer = match receive.try_recv() {
        Ok(answer) => answer,
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
    };
    tab.following = None;
    let reported = tab.first_pane().and_then(|p| p.reported_dir.as_deref()).and_then(|r| ht_core::remote_cwd::reported(r, local_host));
    let Some(folder) = answer.or(reported) else { return };
    if !matches!(tab.connection, Connection::Connected { .. }) || tab.followed.as_deref() == Some(folder.as_str()) {
        return;
    }
    if let Some(explorer) = tab.explorer.as_mut() {
        explorer.go(&folder);
        tab.followed = Some(folder);
    }
}

/// A tab's zoom after Bigger, Smaller or Default (Linux), keeping the size within 6–72 pt.
fn tab_zoomed(zoom: f64, font_size: f64, step: ht_core::profile::ZoomStep) -> f64 {
    use ht_core::profile::{SIZE_RANGE, ZOOM_STEP, ZoomStep};
    let zoom = match step {
        ZoomStep::Bigger => zoom + ZOOM_STEP,
        ZoomStep::Smaller => zoom - ZOOM_STEP,
        ZoomStep::Default => 0.0,
    };
    zoom.clamp(SIZE_RANGE.start() - font_size, SIZE_RANGE.end() - font_size)
}
