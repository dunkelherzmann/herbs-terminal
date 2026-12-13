//! Get Info: permissions, owner and group, and on macOS the Hidden and Locked flags. Modes read as `ls -l`
//! shows them, the octal field parses as chmod takes it, and Apply changes only what was edited, on every
//! selected item, optionally all the way down (folders inside stay openable, links inside are left alone).

use std::fs;
#[cfg(unix)]
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::fileops::{FileIssue, display_name};

pub const SETUID: u32 = 0o4000;
pub const SETGID: u32 = 0o2000;
pub const STICKY: u32 = 0o1000;

/// rwx text for permission bits, as `ls -l` shows it (`rwxr-x---`), with s/S and t/T for the special bits:
/// lowercase when the execute bit under it is set, uppercase when it isn't.
pub fn symbolic_mode(mode: u32) -> String {
    const MARKS: [(u32, char); 9] = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    let mut text: Vec<char> = MARKS.iter().map(|&(bit, mark)| if mode & bit != 0 { mark } else { '-' }).collect();
    for (bit, index, mark) in [(SETUID, 2, 's'), (SETGID, 5, 's'), (STICKY, 8, 't')] {
        if mode & bit != 0 {
            text[index] = if text[index] == 'x' { mark } else { mark.to_ascii_uppercase() };
        }
    }
    text.into_iter().collect()
}

/// The type letter `ls -l` puts first, from a full `st_mode`: `-` file, `d` folder, `l` link, `c`/`b` devices,
/// `p` pipe, `s` socket.
pub fn type_letter(st_mode: u32) -> char {
    match st_mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        0o020000 => 'c',
        0o060000 => 'b',
        0o010000 => 'p',
        0o140000 => 's',
        _ => '-',
    }
}

/// The whole `ls -l` mode column for a full `st_mode`: `drwxr-xr-x`, `lrwxrwxrwx`, `-rwsr-xr-x`.
pub fn ls_mode(st_mode: u32) -> String {
    format!("{}{}", type_letter(st_mode), symbolic_mode(st_mode & 0o7777))
}

/// The octal text the Octal field shows: at least three digits ("644", "4755", "007").
pub fn octal_string(mode: u32) -> String {
    format!("{:03o}", mode & 0o7777)
}

/// What the Octal field accepts: its digits read in base 8, up to 7777. Anything else (an 8 or 9, too large,
/// no digits) is None, and the field keeps its old value.
pub fn parse_octal(text: &str) -> Option<u32> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    u32::from_str_radix(&digits, 8).ok().filter(|&v| v <= 0o7777)
}

/// The mode a folder inside a recursive change gets: `mode`, plus search wherever reading is allowed.
pub fn folder_mode(mode: u32) -> u32 {
    let mut result = mode;
    for (read, search) in [(0o400, 0o100), (0o040, 0o010), (0o004, 0o001)] {
        if mode & read != 0 {
            result |= search;
        }
    }
    result
}

/// What Get Info shows for one file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    /// The folder that holds it.
    pub location: String,
    pub is_folder: bool,
    pub is_link: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// Permission bits, including setuid, setgid and sticky (0o7777).
    pub mode: u32,
    /// The owner's and group's names, or their numbers when they have none here.
    pub owner: String,
    pub group: String,
    /// Only on macOS: Finder's Hidden flag and Locked (the user-immutable flag).
    pub hidden: Option<bool>,
    pub locked: Option<bool>,
}

impl FileInfo {
    /// "Link", "Folder" or "File", as the Kind row says.
    pub fn kind(&self) -> &'static str {
        if self.is_link {
            "Link"
        } else if self.is_folder {
            "Folder"
        } else {
            "File"
        }
    }

    /// "rwxr-xr-x  (755)", the Permissions row.
    pub fn permissions_text(&self) -> String {
        format!("{}  ({:o})", symbolic_mode(self.mode), self.mode)
    }
}

/// The changes Apply makes; None leaves that attribute as it is on each item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileInfoChange {
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub hidden: Option<bool>,
    pub locked: Option<bool>,
    /// Also change everything inside folders. Folders inside keep their search (x) bits wherever they are
    /// readable, so they stay openable; links inside are left alone.
    pub recursive: bool,
}

