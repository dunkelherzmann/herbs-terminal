//! Every command the window can run, with its menu title, shortcut and hover text.
//! The Main Menu, the keyboard shortcuts and the test bridge all go through this one table.

use egui::{Key, KeyboardShortcut, Modifiers};

/// Whether the app can keep its windows above other apps' windows. GNOME on Wayland lets only the person do that,
/// from the window's own menu.
pub const KEEP_ON_TOP_AVAILABLE: bool = cfg!(any(target_os = "macos", windows));

/// The hover text of Keep on Top where the app can't do it itself.
pub const KEEP_ON_TOP_ELSEWHERE: &str = "On Linux the window manager keeps a window above the others: press Alt+Space in this window and choose Always on Top.";

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    NewTab,
    NewWindow,
    ConnectSsh,
    SelectTab(usize),
    SelectLastTab,
    FindInTerminal,
    FindNext,
    FindPrevious,
    UseSelectionForFind,
    JumpToSelection,
    PreviousMark,
    NextMark,
    SelectLastCommand,
    ClearToPreviousMark,
    ZoomBigger,
    ZoomSmaller,
    ZoomDefault,
    ColorScheme(String),
    ColorPreset(String),
    ImportPreset,
    RestoreDefaults,
    ToggleFullScreen,
    KeepOnTop,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    PasteEscaped,
    PasteSelection,
    PasteEscapedSelection,
    AdvancedPaste,
    CopyAsHtml,
    SelectAll,
    SelectNone,
    ClearToStart,
    ClearScrollback,
    ExportSession,
    ExportSelectedText,
    /// A picture of the whole session, scrollback included.
    TakeScreenshot,
    /// A picture of the lines in view.
    TakeScreenshotOfScreen,
    SplitVertically,
    SplitHorizontally,
    ClosePane,
    NextPane,
    PreviousPane,
    MultiExec,
    RunCommandOnHosts,
    NewTabWithProfile(String),
    UseProfile(String),
    Disconnect,
    PreviousTab,
    NextTab,
    RenameTab,
    MoveTabLeft,
    MoveTabRight,
    CloseOtherTabs,
    DuplicateTab,
    UndoCloseTab,
    RecordMacro,
    PlayMacro(String),
    UnlockMacros,
    ManageMacros,
    PinTab,
    MoveTabToNewWindow,
    Print,
    ReadOnly,
    Inspector,
    TabOverview,
    OptionAsMeta,
    MouseReporting,
    Reset,
    HardReset,
    SecureKeyboardEntry,
    Minimize,
    WindowZoom,
    Settings,
    About,
    Hide,
    Quit,
    CloseTab,
    CloseWindow,
    SwitchView,
    Snippets,
    ManageLogins,
    Search,
    RestoreDefaultSize,
    MakeSizeDefault,
}

const fn cmd() -> Modifiers {
    Modifiers::COMMAND
}

/// The shortcut for a command, in menus, hints and on the keyboard.
/// The keys chosen in Settings ▸ Shortcuts come first; keys given to another command there are no longer this one's.
pub fn shortcut(command: &Command) -> Option<KeyboardShortcut> {
    match crate::shortcuts::changed(command) {
        Some(keys) => keys,
        None => default_shortcut(command).filter(|s| !crate::shortcuts::taken_by_another(command, &crate::shortcuts::normal(s.modifiers, s.logical_key))),
    }
}

