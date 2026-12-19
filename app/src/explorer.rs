//! The file explorer of a tab (spec §5): Thunar's layout, on this computer or on the tab's SSH host over SFTP.
//!
//! Places side pane, a navigation row (back, forward, up, home, a clickable or typed location, reload, hidden files,
//! bookmark, Administrator mode, File Actions), the file list with its menus, a Find filter, a transfer strip and a
//! status line. Listing, file changes and transfers run on threads; results come back through a channel polled each
//! frame. On a host every request rides an SFTP channel opened through the tab's shared connection; a channel that
//! breaks or times out is dropped and the next request opens a fresh one. Administrator mode swaps in a root SFTP
//! session (the system `sftp-server` under sudo) for every action, here or on the host.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Align2, Color32, FontFamily, FontId, Key, Modifiers, Rect, Sense, Vec2, pos2, vec2};
use ht_core::fileops::{self, Bookmarks, EntryKind, FileChange, FileIssue, Job, OperationLog, Place, Trash};
use ht_core::naming::NewItem;
use ht_core::sftp::{self, SftpClient};
use ht_core::ssh::Endpoint;
use ht_core::textfile;
use ht_core::transfer::{self, AdminTarget, Transfer};
use parking_lot::Mutex;

use crate::editor::Editor;
use crate::icons;
use crate::info_ui::{InfoSource, InfoWindow};
use crate::theme::Chrome;
use crate::window::Shared;

const SIDE: f32 = 170.0;
const ROW: f32 = 24.0;
const NAV: f32 = 40.0;
/// The least room the path keeps in the explorer's toolbar before its buttons give way to it.
const PATH_ROOM: f32 = 150.0;
const STATUS: f32 = 22.0;
const LIGHT_ICONS: &str = "icons-light";

// MARK: Where the explorer keeps its choices

thread_local! {
    static DATA_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static FILE_CLIP: RefCell<Option<FileClip>> = const { RefCell::new(None) };
}

/// Keeps this thread's explorer and editor files (bookmarks, Show Hidden, Wrap Lines) in `dir` instead of the app's
/// data folder. Tests use it so they never read or write the user's own files.
pub fn use_data_dir(dir: PathBuf) {
    DATA_DIR.with(|d| *d.borrow_mut() = Some(dir));
}

pub(crate) fn data_dir() -> PathBuf {
    DATA_DIR.with(|d| d.borrow().clone()).unwrap_or_else(ht_core::paths::data_dir)
}

/// Choices the explorer and the editor remember between runs.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Prefs {
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default)]
    pub wrap_lines: Option<bool>,
}

impl Prefs {
    pub(crate) fn load() -> Prefs {
        std::fs::read(data_dir().join("explorer.json")).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub(crate) fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(data) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(dir.join("explorer.json"), data);
        }
    }
}

fn bookmarks_file() -> PathBuf {
    data_dir().join("bookmarks.json")
}

// MARK: SFTP channels

/// Opens a new SFTP client (through the tab's connection, or anything else that speaks SFTP).
pub type Connect = Arc<dyn Fn() -> sftp::Result<SftpClient> + Send + Sync>;

/// One SFTP channel shared by an explorer and the editors and Get Info windows it opens. Requests take turns; a
/// channel that breaks or times out is dropped and the next request opens a fresh one. Administrator mode's root
/// session can't be reopened (its password isn't kept), so it stays until Administrator mode ends.
#[derive(Clone)]
pub struct Channel {
    client: Arc<Mutex<Option<SftpClient>>>,
    connect: Connect,
    admin: bool,
}

impl Channel {
    pub fn new(connect: Connect) -> Channel {
        Channel { client: Arc::default(), connect, admin: false }
    }

    /// Administrator mode's root session.
    pub fn administrator(client: SftpClient) -> Channel {
        Channel {
            client: Arc::new(Mutex::new(Some(client))),
            connect: Arc::new(|| Err(sftp::Error::other("Administrator mode has ended. Turn it on again with the lock."))),
            admin: true,
        }
    }

    pub fn is_admin(&self) -> bool {
        self.admin
    }

    /// Runs `work` on the channel (blocking: call it on a background thread).
    pub fn with<T>(&self, work: impl FnOnce(&mut SftpClient) -> sftp::Result<T>) -> sftp::Result<T> {
        let mut guard = self.client.lock();
        if guard.is_none() {
            *guard = Some((self.connect)()?);
        }
        let Some(client) = guard.as_mut() else { return Err(sftp::Error::Closed) };
        let result = work(client);
        if let Err(error) = &result
            && !error.channel_is_fine()
            && !self.admin
        {
            *guard = None;
        }
        result
    }

    /// Runs a long transfer on a channel of its own, so listings keep working meanwhile (the root session is one
    /// channel, so there it takes its turn).
    pub fn with_own<T>(&self, work: impl FnOnce(&mut SftpClient) -> sftp::Result<T>) -> sftp::Result<T> {
        if self.admin {
            return self.with(work);
        }
        let mut client = (self.connect)()?;
        work(&mut client)
    }

    /// Ends the channel.
    pub fn stop(&self) {
        if let Some(mut client) = self.client.lock().take() {
            client.stop();
        }
    }
}

/// `ssh … -s sftp` through the tab's own connection socket; it fails rather than log in again when the master has gone.
/// On Windows, whose ssh shares no connection, a login of its own (see `ht_core::ssh::side_options`).
fn sftp_through(endpoint: &Endpoint, control_path: &str) -> std::process::Command {
    // Windows' ssh shares no connection: the channel logs in on its own (ssh::side_options).
    if cfg!(windows) {
        return ht_core::ssh::sftp_command(endpoint);
    }
    let mut args = endpoint.ssh_args_with(
        control_path,
        &["-S", control_path, "-o", "ControlMaster=no", "-o", ht_core::ssh::FAILING_PROXY, "-o", "BatchMode=yes", "-T", "-s"],
    );
    args.push("sftp".into());
    let mut command = std::process::Command::new(ht_core::ssh::ssh_program());
    ht_core::ssh::hidden(&mut command).args(args);
    command
}

// MARK: The clipboard between explorers

/// Where items live: this computer, or a host (its bookmark key).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Host {
    Local,
    Remote(String),
}

/// What Copy or Cut in an explorer put on the clipboard. Local items also go on the system clipboard as files;
/// items on a host are named there as text (`marker`), and paste into a local folder as downloads.
#[derive(Clone)]
struct FileClip {
    host: Host,
    items: Vec<String>,
    cut: bool,
    channel: Option<Channel>,
    marker: String,
}

// MARK: Listing

/// One row of the file list.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub path: String,
    /// Opens in the explorer: folders and links to folders.
    pub is_dir: bool,
    pub is_link: bool,
    /// Bytes, for files.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

fn list_local(folder: &str, hidden: bool) -> Result<Vec<Item>, String> {
    let entries = fileops::list_dir(Path::new(folder), hidden).map_err(|e| e.0)?;
    Ok(entries
        .into_iter()
        .map(|e| Item {
            size: if e.opens_as_folder { None } else { e.size },
            name: e.name,
            path: e.path.display().to_string(),
            is_dir: e.opens_as_folder,
            is_link: e.kind == EntryKind::Link,
            modified: e.modified,
        })
        .collect())
}

fn seconds(time: Option<u32>) -> Option<SystemTime> {
    time.map(|t| UNIX_EPOCH + Duration::from_secs(u64::from(t)))
}

fn list_remote(client: &mut SftpClient, folder: &str, hidden: bool) -> sftp::Result<Vec<Item>> {
    let mut items = Vec::new();
    for entry in client.list(folder)? {
        if !hidden && entry.name.starts_with('.') {
            continue;
        }
        let path = sftp::remote_join(folder, &entry.name);
        // A link lists with its own attributes; follow it, as Thunar does, so a link to a folder opens as one.
        let attrs = if entry.attrs.is_link() {
            match client.stat(&path, true) {
                Ok(target) => target,
                Err(e) if e.channel_is_fine() => entry.attrs.clone(),
                Err(e) => return Err(e),
            }
        } else {
            entry.attrs.clone()
        };
        items.push(Item {
            name: entry.name.clone(),
            path,
            is_dir: attrs.is_dir(),
            is_link: entry.attrs.is_link(),
            size: if attrs.is_dir() { None } else { attrs.size },
            modified: seconds(attrs.mtime),
        });
    }
    items.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| fileops::natural_cmp(&a.name, &b.name)));
    Ok(items)
}

/// Finder's file sizes: "41 bytes", "12 KB", "1.2 MB", "3.45 GB".
pub fn format_size(bytes: u64) -> String {
    match bytes {
        0 => "Zero KB".into(),
        1 => "1 byte".into(),
        n if n < 1000 => format!("{n} bytes"),
        n if n < 1_000_000 => format!("{} KB", (n as f64 / 1e3).round() as u64),
        n if n < 1_000_000_000 => format!("{:.1} MB", n as f64 / 1e6),
        n if n < 1_000_000_000_000 => format!("{:.2} GB", n as f64 / 1e9),
        n => format!("{:.2} TB", n as f64 / 1e12),
    }
}

// MARK: The explorer

/// What the window does for the explorer.
pub enum ExplorerAction {
    /// Show this file in an editor tab after the current tab.
    OpenEditor(Box<Editor>),
    /// Open a Get Info window.
    GetInfo(Box<InfoWindow>),
    /// Open a terminal tab in this folder on this computer.
    OpenTerminal(PathBuf),
}

enum Done {
    Listing { generation: u64, result: Result<Vec<Item>, String> },
    Change { result: Result<Outcome, String>, log: Option<OperationLog> },
    Opened(Result<Box<Editor>, String>),
    AdminNeedsPassword,
    SignedIn(Result<String, String>),
    Admin(Result<SftpClient, String>),
    Transfer { id: u64, result: Result<(), String> },
}

/// What a finished file change asks for.
#[derive(Default)]
struct Outcome {
    change: Option<(FileChange, Option<&'static str>)>,
    select: Vec<String>,
    /// Start renaming this new item in place; open it in the editor afterwards when `edit` is set.
    rename: Option<String>,
    edit: bool,
    /// Open this file in the editor.
    open: Option<String>,
    clear_cut: bool,
}

#[derive(Clone)]
enum TransferJob {
    Upload { local: PathBuf, folder: String, channel: Channel },
    Download { remote: String, folder: PathBuf, channel: Channel },
}

#[derive(Clone, Debug, PartialEq)]
enum TransferState {
    Running,
    Finished,
    Failed(String),
    Cancelled,
}

struct TransferItem {
    id: u64,
    name: String,
    upload: bool,
    route: String,
    total: Arc<AtomicU64>,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    state: TransferState,
    job: TransferJob,
    /// Where its Cancel or Retry was drawn last frame, for the test bridge.
    button: Option<Rect>,
}

struct Rename {
    original: String,
    text: String,
    edit: bool,
    focus: bool,
}

enum Alert {
    Message { title: String, text: String },
    ConfirmDelete { names: Vec<String> },
    /// New Folder, New File and Rename ask for the name: OK or Cancel.
    AskName { purpose: NamePurpose, title: String, message: String, text: String, focus: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum NamePurpose {
    Create(NewItem),
    Rename(String),
}

/// Signing the explorer in with a password, on Windows, when the tab's login was typed and the user's key or agent
/// isn't let in (Windows' ssh can't share the tab's login).
struct SignIn {
    password: String,
    checking: bool,
    error: Option<String>,
    focus: bool,
}

struct AdminPrompt {
    password: String,
    needs_password: bool,
    checking: bool,
    error: Option<String>,
    focus: bool,
}

#[derive(Default)]
struct History {
    back: Vec<String>,
    forward: Vec<String>,
}

/// Everything the menus, buttons, keys and the test bridge can ask of an explorer.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Open,
    Edit,
    OpenDefault,
    Rename,
    Info,
    Reveal,
    CopyPath,
    BookmarkSelected,
    Terminal,
    Cut,
    Copy,
    Paste,
    Delete,
    NewFolder,
    NewFile,
    SelectAll,
    Undo,
    Redo,
    Find,
    Upload,
    Download,
    Back,
    Forward,
    Up,
    Home,
    Location,
    Reload,
    Hidden,
    Bookmark,
    Admin,
}

const ACT_NAMES: &[(&str, Act)] = &[
    ("open", Act::Open),
    ("edit", Act::Edit),
    ("open-default", Act::OpenDefault),
    ("rename", Act::Rename),
    ("info", Act::Info),
    ("reveal", Act::Reveal),
    ("copy-path", Act::CopyPath),
    ("bookmark-selected", Act::BookmarkSelected),
    ("terminal", Act::Terminal),
    ("cut", Act::Cut),
    ("copy", Act::Copy),
    ("paste", Act::Paste),
    ("delete", Act::Delete),
    ("new-folder", Act::NewFolder),
    ("new-file", Act::NewFile),
    ("select-all", Act::SelectAll),
    ("undo", Act::Undo),
    ("redo", Act::Redo),
    ("find", Act::Find),
    ("upload", Act::Upload),
    ("download", Act::Download),
    ("back", Act::Back),
    ("forward", Act::Forward),
    ("up", Act::Up),
    ("home", Act::Home),
    ("location", Act::Location),
    ("reload", Act::Reload),
    ("hidden", Act::Hidden),
    ("bookmark", Act::Bookmark),
    ("admin", Act::Admin),
];

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub struct Explorer {
    folder: String,
    home: String,
    host: Host,
    /// "this Mac", or `user@host`.
    label: String,
    bookmark_key: String,
    endpoint: Option<Endpoint>,
    remote: Option<Channel>,
    admin: Option<Channel>,
    admin_prompt: Option<AdminPrompt>,
    sign_in: Option<SignIn>,
    history: History,
    items: Vec<Item>,
    loading: bool,
    error: Option<String>,
    generation: u64,
    selected: BTreeSet<String>,
    anchor: Option<usize>,
    list_focus: bool,
    show_hidden: bool,
    filter: Option<String>,
    focus_filter: bool,
    location: Option<String>,
    focus_location: bool,
    /// The path's segments as last drawn: name, folder, place on screen (the test bridge clicks them), the text shown
    /// and where its letters' ink sits (so a test can measure the text's place in its button).
    crumbs_drawn: std::cell::RefCell<Vec<Crumb>>,
    /// The "…" button for the folded folders as last drawn, and where its dots' ink sits.
    fold_drawn: std::cell::Cell<Option<(Rect, Rect)>>,
    /// Where "Open with Administrator Mode…" was last drawn, while a folder can't be listed (for the test bridge).
    admin_offer_drawn: Option<Rect>,
    clear_drawn: Option<Rect>,
    rename: Option<Rename>,
    log: OperationLog,
    working: Option<String>,
    jobs: usize,
    transfers: Vec<TransferItem>,
    next_transfer: u64,
    status: Option<String>,
    alert: Option<Alert>,
    bookmarks: Bookmarks,
    places: Vec<Place>,
    devices: Vec<Place>,
    trash: Arc<dyn Trash>,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    actions: Vec<ExplorerAction>,
    pending_select: Vec<String>,
    id: egui::Id,
}

impl Explorer {
    /// The explorer of a local tab, opened on `folder`.
    pub fn new(folder: String) -> Explorer {
        let home = ht_core::paths::home();
        let mut explorer = Explorer::empty(folder, home.display().to_string(), Host::Local, local_label(), fileops::LOCAL_HOST.into());
        explorer.places = fileops::standard_places_in(&home);
        explorer.devices = fileops::devices();
        explorer.load();
        explorer
    }

    /// The explorer of a tab connected via SSH: SFTP channels through the tab's connection socket `control_path`.
    /// An empty `home` means the explorer can't log in yet: it asks for the password first.
    pub fn new_remote(endpoint: Endpoint, control_path: String, home: String) -> Explorer {
        let key = format!("{}:{}", endpoint.label(), endpoint.port);
        let ssh = endpoint.clone();
        let connect: Connect = Arc::new(move || SftpClient::spawn(sftp_through(&ssh, &control_path), None));
        if home.is_empty() {
            let mut explorer = Explorer::empty("/".into(), "/".into(), Host::Remote(key.clone()), endpoint.label(), key);
            explorer.remote = Some(Channel::new(connect));
            explorer.endpoint = Some(endpoint);
            explorer.sign_in = Some(SignIn { password: String::new(), checking: false, error: None, focus: true });
            return explorer;
        }
        let mut explorer = Explorer::with_connector(&endpoint.label(), &key, home, connect);
        explorer.endpoint = Some(endpoint);
        explorer
    }

