//! Shortcuts you can change (Settings ▸ Shortcuts): which commands take one, the keys chosen for them, and the keys
//! that can't be taken because a terminal needs them.
//!
//! The settings file holds only what was changed, as a command's name and its keys ("shift+cmd+K", or "" for none).
//! `apply` hands them to `commands::shortcut`, so the menus, the hover texts and the keyboard all follow.

use std::cell::RefCell;
use std::collections::BTreeMap;

use egui::{Key, KeyboardShortcut, Modifiers};

use crate::commands::{self, Command, MenuItem};

thread_local! {
    /// The changed shortcuts of this process. Every window runs on one thread, and each unit test has its own.
    static CHANGED: RefCell<Vec<(Command, Option<KeyboardShortcut>)>> = const { RefCell::new(Vec::new()) };
}

/// A command whose shortcut can be changed, with the menu it's listed under.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub group: String,
    pub title: String,
    pub hint: &'static str,
    pub command: Command,
}

impl Entry {
    /// Its name in the settings file.
    pub fn key(&self) -> String {
        format!("{:?}", self.command)
    }
    /// "Shell ▸ Print…": titles repeat between menus (Edit has no Zoom, Window and the Zoom menu do).
    pub fn path(&self) -> String {
        format!("{} ▸ {}", self.group, self.title)
    }
}