/// The shortcut a command has until it's changed, following macOS Terminal on the Mac and Linux terminals elsewhere
/// (spec §2, §11).
pub fn default_shortcut(command: &Command) -> Option<KeyboardShortcut> {
    let mac = cfg!(target_os = "macos");
    let c = cmd();
    let cs = Modifiers { shift: true, ..c };
    let ca = Modifiers { alt: true, ..c };
    let ctrl_alt = Modifiers { ctrl: true, alt: true, ..Modifiers::NONE };
    let ctrl_shift = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
    let k = |m: Modifiers, key: Key| Some(KeyboardShortcut::new(m, key));
    use Command::*;
    if mac {
        match command {
            NewTab => k(c, Key::T),
            NewWindow => k(c, Key::N),
            CloseTab => k(c, Key::W),
            ExportSession => k(c, Key::S),
            ExportSelectedText => k(cs, Key::S),
            TakeScreenshot => k(Modifiers { alt: true, ..cs }, Key::S),
            TakeScreenshotOfScreen => k(Modifiers { ctrl: true, ..ca }, Key::S),
            SplitVertically => k(c, Key::D),
            SplitHorizontally => k(cs, Key::D),
            ClosePane => k(ca, Key::W),
            // iTerm2's key.
            UndoCloseTab => k(cs, Key::T),
            Print => k(c, Key::P),
            // Terminal.app's key for its inspector.
            Inspector => k(c, Key::I),
            TabOverview => k(cs, Key::O),
            NextPane => k(ca, Key::ArrowRight),
            PreviousPane => k(ca, Key::ArrowLeft),
            MultiExec => k(cs, Key::M),
            ConnectSsh => k(cs, Key::K),
            PreviousTab => k(cs, Key::OpenBracket),
            NextTab => k(cs, Key::CloseBracket),
            RenameTab => k(cs, Key::I),
            Reset => k(ca, Key::R),
            HardReset => k(Modifiers { ctrl: true, ..ca }, Key::R),
            ClearToStart => k(c, Key::K),
            ClearScrollback => k(ca, Key::K),
            ZoomBigger => k(c, Key::Equals),
            ZoomSmaller => k(c, Key::Minus),
            ZoomDefault => k(c, Key::Num0),
            Copy => k(c, Key::C),
            // iTerm2's keys for Copy with Styles and Advanced Paste.
            CopyAsHtml => k(ca, Key::C),
            AdvancedPaste => k(ca, Key::V),
            Paste => k(c, Key::V),
            PasteEscaped => k(Modifiers { ctrl: true, ..c }, Key::V),
            Cut => k(c, Key::X),
            SelectAll => k(c, Key::A),
            SelectNone => k(cs, Key::A),
            PasteSelection => k(cs, Key::V),
            // Terminal's keys for its View ▸ Allow Mouse Reporting and Use Option as Meta Key.
            MouseReporting => k(c, Key::R),
            OptionAsMeta => k(ca, Key::O),
            Undo => k(c, Key::Z),
            Redo => k(cs, Key::Z),
            FindInTerminal | Search => k(c, Key::F),
            FindNext => k(c, Key::G),
            FindPrevious => k(cs, Key::G),
            UseSelectionForFind => k(c, Key::E),
            JumpToSelection => k(c, Key::J),
            // Terminal.app's keys.
            PreviousMark => k(c, Key::ArrowUp),
            NextMark => k(c, Key::ArrowDown),
            ClearToPreviousMark => k(c, Key::L),
            Settings => k(c, Key::Comma),
            Minimize => k(c, Key::M),
            Hide => k(c, Key::H),
            Quit => k(c, Key::Q),
            ToggleFullScreen => k(Modifiers { ctrl: true, ..c }, Key::F),
            KeepOnTop => k(Modifiers { ctrl: true, ..c }, Key::T),
            SelectTab(i) => digit(*i).and_then(|key| k(c, key)),
            SelectLastTab => k(c, Key::Num9),
            _ => None,
        }
    } else {
        match command {
            NewTab => k(ctrl_shift, Key::T),
            NewWindow => k(ctrl_shift, Key::N),
            CloseTab => k(ctrl_shift, Key::W),
            ExportSession => k(ctrl_shift, Key::S),
            ExportSelectedText => k(ctrl_alt, Key::S),
            TakeScreenshot => k(Modifiers { shift: true, ..ctrl_alt }, Key::S),
            TakeScreenshotOfScreen => k(Modifiers { shift: true, ..ctrl_alt }, Key::C),
            Copy => k(ctrl_shift, Key::C),
            Paste => k(ctrl_shift, Key::V),
            PasteEscaped => k(ctrl_alt, Key::V),
            AdvancedPaste => k(Modifiers { shift: true, ..ctrl_alt }, Key::V),
            // Ptyxis's key; Ctrl+A stays the shell's (start of the line).
            SelectAll => k(ctrl_shift, Key::A),
            // xterm's key for pasting the selection.
            PasteSelection => k(Modifiers::SHIFT, Key::Insert),
            FindInTerminal | Search => k(ctrl_shift, Key::F),
            // Ptyxis's keys for the next and previous match.
            FindNext => k(ctrl_shift, Key::G),
            FindPrevious => k(ctrl_shift, Key::H),
            UseSelectionForFind => k(ctrl_alt, Key::E),
            JumpToSelection => k(ctrl_shift, Key::J),
            PreviousMark => k(ctrl_shift, Key::ArrowUp),
            NextMark => k(ctrl_shift, Key::ArrowDown),
            SplitVertically => k(ctrl_shift, Key::E),
            SplitHorizontally => k(ctrl_shift, Key::D),
            // Ptyxis's key.
            TabOverview => k(ctrl_shift, Key::O),
            ClosePane => k(ctrl_alt, Key::W),
            // Ptyxis's key.
            UndoCloseTab => k(Modifiers { shift: true, ..ctrl_alt }, Key::T),
            Print => k(ctrl_shift, Key::P),
            Inspector => k(ctrl_alt, Key::I),
            NextPane => k(ctrl_alt, Key::ArrowRight),
            PreviousPane => k(ctrl_alt, Key::ArrowLeft),
            MultiExec => k(ctrl_shift, Key::M),
            ConnectSsh => k(ctrl_shift, Key::K),
            SelectTab(i) => digit(*i).and_then(|key| k(Modifiers::ALT, key)),
            // Alt+9 is tab 9 on Linux, as in Ptyxis; the last tab on Windows.
            SelectLastTab if !LINUX => k(Modifiers::ALT, Key::Num9),
            PreviousTab => k(Modifiers::CTRL, Key::PageUp),
            NextTab => k(Modifiers::CTRL, Key::PageDown),
            MoveTabLeft => k(ctrl_shift, Key::PageUp),
            MoveTabRight => k(ctrl_shift, Key::PageDown),
            RenameTab => k(ctrl_shift, Key::I),
            SwitchView => k(ctrl_shift, Key::X),
            ClearToStart => k(ctrl_shift, Key::L),
            ClearScrollback => k(ctrl_alt, Key::K),
            Reset => k(ctrl_alt, Key::R),
            HardReset => k(Modifiers { shift: true, ..ctrl_alt }, Key::R),
            ZoomBigger => k(Modifiers::CTRL, Key::Plus),
            ZoomSmaller => k(Modifiers::CTRL, Key::Minus),
            ZoomDefault => k(Modifiers::CTRL, Key::Num0),
            Settings => k(Modifiers::CTRL, Key::Comma),
            ToggleFullScreen => k(Modifiers::NONE, Key::F11),
            // Ctrl+Shift+Q closes the window on Linux, as in Ptyxis, and quits on Windows.
            CloseWindow if LINUX => k(ctrl_shift, Key::Q),
            Quit if !LINUX => k(ctrl_shift, Key::Q),
            KeepOnTop if KEEP_ON_TOP_AVAILABLE => k(ctrl_alt, Key::T),
            _ => None,
        }
    }
}