    /// An explorer on any SFTP server: `label` names it, `key` keeps its bookmarks apart. Administrator mode needs an
    /// SSH endpoint, so it isn't offered here.
    pub fn with_connector(label: &str, key: &str, home: String, connect: Connect) -> Explorer {
        let mut explorer = Explorer::empty(home.clone(), home, Host::Remote(key.into()), label.into(), key.into());
        explorer.remote = Some(Channel::new(connect));
        explorer.load();
        explorer
    }

    fn empty(folder: String, home: String, host: Host, label: String, bookmark_key: String) -> Explorer {
        let (tx, rx) = mpsc::channel();
        let prefs = Prefs::load();
        Explorer {
            folder: normalize(&folder),
            home,
            host,
            label,
            bookmark_key,
            endpoint: None,
            remote: None,
            admin: None,
            admin_prompt: None,
            sign_in: None,
            history: History::default(),
            items: Vec::new(),
            loading: false,
            error: None,
            generation: 0,
            selected: BTreeSet::new(),
            anchor: None,
            list_focus: false,
            show_hidden: prefs.show_hidden,
            filter: None,
            focus_filter: false,
            location: None,
            focus_location: false,
            crumbs_drawn: Default::default(),
            fold_drawn: Default::default(),
            admin_offer_drawn: None,
            clear_drawn: None,
            rename: None,
            log: OperationLog::new(),
            working: None,
            jobs: 0,
            transfers: Vec::new(),
            next_transfer: 1,
            status: None,
            alert: None,
            bookmarks: Bookmarks::load(&bookmarks_file()),
            places: Vec::new(),
            devices: Vec::new(),
            trash: Arc::new(fileops::SystemTrash),
            tx,
            rx,
            wake: None,
            actions: Vec::new(),
            pending_select: Vec::new(),
            id: egui::Id::unique(("explorer", NEXT_ID.fetch_add(1, Ordering::Relaxed))),
        }
    }

    /// Where Move to Trash sends items (tests use a Trash of their own).
    pub fn set_trash(&mut self, trash: Arc<dyn Trash>) {
        self.trash = trash;
    }

    /// The drives under Devices (tests give their own, since a test machine's drives can't be chosen).
    pub fn set_devices(&mut self, devices: Vec<Place>) {
        self.devices = devices;
    }

    /// The folder shown.
    pub fn folder(&self) -> String {
        self.folder.clone()
    }

    pub fn is_remote(&self) -> bool {
        self.host != Host::Local
    }

    pub fn is_administrator(&self) -> bool {
        self.admin.is_some()
    }

    /// Shows the Find field (⌘F).
    pub fn open_find(&mut self) {
        if self.filter.is_none() {
            self.filter = Some(String::new());
        }
        self.focus_filter = true;
    }

    /// The channel requests go through: the root session in Administrator mode, the host's otherwise; None for
    /// this computer's own files.
    fn channel(&self) -> Option<Channel> {
        self.admin.clone().or_else(|| self.remote.clone())
    }

    fn spawn(&mut self, work: impl FnOnce() -> Done + Send + 'static) {
        self.jobs += 1;
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    fn load(&mut self) {
        // Nothing can be listed before the sign-in; it loads the home folder once the password is taken.
        if self.sign_in.is_some() {
            return;
        }
        self.generation += 1;
        self.loading = true;
        let (generation, folder, hidden) = (self.generation, self.folder.clone(), self.show_hidden);
        match self.channel() {
            Some(channel) => self.spawn(move || Done::Listing {
                generation,
                result: channel.with(|c| list_remote(c, &folder, hidden)).map_err(|e| e.to_string()),
            }),
            None => self.spawn(move || Done::Listing { generation, result: list_local(&folder, hidden) }),
        }
    }

    pub fn poll(&mut self) {
        while let Ok(done) = self.rx.try_recv() {
            self.jobs = self.jobs.saturating_sub(1);
            self.handle(done);
        }
    }

    /// Waits (up to a minute) until every listing, change and transfer has finished. For tests and the bridge.
    pub fn wait_idle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.jobs > 0 && Instant::now() < deadline {
            if let Ok(done) = self.rx.recv_timeout(Duration::from_millis(50)) {
                self.jobs = self.jobs.saturating_sub(1);
                self.handle(done);
            }
        }
    }

    fn handle(&mut self, done: Done) {
        match done {
            Done::Listing { generation, result } => {
                if generation != self.generation {
                    return;
                }
                self.loading = false;
                match result {
                    Ok(items) => {
                        self.error = None;
                        let names: HashSet<&str> = items.iter().map(|i| i.name.as_str()).collect();
                        let mut keep: BTreeSet<String> = self.selected.iter().filter(|n| names.contains(n.as_str())).cloned().collect();
                        for name in self.pending_select.drain(..) {
                            if names.contains(name.as_str()) {
                                keep.insert(name);
                            }
                        }
                        self.selected = keep;
                        self.items = items;
                    }
                    Err(message) => {
                        self.items.clear();
                        self.selected.clear();
                        self.error = Some(message);
                    }
                }
            }
            Done::Change { result, log } => {
                self.working = None;
                if let Some(log) = log {
                    self.log = log;
                }
                match result {
                    Ok(outcome) => {
                        if let Some((change, title)) = outcome.change {
                            self.log.record(change, title);
                        }
                        if outcome.clear_cut {
                            FILE_CLIP.with(|c| *c.borrow_mut() = None);
                        }
                        if !outcome.select.is_empty() {
                            self.selected.clear();
                            self.pending_select = outcome.select;
                        }
                        if let Some(name) = outcome.rename {
                            self.rename = Some(Rename { original: name.clone(), text: name, edit: outcome.edit, focus: true });
                        }
                        if let Some(path) = outcome.open {
                            self.open_editor(path, false);
                        }
                    }
                    Err(message) => self.alert = Some(Alert::Message { title: "The change couldn't be made".into(), text: message }),
                }
                self.load();
            }
            Done::Opened(result) => match result {
                Ok(editor) => self.actions.push(ExplorerAction::OpenEditor(editor)),
                Err(message) => self.alert = Some(Alert::Message { title: "The file couldn't be opened".into(), text: message }),
            },
            Done::SignedIn(result) => match result {
                Ok(home) => {
                    self.sign_in = None;
                    self.home = home.clone();
                    self.folder = normalize(&home);
                    self.load();
                }
                Err(message) => {
                    if let Some(endpoint) = &self.endpoint {
                        ht_core::ssh::forget_session_password(endpoint);
                    }
                    if let Some(prompt) = &mut self.sign_in {
                        prompt.checking = false;
                        prompt.error = Some(message);
                        prompt.focus = true;
                    }
                }
            },
            Done::AdminNeedsPassword => {
                if let Some(prompt) = &mut self.admin_prompt {
                    prompt.needs_password = true;
                    prompt.checking = false;
                    prompt.focus = true;
                }
            }
            Done::Admin(result) => match result {
                Ok(client) => {
                    self.admin = Some(Channel::administrator(client));
                    self.admin_prompt = None;
                    self.load();
                }
                Err(message) => match &mut self.admin_prompt {
                    Some(prompt) if prompt.needs_password => {
                        prompt.checking = false;
                        prompt.error = Some(message);
                        prompt.focus = true;
                    }
                    _ => {
                        self.admin_prompt = None;
                        self.alert = Some(Alert::Message { title: "Administrator mode isn't available".into(), text: message });
                    }
                },
            },
            Done::Transfer { id, result } => {
                let mut reload = false;
                if let Some(item) = self.transfers.iter_mut().find(|t| t.id == id) {
                    item.state = match result {
                        _ if item.cancel.load(Ordering::SeqCst) => TransferState::Cancelled,
                        Ok(()) => TransferState::Finished,
                        Err(message) => TransferState::Failed(message),
                    };
                    reload = match &item.job {
                        TransferJob::Upload { folder, .. } => *folder == self.folder && self.host != Host::Local,
                        TransferJob::Download { folder, .. } => self.host == Host::Local && *folder == Path::new(&self.folder),
                    };
                }
                if reload {
                    self.load();
                }
            }
        }
    }

    // MARK: Moving around

    fn visit(&mut self, path: &str) {
        let path = normalize(path);
        if path != self.folder {
            let old = std::mem::replace(&mut self.folder, path);
            self.history.back.push(old);
            if self.history.back.len() > 100 {
                self.history.back.remove(0);
            }
            self.history.forward.clear();
        }
        self.entered();
    }

    fn entered(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.filter = None;
        self.rename = None;
        self.location = None;
        self.items.clear();
        self.error = None;
        self.load();
    }

    /// Opens `path`: absolute, `~`-relative or relative to the current folder (the location field's rules).
    pub fn go(&mut self, path: &str) {
        if let Some(target) = self.resolve(path) {
            self.visit(&target);
        }
    }

    fn resolve(&self, input: &str) -> Option<String> {
        let text = input.trim();
        if text.is_empty() {
            return None;
        }
        if text == "~" || text.starts_with("~/") {
            return Some(normalize(&format!("{}{}", self.home, &text[1..])));
        }
        Some(normalize(&if is_absolute(&self.host, text) { text.to_string() } else { join(&self.host, &self.folder, text) }))
    }

    // MARK: Test hooks

    /// The rows shown (after Find): name, folder or not, size.
    pub fn entries(&self) -> Vec<(String, bool, Option<u64>)> {
        self.visible().iter().map(|i| (i.name.clone(), i.is_dir, i.size)).collect()
    }

    /// Selects the rows with these names.
    pub fn select(&mut self, names: &[&str]) {
        self.selected = self.visible().iter().filter(|i| names.contains(&i.name.as_str())).map(|i| i.name.clone()).collect();
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    pub fn selection(&self) -> Vec<String> {
        self.visible().iter().filter(|i| self.selected.contains(&i.name)).map(|i| i.name.clone()).collect()
    }

    /// Selects by name for the test bridge: a folder may be named with or without its trailing `/`.
    pub fn bridge_select(&mut self, names: &[String]) {
        let wanted: Vec<&str> = names.iter().map(|n| n.trim_end_matches('/')).collect();
        self.select(&wanted);
    }

    /// What the test bridge reads off this explorer: the folder (local folders with links
    /// resolved), the rows (folders marked with `/`), the selection, the places, and the state of its controls.
    pub fn bridge_state(&mut self) -> serde_json::Value {
        self.poll();
        let path = if self.host == Host::Local {
            ht_core::paths::canonical(Path::new(&self.folder)).map(|p| p.display().to_string()).unwrap_or_else(|_| self.folder.clone())
        } else {
            self.folder.clone()
        };
        let mut places: Vec<String> = match &self.host {
            Host::Local => self.places.iter().chain(&self.devices).map(|p| p.name.clone()).collect(),
            Host::Remote(_) => vec!["Home".into(), "File System".into()],
        };
        places.extend(self.bookmarks.paths(&self.bookmark_key).iter().map(|p| {
            let name = sftp::file_name(p);
            if name.is_empty() { "/".to_string() } else { name.to_string() }
        }));
        let (undo_title, redo_title) = self.undo_titles();
        serde_json::json!({
            "path": path,
            "items": self.visible().iter().map(|i| if i.is_dir { format!("{}/", i.name) } else { i.name.clone() }).collect::<Vec<_>>(),
            "selected": self.selection(),
            "places": places,
            "hidden": self.show_hidden,
            "bookmarked": self.bookmarks.contains(&self.bookmark_key, &self.folder),
            "status": self.error.clone().or_else(|| self.working.clone()).or_else(|| self.alert_text()).unwrap_or_default(),
            "finding": self.filter.is_some(),
            "filter": self.filter.clone().unwrap_or_default(),
            "canUndo": self.log.can_undo(),
            "canRedo": self.log.can_redo(),
            "undoTitle": undo_title,
            "redoTitle": redo_title,
            "administrator": self.admin.is_some(),
            "remote": self.is_remote(),
            "loading": self.loading,
            "editingLocation": self.location.is_some(),
            "adminOffer": self.admin_offer_drawn.filter(|_| self.error.is_some()).map(|r| [r.min.x, r.min.y, r.width(), r.height()]),
            "crumbs": self.crumbs_drawn.borrow().iter().map(|(name, path, r, shown, ink, cap)| {
                serde_json::json!({"name": name, "path": path, "shown": shown, "rect": [r.min.x, r.min.y, r.width(), r.height()], "ink": [ink.min.x, ink.min.y, ink.width(), ink.height()], "cap": [cap.min.x, cap.min.y, cap.width(), cap.height()]})
            }).collect::<Vec<_>>(),
            "fold": self.fold_drawn.get().map(|(r, ink)| serde_json::json!({"rect": [r.min.x, r.min.y, r.width(), r.height()], "ink": [ink.min.x, ink.min.y, ink.width(), ink.height()]})),
            // The bridge's words: running, completed, cancelled, or "failed: why".
            "transfers": self.transfers.iter().map(|t| {
                let state = match &t.state {
                    TransferState::Running => "running".to_string(),
                    TransferState::Finished => "completed".to_string(),
                    TransferState::Cancelled => "cancelled".to_string(),
                    TransferState::Failed(m) => format!("failed: {m}"),
                };
                let rect = |r: Rect| [r.min.x, r.min.y, r.width(), r.height()];
                serde_json::json!({"name": t.name, "state": state, "button": t.button.map(rect)})
            }).collect::<Vec<_>>(),
            "clearFinished": self.clear_drawn.filter(|_| !self.transfers.is_empty()).map(|r| [r.min.x, r.min.y, r.width(), r.height()]),
        })
    }

    /// Checks (`run` false) or runs a command by its bridge name, as `run_action` does.
    pub fn bridge_command(&mut self, name: &str, run: bool, shared: &mut Shared) -> &'static str {
        let Some((_, act)) = ACT_NAMES.iter().find(|(n, _)| *n == name) else { return "missing" };
        if !self.enabled(act) {
            return "disabled";
        }
        if !run {
            return "enabled";
        }
        self.perform(act.clone(), shared);
        "ran"
    }

    /// Uploads into the folder shown, for the test bridge.
    pub fn bridge_upload(&mut self, paths: &[String]) -> bool {
        if self.channel().is_none() {
            return false;
        }
        let folder = self.folder.clone();
        self.upload(paths.iter().map(PathBuf::from).collect(), &folder);
        true
    }

    /// Downloads the selection into a local folder, for the test bridge.
    pub fn bridge_download(&mut self, into: &str) -> bool {
        if self.channel().is_none() {
            return false;
        }
        let names = self.selection();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.download(&names, PathBuf::from(into));
        true
    }

    /// The question on screen, for the test bridge: heading, buttons (the default first) and the number of fields.
    pub fn bridge_dialog(&self) -> Option<(String, Vec<String>, usize)> {
        if let Some(prompt) = &self.sign_in {
            return (!prompt.checking).then(|| (format!("Sign in to {}", self.label), vec!["Sign In".into()], 1));
        }
        if let Some(prompt) = &self.admin_prompt {
            // Only while it waits for the password (not while it checks one).
            if !prompt.needs_password || prompt.checking {
                return None;
            }
            let target = self.admin_target().map(|t| t.label()).unwrap_or_default();
            return Some((format!("Administrator Mode on {target}"), vec!["Enter Administrator Mode".into(), "Cancel".into()], 1));
        }
        match self.alert.as_ref()? {
            Alert::Message { title, .. } => Some((title.clone(), vec!["OK".into()], 0)),
            Alert::ConfirmDelete { names } => Some((delete_question(names).0, vec!["Cancel".into(), "Delete".into()], 0)),
            Alert::AskName { title, .. } => Some((title.clone(), vec!["OK".into(), "Cancel".into()], 1)),
        }
    }

    /// Answers the question on screen as its buttons do, with `fields` typed into it first. False when there is none
    /// or it has no such button.
    pub fn bridge_answer(&mut self, response: &str, fields: &[String]) -> bool {
        let response = response.to_lowercase();
        if let Some(prompt) = &mut self.sign_in {
            if prompt.checking || response != "sign in" {
                return false;
            }
            prompt.password = fields.first().cloned().unwrap_or_default();
            self.submit_sign_in();
            return true;
        }
        if self.admin_prompt.is_some() {
            return self.bridge_admin_answer(&response, fields);
        }
        match self.alert.take() {
            Some(Alert::Message { .. }) if response == "ok" => true,
            Some(Alert::ConfirmDelete { names }) if response == "cancel" || response == "delete" => {
                if response == "delete" {
                    self.delete_now(names);
                }
                true
            }
            Some(Alert::AskName { purpose, text, .. }) if response == "ok" || response == "cancel" => {
                if response == "ok" {
                    self.name_chosen(purpose, fields.first().cloned().unwrap_or(text));
                }
                true
            }
            other => {
                self.alert = other;
                false
            }
        }
    }