impl FileInfoChange {
    pub fn is_empty(&self) -> bool {
        self.mode.is_none() && self.owner.is_none() && self.group.is_none() && self.hidden.is_none() && self.locked.is_none()
    }
}

/// The Get Info window's editable state for one or more items. The first item's values fill the fields;
/// [`InfoEditor::change`] holds only what was edited.
#[derive(Debug, Clone, Default)]
pub struct InfoEditor {
    pub items: Vec<FileInfo>,
    pub mode: u32,
    pub owner: String,
    pub group: String,
    pub hidden: bool,
    pub locked: bool,
    pub recursive: bool,
    /// Hidden and Locked exist only on this Mac.
    pub has_mac_flags: bool,
    original: Option<FileInfo>,
}

impl InfoEditor {
    pub fn new(items: Vec<FileInfo>, has_mac_flags: bool) -> Self {
        let mut editor = InfoEditor { has_mac_flags, ..InfoEditor::default() };
        editor.reload(items);
        editor
    }

    /// Shows fresh values (after Apply, or Revert); the Apply to enclosed items choice is kept.
    pub fn reload(&mut self, items: Vec<FileInfo>) {
        if let Some(first) = items.first() {
            self.mode = first.mode;
            self.owner = first.owner.clone();
            self.group = first.group.clone();
            self.hidden = first.hidden.unwrap_or(false);
            self.locked = first.locked.unwrap_or(false);
            self.original = Some(first.clone());
        }
        self.items = items;
    }

    /// The window's title: "notes.txt Info" or "Info for 3 items".
    pub fn window_title(&self) -> String {
        match self.items.as_slice() {
            [one] => format!("{} Info", one.name),
            items => format!("Info for {} items", items.len()),
        }
    }

    pub fn has_folders(&self) -> bool {
        self.items.iter().any(|i| i.is_folder)
    }

    /// The third permissions column: "Open" for a single folder, "Execute" otherwise.
    pub fn execute_label(&self) -> &'static str {
        if self.has_folders() && self.items.len() == 1 { "Open" } else { "Execute" }
    }

    pub fn octal(&self) -> String {
        octal_string(self.mode)
    }

    /// Typing in the Octal field: a valid value replaces the mode, anything else is ignored.
    pub fn set_octal(&mut self, text: &str) {
        if let Some(mode) = parse_octal(text) {
            self.mode = mode;
        }
    }

    pub fn symbolic(&self) -> String {
        symbolic_mode(self.mode)
    }

    /// A checkbox: flips one permission bit.
    pub fn toggle(&mut self, bit: u32) {
        self.mode ^= bit & 0o7777;
    }

    /// What Apply would change: only the fields that differ from the first item.
    pub fn change(&self) -> FileInfoChange {
        let Some(original) = &self.original else { return FileInfoChange::default() };
        let mut change = FileInfoChange { recursive: self.recursive, ..FileInfoChange::default() };
        if self.mode != original.mode {
            change.mode = Some(self.mode);
        }
        let (owner, group) = (self.owner.trim(), self.group.trim());
        if !owner.is_empty() && owner != original.owner {
            change.owner = Some(owner.to_string());
        }
        if !group.is_empty() && group != original.group {
            change.group = Some(group.to_string());
        }
        if self.has_mac_flags && Some(self.hidden) != original.hidden {
            change.hidden = Some(self.hidden);
        }
        if self.has_mac_flags && Some(self.locked) != original.locked {
            change.locked = Some(self.locked);
        }
        // A recursive change applies the current values all the way down even where the first item matches.
        if self.recursive && change.is_empty() && self.has_folders() {
            change.mode = Some(self.mode);
        }
        change
    }
}

/// Get Info for one item on this computer (a link is described, not followed).
pub fn load_info(path: &Path) -> Result<FileInfo, FileIssue> {
    let meta = fs::symlink_metadata(path).map_err(|e| FileIssue::io(&e, path))?;
    let (mode, owner, group) = unix_bits(&meta);
    let (hidden, locked) = mac_flags(&meta);
    Ok(FileInfo {
        name: display_name(path),
        location: path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        is_folder: meta.is_dir(),
        is_link: meta.file_type().is_symlink(),
        size: Some(meta.len()),
        modified: meta.modified().ok(),
        mode,
        owner,
        group,
        hidden,
        locked,
    })
}