const LINUX: bool = cfg!(target_os = "linux");

/// How many tabs have a number key of their own: 1–8 (9 is the last tab), or 1–9 on Linux.
pub const NUMBERED_TABS: usize = if LINUX { 9 } else { 8 };

fn digit(index: usize) -> Option<Key> {
    [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9]
        .get(index)
        .filter(|_| index < NUMBERED_TABS)
        .copied()
}

/// The shortcut as the menus show it (⇧⌘K on the Mac, Ctrl+Shift+K elsewhere).
pub fn shortcut_text(command: &Command) -> String {
    let Some(s) = shortcut(command) else { return String::new() };
    format_shortcut(&s)
}

pub fn format_shortcut(s: &KeyboardShortcut) -> String {
    let key = match s.logical_key {
        Key::Equals | Key::Plus => "+".to_string(),
        Key::Minus => "−".to_string(),
        Key::ArrowRight => "→".to_string(),
        Key::ArrowLeft => "←".to_string(),
        Key::ArrowUp => "↑".to_string(),
        Key::ArrowDown => "↓".to_string(),
        Key::OpenBracket => "[".to_string(),
        Key::CloseBracket => "]".to_string(),
        Key::Comma => ",".to_string(),
        Key::PageUp => "Page Up".to_string(),
        Key::PageDown => "Page Down".to_string(),
        other => other.symbol_or_name().to_string(),
    };
    let m = s.modifiers;
    if cfg!(target_os = "macos") {
        let mut t = String::new();
        if m.ctrl {
            t.push('⌃');
        }
        if m.alt {
            t.push('⌥');
        }
        if m.shift {
            t.push('⇧');
        }
        if m.mac_cmd || m.command {
            t.push('⌘');
        }
        t + &key
    } else {
        let mut parts = Vec::new();
        if m.ctrl || m.command {
            parts.push("Ctrl");
        }
        if m.alt {
            parts.push("Alt");
        }
        if m.shift {
            parts.push("Shift");
        }
        parts.push(&key);
        parts.join("+")
    }
}

/// A hint's shortcuts as this system writes them: "⇧⌘K" on the Mac, "Ctrl+Shift+K" elsewhere.
pub fn keys(text: &str) -> String {
    if cfg!(target_os = "macos") { text.to_string() } else { pc_keys(text) }
}

/// Rewrites Mac shortcut notation ("⌘F", "⇧Return", "⌥⌘D") the way Windows and Linux write it ("Ctrl+F",
/// "Shift+Enter", "Ctrl+Alt+D"), in the order Ctrl, Alt, Shift, as the menus show them.
pub fn pc_keys(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if !"⌃⌥⇧⌘".contains(c) {
            out.push(c);
            continue;
        }
        let mut held = vec![c];
        while let Some(&m) = chars.peek().filter(|m| "⌃⌥⇧⌘".contains(**m)) {
            held.push(m);
            chars.next();
        }
        // The key: a word such as "Return", or one character.
        let mut key = String::new();
        if let Some(first) = chars.next() {
            key.push(first);
            if first.is_ascii_uppercase() && chars.peek().is_some_and(|n| n.is_ascii_lowercase()) {
                while let Some(&n) = chars.peek().filter(|n| n.is_ascii_alphabetic()) {
                    key.push(n);
                    chars.next();
                }
            }
        }
        let key = match key.as_str() {
            "Return" => "Enter",
            "⌫" => "Backspace",
            "↑" => "Up",
            "↓" => "Down",
            other => other,
        };
        let mut parts = Vec::new();
        if held.contains(&'⌃') || held.contains(&'⌘') {
            parts.push("Ctrl");
        }
        if held.contains(&'⌥') {
            parts.push("Alt");
        }
        if held.contains(&'⇧') {
            parts.push("Shift");
        }
        parts.push(key);
        out.push_str(&parts.join("+"));
    }
    // The Return key on its own ("Save (Return)", "press Return") is Enter there too. Hints never use the word
    // otherwise: they say "go back" or "put back".
    let mut words = String::new();
    let mut rest = out.as_str();
    while let Some(at) = rest.find("Return") {
        let before = rest[..at].chars().next_back();
        let after = rest[at + 6..].chars().next();
        words.push_str(&rest[..at]);
        words.push_str(if before.is_some_and(char::is_alphanumeric) || after.is_some_and(char::is_alphanumeric) { "Return" } else { "Enter" });
        rest = &rest[at + 6..];
    }
    words.push_str(rest);
    words
}