    fn bridge_admin_answer(&mut self, response: &str, fields: &[String]) -> bool {
        let Some(prompt) = &mut self.admin_prompt else { return false };
        if !prompt.needs_password || prompt.checking {
            return false;
        }
        match response {
            "cancel" => {
                self.admin_prompt = None;
                true
            }
            "enter administrator mode" => {
                prompt.password = fields.first().cloned().unwrap_or_default();
                self.submit_password();
                true
            }
            _ => false,
        }
    }

    /// Opens Find with this text.
    pub fn set_filter(&mut self, text: &str) {
        self.filter = Some(text.to_string());
    }

    /// The status line's text.
    pub fn status_line(&self) -> String {
        self.status_text()
    }

    /// The message shown in an alert, if any.
    pub fn alert_text(&self) -> Option<String> {
        match &self.alert {
            Some(Alert::Message { title, text }) => Some(format!("{title}\n{text}")),
            Some(Alert::ConfirmDelete { names }) => Some(delete_question(names).0),
            Some(Alert::AskName { title, .. }) => Some(title.clone()),
            None => None,
        }
    }

    /// Answers a Delete question: true deletes, false cancels.
    pub fn confirm(&mut self, yes: bool) {
        if let Some(Alert::ConfirmDelete { names }) = self.alert.take()
            && yes
        {
            self.delete_now(names);
        }
    }

    /// Renames an item in this folder (what typing a new name in place does).
    pub fn rename(&mut self, from: &str, to: &str) {
        self.rename = Some(Rename { original: from.into(), text: to.into(), edit: false, focus: false });
        self.commit_rename();
    }

    /// Uploads local files or folders into the host folder `to`.
    pub fn upload(&mut self, files: Vec<PathBuf>, to: &str) {
        let Some(channel) = self.channel() else { return };
        for local in files {
            self.start_transfer(TransferJob::Upload { local, folder: to.to_string(), channel: channel.clone() });
        }
    }

    /// Downloads items of this folder (by name) into the local folder `to`.
    pub fn download(&mut self, items: &[&str], to: PathBuf) {
        let Some(channel) = self.channel() else { return };
        for name in items {
            let remote = sftp::remote_join(&self.folder, name);
            self.start_transfer(TransferJob::Download { remote, folder: to.clone(), channel: channel.clone() });
        }
    }

    /// "Undo Rename" and "Redo Copy", as the File Actions menu names them.
    pub fn undo_titles(&self) -> (String, String) {
        (self.log.undo_title(), self.log.redo_title())
    }

    /// Runs a menu or button action by its bridge name ("copy", "paste", "new-folder", "back", …). Returns "ran",
    /// "disabled" or "missing".
    pub fn run_action(&mut self, name: &str, shared: &mut Shared) -> &'static str {
        let Some((_, act)) = ACT_NAMES.iter().find(|(n, _)| *n == name) else { return "missing" };
        if !self.enabled(act) {
            return "disabled";
        }
        self.perform(act.clone(), shared);
        "ran"
    }

    // MARK: Actions

    fn visible(&self) -> Vec<&Item> {
        let needle = self.filter.as_deref().unwrap_or("").to_lowercase();
        self.items.iter().filter(|i| needle.is_empty() || i.name.to_lowercase().contains(&needle)).collect()
    }

    fn selected_items(&self) -> Vec<Item> {
        self.visible().into_iter().filter(|i| self.selected.contains(&i.name)).cloned().collect()
    }

    fn admin_target(&self) -> Option<AdminTarget> {
        match (&self.host, &self.endpoint) {
            (Host::Local, _) if cfg!(unix) => Some(AdminTarget::Local),
            (Host::Remote(_), Some(endpoint)) => Some(AdminTarget::Remote(endpoint.clone())),
            _ => None,
        }
    }

    fn enabled(&self, act: &Act) -> bool {
        let selection = self.selected_items();
        let one = selection.len() == 1;
        let any = !selection.is_empty();
        let files = selection.iter().any(|i| !i.is_dir);
        match act {
            Act::Open | Act::Info | Act::CopyPath | Act::Cut | Act::Copy | Act::Delete => any,
            Act::Edit => files,
            Act::OpenDefault => files && self.host == Host::Local && self.admin.is_none(),
            Act::Reveal => any && self.host == Host::Local,
            Act::Rename => one,
            Act::BookmarkSelected => one && selection[0].is_dir,
            Act::Terminal => self.host == Host::Local && (selection.is_empty() || (one && selection[0].is_dir)),
            Act::Undo => self.log.can_undo() && self.working.is_none(),
            Act::Redo => self.log.can_redo() && self.working.is_none(),
            Act::Upload => self.host != Host::Local,
            Act::Download => self.host != Host::Local && any,
            Act::Back => !self.history.back.is_empty(),
            Act::Forward => !self.history.forward.is_empty(),
            Act::Up => parent(&self.host, &self.folder) != self.folder,
            Act::Admin => self.admin_target().is_some(),
            Act::Paste | Act::NewFolder | Act::NewFile | Act::SelectAll | Act::Find | Act::Home | Act::Location | Act::Reload | Act::Hidden | Act::Bookmark => true,
        }
    }

    fn perform(&mut self, act: Act, shared: &mut Shared) {
        if !self.enabled(&act) {
            return;
        }
        let selection = self.selected_items();
        match act {
            Act::Open => {
                if let Some(item) = selection.first() {
                    let item = item.clone();
                    self.open_item(&item);
                }
            }
            Act::Edit => {
                for item in selection.iter().filter(|i| !i.is_dir) {
                    self.open_editor(item.path.clone(), false);
                }
            }
            Act::OpenDefault => {
                for item in &selection {
                    if let Err(e) = open_with_default_app(Path::new(&item.path)) {
                        self.alert = Some(Alert::Message { title: "The item couldn't be opened".into(), text: e.to_string() });
                    }
                }
            }
            Act::Rename => {
                if let Some(item) = selection.first() {
                    self.alert = Some(Alert::AskName {
                        purpose: NamePurpose::Rename(item.name.clone()),
                        title: "Rename".into(),
                        message: format!("New name for “{}”:", item.name),
                        text: item.name.clone(),
                        focus: true,
                    });
                }
            }
            Act::Info => self.get_info(selection.iter().map(|i| i.name.clone()).collect()),
            Act::Reveal => {
                let paths: Vec<PathBuf> = selection.iter().map(|i| PathBuf::from(&i.path)).collect();
                if let Err(e) = reveal(&paths) {
                    self.alert = Some(Alert::Message { title: "The item couldn't be shown".into(), text: e.to_string() });
                }
            }
            Act::CopyPath => {
                let text: Vec<String> = selection.iter().map(|i| i.path.clone()).collect();
                shared.clipboard.set_text(&text.join("\n"));
                self.status = Some(if text.len() == 1 { "Copied the path.".into() } else { format!("Copied {} paths.", text.len()) });
            }
            Act::BookmarkSelected => {
                if let Some(item) = selection.first() {
                    let path = normalize(&item.path);
                    self.toggle_bookmark(&path);
                }
            }
            Act::Terminal => {
                let folder = selection.first().map(|i| i.path.clone()).unwrap_or_else(|| self.folder.clone());
                self.actions.push(ExplorerAction::OpenTerminal(PathBuf::from(folder)));
            }
            Act::Cut | Act::Copy => self.copy(selection, act == Act::Cut, shared),
            Act::Paste => self.paste(shared),
            Act::Delete => self.delete(selection.iter().map(|i| i.name.clone()).collect()),
            Act::NewFolder => self.create(NewItem::Folder),
            Act::NewFile => self.create(NewItem::File),
            Act::SelectAll => self.selected = self.visible().iter().map(|i| i.name.clone()).collect(),
            Act::Undo => self.undo(true),
            Act::Redo => self.undo(false),
            Act::Find => self.open_find(),
            Act::Upload => {
                let files = match shared.chosen_file.take() {
                    Some(file) => vec![file],
                    None => rfd::FileDialog::new().set_title("Upload to the host").pick_files().unwrap_or_default(),
                };
                let folder = self.folder.clone();
                self.upload(files, &folder);
            }
            Act::Download => {
                let folder = shared.chosen_file.take().or_else(|| rfd::FileDialog::new().set_title("Download to").set_directory(&shared.home).pick_folder());
                if let Some(folder) = folder {
                    let names: Vec<String> = selection.iter().map(|i| i.name.clone()).collect();
                    let names: Vec<&str> = names.iter().map(String::as_str).collect();
                    self.download(&names, folder);
                }
            }
            Act::Back => {
                if let Some(previous) = self.history.back.pop() {
                    let old = std::mem::replace(&mut self.folder, previous);
                    self.history.forward.push(old);
                    self.entered();
                }
            }
            Act::Forward => {
                if let Some(next) = self.history.forward.pop() {
                    let old = std::mem::replace(&mut self.folder, next);
                    self.history.back.push(old);
                    self.entered();
                }
            }
            Act::Up => {
                let parent = parent(&self.host, &self.folder);
                self.visit(&parent);
            }
            Act::Home => {
                let home = self.home.clone();
                self.visit(&home);
            }
            Act::Location => {
                self.location = Some(self.folder.clone());
                self.focus_location = true;
            }
            Act::Reload => {
                if self.host == Host::Local {
                    self.devices = fileops::devices();
                }
                self.load();
            }
            Act::Hidden => {
                self.show_hidden = !self.show_hidden;
                let mut prefs = Prefs::load();
                prefs.show_hidden = self.show_hidden;
                prefs.save();
                self.load();
            }
            Act::Bookmark => {
                let folder = self.folder.clone();
                self.toggle_bookmark(&folder);
            }
            Act::Admin => self.toggle_admin(),
        }
    }

    fn open_item(&mut self, item: &Item) {
        if item.is_dir {
            self.visit(&item.path);
        } else {
            self.open_editor(item.path.clone(), true);
        }
    }

    /// Opens a file in the editor; other files open with their own app on this computer, or explain why not.
    fn open_editor(&mut self, path: String, or_default_app: bool) {
        let local_files = self.host == Host::Local;
        match self.channel() {
            None => {
                let file = PathBuf::from(&path);
                if !textfile::is_local_text(&file) {
                    if or_default_app {
                        if let Err(e) = open_with_default_app(&file) {
                            self.alert = Some(Alert::Message { title: "The item couldn't be opened".into(), text: e.to_string() });
                        }
                    } else {
                        self.alert = Some(Alert::Message {
                            title: "The file couldn't be opened".into(),
                            text: textfile::not_text_message(&fileops::display_name(&file)),
                        });
                    }
                    return;
                }
                self.spawn(move || Done::Opened(Editor::open_local(&file).map(Box::new)));
            }
            Some(channel) => {
                let name = sftp::file_name(&path).to_string();
                if textfile::text_by_extension(&name) == Some(false) {
                    if or_default_app && local_files {
                        let _ = open_with_default_app(Path::new(&path));
                    } else {
                        self.alert = Some(Alert::Message { title: "The file couldn't be opened".into(), text: textfile::not_text_message(&name) });
                    }
                    return;
                }
                let location = self.location_of(&path);
                self.spawn(move || Done::Opened(Editor::open_remote(channel, path, location).map(Box::new)));
            }
        }
    }

    fn location_of(&self, path: &str) -> String {
        let base = match &self.host {
            Host::Local => path.to_string(),
            Host::Remote(_) => format!("{}:{}", self.label, path),
        };
        if self.admin.is_some() { format!("{base} (root)") } else { base }
    }

    fn get_info(&mut self, names: Vec<String>) {
        let source = match self.channel() {
            None => InfoSource::Local { paths: names.iter().map(|n| Path::new(&self.folder).join(n)).collect() },
            Some(channel) => InfoSource::Remote { channel, folder: self.folder.clone(), names, local_accounts: self.host == Host::Local },
        };
        self.actions.push(ExplorerAction::GetInfo(Box::new(InfoWindow::open(source))));
    }

    fn toggle_bookmark(&mut self, path: &str) {
        let file = bookmarks_file();
        let mut bookmarks = Bookmarks::load(&file);
        bookmarks.toggle(&self.bookmark_key, path);
        let _ = std::fs::create_dir_all(data_dir());
        if let Err(e) = bookmarks.save(&file) {
            self.alert = Some(Alert::Message { title: "The bookmark couldn't be saved".into(), text: e.0 });
        }
        self.bookmarks = bookmarks;
    }

    fn change(&mut self, note: &str, work: impl FnOnce() -> (Result<Outcome, String>, Option<OperationLog>) + Send + 'static) {
        self.working = Some(note.to_string());
        self.spawn(move || {
            let (result, log) = work();
            Done::Change { result, log }
        });
    }

    /// New Folder and New File: asks for the name first.
    fn create(&mut self, kind: NewItem) {
        let folder = kind == NewItem::Folder;
        let here = last_name(&self.host, &self.folder);
        self.alert = Some(Alert::AskName {
            purpose: NamePurpose::Create(kind),
            title: if folder { "New Folder" } else { "New File" }.into(),
            message: format!("Name for the new {} in {here}:", if folder { "folder" } else { "file" }),
            text: kind.untitled().to_string(),
            focus: true,
        });
    }

    /// What OK in a name question does.
    fn name_chosen(&mut self, purpose: NamePurpose, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        match purpose {
            NamePurpose::Create(kind) => self.create_named(kind, name),
            NamePurpose::Rename(original) => {
                self.rename = Some(Rename { original, text: name, edit: false, focus: false });
                self.commit_rename();
            }
        }
    }

    fn create_named(&mut self, kind: NewItem, name: String) {
        let folder = self.folder.clone();
        let edit = kind != NewItem::Folder;
        match self.channel() {
            None => self.change("Creating…", move || {
                let result = fileops::create_item(kind, Some(&name), Path::new(&folder)).map_err(|e| e.0).map(|change| {
                    let made = change.current_paths().first().map(|p| fileops::display_name(p)).unwrap_or_default();
                    let title = if kind == NewItem::Folder { "New Folder" } else { "New File" };
                    let open = edit.then(|| Path::new(&folder).join(&made).display().to_string());
                    Outcome { change: Some((change, Some(title))), select: vec![made], open, ..Outcome::default() }
                });
                (result, None)
            }),
            Some(channel) => self.change("Creating…", move || {
                let result = channel
                    .with(|c| {
                        let mut t = Transfer::new(c);
                        if kind == NewItem::Folder { t.new_folder(&name, &folder) } else { t.new_file(&name, &folder) }
                    })
                    .map_err(|e| e.to_string())
                    .map(|path| {
                        let made = sftp::file_name(&path).to_string();
                        Outcome { select: vec![made], open: edit.then(|| path.clone()), ..Outcome::default() }
                    });
                (result, None)
            }),
        }
    }

    fn commit_rename(&mut self) {
        let Some(rename) = self.rename.take() else { return };
        let name = rename.text.trim().to_string();
        let folder = self.folder.clone();
        let original = rename.original.clone();
        if name.is_empty() || name == original {
            if rename.edit {
                self.open_editor(join(&self.host, &folder, &original), false);
            }
            return;
        }
        let edit = rename.edit;
        match self.channel() {
            None => self.change("Renaming…", move || {
                let item = Path::new(&folder).join(&original);
                let result = fileops::rename_item(&item, &name).map_err(|e| e.0).map(|change| Outcome {
                    change: Some((change, Some("Rename"))),
                    select: vec![name.clone()],
                    open: edit.then(|| Path::new(&folder).join(&name).display().to_string()),
                    ..Outcome::default()
                });
                (result, None)
            }),
            Some(channel) => self.change("Renaming…", move || {
                let result = channel.with(|c| Transfer::new(c).rename(&folder, &original, &name)).map_err(|e| e.to_string()).map(|m| Outcome {
                    change: Some((FileChange::Moved(vec![fileops::Move { from: m.from.into(), to: m.to.into() }]), Some("Rename"))),
                    select: vec![name.clone()],
                    open: edit.then(|| sftp::remote_join(&folder, &name)),
                    ..Outcome::default()
                });
                (result, None)
            }),
        }
    }