/// Get Info for several items.
pub fn load_infos(paths: &[PathBuf]) -> Result<Vec<FileInfo>, FileIssue> {
    paths.iter().map(|p| load_info(p)).collect()
}

#[cfg(unix)]
fn unix_bits(meta: &fs::Metadata) -> (u32, String, String) {
    use std::os::unix::fs::MetadataExt;
    (
        meta.mode() & 0o7777,
        user_name(meta.uid()).unwrap_or_else(|| meta.uid().to_string()),
        group_name(meta.gid()).unwrap_or_else(|| meta.gid().to_string()),
    )
}

#[cfg(not(unix))]
fn unix_bits(_meta: &fs::Metadata) -> (u32, String, String) {
    (0, String::new(), String::new())
}

#[cfg(target_os = "macos")]
fn mac_flags(meta: &fs::Metadata) -> (Option<bool>, Option<bool>) {
    use std::os::macos::fs::MetadataExt;
    let flags = meta.st_flags();
    (Some(flags & libc::UF_HIDDEN != 0), Some(flags & libc::UF_IMMUTABLE != 0))
}

#[cfg(not(target_os = "macos"))]
fn mac_flags(_meta: &fs::Metadata) -> (Option<bool>, Option<bool>) {
    (None, None)
}

/// Applies `change` to each item (and, when recursive, to everything inside folders). Safe to run on a
/// background thread.
pub fn apply_change(change: &FileInfoChange, paths: &[PathBuf]) -> Result<(), FileIssue> {
    let owner = change.owner.as_deref().map(local_user).transpose()?;
    let group = change.group.as_deref().map(local_group).transpose()?;
    for path in paths {
        apply_one(change, owner, group, path, true)?;
    }
    Ok(())
}

#[cfg(unix)]
fn apply_one(change: &FileInfoChange, owner: Option<u32>, group: Option<u32>, path: &Path, top: bool) -> Result<(), FileIssue> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path).map_err(|e| FileIssue::io(&e, path))?;
    // Inside a folder, links are skipped: changing one would change whatever it points at.
    if !top && meta.file_type().is_symlink() {
        return Ok(());
    }
    let is_folder = meta.is_dir();
    let ownership = owner.is_some() || group.is_some();
    // A locked item refuses every other change, so unlocking comes first and locking last.
    if change.locked == Some(false) {
        set_flag(path, Flag::Locked, false).map_err(|e| explain(&e, path, false))?;
    }
    let descend = change.recursive && is_folder;
    let final_mode = change.mode.map(|mode| if is_folder && !top { folder_mode(mode) } else { mode });
    if let Some(mode) = final_mode {
        // While its contents change, a folder stays readable and searchable for its owner; it gets its own
        // mode once they're done (so 640 on a folder can still reach the files inside).
        let first = if descend { mode | 0o500 } else { mode };
        fs::set_permissions(path, fs::Permissions::from_mode(first)).map_err(|e| explain(&e, path, false))?;
    }
    if ownership {
        std::os::unix::fs::chown(path, owner, group).map_err(|e| explain(&e, path, true))?;
    }
    if let Some(hidden) = change.hidden {
        set_flag(path, Flag::Hidden, hidden).map_err(|e| explain(&e, path, false))?;
    }
    if descend {
        let mut children: Vec<PathBuf> = fs::read_dir(path)
            .map_err(|e| FileIssue::io(&e, path))?
            .flatten()
            .map(|e| e.path())
            .collect();
        children.sort();
        for child in children {
            apply_one(change, owner, group, &child, false)?;
        }
        if let Some(mode) = final_mode.filter(|m| m | 0o500 != *m) {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| explain(&e, path, false))?;
        }
    }
    if change.locked == Some(true) {
        set_flag(path, Flag::Locked, true).map_err(|e| explain(&e, path, false))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_one(_change: &FileInfoChange, _owner: Option<u32>, _group: Option<u32>, path: &Path, _top: bool) -> Result<(), FileIssue> {
    Err(FileIssue(format!("Permissions of “{}” can't be changed here.", display_name(path))))
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum Flag {
    Hidden,
    Locked,
}

/// Sets or clears Finder's Hidden flag or the user-immutable (Locked) flag.
#[cfg(target_os = "macos")]
fn set_flag(path: &Path, flag: Flag, on: bool) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::macos::fs::MetadataExt;
    use std::os::unix::ffi::OsStrExt;
    let bit = match flag {
        Flag::Hidden => libc::UF_HIDDEN,
        Flag::Locked => libc::UF_IMMUTABLE,
    };
    let current = fs::metadata(path)?.st_flags();
    let wanted = if on { current | bit } else { current & !bit };
    if wanted == current {
        return Ok(());
    }
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: `c_path` is a valid NUL-terminated path that outlives the call.
    if unsafe { libc::chflags(c_path.as_ptr(), wanted) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn set_flag(_path: &Path, _flag: Flag, _on: bool) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "Hidden and Locked exist only on macOS"))
}