/// One entry of a menu.
#[derive(Debug, Clone)]
pub enum MenuItem {
    Item { title: String, command: Command, hint: &'static str, enabled: bool, checked: Option<bool> },
    Submenu { title: String, items: Vec<MenuItem> },
    Separator,
}

impl MenuItem {
    pub fn item(title: &str, command: Command, hint: &'static str) -> MenuItem {
        MenuItem::Item { title: title.to_string(), command, hint, enabled: true, checked: None }
    }
    pub fn check(title: &str, command: Command, hint: &'static str, on: bool) -> MenuItem {
        MenuItem::Item { title: title.to_string(), command, hint, enabled: true, checked: Some(on) }
    }
    pub fn disabled(mut self, disabled: bool) -> MenuItem {
        if let MenuItem::Item { enabled, .. } = &mut self {
            *enabled = !disabled;
        }
        self
    }
    pub fn title(&self) -> &str {
        match self {
            MenuItem::Item { title, .. } | MenuItem::Submenu { title, .. } => title,
            MenuItem::Separator => "",
        }
    }
}

/// What the Main Menu needs to know about the window to show its items' states.
#[derive(Default)]
pub struct MenuContext {
    pub tabs: Vec<String>,
    pub profiles: Vec<String>,
    pub current_profile: String,
    pub presets: Vec<String>,
    pub current_preset: String,
    pub color_scheme: String,
    pub multiexec: bool,
    pub connected: bool,
    pub keep_on_top: bool,
    pub secure_entry: bool,
    /// The window has a closed tab to bring back.
    pub can_undo_close: bool,
    /// The current tab is pinned.
    pub pinned: bool,
    /// The focused terminal has selected text (Export Selected Text, Use Selection for Find, Jump to Selection).
    pub has_selection: bool,
    /// The focused pane's profile uses Option as Meta.
    pub option_as_meta: bool,
    /// Programs in the focused pane may use the mouse.
    pub mouse_reporting: bool,
    /// The focused pane is read-only, and the inspector is open.
    pub read_only: bool,
    pub inspector: bool,
    /// The tab overview is showing.
    pub overview: bool,
    /// A macro is being recorded in this window; the saved ones, and whether they need the Administrator Password.
    pub recording: bool,
    pub macros: Vec<String>,
    pub macros_locked: bool,
}

pub fn edit_items(standard: bool) -> Vec<MenuItem> {
    use Command::*;
    let mut items = Vec::new();
    if standard {
        items.extend([
            MenuItem::item("Undo", Undo, "Undo the last change in the focused field."),
            MenuItem::item("Redo", Redo, "Redo what was undone."),
            MenuItem::Separator,
            MenuItem::item("Cut", Cut, "Cut the selection to the clipboard."),
            MenuItem::item("Copy", Copy, "Copy the selection to the clipboard as plain text."),
            MenuItem::item("Copy as HTML", CopyAsHtml, "Copy the selection with its colors, for apps that take styled text; others get plain text."),
            MenuItem::item("Paste", Paste, "Paste the clipboard."),
            MenuItem::item("Paste Escaped Text", PasteEscaped, "Paste the clipboard quoted for the shell, so it's taken literally."),
            MenuItem::item("Advanced Paste…", AdvancedPaste, "Show the clipboard's text to change before pasting it."),
            MenuItem::item("Select All", SelectAll, "Select everything."),
            MenuItem::item("Select None", SelectNone, "Clear the selection."),
            MenuItem::item("Paste Selection", PasteSelection, "Type the selected text, without copying it."),
            MenuItem::item("Paste Escaped Selection", PasteEscapedSelection, "Type the selected text quoted for the shell, without copying it."),
            MenuItem::Separator,
        ]);
    }
    items.extend([
        MenuItem::item("Find Next", FindNext, "Go to the next match of the find bar's text."),
        MenuItem::item("Find Previous", FindPrevious, "Go to the previous match of the find bar's text."),
        MenuItem::item("Use Selection for Find", UseSelectionForFind, "Search for the selected text."),
        MenuItem::item("Jump to Selection", JumpToSelection, "Scroll the selected text into view."),
        MenuItem::Separator,
        MenuItem::item("Jump to Previous Mark", PreviousMark, "Scroll back to the line of the command before. Return marks each line it's pressed on."),
        MenuItem::item("Jump to Next Mark", NextMark, "Scroll forward to the line of the next command."),
        MenuItem::item("Select Last Command", SelectLastCommand, "Select the last command typed and what it printed."),
        MenuItem::item("Clear to Previous Mark", ClearToPreviousMark, "Take the last command and what it printed off the screen."),
        MenuItem::Separator,
    ]);
    items.push(MenuItem::item("Clear to Start", ClearToStart, "Clear the screen and scrollback above the prompt."));
    items.push(MenuItem::item("Clear Scrollback", ClearScrollback, "Forget the lines scrolled off the screen."));
    items
}

/// Shell ▸ Macros: record one, play one, manage them.
fn macro_items(c: &MenuContext) -> Vec<MenuItem> {
    use Command::*;
    let mut items = vec![
        if c.recording {
            MenuItem::item("Stop Recording…", RecordMacro, "End the recording and give the macro a name.")
        } else {
            MenuItem::item("Start Recording", RecordMacro, "Keep what you type, paste and send into this terminal, with its pauses, to play it again later. Passwords you type are kept too.")
        },
        MenuItem::Separator,
    ];
    if c.macros_locked {
        items.push(MenuItem::item("Unlock…", UnlockMacros, "Enter the Administrator Password to play your macros."));
    } else if c.macros.is_empty() {
        items.push(MenuItem::item("No Macros", PlayMacro(String::new()), "Macros you record are listed here.").disabled(true));
    } else {
        items.extend(c.macros.iter().map(|m| MenuItem::item(m, PlayMacro(m.clone()), "Type this macro again, with its pauses. Esc stops it.")));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::item("Manage Macros…", ManageMacros, "Rename or delete macros."));
    items
}

/// The two screenshots, in the Shell menu and in the camera button's menu.
pub fn screenshot_items() -> [MenuItem; 2] {
    use Command::*;
    [
        MenuItem::item("Screenshot of Visible Screen", TakeScreenshotOfScreen, "Copy the lines in view now to the clipboard as a picture."),
        MenuItem::item("Screenshot of Whole Session", TakeScreenshot, "Copy the whole session, scrollback included, to the clipboard as one picture."),
    ]
}

pub fn shell_items(c: &MenuContext) -> Vec<MenuItem> {
    use Command::*;
    let mut items = vec![
        MenuItem::item("New Tab", NewTab, "Open another local terminal in this window."),
        MenuItem::item("Export Session…", ExportSession, "Save everything in this terminal, scrollback included, to a text file."),
        MenuItem::item("Export Selected Text…", ExportSelectedText, "Save the selected text to a text file.").disabled(!c.has_selection),
    ];
    items.extend(screenshot_items());
    items.extend([
        MenuItem::item("Print…", Print, "Print everything in this terminal, scrollback included, in black on white."),
        MenuItem::item("Split Vertically", SplitVertically, "Place a new pane beside this one."),
        MenuItem::item("Split Horizontally", SplitHorizontally, "Place a new pane below this one."),
        MenuItem::item("Close Pane", ClosePane, "Close the focused pane."),
        MenuItem::item("Select Next Pane", NextPane, "Move the focus to the next pane."),
        MenuItem::item("Select Previous Pane", PreviousPane, "Move the focus to the previous pane."),
        MenuItem::Separator,
        MenuItem::check("MultiExec", MultiExec, "Type into every terminal of this window at once.", c.multiexec),
        MenuItem::item("Run Command on Hosts…", RunCommandOnHosts, "Run one command on several machines."),
        MenuItem::Submenu { title: "Macros".into(), items: macro_items(c) },
        MenuItem::Submenu {
            title: "New Tab with Profile".into(),
            items: c.profiles.iter().map(|p| MenuItem::item(p, NewTabWithProfile(p.clone()), "Open a new tab with this profile.")).collect(),
        },
        MenuItem::Submenu {
            title: "Use Profile".into(),
            items: c
                .profiles
                .iter()
                .map(|p| MenuItem::check(p, UseProfile(p.clone()), "Use this profile in the focused terminal.", *p == c.current_profile))
                .collect(),
        },
        MenuItem::item("New Remote Connection…", ConnectSsh, "Open a remote shell."),
        MenuItem::item("Disconnect", Disconnect, "End this tab's SSH session.").disabled(!c.connected),
        MenuItem::Separator,
        MenuItem::item("Show Previous Tab", PreviousTab, "Select the tab to the left."),
        MenuItem::item("Show Next Tab", NextTab, "Select the tab to the right."),
        MenuItem::item("Rename Tab…", RenameTab, "Give this tab a name of your own."),
        MenuItem::item("Move Tab Left", MoveTabLeft, "Move this tab one place to the left."),
        MenuItem::item("Move Tab Right", MoveTabRight, "Move this tab one place to the right."),
        MenuItem::item("Duplicate Tab", DuplicateTab, "Open another tab like this one: same profile and folder, and the same host when it's connected."),
        MenuItem::item("Close Other Tabs", CloseOtherTabs, "Close every tab of this window except this one.").disabled(c.tabs.len() < 2),
        MenuItem::check("Pin Tab", PinTab, "Keep this tab at the start of the strip, with a pin in place of its close box.", c.pinned),
        MenuItem::item("Move Tab to New Window", MoveTabToNewWindow, "Put this tab in a window of its own; what runs in it keeps running.").disabled(c.tabs.len() < 2),
        MenuItem::item("Undo Close Tab", UndoCloseTab, "Open the last tab you closed again, in its folder, or on its host when it was connected.").disabled(!c.can_undo_close),
        MenuItem::Separator,
        MenuItem::item("Reset", Reset, "Reset the terminal's modes."),
        MenuItem::item("Hard Reset", HardReset, "Reset the terminal and clear its screen."),
        MenuItem::Separator,
        MenuItem::check(META_KEY_ITEM, OptionAsMeta, META_KEY_HINT, c.option_as_meta),
        MenuItem::check("Allow Mouse Reporting", MouseReporting, "Let programs such as vim and htop use the mouse in this terminal.", c.mouse_reporting),
        MenuItem::check("Read-Only", ReadOnly, "Keep typing, pastes, drops and clicks from the program in this terminal.", c.read_only),
        MenuItem::check("Terminal Inspector", Inspector, "Show what this terminal runs and how it's set up.", c.inspector),
    ]);
    if cfg!(target_os = "macos") {
        items.push(MenuItem::Separator);
        items.push(MenuItem::check("Secure Keyboard Entry", SecureKeyboardEntry, "Stop other apps from reading what you type.", c.secure_entry));
    }
    items
}

pub fn window_items(overview: bool) -> Vec<MenuItem> {
    use Command::*;
    let mut items = vec![
        MenuItem::item("Minimize", Minimize, "Put this window in the Dock."),
        MenuItem::item("Zoom", WindowZoom, "Fill the screen's free space with this window."),
        MenuItem::Separator,
        MenuItem::check("Tab Overview", TabOverview, "Show every tab of this window as a small live picture, to pick one.", overview),
    ];
    for i in 0..NUMBERED_TABS {
        items.push(MenuItem::item(&format!("Show Tab {}", i + 1), SelectTab(i), "Select this tab."));
    }
    items.push(MenuItem::item("Show Last Tab", SelectLastTab, "Select the last tab."));
    if LINUX {
        items.push(MenuItem::Separator);
        items.push(MenuItem::item("Close Window", CloseWindow, "Close this window and its tabs."));
    }
    items
}

/// The Main Menu, top to bottom.
/// The ☰ menu's last item in each system's words: Quit Herb's Terminal on the Mac, Quit on Linux, Exit on Windows.
pub const QUIT_ITEM: &str = if cfg!(target_os = "macos") {
    "Quit Herb's Terminal"
} else if cfg!(windows) {
    "Exit"
} else {
    "Quit"
};

/// The Shell menu's Meta key item: the key is Option on the Mac and Alt elsewhere.
pub const META_KEY_ITEM: &str = if cfg!(target_os = "macos") { "Use Option as Meta Key" } else { "Use Alt as Meta Key" };
pub const META_KEY_HINT: &str = if cfg!(target_os = "macos") {
    "Option+key sends Esc+key, for word movement in the shell and Emacs."
} else {
    "Alt+key sends Esc+key, for word movement in the shell and Emacs."
};
/// The same choice as Settings ▸ Terminal words it.
pub const META_KEY_SETTING: &str = if cfg!(target_os = "macos") { "Use Option as Meta key" } else { "Use Alt as Meta key" };

pub fn main_menu(c: &MenuContext) -> Vec<MenuItem> {
    use Command::*;
    let mut appearance = vec![MenuItem::Submenu {
        title: "Color scheme".into(),
        items: ["System", "Light", "Dark"]
            .iter()
            .map(|s| MenuItem::check(s, ColorScheme(s.to_string()), "Follow the system, or always use light or dark.", c.color_scheme == *s))
            .collect(),
    }];
    let mut presets = vec![MenuItem::check("macOS Terminal Basic", ColorPreset(String::new()), "The stock colors.", c.current_preset.is_empty())];
    presets.extend(c.presets.iter().map(|p| MenuItem::check(p, ColorPreset(p.clone()), "Use this color preset.", *p == c.current_preset)));
    appearance.push(MenuItem::Submenu { title: "Color preset".into(), items: presets });
    appearance.push(MenuItem::Separator);
    appearance.push(MenuItem::item("Import iTerm2 Color Preset…", ImportPreset, "Add colors from an .itermcolors file."));
    appearance.push(MenuItem::item("Restore Defaults", RestoreDefaults, "Put the font, size, cursor and colors back to the Basic look."));

    let mut items = vec![
        MenuItem::item("New Tab", NewTab, "Open another local terminal in this window."),
        MenuItem::item("New Window", NewWindow, "Open a new Herb's Terminal window."),
        MenuItem::item("Connect via SSH…", ConnectSsh, "Open a remote shell."),
        MenuItem::Submenu {
            title: "Open Tabs".into(),
            items: c.tabs.iter().enumerate().map(|(i, t)| MenuItem::item(t, SelectTab(i), "Select this tab.")).collect(),
        },
        MenuItem::Separator,
        MenuItem::item("Find in Terminal…", FindInTerminal, "Search this tab's scrollback."),
        MenuItem::Submenu {
            title: "Zoom".into(),
            items: vec![
                MenuItem::item("Bigger", ZoomBigger, "Larger text in this tab."),
                MenuItem::item("Smaller", ZoomSmaller, "Smaller text in this tab."),
                MenuItem::item("Default", ZoomDefault, "Use the font size set in Settings."),
            ],
        },
        MenuItem::Submenu { title: "Appearance".into(), items: appearance },
        MenuItem::item("Toggle Full Screen", ToggleFullScreen, "Fill the screen with this window."),
        if KEEP_ON_TOP_AVAILABLE {
            MenuItem::check("Keep on Top", KeepOnTop, "Keep Herb's Terminal above every other app's windows.", c.keep_on_top)
        } else {
            MenuItem::check("Keep on Top", KeepOnTop, KEEP_ON_TOP_ELSEWHERE, false).disabled(true)
        },
        MenuItem::Separator,
        MenuItem::Submenu { title: "Edit".into(), items: edit_items(true) },
        MenuItem::Submenu { title: "Shell".into(), items: shell_items(c) },
        MenuItem::Submenu { title: "Window".into(), items: window_items(c.overview) },
        MenuItem::Separator,
        MenuItem::item("Settings…", Settings, "Font, size, cursor, window size and color presets."),
        MenuItem::item("About Herb's Terminal", About, "Who made it, and where to find it."),
        MenuItem::Separator,
    ];
    if cfg!(target_os = "macos") {
        items.push(MenuItem::item("Hide Herb's Terminal", Hide, "Hide every window of the app."));
    }
    items.push(MenuItem::item(QUIT_ITEM, Quit, "Close every window and quit."));
    items
}

/// Commands with shortcuts the window checks every frame, in priority order.
pub fn shortcut_commands() -> Vec<Command> {
    use Command::*;
    let mut list = vec![
        NewTab, NewWindow, UndoCloseTab, Print, Inspector, TabOverview, CloseTab, CloseWindow, ExportSession, ExportSelectedText, TakeScreenshot, TakeScreenshotOfScreen, FindNext, FindPrevious,
        UseSelectionForFind, JumpToSelection, PreviousMark, NextMark, ClearToPreviousMark, SplitVertically, SplitHorizontally, ClosePane, NextPane,
        PreviousPane, MultiExec, ConnectSsh, PreviousTab, NextTab, RenameTab, MoveTabLeft, MoveTabRight, HardReset, Reset,
        ClearScrollback, ClearToStart, ZoomBigger, ZoomSmaller, ZoomDefault, PasteEscaped, AdvancedPaste, PasteSelection, CopyAsHtml, Copy, Cut, Paste, SelectAll,
        SelectNone, MouseReporting, OptionAsMeta, Search,
        Settings, Minimize, Hide, Quit, ToggleFullScreen, KeepOnTop, SwitchView, SelectLastTab,
    ];
    list.extend((0..NUMBERED_TABS).map(SelectTab));
    // Commands without keys of their own can be given some.
    for entry in crate::shortcuts::entries() {
        if entry.command != FindInTerminal && !list.contains(&entry.command) {
            list.push(entry.command);
        }
    }
    // egui lets an extra Shift or Option through when it matches a shortcut, so ⇧⌘S would also match ⌘S: the
    // shortcuts with more modifiers are tried first.
    let held = |c: &Command| shortcut(c).map_or(0, |s| s.modifiers.shift as u8 + s.modifiers.alt as u8 + s.modifiers.ctrl as u8);
    list.sort_by_key(|c| std::cmp::Reverse(held(c)));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> MenuContext {
        MenuContext {
            tabs: vec!["Terminal 1".into()],
            profiles: vec!["Basic".into()],
            current_profile: "Basic".into(),
            presets: vec!["Nord".into()],
            current_preset: String::new(),
            color_scheme: "System".into(),
            multiexec: false,
            connected: false,
            keep_on_top: false,
            secure_entry: false,
            can_undo_close: false,
            pinned: false,
            has_selection: false,
            option_as_meta: false,
            mouse_reporting: true,
            read_only: false,
            inspector: false,
            overview: false,
            ..Default::default()
        }
    }

    #[test]
    fn main_menu_has_the_macs_order() {
        let titles: Vec<String> = main_menu(&ctx()).iter().map(|i| i.title().to_string()).filter(|t| !t.is_empty()).collect();
        let start = ["New Tab", "New Window", "Connect via SSH…", "Open Tabs", "Find in Terminal…", "Zoom", "Appearance"];
        assert_eq!(&titles[..7], start);
        let edit = titles.iter().position(|t| t == "Edit").unwrap();
        assert_eq!(&titles[edit..edit + 3], ["Edit", "Shell", "Window"]);
        assert_eq!(titles.last().unwrap(), QUIT_ITEM);
    }

    #[test]
    fn shortcuts_are_unique() {
        let mut seen = std::collections::HashMap::new();
        for c in shortcut_commands() {
            if matches!(c, Command::Search) {
                continue;
            }
            if let Some(s) = shortcut(&c) {
                let key = format_shortcut(&s);
                assert!(seen.insert(key.clone(), c.clone()).is_none(), "{key} used twice ({c:?} and {:?})", seen[&key]);
            }
        }
    }

    #[test]
    fn a_shortcut_with_more_keys_is_tried_before_the_one_it_contains() {
        // Whenever two shortcuts share a key and one holds every modifier of the other and more (⇧⌘S and ⌘S), the
        // one with more comes first.
        let order: Vec<(Command, KeyboardShortcut)> = shortcut_commands().into_iter().filter_map(|c| shortcut(&c).map(|s| (c, s))).collect();
        let mods = |m: Modifiers| [m.shift, m.alt, m.ctrl, m.command || m.mac_cmd];
        let mut pairs = 0;
        for (i, (a, sa)) in order.iter().enumerate() {
            for (b, sb) in &order[i + 1..] {
                let (ma, mb) = (mods(sa.modifiers), mods(sb.modifiers));
                if sa.logical_key == sb.logical_key && ma != mb && (0..4).all(|k| !mb[k] || ma[k]) {
                    pairs += 1;
                }
                let wrong = sa.logical_key == sb.logical_key && ma != mb && (0..4).all(|k| !ma[k] || mb[k]);
                assert!(!wrong, "{b:?} has every modifier of {a:?} and more, so it must come first");
            }
        }
        assert!(pairs > 0, "no overlapping shortcuts were checked");
    }

    #[test]
    fn hints_name_keys_the_way_windows_and_linux_do() {
        assert_eq!(pc_keys("Search (⌘F)\nFind text."), "Search (Ctrl+F)\nFind text.");
        assert_eq!(pc_keys("New Connection (⇧⌘K)"), "New Connection (Ctrl+Shift+K)");
        assert_eq!(pc_keys("⌥⌘D and ⇧Return to the previous one; ⌘Return runs it."), "Ctrl+Alt+D and Shift+Enter to the previous one; Ctrl+Enter runs it.");
        assert_eq!(pc_keys("⌘+ / ⌘− / ⌘0 change it"), "Ctrl++ / Ctrl+− / Ctrl+0 change it");
        assert_eq!(pc_keys("⌘⌫"), "Ctrl+Backspace");
        assert_eq!(pc_keys("Open Parent (⌘↑)"), "Open Parent (Ctrl+Up)");
        assert_eq!(pc_keys("Hide Hidden Files (⇧⌘.)"), "Hide Hidden Files (Ctrl+Shift+.)");
        assert_eq!(pc_keys("No shortcut here."), "No shortcut here.");
        assert_eq!(pc_keys("Save (Return)\nPress Return to go there; Returns stay."), "Save (Enter)\nPress Enter to go there; Returns stay.");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_shortcuts_read_like_terminal() {
        assert_eq!(shortcut_text(&Command::ConnectSsh), "⇧⌘K");
        assert_eq!(shortcut_text(&Command::HardReset), "⌃⌥⌘R");
        assert_eq!(shortcut_text(&Command::SelectLastTab), "⌘9");
        // ⇧⌘S exports the selected text, as in Terminal.app; the picture moves to ⌥⇧⌘S.
        assert_eq!(shortcut_text(&Command::ExportSelectedText), "⇧⌘S");
        assert_eq!(shortcut_text(&Command::TakeScreenshot), "⌥⇧⌘S");
        assert_eq!(shortcut_text(&Command::TakeScreenshotOfScreen), "⌃⌥⌘S");
        assert_eq!(shortcut_text(&Command::FindNext), "⌘G");
        assert_eq!(shortcut_text(&Command::FindPrevious), "⇧⌘G");
        assert_eq!(shortcut_text(&Command::UseSelectionForFind), "⌘E");
        assert_eq!(shortcut_text(&Command::JumpToSelection), "⌘J");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_keys_follow_ptyxis() {
        assert_eq!(shortcut_text(&Command::SelectTab(8)), "Alt+9");
        assert_eq!(shortcut_text(&Command::SelectLastTab), "");
        assert_eq!(shortcut_text(&Command::CloseWindow), "Ctrl+Shift+Q");
        assert_eq!(shortcut_text(&Command::Quit), "");
        assert_eq!(shortcut_text(&Command::FindNext), "Ctrl+Shift+G");
        assert_eq!(shortcut_text(&Command::FindPrevious), "Ctrl+Shift+H");
    }
}