    fn copy(&mut self, items: Vec<Item>, cut: bool, shared: &mut Shared) {
        let paths: Vec<String> = items.iter().map(|i| i.path.clone()).collect();
        let marker = match &self.host {
            Host::Local => {
                shared.clipboard.set_files(&paths.iter().map(PathBuf::from).collect::<Vec<_>>());
                String::new()
            }
            Host::Remote(_) => {
                let text: Vec<String> = paths.iter().map(|p| format!("{}:{}", self.label, p)).collect();
                let text = text.join("\n");
                shared.clipboard.set_text(&text);
                text
            }
        };
        let channel = if self.host == Host::Local { None } else { self.channel() };
        let count = paths.len();
        FILE_CLIP.with(|c| *c.borrow_mut() = Some(FileClip { host: self.host.clone(), items: paths, cut, channel, marker }));
        let noun = if count == 1 { "item".to_string() } else { format!("{count} items") };
        self.status = Some(if cut { format!("Cut {noun}. Paste moves it to the folder you paste in.") } else { format!("Copied {noun}.") });
    }

    fn paste(&mut self, shared: &mut Shared) {
        let clip = FILE_CLIP.with(|c| c.borrow().clone());
        let from_host = clip.clone().filter(|c| c.host != Host::Local && !c.marker.is_empty() && shared.clipboard.text() == c.marker);
        let (source, items, cut, source_channel) = match from_host {
            Some(c) => (c.host, c.items, c.cut, c.channel),
            None => {
                let files = shared.clipboard.files();
                if files.is_empty() {
                    self.status = Some("There's nothing to paste.".into());
                    return;
                }
                let items: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                let cut = clip.as_ref().is_some_and(|c| c.host == Host::Local && c.cut && c.items == items);
                (Host::Local, items, cut, None)
            }
        };
        let folder = self.folder.clone();
        if source == self.host {
            match self.channel() {
                None => {
                    let paths: Vec<PathBuf> = items.iter().map(PathBuf::from).collect();
                    self.change(if cut { "Moving…" } else { "Copying…" }, move || {
                        let job = Job::new();
                        let made = if cut { fileops::move_items(&paths, Path::new(&folder), &job) } else { fileops::copy_items(&paths, Path::new(&folder), &job) };
                        let result = made.map_err(|e| e.0).map(|change| Outcome {
                            select: change.current_paths().iter().map(|p| fileops::display_name(p)).collect(),
                            change: Some((change, None)),
                            clear_cut: cut,
                            ..Outcome::default()
                        });
                        (result, None)
                    });
                }
                Some(channel) => self.change(if cut { "Moving…" } else { "Copying…" }, move || {
                    let result = channel
                        .with(|c| {
                            let mut t = Transfer::new(c);
                            if cut {
                                let moves = t.move_into(&items, &folder)?;
                                let select = moves.iter().map(|m| sftp::file_name(&m.to).to_string()).collect();
                                let moves = moves.into_iter().map(|m| fileops::Move { from: m.from.into(), to: m.to.into() }).collect();
                                Ok(Outcome { change: Some((FileChange::Moved(moves), None)), select, clear_cut: true, ..Outcome::default() })
                            } else {
                                let made = t.copy_into(&items, &folder)?;
                                Ok(Outcome { select: made.iter().map(|p| sftp::file_name(p).to_string()).collect(), ..Outcome::default() })
                            }
                        })
                        .map_err(|e| e.to_string());
                    (result, None)
                }),
            }
        } else if source == Host::Local {
            // Files from this computer paste onto the host as uploads.
            self.upload(items.into_iter().map(PathBuf::from).collect(), &folder);
        } else if self.host == Host::Local {
            // Items copied on a host paste here as real files, downloaded now.
            let Some(channel) = source_channel else { return };
            for remote in items {
                self.start_transfer(TransferJob::Download { remote, folder: PathBuf::from(&folder), channel: channel.clone() });
            }
        } else {
            self.alert = Some(Alert::Message {
                title: "These items can't be pasted here".into(),
                text: "They were copied on another host. Download them to this computer first, then upload them here.".into(),
            });
        }
    }

    fn delete(&mut self, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        if self.channel().is_some() {
            // On a host (and as root) deleting is permanent, so it asks first.
            self.alert = Some(Alert::ConfirmDelete { names });
        } else {
            self.delete_now(names);
        }
    }

    fn delete_now(&mut self, names: Vec<String>) {
        let folder = self.folder.clone();
        match self.channel() {
            None => {
                let trash = self.trash.clone();
                let paths: Vec<PathBuf> = names.iter().map(|n| Path::new(&folder).join(n)).collect();
                self.change("Moving to Trash…", move || {
                    let result = fileops::trash_items(&paths, &*trash).map_err(|e| e.0).map(|change| Outcome { change: Some((change, None)), ..Outcome::default() });
                    (result, None)
                });
            }
            Some(channel) => {
                let as_root = channel.is_admin();
                self.change("Deleting…", move || {
                    let result = channel
                        .with(|c| {
                            let mut t = Transfer::new(c);
                            for name in &names {
                                t.remove(&sftp::remote_join(&folder, name), as_root)?;
                            }
                            Ok(Outcome::default())
                        })
                        .map_err(|e| e.to_string());
                    (result, None)
                });
            }
        }
    }

    fn undo(&mut self, undo: bool) {
        let mut log = self.log.clone();
        let note = if undo { "Undoing…" } else { "Redoing…" };
        match self.channel() {
            None => {
                let trash = self.trash.clone();
                self.change(note, move || {
                    let result = if undo { log.undo(&*trash) } else { log.redo(&*trash) };
                    (result.map(|_| Outcome::default()).map_err(|e| e.0), Some(log))
                });
            }
            Some(channel) => self.change(note, move || {
                let revert = |change: &FileChange| -> Result<FileChange, FileIssue> {
                    let FileChange::Moved(moves) = change else { return Err(FileIssue::new("This change can't be undone on the host.")) };
                    let moves: Vec<transfer::Move> =
                        moves.iter().map(|m| transfer::Move { from: m.from.display().to_string(), to: m.to.display().to_string() }).collect();
                    let back = channel.with(|c| Transfer::new(c).revert(&moves)).map_err(|e| FileIssue::new(e.to_string()))?;
                    Ok(FileChange::Moved(back.into_iter().map(|m| fileops::Move { from: m.from.into(), to: m.to.into() }).collect()))
                };
                let result = if undo { log.undo_with(revert) } else { log.redo_with(revert) };
                (result.map(|_| Outcome::default()).map_err(|e| e.0), Some(log))
            }),
        }
    }

    fn start_transfer(&mut self, job: TransferJob) {
        let id = self.next_transfer;
        self.next_transfer += 1;
        let (name, upload, route) = match &job {
            TransferJob::Upload { local, folder, .. } => {
                let name = fileops::display_name(local);
                let route = format!("{} → {}", local.display(), sftp::remote_join(folder, &name));
                (name, true, route)
            }
            TransferJob::Download { remote, folder, .. } => {
                let name = sftp::file_name(remote).to_string();
                (name.clone(), false, format!("{remote} → {}", folder.join(&name).display()))
            }
        };
        let item = TransferItem {
            id,
            name,
            upload,
            route,
            total: Arc::default(),
            done: Arc::default(),
            cancel: Arc::default(),
            state: TransferState::Running,
            job: job.clone(),
            button: None,
        };
        let (total, done, cancel) = (item.total.clone(), item.done.clone(), item.cancel.clone());
        self.transfers.push(item);
        self.spawn(move || Done::Transfer { id, result: run_transfer(&job, &total, &done, &cancel) });
    }

    fn retry(&mut self, id: u64) {
        let Some(index) = self.transfers.iter().position(|t| t.id == id && matches!(t.state, TransferState::Failed(_) | TransferState::Cancelled)) else {
            return;
        };
        let item = self.transfers.remove(index);
        self.start_transfer(item.job);
    }

    fn toggle_admin(&mut self) {
        if let Some(channel) = self.admin.take() {
            channel.stop();
            self.load();
            return;
        }
        if self.admin_prompt.is_some() {
            self.admin_prompt = None;
            return;
        }
        let Some(target) = self.admin_target() else { return };
        self.admin_prompt = Some(AdminPrompt { password: String::new(), needs_password: false, checking: true, error: None, focus: false });
        self.spawn(move || {
            if transfer::admin_needs_password(&target) {
                Done::AdminNeedsPassword
            } else {
                Done::Admin(transfer::admin_open_session(&target, None).map_err(|e| e.to_string()))
            }
        });
    }

    /// Logs the explorer in with the password typed in the Sign in bar, kept in memory for the tab's other logins
    /// (transfers, Administrator mode) until it disconnects.
    fn submit_sign_in(&mut self) {
        let Some(endpoint) = self.endpoint.clone() else { return };
        let Some(prompt) = &mut self.sign_in else { return };
        let password = std::mem::take(&mut prompt.password);
        prompt.checking = true;
        prompt.error = None;
        ht_core::ssh::remember_session_password(&endpoint, &password);
        self.spawn(move || {
            let home = SftpClient::spawn(ht_core::ssh::sftp_command(&endpoint), None).ok().and_then(|mut client| {
                let home = client.realpath(".").ok();
                client.stop();
                home
            });
            Done::SignedIn(home.ok_or_else(|| "That password wasn't accepted. Try again.".into()))
        });
    }

    fn submit_password(&mut self) {
        let Some(target) = self.admin_target() else { return };
        let Some(prompt) = &mut self.admin_prompt else { return };
        // The password goes to sudo once and is never kept.
        let password = std::mem::take(&mut prompt.password);
        prompt.checking = true;
        prompt.error = None;
        self.spawn(move || {
            if !transfer::admin_check_password(&target, &password) {
                return Done::Admin(Err("Sorry, that password wasn't accepted. Try again.".into()));
            }
            Done::Admin(transfer::admin_open_session(&target, Some(&password)).map_err(|e| e.to_string()))
        });
    }

    // MARK: Keys