/// Every command that takes a shortcut, in the menus' order, each once. Left out: menu entries that stand for a tab,
/// a profile or a color; Undo, Redo and Cut, which belong to text fields; and the two keys macOS keeps for itself.
pub fn entries() -> Vec<Entry> {
    fn walk(items: &[MenuItem], group: &str, out: &mut Vec<Entry>) {
        for item in items {
            match item {
                MenuItem::Submenu { title, items } if title != "Open Tabs" => walk(items, title, out),
                MenuItem::Item { title, command, hint, .. } => {
                    let system = cfg!(target_os = "macos") && matches!(command, Command::Quit | Command::Hide);
                    let unavailable = *command == Command::KeepOnTop && !commands::KEEP_ON_TOP_AVAILABLE;
                    let value = matches!(command, Command::ColorScheme(_) | Command::ColorPreset(_) | Command::UseProfile(_) | Command::NewTabWithProfile(_) | Command::PlayMacro(_) | Command::UnlockMacros);
                    let field = matches!(command, Command::Undo | Command::Redo | Command::Cut);
                    if !(system || unavailable || value || field) && !out.iter().any(|e| e.command == *command) {
                        out.push(Entry { group: group.to_string(), title: title.clone(), hint, command: command.clone() });
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&commands::main_menu(&commands::MenuContext::default()), "Main Menu", &mut out);
    out.push(Entry {
        group: "Main Menu".into(),
        title: "Switch Terminal / Explorer".into(),
        hint: "Show this tab's files instead of its terminal, or its terminal again.",
        command: Command::SwitchView,
    });
    // Groups whole, in the order they first appear (the submenus stand in the middle of the Main Menu).
    let mut groups: Vec<String> = Vec::new();
    for e in &out {
        if !groups.contains(&e.group) {
            groups.push(e.group.clone());
        }
    }
    out.sort_by_key(|e| groups.iter().position(|g| *g == e.group));
    out
}

/// The command the keys belong to: both searches answer to Find in Terminal's.
fn owner(command: &Command) -> &Command {
    if *command == Command::Search { &Command::FindInTerminal } else { command }
}

/// What was chosen for `command`: `None` when it wasn't changed, `Some(None)` when it has no shortcut any more.
pub fn changed(command: &Command) -> Option<Option<KeyboardShortcut>> {
    let command = owner(command);
    CHANGED.with_borrow(|c| c.iter().find(|(of, _)| of == command).map(|(_, keys)| *keys))
}

/// Whether the keys were given to a command other than `command`: its own default steps aside then.
pub fn taken_by_another(command: &Command, keys: &KeyboardShortcut) -> bool {
    let command = owner(command);
    CHANGED.with_borrow(|c| c.iter().any(|(of, k)| of != command && *k == Some(*keys)))
}

/// Takes the settings' changed shortcuts into use. Names and keys this version doesn't know are passed over, and so
/// are keys given to a second command.
pub fn apply(saved: &BTreeMap<String, String>) {
    let entries = entries();
    let mut list: Vec<(Command, Option<KeyboardShortcut>)> = Vec::new();
    for (name, text) in saved {
        let Some(entry) = entries.iter().find(|e| e.key() == *name) else { continue };
        if text.is_empty() {
            list.push((entry.command.clone(), None));
        } else if let Some(keys) = parse(text).filter(|k| needed_elsewhere(k).is_none()).filter(|k| !list.iter().any(|(_, other)| *other == Some(*k))) {
            list.push((entry.command.clone(), Some(keys)));
        }
    }
    CHANGED.with_borrow_mut(|c| *c = list);
}

/// "ctrl+alt+shift+cmd+K", as the settings file keeps it.
pub fn text(keys: &KeyboardShortcut) -> String {
    let m = keys.modifiers;
    let mut out = String::new();
    for (held, name) in [(m.ctrl, "ctrl+"), (m.alt, "alt+"), (m.shift, "shift+"), (m.command || m.mac_cmd, "cmd+")] {
        if held {
            out.push_str(name);
        }
    }
    out + keys.logical_key.name()
}

pub fn parse(text: &str) -> Option<KeyboardShortcut> {
    let mut m = Modifiers::NONE;
    let mut rest = text;
    while let Some((name, after)) = rest.split_once('+') {
        match name {
            "ctrl" => m.ctrl = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            "cmd" => m.command = true,
            _ => break,
        }
        rest = after;
    }
    Some(normal(m, Key::from_name(rest)?))
}

/// The same keys whichever way the toolkit reports them: ⌘ as `command` on the Mac, Ctrl as `ctrl` elsewhere.
pub fn normal(m: Modifiers, key: Key) -> KeyboardShortcut {
    let m = if cfg!(target_os = "macos") {
        Modifiers { alt: m.alt, ctrl: m.ctrl, shift: m.shift, command: m.command || m.mac_cmd, mac_cmd: false }
    } else {
        Modifiers { alt: m.alt, ctrl: m.ctrl || m.command, shift: m.shift, command: false, mac_cmd: false }
    };
    KeyboardShortcut::new(m, plain(key))
}

/// Shift turns the brackets into braces before the toolkit names the key; a shortcut means the key itself.
fn plain(key: Key) -> Key {
    match key {
        Key::OpenCurlyBracket => Key::OpenBracket,
        Key::CloseCurlyBracket => Key::CloseBracket,
        other => other,
    }
}

/// Whether the key is a letter, an arrow, a function key and the like, the same on every keyboard layout. Digits and
/// symbols need Shift or Option on some layouts, so those held besides the shortcut's own are let through.
fn same_on_every_layout(key: Key) -> bool {
    let name = key.name();
    let letter = name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic();
    letter || is_function(key) || is_editing(key)
}

fn is_function(key: Key) -> bool {
    let name = key.name();
    name.strip_prefix('F').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_editing(key: Key) -> bool {
    matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::PageUp | Key::PageDown | Key::Home | Key::End
        | Key::Insert | Key::Delete | Key::Enter | Key::Tab | Key::Space | Key::Backspace | Key::Escape)
}

/// Takes the shortcut's key press out of the frame's events; true when it was there. Letters and named keys need
/// exactly the shortcut's modifiers: ⇧⌘S doesn't run ⌘S's command, even once nothing uses ⇧⌘S.
pub fn consume(input: &mut egui::InputState, shortcut: &KeyboardShortcut) -> bool {
    let wanted = normal(shortcut.modifiers, shortcut.logical_key);
    let mut found = false;
    input.events.retain(|event| {
        let egui::Event::Key { key, modifiers, pressed: true, .. } = event else { return true };
        let pressed = normal(*modifiers, *key);
        let hit = pressed == wanted
            || (pressed.logical_key == wanted.logical_key && !same_on_every_layout(wanted.logical_key) && modifiers.matches_logically(shortcut.modifiers));
        found |= hit;
        !hit
    });
    found
}

/// Why a shortcut can't have these keys: typing, the shell and text fields need them.
pub fn needed_elsewhere(keys: &KeyboardShortcut) -> Option<&'static str> {
    let KeyboardShortcut { modifiers: m, logical_key: key } = *keys;
    let mac = cfg!(target_os = "macos");
    let letter = key.name().len() == 1 && key.name().as_bytes()[0].is_ascii_alphabetic();
    let digit = key.name().len() == 1 && key.name().as_bytes()[0].is_ascii_digit();
    if key == Key::Escape {
        return Some("Esc is kept for programs in the terminal.");
    }
    if m.command || (m.ctrl && m.alt) || (m.ctrl && m.shift && !mac) {
        return None;
    }
    if m.ctrl {
        let free = is_function(key) || matches!(key, Key::PageUp | Key::PageDown | Key::Comma | Key::Period | Key::Plus | Key::Minus | Key::Equals | Key::Num0 | Key::Insert);
        return (!free && !(mac && m.shift && letter)).then_some("Programs in the terminal use this key with Ctrl.");
    }
    if m.alt {
        if key == Key::F4 && cfg!(windows) {
            return Some("Windows closes windows with Alt+F4.");
        }
        let free = is_function(key) || (digit && !mac);
        return (!free).then_some(if mac { "Option with this key types a character." } else { "Programs in the terminal use this key with Alt." });
    }
    if is_function(key) || (m.shift && key == Key::Insert) {
        return None;
    }
    Some("A plain key is for typing: hold another key with it.")
}

/// The command that has these keys already, as its menu names it.
pub fn taken(keys: &KeyboardShortcut, except: &Command) -> Option<String> {
    let has = |c: &Command| owner(c) != except && commands::shortcut(c).is_some_and(|s| normal(s.modifiers, s.logical_key) == *keys);
    if let Some(e) = entries().into_iter().find(|e| has(&e.command)) {
        return Some(e.title.trim_end_matches('…').to_string());
    }
    let fixed = [(Command::Undo, "Undo"), (Command::Redo, "Redo"), (Command::Cut, "Cut"), (Command::Quit, commands::QUIT_ITEM), (Command::Hide, "Hide Herb's Terminal")];
    fixed.into_iter().find(|(c, _)| has(c)).map(|(_, t)| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(list: &[(&str, &str)]) -> BTreeMap<String, String> {
        list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn press(m: Modifiers, key: Key) -> egui::InputState {
        let mut input = egui::InputState::default();
        input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m });
        input
    }

    #[test]
    fn a_changed_shortcut_takes_the_place_of_the_default_everywhere() {
        let before = commands::shortcut_text(&Command::RenameTab);
        assert!(!before.is_empty());
        apply(&saved(&[("RenameTab", "cmd+F6"), ("Search", "cmd+F7"), ("NewTab", ""), ("Nonsense", "cmd+K"), ("Print", "cmd+NoKey")]));
        assert_eq!(commands::shortcut(&Command::RenameTab), Some(normal(Modifiers::COMMAND, Key::F6)));
        assert_eq!(commands::shortcut(&Command::NewTab), None);
        assert_ne!(commands::shortcut_text(&Command::RenameTab), before);
        assert!(commands::shortcut(&Command::Print).is_some(), "keys it can't read leave the default");
        apply(&saved(&[("FindInTerminal", "cmd+F7")]));
        assert_eq!(commands::shortcut(&Command::Search), commands::shortcut(&Command::FindInTerminal), "the toolbar's Search has the same keys");
        apply(&BTreeMap::new());
        assert_eq!(commands::shortcut_text(&Command::RenameTab), before);
    }

    #[test]
    fn keys_given_to_one_command_leave_the_one_that_had_them() {
        let keys = commands::shortcut(&Command::Print).map(|s| normal(s.modifiers, s.logical_key)).unwrap();
        apply(&saved(&[("PinTab", &text(&keys)), ("Reset", &text(&keys))]));
        assert_eq!(commands::shortcut(&Command::PinTab), Some(keys));
        assert_eq!(commands::shortcut(&Command::Print), None);
        assert_ne!(commands::shortcut(&Command::Reset), Some(keys), "the second to ask for the same keys keeps its own");
        assert!(commands::shortcut_commands().contains(&Command::PinTab), "a command without a default is looked for too");
    }

    #[test]
    fn keys_read_back_as_they_were_written() {
        for e in entries() {
            let Some(s) = commands::shortcut(&e.command) else { continue };
            let keys = normal(s.modifiers, s.logical_key);
            assert_eq!(parse(&text(&keys)), Some(keys), "{}", text(&keys));
            assert_eq!(needed_elsewhere(&keys), None, "{} is the default of {}", text(&keys), e.path());
        }
        assert_eq!(parse("cmd+shift"), None);
        assert_eq!(parse("cmd+Plus").map(|k| k.logical_key), Some(Key::Plus));
    }

    #[test]
    fn the_list_has_every_command_once_under_its_menu() {
        let list = entries();
        let paths: Vec<String> = list.iter().map(Entry::path).collect();
        for wanted in ["Main Menu ▸ New Tab", "Zoom ▸ Bigger", "Edit ▸ Copy", "Shell ▸ Pin Tab", "Window ▸ Tab Overview", "Window ▸ Show Tab 1", "Main Menu ▸ Switch Terminal / Explorer"] {
            assert!(paths.iter().any(|p| p == wanted), "{wanted} in {paths:?}");
        }
        let mut unique = paths.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), list.len());
        assert!(!list.iter().any(|e| matches!(e.command, Command::Undo | Command::Cut | Command::UseProfile(_))));
        assert_eq!(list.iter().any(|e| e.command == Command::Quit), !cfg!(target_os = "macos"));
        let groups: Vec<&str> = list.iter().map(|e| e.group.as_str()).collect();
        let mut seen: Vec<&str> = Vec::new();
        for g in groups {
            if seen.last() != Some(&g) {
                assert!(!seen.contains(&g), "{g} is in two places");
                seen.push(g);
            }
        }
    }

    #[test]
    fn keys_a_terminal_needs_are_refused() {
        let refused = |m: Modifiers, key: Key| needed_elsewhere(&normal(m, key)).is_some();
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
        assert!(refused(Modifiers::NONE, Key::A));
        assert!(refused(Modifiers::SHIFT, Key::A));
        assert!(refused(Modifiers::CTRL, Key::C));
        assert!(refused(Modifiers::CTRL, Key::ArrowLeft));
        assert!(refused(Modifiers::ALT, Key::B));
        assert!(refused(Modifiers::NONE, Key::Enter));
        assert!(refused(ctrl_shift, Key::Escape));
        assert!(!refused(Modifiers::NONE, Key::F5));
        assert!(!refused(ctrl_shift, Key::K));
        assert!(!refused(Modifiers::COMMAND, if cfg!(target_os = "macos") { Key::K } else { Key::PageUp }));
        assert_eq!(refused(Modifiers::ALT, Key::Num1), cfg!(target_os = "macos"));
        assert_eq!(refused(Modifiers::ALT, Key::F4), cfg!(windows));
    }

    #[test]
    fn taken_keys_name_their_command() {
        let of = |c: &Command| commands::shortcut(c).map(|s| normal(s.modifiers, s.logical_key)).unwrap();
        assert_eq!(taken(&of(&Command::Print), &Command::RenameTab).as_deref(), Some("Print"));
        assert_eq!(taken(&of(&Command::Print), &Command::Print), None);
        assert_eq!(taken(&of(&Command::FindInTerminal), &Command::FindInTerminal), None, "Search isn't a second command");
        if cfg!(target_os = "macos") {
            assert_eq!(taken(&of(&Command::Quit), &Command::Print).as_deref(), Some("Quit Herb's Terminal"));
        }
        assert_eq!(taken(&of(&Command::RenameTab), &Command::Print).as_deref(), Some("Rename Tab"));
    }

    #[test]
    fn a_shortcut_answers_to_its_own_modifiers_only() {
        let mods = if cfg!(target_os = "macos") { Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE } } else { Modifiers { ctrl: true, command: true, alt: true, ..Modifiers::NONE } };
        let with_shift = Modifiers { shift: true, ..mods };
        let key = normal(mods, Key::S);
        assert!(consume(&mut press(mods, Key::S), &key));
        assert!(!consume(&mut press(with_shift, Key::S), &key), "⇧⌘S isn't ⌘S");
        // Symbols need Shift on some keyboards.
        assert!(consume(&mut press(with_shift, Key::Plus), &normal(mods, Key::Plus)));
        assert!(consume(&mut press(with_shift, Key::OpenCurlyBracket), &normal(with_shift, Key::OpenBracket)));
        let mut input = press(mods, Key::S);
        assert!(!consume(&mut input, &normal(mods, Key::D)) && input.events.len() == 1, "other keys stay");
    }
}