/// Permission errors say what to do about them.
#[cfg(unix)]
fn explain(error: &io::Error, path: &Path, ownership: bool) -> FileIssue {
    let denied = error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(libc::EPERM);
    if !denied {
        return FileIssue(format!("“{}”: {}", display_name(path), crate::fileops::reason(error)));
    }
    let name = display_name(path);
    FileIssue(if ownership {
        format!("Only root can give “{name}” to another owner. Turn on Administrator mode (the lock) and try again.")
    } else {
        format!("You don't have permission to change “{name}”. Turn on Administrator mode (the lock) and try again.")
    })
}

// MARK: Account names and numbers

/// The number for a user name on this computer. A number is accepted as it is.
pub fn local_user(name: &str) -> Result<u32, FileIssue> {
    if let Ok(id) = name.parse::<u32>() {
        return Ok(id);
    }
    lookup_user(name).ok_or_else(|| FileIssue(format!("There's no user named “{name}” on this computer.")))
}

/// The number for a group name on this computer. A number is accepted as it is.
pub fn local_group(name: &str) -> Result<u32, FileIssue> {
    if let Ok(id) = name.parse::<u32>() {
        return Ok(id);
    }
    lookup_group(name).ok_or_else(|| FileIssue(format!("There's no group named “{name}” on this computer.")))
}

/// A buffer size for the `_r` lookups, grown when the system says it is too small.
#[cfg(unix)]
fn with_buffer<T>(mut call: impl FnMut(&mut [libc::c_char]) -> Result<Option<T>, libc::c_int>) -> Option<T> {
    let mut size = 1024;
    loop {
        let mut buffer = vec![0 as libc::c_char; size];
        match call(&mut buffer) {
            Ok(found) => return found,
            Err(libc::ERANGE) if size < 1 << 20 => size *= 4,
            Err(_) => return None,
        }
    }
}

/// The account name for a user number, if it has one here.
#[cfg(unix)]
pub fn user_name(uid: u32) -> Option<String> {
    with_buffer(|buffer| {
        // SAFETY: an all-zero passwd is a valid value for getpwuid_r to overwrite.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer refers to a live local or to `buffer`, whose true length is passed.
        let status = unsafe { libc::getpwuid_r(uid, &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut result) };
        if status != 0 {
            return Err(status);
        }
        if result.is_null() || entry.pw_name.is_null() {
            return Ok(None);
        }
        // SAFETY: on success pw_name points at a NUL-terminated string inside `buffer`, still alive here.
        Ok(Some(unsafe { std::ffi::CStr::from_ptr(entry.pw_name) }.to_string_lossy().into_owned()))
    })
}

/// The name for a group number, if it has one here.
#[cfg(unix)]
pub fn group_name(gid: u32) -> Option<String> {
    with_buffer(|buffer| {
        // SAFETY: an all-zero group is a valid value for getgrgid_r to overwrite.
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::group = std::ptr::null_mut();
        // SAFETY: every pointer refers to a live local or to `buffer`, whose true length is passed.
        let status = unsafe { libc::getgrgid_r(gid, &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut result) };
        if status != 0 {
            return Err(status);
        }
        if result.is_null() || entry.gr_name.is_null() {
            return Ok(None);
        }
        // SAFETY: on success gr_name points at a NUL-terminated string inside `buffer`, still alive here.
        Ok(Some(unsafe { std::ffi::CStr::from_ptr(entry.gr_name) }.to_string_lossy().into_owned()))
    })
}