    /// The explorer's keyboard shortcuts. The window calls this before its own, so ⌘C, ⌘V, ⌘Z and the rest act on
    /// the file list here; while a text field has focus they stay with the field.
    pub fn shortcuts(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        if self.alert.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let command = Modifiers::COMMAND;
        let shift = Modifiers { shift: true, ..Modifiers::COMMAND };
        let alt = Modifiers { alt: true, ..Modifiers::COMMAND };
        let mut acts = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::Copy => {
                    acts.push(Act::Copy);
                    false
                }
                egui::Event::Cut => {
                    acts.push(Act::Cut);
                    false
                }
                egui::Event::Paste(_) => {
                    acts.push(Act::Paste);
                    false
                }
                _ => true,
            });
            let table: [(Modifiers, Key, Act); 19] = [
                (shift, Key::Z, Act::Redo),
                (command, Key::Z, Act::Undo),
                (shift, Key::H, Act::Home),
                (shift, Key::Period, Act::Hidden),
                (alt, Key::D, Act::Bookmark),
                (command, Key::C, Act::Copy),
                (command, Key::X, Act::Cut),
                (command, Key::V, Act::Paste),
                (command, Key::A, Act::SelectAll),
                (command, Key::F, Act::Find),
                (command, Key::L, Act::Location),
                (command, Key::R, Act::Reload),
                (command, Key::OpenBracket, Act::Back),
                (command, Key::CloseBracket, Act::Forward),
                (command, Key::ArrowUp, Act::Up),
                (command, Key::ArrowDown, Act::Open),
                (command, Key::Backspace, Act::Delete),
                (command, Key::I, Act::Info),
                (Modifiers::NONE, Key::Enter, Act::Open),
            ];
            for (modifiers, key, act) in table {
                if i.consume_key(modifiers, key) {
                    acts.push(act);
                }
            }
            // Bare Delete is Thunar's BackSpace: back.
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                acts.push(Act::Back);
            }
            for (key, step) in [(Key::ArrowDown, 1isize), (Key::ArrowUp, -1)] {
                let extend = i.modifiers.shift;
                if i.consume_key(Modifiers::SHIFT, key) || i.consume_key(Modifiers::NONE, key) {
                    self.step_selection(step, extend);
                }
            }
        });
        for act in acts {
            self.perform(act, shared);
        }
    }

    fn step_selection(&mut self, step: isize, extend: bool) {
        let count = self.visible().len();
        if count == 0 {
            return;
        }
        let names: Vec<String> = self.visible().iter().map(|i| i.name.clone()).collect();
        let current = names.iter().rposition(|n| self.selected.contains(n));
        let next = match current {
            None => 0,
            Some(i) => (i as isize + step).clamp(0, count as isize - 1) as usize,
        };
        if !extend {
            self.selected.clear();
            self.anchor = Some(next);
        }
        self.selected.insert(names[next].clone());
    }

    fn click_row(&mut self, index: usize, modifiers: Modifiers) {
        let names: Vec<String> = self.visible().iter().map(|i| i.name.clone()).collect();
        let Some(name) = names.get(index).cloned() else { return };
        if modifiers.command {
            if !self.selected.remove(&name) {
                self.selected.insert(name);
            }
            self.anchor = Some(index);
        } else if modifiers.shift {
            let from = self.anchor.unwrap_or(index).min(names.len() - 1);
            let (a, b) = if from <= index { (from, index) } else { (index, from) };
            self.selected = names[a..=b].iter().cloned().collect();
        } else {
            self.selected = [name].into();
            self.anchor = Some(index);
        }
    }

    // MARK: Drawing

    /// Draws the explorer in `ui`'s whole rectangle and returns what the window should do.
    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) -> Vec<ExplorerAction> {
        self.wake = Some(shared.wake.clone());
        self.poll();
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, list_fill(chrome));
        // The side pane gives way below 560 points, so Linux's smallest window (502 points) leaves the path its room.
        let side = if rect.width() >= 560.0 { SIDE } else { 0.0 };
        if side > 0.0 {
            let pane = Rect::from_min_max(rect.min, pos2(rect.min.x + side, rect.max.y));
            ui.painter().rect_filled(pane, 0.0, side_fill(chrome));
            let mut side_ui = ui.new_child(egui::UiBuilder::new().max_rect(pane).layout(egui::Layout::top_down(egui::Align::Min)));
            side_ui.set_clip_rect(pane);
            self.side_pane(&mut side_ui, chrome);
            let x = pane.right() + 0.5;
            ui.painter().line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], egui::Stroke::new(1.0, chrome.separator));
        }
        let right = Rect::from_min_max(pos2(rect.min.x + side + if side > 0.0 { 1.0 } else { 0.0 }, rect.min.y), rect.max);
        let mut col = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min)));
        col.set_clip_rect(right);
        col.spacing_mut().item_spacing = Vec2::ZERO;
        self.column(&mut col, shared, chrome);
        self.alerts(ui.ctx(), shared, chrome);
        let busy = self.jobs > 0 || self.transfers.iter().any(|t| t.state == TransferState::Running);
        if busy {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        std::mem::take(&mut self.actions)
    }

    fn side_pane(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let mut sections: Vec<(String, Vec<Place>, bool)> = Vec::new();
        match &self.host {
            Host::Local => {
                sections.push(("Places".into(), self.places.clone(), false));
                sections.push(("Devices".into(), self.devices.clone(), false));
            }
            Host::Remote(_) => sections.push((
                self.label.clone(),
                vec![
                    Place { name: "Home".into(), icon: "home", path: self.home.clone().into() },
                    Place { name: "File System".into(), icon: "drive", path: "/".into() },
                ],
                false,
            )),
        }
        let marks: Vec<Place> = self
            .bookmarks
            .paths(&self.bookmark_key)
            .iter()
            .map(|p| Place { name: last_name(&self.host, p), icon: "folder", path: p.into() })
            .collect();
        sections.push(("Bookmarks".into(), marks, true));
        let mut open = None;
        let mut remove = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.add_space(10.0);
            let mut first = true;
            let mut number = 0;
            for (title, places, removable) in &sections {
                if places.is_empty() {
                    continue;
                }
                if !first {
                    ui.add_space(12.0);
                }
                first = false;
                let (r, heading) = ui.allocate_exact_size(vec2(SIDE, 19.0), Sense::hover());
                heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, title));
                ui.painter().text(
                    pos2(r.left() + 14.0, r.center().y),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::new(11.0, FontFamily::Name("ui-bold".into())),
                    chrome.secondary,
                );
                for place in places {
                    let path = place.path.display().to_string();
                    let current = normalize(&path) == self.folder;
                    let response = place_row(ui, chrome, place_icon(place.icon), &place.name, &path, current);
                    number += 1;
                    crate::widgets::identify(ui, &response, &format!("explorer.place.{number}"));
                    crate::widgets::mark_selected(ui, &response, current);
                    if response.clicked() {
                        open = Some(path.clone());
                    }
                    if *removable {
                        response.context_menu(|ui| {
                            if ui.button("Remove Bookmark").on_hover_text("Take this folder out of the Bookmarks.").clicked() {
                                remove = Some(path.clone());
                                ui.close();
                            }
                        });
                    }
                }
            }
        });
        if let Some(path) = open {
            self.visit(&path);
        }
        if let Some(path) = remove {
            self.toggle_bookmark(&path);
        }
    }

    fn column(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        if self.sign_in.is_some() {
            // Nothing is listed until the explorer has logged in: the sign-in takes the whole column.
            self.sign_in_panel(ui, chrome);
            return;
        }
        let full = ui.max_rect();
        if self.admin.is_some() || self.admin_prompt.is_some() {
            self.admin_bar(ui, chrome);
        }
        self.nav_row(ui, shared, chrome);
        if self.filter.is_some() {
            self.filter_bar(ui, chrome);
        }
        if let Some(note) = self.working.clone() {
            let (r, _) = ui.allocate_exact_size(vec2(full.width(), 26.0), Sense::hover());
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            row.spacing_mut().item_spacing.x = 8.0;
            row.add(egui::Spinner::new().size(12.0));
            row.label(egui::RichText::new(note).size(11.0).color(chrome.secondary));
            hairline(ui, r.bottom(), r.left(), r.right(), chrome);
        }
        let strip = self.strip_height();
        let top = ui.cursor().min.y;
        let list = Rect::from_min_max(pos2(full.left(), top), pos2(full.right(), (full.bottom() - STATUS - strip).max(top)));
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list).layout(egui::Layout::top_down(egui::Align::Min)));
        list_ui.set_clip_rect(list);
        if let Some(error) = self.error.clone() {
            self.error_view(&mut list_ui, &error, chrome);
        } else {
            self.list(&mut list_ui, shared, chrome);
        }
        if strip > 0.0 {
            let r = Rect::from_min_max(pos2(full.left(), list.bottom()), pos2(full.right(), list.bottom() + strip));
            let mut strip_ui = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)));
            self.transfer_strip(&mut strip_ui, chrome);
        }
        let status = Rect::from_min_max(pos2(full.left(), full.bottom() - STATUS), full.max);
        ui.painter().rect_filled(status, 0.0, side_fill(chrome));
        hairline(ui, status.top(), status.left(), status.right(), chrome);
        let text = self.status_text();
        let response = ui.interact(status, self.id.with("status"), Sense::hover());
        ui.painter().text(pos2(status.left() + 10.0, status.center().y), Align2::LEFT_CENTER, &text, FontId::proportional(11.0), chrome.secondary);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    }

    fn status_text(&self) -> String {
        if let Some(note) = &self.working {
            return note.clone();
        }
        if self.loading && self.items.is_empty() {
            return "Loading…".into();
        }
        if let Some(status) = &self.status {
            return status.clone();
        }
        let shown = self.visible().len();
        let selected = self.selection().len();
        let noun = |n: usize| if n == 1 { "1 item".to_string() } else { format!("{n} items") };
        let mut text = if selected > 0 { format!("{selected} of {} selected", noun(shown)) } else { noun(shown) };
        if self.filter.as_deref().is_some_and(|f| !f.is_empty()) {
            text.push_str(&format!(" (of {})", self.items.len()));
        }
        if self.admin.is_some() {
            text.push_str(" · as root");
        }
        text
    }

    fn admin_bar(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let width = ui.max_rect().width();
        let target = self.admin_target().map(|t| t.label()).unwrap_or_default();
        let height = if self.admin_prompt.as_ref().is_some_and(|p| p.needs_password) { 64.0 } else { 30.0 };
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter().rect_filled(r, 0.0, chrome.danger);
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 4.0))).layout(egui::Layout::top_down(egui::Align::Min)));
        bar.spacing_mut().item_spacing = vec2(8.0, 4.0);
        let white = Color32::WHITE;
        let mut leave = false;
        let mut submit = false;
        if self.admin.is_some() {
            bar.horizontal_centered(|ui| {
                ui.label(widgets_icon(icons::LOCK_SIMPLE_OPEN, 14.0, white));
                ui.label(egui::RichText::new(format!("Administrator mode: working as root on {target}")).color(white).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Leave Administrator Mode").on_hover_text("Go back to working with your own account's access.").clicked() {
                        leave = true;
                    }
                });
            });
        } else if let Some(prompt) = &mut self.admin_prompt {
            if !prompt.needs_password {
                bar.horizontal_centered(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(white));
                    ui.label(egui::RichText::new(format!("Starting Administrator mode on {target}…")).color(white));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").on_hover_text("Don't start Administrator mode.").clicked() {
                            leave = true;
                        }
                    });
                });
            } else {
                let what = if self.host == Host::Local {
                    format!("Enter your password for {target}. The explorer then works as root: it can open and change any file.")
                } else {
                    format!("Enter the sudo password for your account on {target}. The explorer then works as root there.")
                };
                bar.label(egui::RichText::new(format!("Administrator Mode on {target}")).color(white).strong());
                bar.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut prompt.password)
                            .password(true)
                            .hint_text("Password")
                            .desired_width(200.0)
                            .interactive(!prompt.checking),
                    );
                    field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::PasswordInput, true, "Password"));
                    let field = field.on_hover_text(what.as_str());
                    if prompt.focus {
                        field.request_focus();
                        prompt.focus = false;
                    }
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !prompt.checking {
                        submit = true;
                    }
                    if prompt.checking {
                        ui.add(egui::Spinner::new().size(12.0).color(white));
                    }
                    if ui.add_enabled(!prompt.checking, egui::Button::new("Enter Administrator Mode")).on_hover_text("Check the password, then work as root.").clicked() {
                        submit = true;
                    }
                    if ui.button("Cancel").on_hover_text("Don't start Administrator mode.").clicked() {
                        leave = true;
                    }
                    if let Some(error) = &prompt.error {
                        ui.label(egui::RichText::new(error.as_str()).color(white).size(11.0));
                    }
                });
            }
        }
        if leave {
            self.admin_prompt = None;
            if let Some(channel) = self.admin.take() {
                channel.stop();
                self.load();
            }
        }
        if submit {
            self.submit_password();
        }
    }

    fn nav_row(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        let width = ui.max_rect().width();
        let (r, _) = ui.allocate_exact_size(vec2(width, NAV + 1.0), Sense::hover());
        hairline(ui, r.bottom() - 0.5, r.left(), r.right(), chrome);
        let inner = Rect::from_min_max(r.min + vec2(8.0, 8.0), pos2(r.right() - 8.0, r.top() + 32.0));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = 4.0;
        let mut acts = Vec::new();
        let b = |row: &mut egui::Ui, icon: &str, label: &str, hint: &str, w: f32, enabled: bool, on: Option<bool>| nav_button(row, chrome, icon, label, hint, w, enabled, on, None);
        if b(&mut row, icons::CARET_LEFT, "Back", "Back (⌘[)\nGo back to the folder you were in before.", 34.0, self.enabled(&Act::Back), None).clicked() {
            acts.push(Act::Back);
        }
        if b(&mut row, icons::CARET_RIGHT, "Forward", "Forward (⌘])\nGo forward again after using Back.", 34.0, self.enabled(&Act::Forward), None).clicked() {
            acts.push(Act::Forward);
        }
        if b(&mut row, icons::ARROW_UP, "Parent folder", "Open Parent (⌘↑)\nGo up to the folder that contains this one.", 37.0, self.enabled(&Act::Up), None).clicked() {
            acts.push(Act::Up);
        }
        if b(&mut row, icons::HOUSE, "Home folder", "Home (⇧⌘H)\nGo to your home folder.", 42.0, true, None).clicked() {
            acts.push(Act::Home);
        }
        // The trailing buttons take their room first; the location fills what is left. In a narrow window the buttons
        // give way in this order, each moving into File Actions, until the path has PATH_ROOM (as the Mac's Finder
        // moves toolbar items it can't fit into a menu): the plain commands first, then the ones that show a state, so
        // Bookmark stays longest, and the lock too while Administrator mode is on. File Actions itself always stays.
        let mut shown = vec![(Act::Location, 40.0), (Act::Reload, 38.0), (Act::Hidden, 44.0), (Act::Bookmark, 38.0)];
        if self.admin_target().is_some() {
            shown.push((Act::Admin, 37.0));
        }
        let trailing = |shown: &[(Act, f32)]| shown.iter().map(|(_, w)| w + 4.0).sum::<f32>() + 39.0 + 4.0;
        let mut moved = Vec::new();
        let order = if self.admin.is_some() { [Act::Location, Act::Reload, Act::Hidden, Act::Bookmark, Act::Admin] } else { [Act::Location, Act::Reload, Act::Hidden, Act::Admin, Act::Bookmark] };
        for act in order {
            if row.available_width() - trailing(&shown) >= PATH_ROOM {
                break;
            }
            if let Some(at) = shown.iter().position(|(a, _)| *a == act) {
                shown.remove(at);
                moved.push(act);
            }
        }
        let room = (row.available_width() - trailing(&shown)).max(40.0);
        let (loc_rect, _) = row.allocate_exact_size(vec2(room, 24.0), Sense::hover());
        let mut loc = row.new_child(egui::UiBuilder::new().max_rect(loc_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if let Some(text) = &mut self.location {
            let edit = egui::TextEdit::singleline(text).desired_width(room - 4.0).hint_text("Location").show(&mut loc);
            edit.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Location"));
            if self.focus_location {
                // The current folder, selected, so what is typed replaces it (as a text field the system focuses).
                edit.response.request_focus();
                self.focus_location = false;
                let mut state = edit.state.clone();
                let end = egui::text::CCursor::new(text.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
                state.store(loc.ctx(), edit.response.id);
            }
            let field = egui::Response::clone(&edit.response).on_hover_text(crate::commands::keys("Location\nPress Return to go there, Esc to cancel."));
            if loc.input(|i| i.key_pressed(Key::Escape)) {
                self.location = None;
            } else if field.lost_focus() {
                let typed = text.clone();
                let enter = loc.input(|i| i.key_pressed(Key::Enter));
                self.location = None;
                if enter {
                    self.go(&typed);
                }
            }
        } else if let Some(path) = self.breadcrumb(&mut loc, loc_rect, chrome) {
            self.visit(&path);
        }
        let has = |act: Act| !moved.contains(&act);
        if has(Act::Location) && b(&mut row, crate::widgets::TEXT_CURSOR_GLYPH, "Edit location", "Open Location (⌘L)\nType a path to go to: absolute, ~/… or relative to this folder.", 40.0, true, None).clicked() {
            acts.push(Act::Location);
        }
        if has(Act::Reload) && b(&mut row, icons::ARROW_CLOCKWISE, "Reload", "Reload (⌘R)\nList this folder again to pick up changes.", 38.0, true, None).clicked() {
            acts.push(Act::Reload);
        }
        let hidden_hint = if self.show_hidden {
            "Hide Hidden Files (⇧⌘.)\nStop showing items whose names start with a dot."
        } else {
            "Show Hidden Files (⇧⌘.)\nAlso list items whose names start with a dot."
        };
        if has(Act::Hidden) && b(&mut row, icons::EYE, "Show hidden files", hidden_hint, 44.0, true, Some(self.show_hidden)).clicked() {
            acts.push(Act::Hidden);
        }
        let marked = self.bookmarks.contains(&self.bookmark_key, &self.folder);
        let mark_hint = if marked {
            "Remove Bookmark (⌥⌘D)\nTake this folder out of the side pane's Bookmarks."
        } else {
            "Bookmark This Folder (⌥⌘D)\nAdd it to the side pane's Bookmarks."
        };
        if has(Act::Bookmark) && b(&mut row, icons::BOOKMARK_SIMPLE, "Bookmark", mark_hint, 38.0, true, Some(marked)).clicked() {
            acts.push(Act::Bookmark);
        }
        if self.admin_target().is_some() && has(Act::Admin) {
            let on = self.admin.is_some();
            let hint = if on {
                "Leave Administrator Mode\nGo back to working with your own account's access."
            } else {
                "Administrator Mode\nWork as root with sudo: open and change any file. You'll be asked for the sudo password."
            };
            let icon = if on { icons::LOCK_SIMPLE_OPEN } else { crate::widgets::LOCK_GLYPH };
            if nav_button(&mut row, chrome, icon, "Administrator mode", hint, 37.0, true, Some(on), on.then_some(chrome.danger)).clicked() {
                acts.push(Act::Admin);
            }
        }
        let menu = nav_button(
            &mut row,
            chrome,
            icons::DOTS_THREE_CIRCLE,
            "File actions",
            "File Actions\nUpload, download, undo, cut, copy, paste, delete, select all and find.",
            39.0,
            true,
            None,
            None,
        );
        // Always below its button, scrolling when the window is too short for every entry (Linux's smallest window
        // is 502 by 300 points), so the menu never covers the button that opened it.
        let below = (ui.ctx().content_rect().bottom() - menu.rect.bottom() - 24.0).max(80.0);
        egui::Popup::menu(&menu).align(egui::RectAlign::BOTTOM_END).align_alternatives(&[]).show(|ui| {
            ui.set_min_width(220.0);
            if let Some(act) = crate::menu::scrolling(ui, below, |ui| self.actions_menu(ui, &moved)) {
                acts.push(act);
            }
        });
        for act in acts {
            self.perform(act, shared);
        }
    }

    /// File Actions; `moved` are the toolbar's buttons a narrow window has no room for, listed first.
    fn actions_menu(&self, ui: &mut egui::Ui, moved: &[Act]) -> Option<Act> {
        let mut chosen = None;
        let transfer_help = if self.host == Host::Local {
            "Connect this tab via SSH first. The explorer then shows the remote host, where you can upload and download."
        } else {
            "Copy files between this computer and the host."
        };
        let delete_help = if self.channel().is_some() { "Delete the selected items permanently (asks first)." } else { TRASH_HINT };
        let undo = self.log.undo_title();
        let redo = self.log.redo_title();
        let mut entries: Vec<Option<(String, &str, &str, Act)>> = moved.iter().filter_map(|act| self.moved_entry(act)).map(Some).collect();
        if !entries.is_empty() {
            entries.push(None);
        }
        entries.extend([
            Some(("Upload File/Folder…".into(), "", transfer_help, Act::Upload)),
            Some(("Download File/Folder…".into(), "", transfer_help, Act::Download)),
            None,
            Some((undo, "⌘Z", "Reverse the last file change made in this explorer.", Act::Undo)),
            Some((redo, "⇧⌘Z", "Repeat the change you just undid.", Act::Redo)),
            None,
            Some(("Cut".into(), "⌘X", "Mark the selected items to be moved by Paste.", Act::Cut)),
            Some(("Copy".into(), "⌘C", "Copy the selected items so Paste duplicates them.", Act::Copy)),
            Some(("Paste".into(), "⌘V", "Put copied or cut items into this folder.", Act::Paste)),
            Some(("Delete".into(), "⌘⌫", delete_help, Act::Delete)),
            Some(("Select All".into(), "⌘A", "Select every item in this folder.", Act::SelectAll)),
            None,
            Some(("Find".into(), "⌘F", "Filter this folder by name.", Act::Find)),
        ]);
        for entry in entries.into_iter() {
            match entry {
                None => {
                    ui.separator();
                }
                Some((title, keys, help, act)) => {
                    let enabled = self.enabled(&act);
                    let response = ui.add_enabled(enabled, egui::Button::new(title.as_str()).shortcut_text(crate::commands::keys(keys)));
                    // Screen readers get the title alone; the shortcut shows beside it.
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &title));
                    if response.on_hover_text(help).on_disabled_hover_text(help).clicked() {
                        chosen = Some(act);
                        ui.close();
                    }
                }
            }
        }
        chosen
    }

    /// A toolbar button's entry in File Actions, for a window too narrow to show the button.
    fn moved_entry(&self, act: &Act) -> Option<(String, &'static str, &'static str, Act)> {
        Some(match act {
            Act::Location => ("Open Location…".into(), "⌘L", "Type a path to go to: absolute, ~/… or relative to this folder.", Act::Location),
            Act::Reload => ("Reload".into(), "⌘R", "List this folder again to pick up changes.", Act::Reload),
            Act::Hidden if self.show_hidden => ("Hide Hidden Files".into(), "⇧⌘.", "Stop showing items whose names start with a dot.", Act::Hidden),
            Act::Hidden => ("Show Hidden Files".into(), "⇧⌘.", "Also list items whose names start with a dot.", Act::Hidden),
            Act::Bookmark if self.bookmarks.contains(&self.bookmark_key, &self.folder) => {
                ("Remove Bookmark".into(), "⌥⌘D", "Take this folder out of the side pane's Bookmarks.", Act::Bookmark)
            }
            Act::Bookmark => ("Bookmark This Folder".into(), "⌥⌘D", "Add it to the side pane's Bookmarks.", Act::Bookmark),
            Act::Admin if self.admin.is_some() => ("Leave Administrator Mode".into(), "", "Go back to working with your own account's access.", Act::Admin),
            Act::Admin => ("Administrator Mode…".into(), "", "Work as root with sudo: open and change any file. You'll be asked for the sudo password.", Act::Admin),
            _ => return None,
        })
    }

    /// The clickable path: one button per folder, the current one bold. A long path first shortens the folders
    /// before the current one to their first letters and "…", the farthest first, as the Mac's Finder does in its path
    /// bar; when that isn't enough, the farthest folders fold into one "…" button whose menu lists them (as Finder,
    /// Files and File Explorer do). Folding goes further rather than leave every folder before the current one at one
    /// letter, so the nearest keeps its name; once it does, no farther folder shows as its first letter alone. No button
    /// is ever drawn cut off.
    fn breadcrumb(&self, ui: &mut egui::Ui, rect: Rect, chrome: &Chrome) -> Option<String> {
        let segments = crumbs(&self.host, &self.folder);
        if segments.is_empty() {
            return None;
        }
        let painter = ui.painter_at(rect);
        let font_of = |path: &str| if path == self.folder { FontId::new(13.0, FontFamily::Name("ui-bold".into())) } else { FontId::proportional(13.0) };
        let full: Vec<_> = segments.iter().map(|(name, path)| painter.layout_no_wrap(name.clone(), font_of(path), chrome.text)).collect();
        // The shortest a folder gets: its first letter and "…", measured in its own font.
        let floor: Vec<f32> = segments
            .iter()
            .map(|(name, path)| {
                let first: String = name.chars().take(1).collect();
                painter.layout_no_wrap(format!("{first}…"), font_of(path), chrome.text).size().x
            })
            .collect();
        let fold_galley = painter.layout_no_wrap("…".into(), FontId::proportional(13.0), chrome.text);
        // Whole letters and "…" in `keep` points, never fewer than the first letter (`keep` below the floor cuts the
        // current folder only, as a last resort).
        let shorten = |index: usize, keep: f32| {
            let (name, path) = &segments[index];
            let mut text = elide_end(ui, name, font_of(path), keep);
            if text == "…" && keep >= floor[index] {
                text = name.chars().take(1).collect::<String>() + "…";
            }
            painter.layout_no_wrap(text, font_of(path), chrome.text)
        };
        const CHEVRON: f32 = 12.0;
        // The `/` root reads as the start of the path, so no chevron follows it; anything else is followed by one.
        let root_first = !windows_paths(&self.host);
        // Width of the path with the first `folded` folders behind "…" and the rest laid out as `laid`.
        let measure = |folded: usize, laid: &[std::sync::Arc<egui::Galley>]| {
            let mut widths: Vec<f32> = Vec::new();
            if folded > 0 {
                widths.push(fold_galley.size().x);
            }
            widths.extend(laid[folded..].iter().map(|g| g.size().x));
            let chevrons = widths.len().saturating_sub(if folded == 0 && root_first && widths.len() > 1 { 2 } else { 1 });
            widths.iter().map(|w| w + 8.0 + 2.0).sum::<f32>() - 2.0 + chevrons as f32 * CHEVRON
        };
        let last = segments.len() - 1;
        // The path with the first `folded` folders behind "…": the rest shortened farthest first, the current folder
        // only once every other one is folded. Returns the layout and the points still over the room.
        let fit = |folded: usize| {
            let mut laid = full.clone();
            let mut over = measure(folded, &laid) - rect.width();
            let shortenable = if folded >= last { folded..=last } else { folded..=last - 1 };
            for index in shortenable {
                if over <= 0.0 {
                    break;
                }
                let width = laid[index].size().x;
                if width <= floor[index] {
                    continue;
                }
                laid[index] = shorten(index, (width - over).max(floor[index]));
                over -= width - laid[index].size().x;
            }
            (laid, over)
        };
        let one_letter = |laid: &[std::sync::Arc<egui::Galley>], index: usize| laid[index].text() == segments[index].0.chars().take(1).collect::<String>() + "…";
        let whole = |laid: &[std::sync::Arc<egui::Galley>], index: usize| laid[index].text() == segments[index].0;
        let mut folded = 0;
        let (mut laid, mut over) = fit(0);
        while over > 0.0 && folded < last {
            folded += 1;
            (laid, over) = fit(folded);
        }
        // Once every farther folder is down to one letter (or can't shorten, as `/`) and the nearest folder before the
        // current one is shortened too, fold farther ones instead: the nearest gets the room they free and reads whole,
        // or at least more than its first letter. The nearest itself never folds this way.
        let crowded = last >= 1 && folded + 1 < last && !whole(&laid, last - 1) && (folded..last - 1).all(|index| one_letter(&laid, index) || laid[index].size().x <= floor[index]);
        if over <= 0.0 && crowded {
            let tries: Vec<_> = (folded + 1..last).map(|more| (more, fit(more))).filter(|(_, (_, over))| *over <= 0.0).collect();
            let pick = tries.iter().find(|(_, (laid, _))| whole(laid, last - 1)).or_else(|| if one_letter(&laid, last - 1) { tries.iter().find(|(_, (laid, _))| !one_letter(laid, last - 1)) } else { None });
            if let Some((more, (better, _))) = pick {
                folded = *more;
                laid = better.clone();
            }
        }
        // Once the nearest folder reads whole, a farther one down to its first letter folds into "…" too: "P…" tells
        // nothing the menu doesn't, and how far a path shortens before it folds shouldn't depend on the system's font.
        if over <= 0.0 && last >= 2 && whole(&laid, last - 1) {
            if let Some(farthest) = (folded..last - 1).rev().find(|&index| one_letter(&laid, index)) {
                let (more, less) = fit(farthest + 1);
                if less <= 0.0 && whole(&more, last - 1) {
                    folded = farthest + 1;
                    laid = more;
                }
            }
        }
        if over > 0.0 {
            // Even "…" and the current folder's first letter don't fit: cut the current folder to the room.
            let fold = if folded > 0 { fold_galley.size().x + 8.0 + 2.0 + CHEVRON } else { 0.0 };
            let room = rect.width() - fold - 8.0;
            laid[last] = shorten(last, room.max(0.0));
        }
        let mut x = rect.left();
        let mut chosen = None;
        let mut drawn = self.crumbs_drawn.borrow_mut();
        drawn.clear();
        self.fold_drawn.set(None);
        let chevron = |x: &mut f32| {
            // A tall thin chevron, 3.5 by 11.5 points, as the original's path bar draws it.
            let c = pos2(*x + CHEVRON / 2.0 - 1.0, rect.center().y);
            let stroke = egui::Stroke::new(1.0, chrome.secondary.gamma_multiply(0.6));
            painter.line_segment([c + vec2(-1.75, -5.75), c + vec2(1.75, 0.0)], stroke);
            painter.line_segment([c + vec2(1.75, 0.0), c + vec2(-1.75, 5.75)], stroke);
            *x += CHEVRON;
        };
        // Where a name's text goes in its button: the regular font's capital height centred, so every name, the bold
        // current folder too, sits on one baseline, centred on its letters rather than on the font's line (whose room
        // below the baseline differs by system font). Returns the text's place and where a capital's ink sits there.
        let cap = ink(&painter.layout_no_wrap("H".into(), FontId::proportional(13.0), chrome.text));
        let place = |segment: Rect, galley: &egui::Galley| {
            let centre = if cap.is_finite() { cap.center().y } else { galley.size().y / 2.0 };
            let ppp = ui.ctx().pixels_per_point();
            let y = ((segment.center().y - centre) * ppp).round() / ppp;
            let pos = pos2(segment.left() + 4.0, y);
            (pos, cap.translate(pos.to_vec2()))
        };
        let mut items: Vec<(Option<usize>, std::sync::Arc<egui::Galley>)> = Vec::new();
        if folded > 0 {
            items.push((None, fold_galley.clone()));
        }
        items.extend((folded..=last).map(|index| (Some(index), laid[index].clone())));
        for (item, (index, galley)) in items.into_iter().enumerate() {
            if item > 0 && !(item == 1 && folded == 0 && root_first) {
                chevron(&mut x);
            }
            let segment = Rect::from_min_size(pos2(x, rect.center().y - 10.0), vec2(galley.size().x + 8.0, 20.0));
            x = segment.right() + 2.0;
            if segment.right() > rect.right() + 0.5 {
                break;
            }
            let Some(index) = index else {
                // The folded folders: a menu of them, the nearest last, as in the path they stand for.
                let response = ui.interact(segment, self.id.with("crumbs-folded"), Sense::click());
                let fill = if response.hovered() { chrome.button_hover } else { chrome.button_fill };
                painter.rect_filled(segment, 4.0, fill);
                // A lone "…" has no capitals to line up with: its dots are centred in the button, as the round
                // buttons' glyphs are.
                let dots = ink(&galley);
                let pos = if dots.is_finite() { pos2(segment.left() + 4.0, segment.center().y - dots.center().y) } else { place(segment, &galley).0 };
                let ppp = ui.ctx().pixels_per_point();
                let pos = pos2(pos.x, (pos.y * ppp).round() / ppp);
                self.fold_drawn.set(Some((segment, dots.translate(pos.to_vec2()))));
                painter.galley(pos, galley, chrome.text);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Earlier folders"));
                let list = segments[..folded].iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join("\n");
                let response = response.on_hover_text(format!("{list}\n\nClick to open one of these folders."));
                egui::Popup::menu(&response).align(egui::RectAlign::BOTTOM_START).show(|ui| {
                    for (name, path) in &segments[..folded] {
                        if ui.button(name.as_str()).on_hover_text(path.as_str()).clicked() {
                            chosen = Some(path.clone());
                            ui.close();
                        }
                    }
                });
                continue;
            };
            let (name, path) = &segments[index];
            let (text_pos, cap) = place(segment, &galley);
            drawn.push((name.clone(), path.clone(), segment, galley.text().to_string(), ink(&galley).translate(text_pos.to_vec2()), cap));
            let response = ui.interact(segment, self.id.with(("crumb", index)), Sense::click());
            let fill = if response.hovered() { chrome.button_hover } else { chrome.button_fill };
            painter.rect_filled(segment, 4.0, fill);
            painter.galley(text_pos, galley, chrome.text);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            let hint = |ui: &mut egui::Ui| {
                let room = (ui.ctx().content_rect().width() - ui.style().spacing.menu_margin.sum().x - 2.0 * HOVER_INSET).min(ui.style().spacing.tooltip_width);
                ui.set_max_width(room);
                let text = format!("{}\n\nClick to open this folder.", path_lines(ui, path, room));
                ui.label(text);
            };
            if inset_hover_ui(response, hint).clicked() {
                chosen = Some(path.clone());
            }
        }
        chosen
    }

    fn sign_in_panel(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let label = self.label.clone();
        let area = ui.max_rect();
        ui.allocate_rect(area, Sense::hover());
        let width = 320.0_f32.min(area.width() - 32.0);
        let inner = Rect::from_center_size(area.center(), vec2(width, 150.0));
        let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Center)));
        panel.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let Some(prompt) = &mut self.sign_in else { return };
        let mut submit = false;
        panel.label(egui::RichText::new(format!("Sign in to {label}")).strong().size(15.0));
        panel.label(egui::RichText::new("Windows' ssh can't share the terminal's login, so the explorer logs in on its own.").color(chrome.text).size(12.0));
        // Above the field, where Sign In's hover text never covers it; the theme's danger red is too dark on the dark
        // background for 12 pt text, so dark mode takes a lighter red.
        if let Some(error) = prompt.error.as_ref().filter(|_| !prompt.checking) {
            let red = if panel.visuals().dark_mode { Color32::from_rgb(0xF0, 0x62, 0x5A) } else { chrome.danger };
            panel.label(egui::RichText::new(error.as_str()).color(red).strong().size(12.0));
        }
        panel.horizontal(|ui| {
            // One height for the field and Sign In in every state, so the row neither jumps on hover nor misaligns.
            // egui's frame differs by up to 2 pt between states; this leaves room for the tallest, from the font in use.
            let row = ui.text_style_height(&egui::TextStyle::Body) + 2.0 * ui.spacing().button_padding.y + 4.0;
            let button = 76.0;
            // egui draws a text edit's hint in the theme's weak text colour, whatever colour the hint is given; in
            // light mode that grey is under 4.5:1 on the field. While it checks, the field is disabled: it keeps its
            // own resting fill, faded to the theme's disabled opacity, so its box stays visible on every system as
            // libadwaita's disabled entries do (GNOME's window colour left it at about 1.05:1). Its hint is drawn at that
            // opacity too, so it starts further out, by the colours as drawn, to end up the resting hint's grey.
            let dark = ui.visuals().dark_mode;
            if !dark {
                ui.visuals_mut().weak_text_color = Some(Color32::from_gray(0x66));
            }
            if prompt.checking {
                let visuals = ui.visuals();
                let (alpha, field, window) = (visuals.disabled_alpha(), visuals.text_edit_bg_color(), visuals.panel_fill);
                // Premultiplied colours drawn over one another, channel by channel.
                let over = |c: Color32, under: [f32; 3]| [0, 1, 2].map(|i| c[i] as f32 + (1.0 - c.a() as f32 / 255.0) * under[i]);
                let window = [window.r() as f32, window.g() as f32, window.b() as f32];
                let resting = over(visuals.weak_text_color(), over(field, window));
                let faded = over(field.gamma_multiply(alpha), window);
                let [r, g, b] = [0, 1, 2].map(|i| ((resting[i] - (1.0 - alpha) * faded[i]) / alpha).round().clamp(0.0, 255.0) as u8);
                ui.visuals_mut().weak_text_color = Some(Color32::from_rgb(r, g, b));
            }
            let field = ui.add_enabled(
                !prompt.checking,
                egui::TextEdit::singleline(&mut prompt.password)
                    .password(true)
                    .hint_text("Password")
                    .min_size(vec2(0.0, row))
                    .desired_width(width - button - 8.0),
            );
            let enabled = !prompt.checking;
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::PasswordInput, enabled, "Password"));
            let hint = format!("Your password on {label}. It's kept in memory only while the tab is connected.");
            // Under the field, from its left edge and no wider than the bar: egui's own hover text is 500 points wide
            // and, with no room to its right, opened leftwards over the sidebar.
            for tip in [egui::Tooltip::for_enabled(&field), egui::Tooltip::for_disabled(&field)] {
                let mut tip = tip.width(width - ui.style().spacing.menu_margin.sum().x);
                tip.popup = tip.popup.align(egui::RectAlign::BOTTOM_START).align_alternatives(&[egui::RectAlign::TOP_START]);
                tip.show(|ui| ui.label(hint.as_str()));
            }
            describe(&field, &hint);
            if prompt.focus {
                field.request_focus();
                prompt.focus = false;
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !prompt.checking {
                submit = true;
            }
            let sign_in = ui.add_enabled_ui(!prompt.checking, |ui| ui.add_sized(vec2(button, row), egui::Button::new("Sign In"))).inner;
            // Under the bar like the field's, ending at Sign In's right edge.
            for tip in [egui::Tooltip::for_enabled(&sign_in), egui::Tooltip::for_disabled(&sign_in)] {
                let mut tip = tip.width(width - ui.style().spacing.menu_margin.sum().x);
                tip.popup = tip.popup.align(egui::RectAlign::BOTTOM_END).align_alternatives(&[egui::RectAlign::TOP_END]);
                tip.show(|ui| ui.label("Log the explorer in with this password."));
            }
            describe(&sign_in, "Log the explorer in with this password.");
            if sign_in.clicked() {
                submit = true;
            }
        });
        // Body text colour: the secondary grey is too faint for 12 pt text in light mode.
        if prompt.checking {
            panel.add(egui::Spinner::new().size(16.0).color(chrome.text));
            panel.label(egui::RichText::new("Signing in…").color(chrome.text).size(12.0));
        }
        if submit {
            self.submit_sign_in();
        }
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let width = ui.max_rect().width();
        let (r, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
        hairline(ui, r.bottom() - 0.5, r.left(), r.right(), chrome);
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 3.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 6.0;
        bar.label(widgets_icon(icons::MAGNIFYING_GLASS, 14.0, chrome.secondary));
        let mut close = false;
        if let Some(text) = &mut self.filter {
            let field = bar.add(egui::TextEdit::singleline(text).frame(egui::Frame::NONE).hint_text("Filter by name").desired_width(width - 80.0));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::SearchInput, true, "Filter by name"));
            let field = field.on_hover_text("Find\nShow only items whose name contains this text.");
            if self.focus_filter {
                field.request_focus();
                self.focus_filter = false;
            }
            if field.has_focus() && bar.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
        }
        if crate::widgets::small_icon(&mut bar, chrome, icons::X_CIRCLE, "Close Find\nShow every item in this folder again (Esc).", true).clicked() {
            close = true;
        }
        if close {
            self.filter = None;
        }
    }

    fn error_view(&mut self, ui: &mut egui::Ui, error: &str, chrome: &Chrome) {
        self.admin_offer_drawn = None;
        egui::Frame::new().inner_margin(16).show(ui, |ui| {
            ui.label(egui::RichText::new(error).color(chrome.text));
            if self.admin.is_none() && self.admin_target().is_some() && transfer::is_permission_error(error) {
                ui.add_space(8.0);
                let button = ui.button("Open with Administrator Mode…");
                self.admin_offer_drawn = Some(button.rect);
                if button.on_hover_text("Administrator Mode\nOpen this folder as root with sudo. Asks for your password.").clicked() {
                    self.toggle_admin();
                }
            }
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        let area = ui.max_rect();
        let background = ui.interact(area, self.id.with("list-bg"), Sense::click());
        if background.clicked() {
            self.selected.clear();
            self.list_focus = true;
            self.commit_rename();
        }
        let mut chosen: Option<Act> = None;
        let paste_ok = !shared.clipboard.files().is_empty() || FILE_CLIP.with(|c| c.borrow().is_some());
        background.context_menu(|ui| {
            self.selected.clear();
            chosen = self.empty_menu(ui, paste_ok);
        });
        let visible: Vec<Item> = self.visible().into_iter().cloned().collect();
        let mut clicked: Option<(usize, Modifiers)> = None;
        let mut opened: Option<usize> = None;
        let mut secondary: Option<usize> = None;
        let mut rename_done = false;
        let width = area.width();
        egui::ScrollArea::vertical().id_salt(self.id.with("list")).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let height = 10.0 + visible.len() as f32 * ROW + 10.0;
            let (content, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let first = ((viewport.min.y - 10.0) / ROW).floor().max(0.0) as usize;
            let last = (((viewport.max.y - 10.0) / ROW).ceil().max(0.0) as usize + 1).min(visible.len());
            for (index, item) in visible.iter().enumerate().take(last).skip(first) {
                let row = Rect::from_min_size(pos2(content.left() + 10.0, content.top() + 10.0 + index as f32 * ROW), vec2(width - 20.0, ROW));
                let selected = self.selected.contains(&item.name);
                let renaming = self.rename.as_ref().is_some_and(|r| r.original == item.name);
                let response = ui.interact(row, self.id.with(("row", &item.name)), Sense::click());
                if selected {
                    let fill = if self.list_focus { chrome.accent } else { chrome.button_hover.gamma_multiply(1.4) };
                    ui.painter().rect_filled(row, 5.0, fill);
                } else if index + 1 < visible.len() && !self.selected.contains(&visible[index + 1].name) {
                    hairline(ui, row.bottom(), row.left() + 28.0, row.right() - 6.0, chrome);
                }
                let on_accent = selected && self.list_focus;
                let text_color = if on_accent { Color32::WHITE } else { chrome.text };
                let icon = if item.is_dir { icons::FOLDER } else { icons::FILE };
                let icon_color = if on_accent { Color32::WHITE } else { chrome.accent };
                ui.painter().text(pos2(row.left() + 15.0, row.center().y), Align2::CENTER_CENTER, icon, FontId::new(18.0, FontFamily::Name(LIGHT_ICONS.into())), icon_color);
                let size_text = if item.is_dir { None } else { item.size.map(format_size) };
                let mut name_right = row.right() - 6.0;
                if let Some(size) = &size_text {
                    let galley = ui.painter().layout_no_wrap(size.clone(), FontId::proportional(11.0), if on_accent { Color32::WHITE } else { chrome.secondary });
                    name_right -= galley.size().x + 12.0;
                    ui.painter().galley(pos2(row.right() - 6.0 - galley.size().x, row.center().y - galley.size().y / 2.0), galley, chrome.secondary);
                }
                let name_rect = Rect::from_min_max(pos2(row.left() + 28.0, row.top()), pos2(name_right, row.bottom()));
                if renaming {
                    if let Some(rename) = &mut self.rename {
                        let field = ui.put(name_rect.shrink2(vec2(0.0, 2.0)), egui::TextEdit::singleline(&mut rename.text).margin(vec2(4.0, 1.0)));
                        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "New name"));
                        if rename.focus {
                            field.request_focus();
                            rename.focus = false;
                        }
                        if ui.input(|i| i.key_pressed(Key::Escape)) {
                            let edit = rename.edit;
                            let original = rename.original.clone();
                            self.rename = None;
                            if edit {
                                self.open_editor(join(&self.host, &self.folder, &original), false);
                            }
                        } else if field.lost_focus() {
                            rename_done = true;
                        }
                    }
                } else {
                    let dim = if item.name.starts_with('.') { 0.6 } else { 1.0 };
                    let galley = ui.painter().layout_no_wrap(item.name.clone(), FontId::proportional(13.0), text_color.gamma_multiply(dim));
                    ui.painter_at(name_rect).galley(pos2(name_rect.left(), name_rect.center().y - galley.size().y / 2.0), galley, text_color);
                }
                let mut hint = if item.is_dir {
                    "Folder\nDouble-click or press Return to open it.".to_string()
                } else {
                    "File\nDouble-click or press Return to open it: text files in the text editor, others in their own app.".to_string()
                };
                if let Some(modified) = item.modified {
                    hint.push_str(&format!("\nModified {}", crate::info_ui::format_date(modified)));
                }
                let response = response.on_hover_text(crate::commands::keys(&hint));
                let name = item.name.clone();
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Row, true, selected, &name));
                if response.double_clicked() {
                    opened = Some(index);
                } else if response.clicked() {
                    clicked = Some((index, ui.input(|i| i.modifiers)));
                }
                if response.secondary_clicked() {
                    secondary = Some(index);
                }
                let item_menu = response.context_menu(|ui| {
                    chosen = self.item_menu(ui, paste_ok);
                });
                let _ = item_menu;
            }
        });
        if rename_done {
            self.commit_rename();
        }
        if let Some(index) = secondary
            && let Some(item) = visible.get(index)
            && !self.selected.contains(&item.name)
        {
            self.selected = [item.name.clone()].into();
            self.anchor = Some(index);
        }
        if let Some((index, modifiers)) = clicked {
            self.list_focus = true;
            if self.rename.is_some() {
                self.commit_rename();
            }
            self.click_row(index, modifiers);
        }
        if let Some(index) = opened
            && let Some(item) = visible.get(index)
        {
            self.selected = [item.name.clone()].into();
            self.open_item(item);
        }
        if let Some(act) = chosen {
            self.perform(act, shared);
        }
        if visible.is_empty() && !self.loading {
            let text = if self.filter.as_deref().is_some_and(|f| !f.is_empty()) { "No items match." } else { "This folder is empty." };
            let r = ui.painter().text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), chrome.secondary);
            ui.interact(r, self.id.with("empty"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
        }
    }

    fn empty_menu(&self, ui: &mut egui::Ui, paste_ok: bool) -> Option<Act> {
        let mut chosen = None;
        let mut item = |ui: &mut egui::Ui, title: &str, hint: &str, act: Act, enabled: bool| {
            if ui.add_enabled(enabled, egui::Button::new(title)).on_hover_text(hint).clicked() {
                chosen = Some(act);
                ui.close();
            }
        };
        item(ui, "New Folder", "Make a folder here; it asks for the name first.", Act::NewFolder, true);
        item(ui, "New File", "Make an empty file here, name it, then edit it in the text editor.", Act::NewFile, true);
        item(ui, "Paste", "Put copied or cut items into this folder.", Act::Paste, paste_ok);
        if self.host == Host::Local {
            ui.separator();
            item(ui, "Open in New Terminal Tab", "Open a terminal tab in this folder.", Act::Terminal, true);
        }
        chosen
    }

    fn item_menu(&self, ui: &mut egui::Ui, paste_ok: bool) -> Option<Act> {
        let selection = self.selected_items();
        let one = selection.len() == 1;
        let folder = one && selection[0].is_dir;
        let files = selection.iter().any(|i| !i.is_dir);
        let local = self.host == Host::Local;
        let mut chosen = None;
        let mut pasted = false;
        let mut item = |ui: &mut egui::Ui, title: &str, hint: &str, act: Act| {
            if ui.button(title).on_hover_text(crate::commands::keys(hint)).clicked() {
                chosen = Some(act);
                ui.close();
            }
        };
        item(ui, "Open", "Open it: folders here, text files in the text editor.", Act::Open);
        if files {
            item(ui, "Open in Text Editor", "Edit the file in a text editor tab.", Act::Edit);
            if local && self.admin.is_none() {
                item(ui, "Open with Default App", "Open the file in the app this computer uses for it.", Act::OpenDefault);
            }
        }
        if one {
            item(ui, "Rename", "Give it a new name (Return to rename, Esc to cancel).", Act::Rename);
        }
        if folder {
            let marked = self.bookmarks.contains(&self.bookmark_key, &normalize(&selection[0].path));
            item(ui, if marked { "Remove Bookmark" } else { "Add Bookmark" }, "Keep this folder in the side pane's Bookmarks.", Act::BookmarkSelected);
        }
        item(ui, "Get Info…", "Permissions, owner, group and more.", Act::Info);
        if local {
            let reveal = if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in File Manager" };
            item(ui, reveal, "Show the item in this computer's file manager.", Act::Reveal);
        }
        item(ui, "Copy Path", "Copy the full path as text.", Act::CopyPath);
        if local && (folder || selection.is_empty()) {
            item(ui, "Open in New Terminal Tab", "Open a terminal tab in this folder.", Act::Terminal);
        }
        ui.separator();
        item(ui, "Cut", "Mark the selected items to be moved by Paste.", Act::Cut);
        item(ui, "Copy", "Copy the selected items so Paste duplicates them.", Act::Copy);
        if ui.add_enabled(paste_ok, egui::Button::new("Paste")).on_hover_text("Put copied or cut items into this folder.").clicked() {
            pasted = true;
            ui.close();
        }
        if self.channel().is_some() {
            item(ui, "Delete…", "Delete the selected items permanently (asks first).", Act::Delete);
        } else {
            item(ui, fileops::MOVE_TO_TRASH, TRASH_HINT, Act::Delete);
        }
        if pasted { Some(Act::Paste) } else { chosen }
    }

    fn strip_height(&self) -> f32 {
        if self.transfers.is_empty() { 0.0 } else { 16.0 + 18.0 + self.transfers.len().min(4) as f32 * 22.0 }
    }

    fn transfer_strip(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0.0, side_fill(chrome));
        hairline(ui, r.top(), r.left(), r.right(), chrome);
        let mut cancel = None;
        let mut retry = None;
        let mut clear = false;
        let mut drawn = Vec::new();
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::Min)));
        inner.spacing_mut().item_spacing = vec2(6.0, 4.0);
        inner.horizontal(|ui| {
            ui.label(egui::RichText::new("Transfers").size(11.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let link = ui.link(egui::RichText::new("Clear Finished").size(11.0));
                self.clear_drawn = Some(link.rect);
                if link.on_hover_text("Clear Finished\nRemove completed, failed and cancelled transfers from this list.").clicked() {
                    clear = true;
                }
            });
        });
        let start = self.transfers.len().saturating_sub(4);
        for item in &self.transfers[start..] {
            inner.horizontal(|ui| {
                ui.set_height(18.0);
                let (icon, hint) = if item.upload {
                    (icons::ARROW_CIRCLE_UP, "Upload from this computer to the host.")
                } else {
                    (icons::ARROW_CIRCLE_DOWN, "Download from the host to this computer.")
                };
                ui.label(widgets_icon(icon, 14.0, chrome.text)).on_hover_text(hint);
                let (name_rect, name_response) = ui.allocate_exact_size(vec2(140.0, 16.0), Sense::hover());
                ui.painter_at(name_rect).text(name_rect.left_center(), Align2::LEFT_CENTER, &item.name, FontId::proportional(11.0), chrome.text);
                let _ = name_response.on_hover_text(item.route.as_str());
                match &item.state {
                    TransferState::Running => {
                        let total = item.total.load(Ordering::Relaxed);
                        let done = item.done.load(Ordering::Relaxed);
                        let fraction = if total == 0 { 0.0 } else { (done as f32 / total as f32).min(1.0) };
                        ui.add(egui::ProgressBar::new(fraction).desired_width((ui.available_width() - 30.0).max(40.0)).desired_height(6.0))
                            .on_hover_text(format!("{} of {}", format_size(done), format_size(total)));
                        let button = crate::widgets::small_icon(ui, chrome, icons::X_CIRCLE, "Cancel\nStop this transfer and discard the partial copy.", true);
                        drawn.push((item.id, button.rect));
                        if button.clicked() {
                            cancel = Some(item.id);
                        }
                    }
                    TransferState::Finished => {
                        ui.label(egui::RichText::new("Done").size(11.0).color(chrome.secondary));
                    }
                    TransferState::Cancelled | TransferState::Failed(_) => {
                        let (text, color) = match &item.state {
                            TransferState::Failed(message) => (message.as_str(), chrome.danger),
                            _ => ("Cancelled", chrome.secondary),
                        };
                        ui.add(egui::Label::new(egui::RichText::new(text).size(11.0).color(color)).truncate()).on_hover_text(text);
                        let link = ui.link(egui::RichText::new("Retry").size(11.0));
                        drawn.push((item.id, link.rect));
                        if link.on_hover_text("Retry\nRun this transfer again from the start.").clicked() {
                            retry = Some(item.id);
                        }
                    }
                }
            });
        }
        for item in &mut self.transfers {
            item.button = drawn.iter().find(|(id, _)| *id == item.id).map(|(_, r)| *r);
        }
        // Cancelled at once: the worker stops at its next chunk or reply and removes its partial copy, but a
        // request to a host that has gone quiet can take up to 30 s to end, and the strip shouldn't wait for it.
        if let Some(id) = cancel
            && let Some(item) = self.transfers.iter_mut().find(|t| t.id == id)
        {
            item.cancel.store(true, Ordering::SeqCst);
            item.state = TransferState::Cancelled;
        }
        if let Some(id) = retry {
            self.retry(id);
        }
        if clear {
            self.transfers.retain(|t| t.state == TransferState::Running);
        }
    }

    fn alerts(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let _ = shared;
        let Some(alert) = &mut self.alert else { return };
        let mut close = false;
        let mut delete = None;
        let mut named = None;
        let modal = egui::Modal::new(self.id.with("alert")).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18).fill(chrome.panel));
        modal.show(ctx, |ui| {
            ui.set_width(360.0);
            match alert {
                Alert::Message { title, text } => {
                    ui.label(egui::RichText::new(title.as_str()).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(text.as_str());
                    ui.add_space(10.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("OK").on_hover_text("Close this message.").clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            close = true;
                        }
                    });
                }
                Alert::ConfirmDelete { names } => {
                    let (message, detail) = delete_question(names);
                    ui.label(egui::RichText::new(message).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(detail);
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Cancel is the default: Return and Esc both cancel.
                        let cancel = ui.add(egui::Button::new(egui::RichText::new("Cancel").color(Color32::WHITE)).fill(chrome.accent)).on_hover_text("Keep the items.");
                        if cancel.clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                            close = true;
                        }
                        if ui.button("Delete").on_hover_text("Delete them permanently.").clicked() {
                            close = true;
                            delete = Some(names.clone());
                        }
                    });
                }
                Alert::AskName { purpose, title, message, text, focus } => {
                    ui.label(egui::RichText::new(title.as_str()).strong().size(14.0));
                    ui.add_space(6.0);
                    ui.label(message.as_str());
                    ui.add_space(6.0);
                    let edit = egui::TextEdit::singleline(text).desired_width(280.0).show(ui);
                    edit.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Name"));
                    if *focus {
                        // Select the name without its extension, ready to type over.
                        *focus = false;
                        edit.response.request_focus();
                        let stem = Path::new(text.as_str()).file_stem().map(|s| s.to_string_lossy().chars().count()).unwrap_or(0);
                        let end = if stem == 0 { text.chars().count() } else { stem };
                        let mut state = edit.state.clone();
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
                        state.store(ui.ctx(), edit.response.id);
                    }
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ok = ui.add(egui::Button::new(egui::RichText::new("OK").color(Color32::WHITE)).fill(chrome.accent)).on_hover_text(crate::commands::keys("OK (Return)\nUse this name."));
                        if ok.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                            close = true;
                            named = Some((purpose.clone(), text.clone()));
                        }
                        if ui.button("Cancel").on_hover_text("Cancel (Esc)\nKeep things as they are.").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            close = true;
                        }
                    });
                }
            }
        });
        if close {
            self.alert = None;
        }
        if let Some((purpose, name)) = named {
            self.name_chosen(purpose, name);
        }
        if let Some(names) = delete {
            self.delete_now(names);
        }
    }
}

impl Drop for Explorer {
    fn drop(&mut self) {
        if let Some(channel) = self.admin.take() {
            channel.stop();
        }
        for item in &self.transfers {
            item.cancel.store(true, Ordering::SeqCst);
        }
    }
}

/// The hover text of Move to Trash, which is Move to Recycle Bin on Windows.
const TRASH_HINT: &str = if cfg!(windows) {
    "Move the selected items to the Recycle Bin. Undo puts them back."
} else {
    "Move the selected items to the Trash. Undo puts them back."
};

fn delete_question(names: &[String]) -> (String, String) {
    let message = match names {
        [one] => format!("Delete “{one}” permanently?"),
        many => format!("Delete {} items permanently?", many.len()),
    };
    (message, "This can't be undone: deleted items don't go to the Trash. Folders are deleted with everything inside.".into())
}

fn run_transfer(job: &TransferJob, total: &AtomicU64, done: &AtomicU64, cancel: &AtomicBool) -> Result<(), String> {
    let progress = |n: u64| {
        done.fetch_add(n, Ordering::Relaxed);
    };
    match job {
        TransferJob::Upload { local, folder, channel } => {
            total.store(transfer::local_size(local), Ordering::Relaxed);
            channel.with_own(|c| Transfer::new(c).with_progress(progress).with_cancel(cancel).upload_into(local, folder).map(|_| ()))
        }
        TransferJob::Download { remote, folder, channel } => channel.with_own(|c| {
            total.store(Transfer::new(c).size(remote).unwrap_or(0), Ordering::Relaxed);
            Transfer::new(c).with_progress(progress).with_cancel(cancel).download_into(remote, folder).map(|_| ())
        }),
    }
    .map_err(|e| if transfer::is_cancelled(&e) { transfer::CANCELLED.to_string() } else { e.to_string() })
}