#[cfg(unix)]
fn lookup_user(name: &str) -> Option<u32> {
    let c_name = std::ffi::CString::new(name).ok()?;
    with_buffer(|buffer| {
        // SAFETY: an all-zero passwd is a valid value for getpwnam_r to overwrite.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `c_name` is NUL-terminated; the other pointers are live locals or `buffer` with its length.
        let status = unsafe { libc::getpwnam_r(c_name.as_ptr(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut result) };
        if status != 0 {
            return Err(status);
        }
        Ok((!result.is_null()).then_some(entry.pw_uid))
    })
}

#[cfg(unix)]
fn lookup_group(name: &str) -> Option<u32> {
    let c_name = std::ffi::CString::new(name).ok()?;
    with_buffer(|buffer| {
        // SAFETY: an all-zero group is a valid value for getgrnam_r to overwrite.
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::group = std::ptr::null_mut();
        // SAFETY: `c_name` is NUL-terminated; the other pointers are live locals or `buffer` with its length.
        let status = unsafe { libc::getgrnam_r(c_name.as_ptr(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut result) };
        if status != 0 {
            return Err(status);
        }
        Ok((!result.is_null()).then_some(entry.gr_gid))
    })
}

#[cfg(not(unix))]
pub fn user_name(_uid: u32) -> Option<String> {
    None
}

#[cfg(not(unix))]
pub fn group_name(_gid: u32) -> Option<String> {
    None
}

#[cfg(not(unix))]
fn lookup_user(_name: &str) -> Option<u32> {
    None
}

#[cfg(not(unix))]
fn lookup_group(_name: &str) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_read_like_ls_dash_l() {
        assert_eq!(symbolic_mode(0o755), "rwxr-xr-x");
        assert_eq!(symbolic_mode(0o640), "rw-r-----");
        assert_eq!(symbolic_mode(0o4755), "rwsr-xr-x");
        assert_eq!(symbolic_mode(0o4644), "rwSr--r--");
        assert_eq!(symbolic_mode(0o2644), "rw-r-Sr--");
        assert_eq!(symbolic_mode(0o2755), "rwxr-sr-x");
        assert_eq!(symbolic_mode(0o1777), "rwxrwxrwt");
        assert_eq!(symbolic_mode(0o1776), "rwxrwxrwT");
        assert_eq!(ls_mode(0o040755), "drwxr-xr-x");
        assert_eq!(ls_mode(0o120777), "lrwxrwxrwx");
        assert_eq!(ls_mode(0o100644), "-rw-r--r--");
        assert_eq!(ls_mode(0o020620), "crw--w----");
        assert_eq!(folder_mode(0o644), 0o755);
        assert_eq!(folder_mode(0o600), 0o700);
        assert_eq!(folder_mode(0o750), 0o750);
    }

    #[test]
    fn octal_text_parses_like_chmod() {
        assert_eq!(octal_string(0o644), "644");
        assert_eq!(octal_string(0o7), "007");
        assert_eq!(octal_string(0o4755), "4755");
        assert_eq!(parse_octal("755"), Some(0o755));
        assert_eq!(parse_octal(" 0644 "), Some(0o644));
        assert_eq!(parse_octal("7777"), Some(0o7777));
        assert_eq!(parse_octal("17777"), None);
        assert_eq!(parse_octal("789"), None);
        assert_eq!(parse_octal(""), None);
    }

    fn sample(name: &str, folder: bool) -> FileInfo {
        FileInfo {
            name: name.into(),
            location: "/tmp".into(),
            is_folder: folder,
            is_link: false,
            size: Some(1),
            modified: None,
            mode: 0o644,
            owner: "herb".into(),
            group: "staff".into(),
            hidden: Some(false),
            locked: Some(false),
        }
    }

    #[test]
    fn the_editor_applies_only_what_was_edited() {
        let mut editor = InfoEditor::new(vec![sample("a.txt", false), sample("b.txt", false)], true);
        assert_eq!(editor.window_title(), "Info for 2 items");
        assert_eq!(editor.execute_label(), "Execute");
        assert!(editor.change().is_empty());
        editor.toggle(0o100);
        assert_eq!(editor.octal(), "744");
        assert_eq!(editor.symbolic(), "rwxr--r--");
        editor.set_octal("9");
        assert_eq!(editor.octal(), "744", "an invalid octal value is ignored");
        editor.owner = " herb ".into();
        editor.group = "wheel".into();
        editor.locked = true;
        let change = editor.change();
        assert_eq!(change.mode, Some(0o744));
        assert_eq!(change.owner, None, "the owner is unchanged once trimmed");
        assert_eq!(change.group.as_deref(), Some("wheel"));
        assert_eq!((change.hidden, change.locked), (None, Some(true)));

        // Without Mac flags, Hidden and Locked are never part of a change.
        let mut plain = InfoEditor::new(vec![sample("a.txt", false)], false);
        plain.locked = true;
        assert!(plain.change().is_empty());

        // A recursive change on a folder applies the current mode even when nothing else was edited.
        let mut folder = InfoEditor::new(vec![sample("site", true)], true);
        assert_eq!(folder.window_title(), "site Info");
        assert_eq!(folder.execute_label(), "Open");
        folder.recursive = true;
        assert_eq!(folder.change(), FileInfoChange { mode: Some(0o644), recursive: true, ..Default::default() });
    }

    #[cfg(unix)]
    #[test]
    fn local_permissions_change_recursively_and_skip_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let mode = |p: &Path| fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        let folder = root.join("project");
        let inner = folder.join("src");
        fs::create_dir_all(&inner).unwrap();
        let file = inner.join("main.c");
        let outside = root.join("outside.txt");
        fs::write(&file, "x").unwrap();
        fs::write(&outside, "y").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&outside, folder.join("link")).unwrap();

        let info = load_info(&folder).unwrap();
        // SAFETY: getuid has no preconditions and can't fail.
        let me = user_name(unsafe { libc::getuid() }).unwrap();
        assert!(info.is_folder && info.owner == me && info.kind() == "Folder");
        assert!(load_info(&folder.join("link")).unwrap().is_link);

        apply_change(&FileInfoChange { mode: Some(0o640), recursive: true, ..Default::default() }, std::slice::from_ref(&folder)).unwrap();
        // The top folder gets exactly 640 (so even its owner can't search it until it's opened up again).
        assert_eq!(mode(&folder), 0o640);
        apply_change(&FileInfoChange { mode: Some(0o755), ..Default::default() }, std::slice::from_ref(&folder)).unwrap();
        assert_eq!(mode(&inner), 0o750, "folders inside stay openable");
        assert_eq!(mode(&file), 0o640);
        assert_eq!(mode(&outside), 0o600, "the link's target is untouched");

        // Giving a file to its own owner works; giving it away needs root (unless the tests run as root).
        apply_change(&FileInfoChange { owner: Some(me.clone()), ..Default::default() }, std::slice::from_ref(&file)).unwrap();
        // SAFETY: getuid has no preconditions and can't fail.
        if unsafe { libc::getuid() } != 0 {
            let refused = apply_change(&FileInfoChange { owner: Some("0".into()), ..Default::default() }, std::slice::from_ref(&file));
            assert_eq!(
                refused,
                Err(FileIssue("Only root can give “main.c” to another owner. Turn on Administrator mode (the lock) and try again.".into()))
            );
        }
        assert_eq!(
            apply_change(&FileInfoChange { owner: Some("no-such-user-herbs".into()), ..Default::default() }, &[file]),
            Err(FileIssue("There's no user named “no-such-user-herbs” on this computer.".into()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn account_names_resolve_both_ways() {
        assert_eq!(local_user("0"), Ok(0));
        assert_eq!(local_user("root"), Ok(0));
        assert_eq!(user_name(0).as_deref(), Some("root"));
        let wheel = group_name(0).unwrap();
        assert_eq!(local_group(&wheel), Ok(0));
        assert!(local_group("no-such-group-herbs").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hidden_and_locked_flags_set_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("flagged.txt");
        fs::write(&file, "x").unwrap();
        let files = [file.clone()];
        apply_change(&FileInfoChange { hidden: Some(true), locked: Some(true), ..Default::default() }, &files).unwrap();
        let flagged = load_info(&file).unwrap();
        assert_eq!((flagged.hidden, flagged.locked), (Some(true), Some(true)));
        assert!(fs::remove_file(&file).is_err(), "a locked file can't be deleted");
        // Unlocking comes first, so a mode change in the same Apply works.
        apply_change(&FileInfoChange { hidden: Some(false), locked: Some(false), mode: Some(0o600), ..Default::default() }, &files).unwrap();
        let clear = load_info(&file).unwrap();
        assert_eq!((clear.hidden, clear.locked, clear.mode), (Some(false), Some(false), 0o600));
    }
}