/// True when the explorer's paths are Windows paths (`C:\\Users\\…`): this PC's own folders on Windows. A host's
/// folders, and every folder on the Mac and Linux, are `/…` paths.
fn windows_paths(host: &Host) -> bool {
    cfg!(windows) && *host == Host::Local
}

/// `name` inside `folder`, in the host's kind of path.
fn join(host: &Host, folder: &str, name: &str) -> String {
    if windows_paths(host) { Path::new(folder).join(name).display().to_string() } else { sftp::remote_join(folder, name) }
}

/// The folder that holds `path` (a root is its own).
fn parent(host: &Host, path: &str) -> String {
    if windows_paths(host) {
        Path::new(path).parent().map_or_else(|| path.to_string(), |p| p.display().to_string())
    } else {
        sftp::parent_path(path)
    }
}

/// The last part of `path`; for a root, the root itself (`/` or `C:\\`).
fn last_name(host: &Host, path: &str) -> String {
    let name = if windows_paths(host) {
        Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        sftp::file_name(path).to_string()
    };
    if name.is_empty() { if windows_paths(host) { path.to_string() } else { "/".into() } } else { name }
}

/// True for a path that starts at a root rather than the current folder.
fn is_absolute(host: &Host, text: &str) -> bool {
    if windows_paths(host) { Path::new(text).is_absolute() || text.starts_with('\\') } else { text.starts_with('/') }
}

/// The breadcrumb's parts: (name, path) from the root down.
fn crumbs(host: &Host, folder: &str) -> Vec<(String, String)> {
    if windows_paths(host) {
        let mut out = Vec::new();
        let mut built = PathBuf::new();
        for part in Path::new(folder).components() {
            built.push(part.as_os_str());
            if matches!(part, std::path::Component::RootDir) {
                continue;
            }
            let name = part.as_os_str().to_string_lossy().trim_end_matches('\\').to_string();
            let path = if matches!(part, std::path::Component::Prefix(_)) { format!("{name}\\") } else { built.display().to_string() };
            out.push((name, path));
        }
        return out;
    }
    let mut segments = vec![("/".to_string(), "/".to_string())];
    let mut built = String::new();
    for part in folder.split('/').filter(|p| !p.is_empty()) {
        built.push('/');
        built.push_str(part);
        segments.push((part.to_string(), built.clone()));
    }
    segments
}

fn normalize(path: &str) -> String {
    if cfg!(windows) && !path.starts_with('/') { windows_normalize(path) } else { sftp::normalize_path(path) }
}

/// A Windows path with `.` and `..` worked out and `/` turned into `\` ("C:\a\b/../c" is "C:\a\c"); `..` never
/// climbs above the drive.
fn windows_normalize(path: &str) -> String {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.display().to_string()
}

/// "this Mac" on the Mac, "this computer" elsewhere.
pub fn local_label() -> String {
    if cfg!(target_os = "macos") { "this Mac".into() } else { "this computer".into() }
}

/// The side pane's and the bars' background: a shade off the list's.
fn side_fill(chrome: &Chrome) -> Color32 {
    chrome.sidebar
}

/// The file list's background: the window's in the dark look, white in the light one.
fn list_fill(chrome: &Chrome) -> Color32 {
    chrome.view
}

fn hairline(ui: &egui::Ui, y: f32, left: f32, right: f32, chrome: &Chrome) {
    let y = y.round() - 0.5;
    ui.painter().line_segment([pos2(left, y), pos2(right, y)], egui::Stroke::new(1.0, chrome.separator));
}

fn widgets_icon(icon: &str, size: f32, color: Color32) -> egui::RichText {
    crate::widgets::icon_text(icon, size).color(color)
}

fn place_icon(name: &str) -> &'static str {
    match name {
        "home" => icons::HOUSE,
        "desktop" => icons::APP_WINDOW,
        "documents" => icons::FILE_TEXT,
        "downloads" => icons::ARROW_CIRCLE_DOWN,
        "movies" | "videos" => icons::FILM_STRIP,
        "music" => icons::MUSIC_NOTE,
        "pictures" => icons::IMAGE,
        "computer" => icons::MONITOR,
        "trash" => icons::TRASH,
        "drive" => icons::HARD_DRIVE,
        _ => icons::FOLDER,
    }
}

/// A side pane row: icon and name, lit under the pointer. (Screen readers hear which one is the folder shown.)
fn place_row(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, name: &str, path: &str, current: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(SIDE, 32.0), Sense::click());
    let tile = Rect::from_min_max(pos2(rect.left() + 10.0, rect.top() + 3.0), pos2(rect.right() - 10.0, rect.bottom() - 3.0));
    if response.hovered() {
        ui.painter().rect_filled(tile, 5.0, chrome.button_fill);
    }
    ui.painter().text(pos2(rect.left() + 29.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::new(19.0, FontFamily::Name(crate::fonts::ICONS.into())), chrome.secondary);
    let clip = Rect::from_min_max(pos2(rect.left() + 46.0, rect.top()), pos2(rect.right() - 12.0, rect.bottom()));
    // A name too long for the pane ends in "…"; the hover text has it in full.
    let shown = elide_end(ui, name, FontId::proportional(13.0), clip.width());
    ui.painter_at(clip).text(pos2(clip.left(), rect.center().y), Align2::LEFT_CENTER, shown, FontId::proportional(13.0), chrome.text);
    // A list item, not a button: Windows reports "selected" only for list items, tabs and the like.
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, current, name));
    // The full name, then the path broken after its separators, as the path's folders have it; screen readers get it
    // unbroken.
    describe(&response, &format!("{name}\nOpen {path}"));
    inset_hover_ui(response, |ui| {
        let room = (ui.ctx().content_rect().width() - ui.style().spacing.menu_margin.sum().x - 2.0 * HOVER_INSET).min(ui.style().spacing.tooltip_width);
        ui.set_max_width(room);
        ui.label(format!("{name}\n{}", path_lines(ui, &format!("Open {path}"), room)));
    })
}

/// The least gap between a hover text and the window's sides: the side pane's inset.
const HOVER_INSET: f32 = 8.0;

/// `add_contents` as `response`'s hover text, kept `HOVER_INSET` points in from the window's four edges: below the
/// control, or above it when only there it keeps that inset. egui's own hover text stops only at the window's edge, so
/// a side pane row's, which starts at that edge, sat 1 point from it (HI1b).
fn inset_hover_ui(response: egui::Response, add_contents: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let ctx = response.ctx.clone();
    let room = ctx.content_rect().shrink(HOVER_INSET);
    // Last frame's size of this hover text (none on its first, unseen sizing frame).
    let size = egui::AreaState::load(&ctx, egui::Tooltip::next_tooltip_id(&ctx, response.id)).and_then(|s| s.size).unwrap_or(Vec2::ZERO);
    let anchor = response.interact_rect;
    let left = anchor.left().min(room.right() - size.x).max(room.left());
    // egui's gap between a hover text and its control.
    let gap = 4.0;
    let below = anchor.bottom() + gap + size.y <= room.bottom();
    let above = anchor.top() - gap - size.y >= room.top();
    // Neither keeps the inset (a tall text in a short window): the side with more room.
    let more_below = room.bottom() - anchor.bottom() >= anchor.top() - room.top();
    let align = if below || (!above && more_below) { egui::RectAlign::BOTTOM_START } else { egui::RectAlign::TOP_START };
    let mut tip = egui::Tooltip::for_enabled(&response);
    tip.popup = tip.popup.anchor(anchor.translate(vec2(left - anchor.left(), 0.0))).align(align).align_alternatives(&[]);
    tip.show(add_contents);
    response
}

/// The hover text as the control's accessible description, as egui's own `on_hover_text` sets it (a hover text placed
/// by hand through `Tooltip` sets none).
fn describe(response: &egui::Response, text: &str) {
    if response.ctx.has_accesskit_node(response.id) {
        response.ctx.accesskit_node_builder(response.id, |node| node.set_description(text));
    }
}

/// `text` shortened at its end with "…" until it fits `width` points in `font`.
fn elide_end(ui: &egui::Ui, text: &str, font: FontId, width: f32) -> String {
    let fits = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x) <= width;
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len();
    while keep > 0 {
        keep -= 1;
        let shortened: String = chars[..keep].iter().collect::<String>().trim_end().to_string() + "…";
        if fits(&shortened) {
            return shortened;
        }
    }
    "…".into()
}

/// A path folder as last drawn: name, folder, button, the text shown, its letters' ink and a capital's ink there.
type Crumb = (String, String, Rect, String, Rect, Rect);

/// A path for a hover text `room` points wide, broken into lines after its separators, so a long path wraps between
/// folder names rather than inside one (egui would break at a "-" or "." first).
fn path_lines(ui: &egui::Ui, path: &str, room: f32) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = |text: &str| ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x;
    let mut lines: Vec<String> = vec![String::new()];
    for piece in path.split_inclusive(['/', '\\']) {
        let line = lines.last_mut().unwrap();
        if !line.is_empty() && width(&format!("{line}{piece}")) > room {
            lines.push(piece.to_string());
        } else {
            line.push_str(piece);
        }
    }
    lines.join("\n")
}

/// Where a laid-out text's letters put ink, relative to its galley: the box around every drawn glyph.
fn ink(galley: &egui::Galley) -> Rect {
    let mut ink = Rect::NOTHING;
    for row in &galley.rows {
        for glyph in &row.glyphs {
            if !glyph.uv_rect.is_nothing() {
                let min = row.pos + glyph.pos.to_vec2() + glyph.uv_rect.offset;
                ink = ink.union(Rect::from_min_size(min, glyph.uv_rect.size));
            }
        }
    }
    ink
}

/// A rounded, filled navigation button with an icon, for the location bar.
#[expect(clippy::too_many_arguments, reason = "a drawing helper: each argument is one visible property")]
fn nav_button(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, label: &str, hint: &str, width: f32, enabled: bool, on: Option<bool>, tint: Option<Color32>) -> egui::Response {
    let hint = &crate::commands::keys(hint);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), if enabled { Sense::click() } else { Sense::hover() });
    crate::widgets::describe(ui, &response, hint);
    let response = response.on_hover_text(hint);
    let fill = if on == Some(true) && tint.is_none() {
        chrome.accent_fill
    } else if enabled && response.is_pointer_button_down_on() {
        chrome.button_hover.gamma_multiply(1.6)
    } else if enabled && response.hovered() {
        chrome.button_hover
    } else {
        chrome.button_fill
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    let color = match (enabled, tint, on) {
        (false, _, _) => chrome.secondary.gamma_multiply(0.5),
        (true, Some(tint), _) => tint,
        (true, None, Some(true)) => chrome.accent,
        _ => chrome.text,
    };
    crate::widgets::paint_icon(ui.painter(), rect.center(), icon, 16.0, color, fill);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, enabled, label);
        info.selected = on;
        info
    });
    let id = match label {
        "Back" => "explorer.back",
        "Forward" => "explorer.forward",
        "Parent folder" => "explorer.up",
        "Home folder" => "explorer.home",
        "Edit location" => "explorer.location",
        "Reload" => "explorer.reload",
        "Show hidden files" => "explorer.hiddenFiles",
        "Bookmark" => "explorer.bookmarkFolder",
        "Administrator mode" => "explorer.administrator",
        "File actions" => "explorer.actions",
        _ => "",
    };
    if !id.is_empty() {
        crate::widgets::identify(ui, &response, id);
    }
    response
}

/// Opens a file, folder or web address with the app this computer uses for it.
pub fn open_with_default_app(path: impl AsRef<std::ffi::OsStr>) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("/usr/bin/open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    #[cfg(windows)]
    {
        shell_open(shell_file(&path.as_ref().to_string_lossy()))
    }
    #[cfg(unix)]
    {
        command.arg(path.as_ref());
        let mut child = command.spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// What ShellExecute is given to open: the whole text as one name, whatever characters it holds (no command line is
/// made of it), with Windows' own slashes in a path. None for a name with a NUL, which would cut it short.
#[cfg(any(windows, test))]
fn shell_file(target: &str) -> Option<Vec<u16>> {
    let text = if ht_core::links::scheme(target).is_some() { target.to_string() } else { target.replace('/', "\\") };
    (!text.is_empty() && !text.contains('\0')).then(|| text.encode_utf16().chain([0]).collect())
}

/// Opens through the shell on a thread of its own, since a slow handler would hold the window up. An error that comes
/// at once is returned.
#[cfg(windows)]
fn shell_open(file: Option<Vec<u16>>) -> std::io::Result<()> {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file = file.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let (done, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: `file` ends in a NUL and outlives the call; the other pointers may be null. COM is closed on this
        // same thread, and only when it was opened.
        let code = unsafe {
            let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
            let result = ShellExecuteW(std::ptr::null_mut(), std::ptr::null(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
            if com {
                CoUninitialize();
            }
            result as usize
        };
        let _ = done.send(code);
    });
    match answer.recv_timeout(std::time::Duration::from_millis(250)) {
        // Over 32 is success; the rest are the shell's error numbers.
        Ok(code) if code <= 32 => Err(std::io::Error::from_raw_os_error(code as i32)),
        _ => Ok(()),
    }
}

fn reveal(paths: &[PathBuf]) -> std::io::Result<()> {
    let Some(first) = paths.first() else { return Ok(()) };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg("-R").args(paths);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(first.parent().unwrap_or(first));
        c
    };
    #[cfg(windows)]
    let mut command = {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{}", first.display()));
        c
    };
    let _ = first;
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::shell_file;

    #[test]
    fn windows_opens_the_whole_name_and_nothing_in_it_is_read() {
        let text = |target: &str| shell_file(target).map(|w| String::from_utf16(&w).unwrap());
        assert_eq!(text("C:\\a&calc.exe^%PATH%.txt").as_deref(), Some("C:\\a&calc.exe^%PATH%.txt\0"));
        assert_eq!(text("C:\\My Files/x.txt").as_deref(), Some("C:\\My Files\\x.txt\0"));
        assert_eq!(text("https://h/a?b=1&c=2").as_deref(), Some("https://h/a?b=1&c=2\0"));
        assert_eq!(text("C:\\a\0b"), None);
        assert_eq!(text(""), None);
    }
}
