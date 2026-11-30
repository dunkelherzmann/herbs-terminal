//! Local file operations for the explorer: copy, move, rename, New Folder / New File and Move to Trash, each
//! returning a [`FileChange`] that [`OperationLog`] can undo and redo under the action's own name ("Undo Copy",
//! "Redo Move to Trash"). Nothing is ever overwritten: clashes get Finder-style "name copy" names
//! ([`crate::naming`]), and renames into place refuse to replace anything that appeared meanwhile.
//!
//! Also here: the explorer's directory listing, the Places side pane, per-host bookmarks, and the Trash
//! (macOS: the real Trash through NSFileManager; Linux: the freedesktop.org Trash with `.trashinfo` records;
//! Windows: not yet available, it returns an error).
//!
//! Everything runs on whatever thread calls it. Long operations take a [`Job`], which reports progress and
//! can be cancelled from another thread.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::naming;

/// A failure the explorer shows as it is, in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIssue(pub String);

impl FileIssue {
    pub fn new(message: impl Into<String>) -> Self {
        FileIssue(message.into())
    }

    /// An I/O error about `path`: "“notes.txt”: permission denied."
    pub fn io(error: &io::Error, path: &Path) -> Self {
        FileIssue(format!("“{}”: {}", display_name(path), reason(error)))
    }

    fn io_listing(error: &io::Error, folder: &Path) -> Self {
        FileIssue(format!("“{}” couldn't be opened: {}", display_name(folder), reason(error)))
    }
}

impl fmt::Display for FileIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FileIssue {}

/// An I/O error's text for people: "permission denied." rather than "Permission denied (os error 13)".
pub fn reason(error: &io::Error) -> String {
    let text = error.to_string();
    let text = text.find(" (os error").map_or(text.as_str(), |cut| &text[..cut]);
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_lowercase(), chars.as_str()),
        None => "it couldn't be changed.".to_string(),
    }
}

/// The last path component, for messages.
pub fn display_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

// MARK: Progress and cancellation

/// Progress and cancellation for a long operation. Clone it, hand one copy to the worker thread and keep the
/// other to show progress or press Cancel.
#[derive(Debug, Clone, Default)]
pub struct Job {
    state: Arc<JobState>,
}

#[derive(Debug, Default)]
struct JobState {
    cancelled: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
}

impl Job {
    pub fn new() -> Self {
        Job::default()
    }

    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::SeqCst)
    }

    /// Bytes copied so far.
    pub fn done(&self) -> u64 {
        self.state.done.load(Ordering::Relaxed)
    }

    /// Bytes to copy in all (0 until the operation has measured them).
    pub fn total(&self) -> u64 {
        self.state.total.load(Ordering::Relaxed)
    }

    /// 0.0 to 1.0, or None before the total is known.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total();
        (total > 0).then(|| (self.done() as f64 / total as f64).min(1.0))
    }

    fn add(&self, bytes: u64) {
        self.state.done.fetch_add(bytes, Ordering::Relaxed);
    }

    fn add_total(&self, bytes: u64) {
        self.state.total.fetch_add(bytes, Ordering::Relaxed);
    }

    fn check(&self) -> Result<(), FileIssue> {
        if self.is_cancelled() { Err(FileIssue::new(CANCELLED)) } else { Ok(()) }
    }
}

/// The message a cancelled operation ends with.
pub const CANCELLED: &str = "Cancelled.";

// MARK: Changes, undo and redo

/// One item that moved: from where, to where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// A reversible change made by an explorer, kept for Undo / Redo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChange {
    /// New items (Copy, New Folder, New File).
    Created(Vec<PathBuf>),
    /// Items moved or renamed.
    Moved(Vec<Move>),
    /// Items moved to the Trash: `from` the original place, `to` where they are in the Trash.
    Trashed(Vec<Move>),
    /// Items taken back out of the Trash: `from` the Trash, `to` the original place.
    PutBack(Vec<Move>),
}

/// What moving an item to this computer's Trash is called: "Move to Recycle Bin" on Windows.
pub const MOVE_TO_TRASH: &str = if cfg!(windows) { "Move to Recycle Bin" } else { "Move to Trash" };

impl FileChange {
    /// The action's name, for "Undo …" and "Redo …".
    pub fn title(&self) -> &'static str {
        match self {
            FileChange::Created(_) => "Copy",
            FileChange::Moved(_) => "Move",
            FileChange::Trashed(_) => MOVE_TO_TRASH,
            FileChange::PutBack(_) => "Put Back",
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            FileChange::Created(items) => items.is_empty(),
            FileChange::Moved(moves) | FileChange::Trashed(moves) | FileChange::PutBack(moves) => moves.is_empty(),
        }
    }

    /// Where the changed items are now (to select them after the change).
    pub fn current_paths(&self) -> Vec<PathBuf> {
        match self {
            FileChange::Created(items) => items.clone(),
            FileChange::Moved(moves) | FileChange::Trashed(moves) | FileChange::PutBack(moves) => {
                moves.iter().map(|m| m.to.clone()).collect()
            }
        }
    }
}

/// One undoable step: the change and the name of the action the user took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub change: FileChange,
    pub title: String,
}

/// Undo / Redo stacks for one explorer pane. Each step keeps the name of the action the user took, so undoing
/// a Move to Trash offers "Redo Move to Trash" although putting it back is itself a different change.
#[derive(Debug, Clone, Default)]
pub struct OperationLog {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl OperationLog {
    pub fn new() -> Self {
        OperationLog::default()
    }

    /// Records a change the user made, under `title` ("New Folder", "Rename") or the change's own name.
    /// Empty changes are ignored; a new change clears Redo.
    pub fn record(&mut self, change: FileChange, title: Option<&str>) {
        if change.is_empty() {
            return;
        }
        let title = title.unwrap_or(change.title()).to_string();
        self.undo.push(Step { change, title });
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// "Undo Copy", or "Undo" when there is nothing to undo.
    pub fn undo_title(&self) -> String {
        self.undo.last().map_or_else(|| "Undo".to_string(), |s| format!("Undo {}", s.title))
    }

    /// "Redo Move to Trash", or "Redo" when there is nothing to redo.
    pub fn redo_title(&self) -> String {
        self.redo.last().map_or_else(|| "Redo".to_string(), |s| format!("Redo {}", s.title))
    }

    pub fn undo_steps(&self) -> &[Step] {
        &self.undo
    }

    pub fn redo_steps(&self) -> &[Step] {
        &self.redo
    }

    /// Undoes the last step on this computer's files. On failure the step stays where it was.
    pub fn undo(&mut self, trash: &dyn Trash) -> Result<(), FileIssue> {
        self.undo_with(|change| revert(change, trash))
    }

    pub fn redo(&mut self, trash: &dyn Trash) -> Result<(), FileIssue> {
        self.redo_with(|change| revert(change, trash))
    }

    /// Undo with another way to revert (a remote explorer's). `revert` returns the opposite change.
    pub fn undo_with(&mut self, revert: impl FnOnce(&FileChange) -> Result<FileChange, FileIssue>) -> Result<(), FileIssue> {
        let Some(step) = self.undo.pop() else { return Ok(()) };
        match revert(&step.change) {
            Ok(opposite) => {
                self.redo.push(Step { change: opposite, title: step.title });
                Ok(())
            }
            Err(error) => {
                self.undo.push(step);
                Err(error)
            }
        }
    }

    pub fn redo_with(&mut self, revert: impl FnOnce(&FileChange) -> Result<FileChange, FileIssue>) -> Result<(), FileIssue> {
        let Some(step) = self.redo.pop() else { return Ok(()) };
        match revert(&step.change) {
            Ok(opposite) => {
                self.undo.push(Step { change: opposite, title: step.title });
                Ok(())
            }
            Err(error) => {
                self.redo.push(step);
                Err(error)
            }
        }
    }
}

/// Performs the opposite of `change` and returns that opposite, so it can be undone in turn. New items go to
/// the Trash (never deleted outright), moved items go back, and trashed items are put back.
pub fn revert(change: &FileChange, trash: &dyn Trash) -> Result<FileChange, FileIssue> {
    match change {
        FileChange::Created(items) => trash_items(items, trash),
        FileChange::Moved(moves) => {
            let mut back = Vec::new();
            for m in moves.iter().rev() {
                refuse_if_present(&m.from)?;
                move_path(&m.to, &m.from, &Job::new())?;
                back.push(Move { from: m.to.clone(), to: m.from.clone() });
            }
            Ok(FileChange::Moved(back))
        }
        FileChange::Trashed(moves) => {
            let mut back = Vec::new();
            for m in moves.iter().rev() {
                refuse_if_present(&m.from)?;
                trash.put_back(&m.to, &m.from)?;
                back.push(Move { from: m.to.clone(), to: m.from.clone() });
            }
            Ok(FileChange::PutBack(back))
        }
        FileChange::PutBack(moves) => {
            let mut again = Vec::new();
            for m in moves {
                let place = trash.trash(&m.to)?;
                again.push(Move { from: m.to.clone(), to: place });
            }
            Ok(FileChange::Trashed(again))
        }
    }
}

fn refuse_if_present(path: &Path) -> Result<(), FileIssue> {
    if exists(path) {
        return Err(FileIssue(format!("“{}” already exists, so it can't be put back.", display_name(path))));
    }
    Ok(())
}

// MARK: Copy, move, create, rename, trash

/// Whether anything (a dangling link included) is at `path`.
pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// A path in `folder` for `name` that nothing uses yet: the name itself, or "name copy", "name copy 2", …
pub fn destination(name: &str, folder: &Path) -> PathBuf {
    folder.join(naming::free_name(name, |candidate| exists(&folder.join(candidate))))
}

/// Copies `items` into `folder`. Clashes, including copying into the same folder, get "copy" names. A folder
/// can't be copied into itself. On failure or cancellation nothing of this copy is left behind.
pub fn copy_items(items: &[PathBuf], folder: &Path, job: &Job) -> Result<FileChange, FileIssue> {
    let target = resolved(folder);
    for item in items {
        let source = resolved(item);
        if target == source || target.starts_with(&source) {
            return Err(FileIssue(format!("“{}” can't be copied into itself.", display_name(item))));
        }
    }
    for item in items {
        job.add_total(tree_size(item));
    }
    let mut created: Vec<PathBuf> = Vec::new();
    for item in items {
        let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dest = destination(&name, folder);
        if let Err(error) = copy_tree(item, &dest, job) {
            let _ = remove_tree(&dest);
            for done in &created {
                let _ = remove_tree(done);
            }
            return Err(error);
        }
        created.push(dest);
    }
    Ok(FileChange::Created(created))
}

/// Moves `items` into `folder`; items already there are left alone. A folder can't be moved into itself.
/// Across volumes the items are copied, then removed. On failure the moves made so far are moved back.
pub fn move_items(items: &[PathBuf], folder: &Path, job: &Job) -> Result<FileChange, FileIssue> {
    let target = resolved(folder);
    let mut moves: Vec<Move> = Vec::new();
    let result = (|| {
        for item in items {
            let parent = item.parent().map(resolved).unwrap_or_default();
            if parent == target {
                continue;
            }
            let source = resolved(item);
            if target == source || target.starts_with(&source) {
                return Err(FileIssue(format!("“{}” can't be moved into itself.", display_name(item))));
            }
            job.check()?;
            let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dest = destination(&name, folder);
            move_path(item, &dest, job)?;
            moves.push(Move { from: item.clone(), to: dest });
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(FileChange::Moved(moves)),
        Err(error) => {
            for m in moves.iter().rev() {
                let _ = move_path(&m.to, &m.from, &Job::new());
            }
            Err(error)
        }
    }
}

/// New Folder / New File in `parent`, named `name` or a free "untitled" name; a clash gets a "copy" name.
pub fn create_item(kind: naming::NewItem, name: Option<&str>, parent: &Path) -> Result<FileChange, FileIssue> {
    let name = name.unwrap_or(kind.untitled());
    naming::validate_file_name(name).map_err(FileIssue)?;
    let target = destination(name, parent);
    let made = match kind {
        naming::NewItem::Folder => fs::create_dir(&target),
        naming::NewItem::File | naming::NewItem::TextFile => {
            fs::OpenOptions::new().write(true).create_new(true).open(&target).map(|_| ())
        }
    };
    made.map_err(|e| FileIssue::io(&e, &target))?;
    Ok(FileChange::Created(vec![target]))
}

/// Renames `item` within its folder, so Undo puts the old name back. An existing name is refused, except the
/// same item under another capitalization (a case-only rename on a case-insensitive disk).
pub fn rename_item(item: &Path, name: &str) -> Result<FileChange, FileIssue> {
    naming::validate_file_name(name).map_err(FileIssue)?;
    let target = item.parent().unwrap_or(Path::new("/")).join(name);
    if target == item {
        return Ok(FileChange::Moved(Vec::new()));
    }
    if exists(&target) {
        if !same_file(item, &target) {
            return Err(FileIssue(format!("An item named “{name}” already exists here.")));
        }
        fs::rename(item, &target).map_err(|e| FileIssue::io(&e, item))?;
    } else {
        rename_no_replace(item, &target).map_err(|e| FileIssue::io(&e, item))?;
    }
    Ok(FileChange::Moved(vec![Move { from: item.to_path_buf(), to: target }]))
}

/// Moves `items` to the Trash.
pub fn trash_items(items: &[PathBuf], trash: &dyn Trash) -> Result<FileChange, FileIssue> {
    let mut moves = Vec::new();
    for item in items {
        let place = trash.trash(item)?;
        moves.push(Move { from: item.clone(), to: place });
    }
    Ok(FileChange::Trashed(moves))
}

/// Bytes in a file, or in every file of a folder tree (links aren't followed).
pub fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if meta.is_dir() {
        fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else if meta.is_file() {
        meta.len()
    } else {
        0
    }
}

fn copy_tree(source: &Path, dest: &Path, job: &Job) -> Result<(), FileIssue> {
    job.check()?;
    let meta = fs::symlink_metadata(source).map_err(|e| FileIssue::io(&e, source))?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(source).map_err(|e| FileIssue::io(&e, source))?;
        return make_link(&target, source, dest).map_err(|e| FileIssue::io(&e, dest));
    }
    if meta.is_dir() {
        fs::create_dir(dest).map_err(|e| FileIssue::io(&e, dest))?;
        let mut children: Vec<_> = fs::read_dir(source)
            .map_err(|e| FileIssue::io(&e, source))?
            .flatten()
            .map(|e| e.file_name())
            .collect();
        children.sort();
        for child in children {
            copy_tree(&source.join(&child), &dest.join(&child), job)?;
        }
        // Permissions last: a read-only folder must still take its children first.
        let _ = fs::set_permissions(dest, meta.permissions());
        copy_extras(source, dest);
        return Ok(());
    }
    copy_file(source, dest, &meta, job)
}

fn copy_file(source: &Path, dest: &Path, meta: &fs::Metadata, job: &Job) -> Result<(), FileIssue> {
    let mut input = fs::File::open(source).map_err(|e| FileIssue::io(&e, source))?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|e| FileIssue::io(&e, dest))?;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        job.check()?;
        let count = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FileIssue::io(&e, source)),
        };
        output.write_all(&buffer[..count]).map_err(|e| FileIssue::io(&e, dest))?;
        job.add(count as u64);
    }
    output.flush().map_err(|e| FileIssue::io(&e, dest))?;
    if let Ok(modified) = meta.modified() {
        let _ = output.set_modified(modified);
    }
    drop(output);
    fs::set_permissions(dest, meta.permissions()).map_err(|e| FileIssue::io(&e, dest))?;
    copy_extras(source, dest);
    Ok(())
}

/// Extended attributes and ACLs (Finder tags, comments), as Finder's copy keeps them.
#[cfg(target_os = "macos")]
fn copy_extras(source: &Path, dest: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (Ok(from), Ok(to)) = (CString::new(source.as_os_str().as_bytes()), CString::new(dest.as_os_str().as_bytes()))
    else {
        return;
    };
    // SAFETY: both paths are valid NUL-terminated strings that outlive the call; a null state is allowed.
    unsafe {
        libc::copyfile(from.as_ptr(), to.as_ptr(), std::ptr::null_mut(), libc::COPYFILE_XATTR | libc::COPYFILE_ACL);
    }
}

#[cfg(not(target_os = "macos"))]
fn copy_extras(_source: &Path, _dest: &Path) {}

#[cfg(unix)]
fn make_link(target: &Path, _source: &Path, dest: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, dest)
}

#[cfg(windows)]
fn make_link(target: &Path, source: &Path, dest: &Path) -> io::Result<()> {
    if fs::metadata(source).map(|m| m.is_dir()).unwrap_or(false) {
        std::os::windows::fs::symlink_dir(target, dest)
    } else {
        std::os::windows::fs::symlink_file(target, dest)
    }
}

fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            make_writable_tree(path);
            fs::remove_dir_all(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A half-made copy may hold read-only folders, which can't be emptied until they're writable again.
fn make_writable_tree(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::symlink_metadata(path)
            && meta.is_dir()
        {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(meta.permissions().mode() | 0o700));
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    make_writable_tree(&entry.path());
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Moves one item to a free `dest`: a rename on the same volume, copy-then-remove across volumes.
fn move_path(source: &Path, dest: &Path, job: &Job) -> Result<(), FileIssue> {
    match rename_no_replace(source, dest) {
        Ok(()) => Ok(()),
        Err(e) if is_cross_device(&e) => {
            job.add_total(tree_size(source));
            if let Err(error) = copy_tree(source, dest, job) {
                let _ = remove_tree(dest);
                return Err(error);
            }
            remove_tree(source).map_err(|e| FileIssue::io(&e, source))
        }
        Err(e) => Err(FileIssue::io(&e, source)),
    }
}

fn is_cross_device(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::CrossesDevices
}

/// rename(2) that fails instead of replacing whatever is at `to`.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let source = CString::new(from.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let target = CString::new(to.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        #[cfg(target_os = "macos")]
        // SAFETY: both arguments are valid NUL-terminated paths that outlive the call.
        let status = unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        // SAFETY: both arguments are valid NUL-terminated paths that outlive the call; AT_FDCWD resolves them
        // against the working folder (they are absolute in practice).
        let status = unsafe {
            libc::renameat2(libc::AT_FDCWD, source.as_ptr(), libc::AT_FDCWD, target.as_ptr(), libc::RENAME_NOREPLACE)
        };
        if status == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // Filesystems without exclusive rename (some network and FUSE mounts) fall back to check-then-rename.
        if !matches!(error.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOTSUP) | Some(libc::ENOSYS)) {
            return Err(error);
        }
    }
    if exists(to) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "an item with that name already exists"));
    }
    fs::rename(from, to)
}

/// The path with links resolved where it exists, `.` and `..` folded otherwise.
fn resolved(path: &Path) -> PathBuf {
    if let Ok(real) = crate::paths::canonical(path) {
        return real;
    }
    // Not there (yet): resolve the parent and keep the name.
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(real) = crate::paths::canonical(parent)
    {
        return real.join(name);
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        resolved(a) == resolved(b)
    }
}

// MARK: Trash

/// Where Move to Trash sends items, and how Undo brings them back.
pub trait Trash: Send + Sync {
    /// Moves `item` to the Trash and returns where it went.
    fn trash(&self, item: &Path) -> Result<PathBuf, FileIssue>;

    /// Moves a trashed item back to `original` (which must be free) and forgets its Trash record.
    fn put_back(&self, trashed: &Path, original: &Path) -> Result<(), FileIssue> {
        rename_no_replace(trashed, original).map_err(|e| FileIssue::io(&e, original))
    }
}

/// This computer's own Trash: macOS's (as Finder uses it), the freedesktop.org Trash on Linux. On Windows the
/// Recycle Bin isn't wired up yet, so it returns an error and nothing is moved.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemTrash;

impl Trash for SystemTrash {
    fn trash(&self, item: &Path) -> Result<PathBuf, FileIssue> {
        #[cfg(target_os = "macos")]
        {
            mac_trash(item)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            FreedesktopTrash::home().trash(item)
        }
        #[cfg(windows)]
        {
            recycle_bin::recycle(item)
        }
    }

    fn put_back(&self, trashed: &Path, original: &Path) -> Result<(), FileIssue> {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            FreedesktopTrash::home().put_back(trashed, original)
        }
        #[cfg(windows)]
        {
            recycle_bin::put_back(trashed, original)
        }
        #[cfg(target_os = "macos")]
        {
            rename_no_replace(trashed, original).map_err(|e| FileIssue::io(&e, original))
        }
    }
}

/// The Windows Recycle Bin, through the shell's own file operation (as File Explorer uses it). The shell reports
/// where each item went (`<drive>\$Recycle.Bin\<user>\$R…`), so Undo can rename it back and drop its `$I…`
/// record, which is how the Recycle Bin's own Restore works.
#[cfg(windows)]
mod recycle_bin {
    use super::{FileIssue, display_name, rename_no_replace};
    use std::cell::RefCell;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NO_UI, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
        IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{AsImpl, HRESULT, PCWSTR, Ref, implement};

    /// Collects where the deleted item landed and the shell's result for it.
    #[implement(IFileOperationProgressSink)]
    struct Sink {
        landed: RefCell<Option<(HRESULT, Option<PathBuf>)>>,
    }

    fn file_path(item: &IShellItem) -> Option<PathBuf> {
        // SAFETY: a valid shell item; the returned string is ours to free.
        unsafe {
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const _));
            path.map(PathBuf::from)
        }
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for Sink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> { Ok(()) }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, hr: HRESULT, created: Ref<IShellItem>) -> windows::core::Result<()> {
            *self.landed.borrow_mut() = Some((hr, created.as_ref().and_then(file_path)));
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
        fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
        fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
        fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
    }

    /// COM for this thread, for as long as the value lives (file work runs on its own threads).
    struct Com(bool);
    impl Com {
        fn start() -> Self {
            // SAFETY: plain COM start-up; a thread already in another mode keeps it (and isn't shut down by us).
            Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok())
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: pairs the successful CoInitializeEx above, on the same thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Moves `item` to the Recycle Bin and returns where it is there.
    pub fn recycle(item: &Path) -> Result<PathBuf, FileIssue> {
        let failed = |why: String| FileIssue(format!("“{}” couldn't be moved to the Recycle Bin: {why}", display_name(item)));
        let original = std::path::absolute(item).map_err(|e| failed(e.to_string()))?;
        // The shell doesn't take `\\?\` paths (as `canonicalize` makes): give it the plain form.
        let text = original.to_string_lossy();
        let plain = match text.strip_prefix(r"\\?\UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
        };
        let wide: Vec<u16> = std::ffi::OsStr::new(&plain).encode_wide().chain(Some(0)).collect();
        let _com = Com::start();
        let sink: IFileOperationProgressSink = Sink { landed: RefCell::new(None) }.into();
        // SAFETY: COM calls on this thread's apartment with valid, NUL-terminated paths.
        unsafe {
            let shell_item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).map_err(|e| failed(e.message()))?;
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(|e| failed(e.message()))?;
            op.SetOperationFlags(FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE)
                .map_err(|e| failed(e.message()))?;
            op.DeleteItem(&shell_item, &sink).map_err(|e| failed(e.message()))?;
            op.PerformOperations().map_err(|e| failed(e.message()))?;
            if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                return Err(failed("it was stopped.".into()));
            }
        }
        // SAFETY: `sink` was made from `Sink` just above.
        let sink: &Sink = unsafe { sink.as_impl() };
        match sink.landed.borrow_mut().take() {
            Some((hr, Some(path))) if hr.is_ok() => Ok(path),
            Some((hr, _)) if hr.is_err() => Err(failed(windows::core::Error::from_hresult(hr).message())),
            // Deleted without a Recycle Bin copy (a drive without one): nothing can bring it back.
            _ => Err(failed("this drive has no Recycle Bin.".into())),
        }
    }

    /// Renames a recycled item back to `original` and removes its `$I…` record from the Recycle Bin.
    pub fn put_back(recycled: &Path, original: &Path) -> Result<(), FileIssue> {
        rename_no_replace(recycled, original).map_err(|e| FileIssue::io(&e, original))?;
        if let Some(name) = recycled.file_name().and_then(|n| n.to_str())
            && let Some(rest) = name.strip_prefix("$R")
        {
            let _ = std::fs::remove_file(recycled.with_file_name(format!("$I{rest}")));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn mac_trash(item: &Path) -> Result<PathBuf, FileIssue> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let Some(path) = item.to_str() else {
        return Err(FileIssue(format!("“{}” couldn't be moved to the Trash: its name isn't valid text.", display_name(item))));
    };
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let mut result = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut result))
            .map_err(|error| FileIssue(error.localizedDescription().to_string()))?;
        Ok(result.and_then(|url| url.path()).map(|p| PathBuf::from(p.to_string())).unwrap_or_else(|| item.to_path_buf()))
    })
}

/// The freedesktop.org Trash: the home Trash for items on the home volume, `.Trash-<uid>` at the top of other
/// volumes. Each trashed item gets a `.trashinfo` record with its original path, so file managers can restore it.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct FreedesktopTrash {
    /// The home Trash folder (holding `files` and `info`).
    pub home_trash: PathBuf,
}

#[cfg(unix)]
impl FreedesktopTrash {
    /// `~/.local/share/Trash`, the host's own Trash.
    pub fn home() -> Self {
        FreedesktopTrash { home_trash: crate::paths::home().join(".local/share/Trash") }
    }

    /// The Trash folder an item on `path`'s volume goes to.
    pub fn trash_for(&self, path: &Path) -> PathBuf {
        use std::os::unix::fs::MetadataExt;
        let home_parent = self.home_trash.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
        let _ = fs::create_dir_all(&home_parent);
        let (Ok(item), Ok(home)) = (fs::symlink_metadata(path), fs::metadata(&home_parent)) else {
            return self.home_trash.clone();
        };
        if item.dev() == home.dev() {
            return self.home_trash.clone();
        }
        // The top of the item's volume: the last folder upward on the same device.
        let mut top = path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
        while let Some(up) = top.parent() {
            match fs::metadata(up) {
                Ok(meta) if meta.dev() == item.dev() => top = up.to_path_buf(),
                _ => break,
            }
        }
        // SAFETY: getuid has no preconditions and can't fail.
        let uid = unsafe { libc::getuid() };
        top.join(format!(".Trash-{uid}"))
    }
}

#[cfg(unix)]
impl Trash for FreedesktopTrash {
    fn trash(&self, item: &Path) -> Result<PathBuf, FileIssue> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let failed = |why: String| FileIssue(format!("“{}” couldn't be moved to the Trash: {why}", display_name(item)));
        let original = if item.is_absolute() {
            item.to_path_buf()
        } else {
            std::env::current_dir().map_err(|e| failed(reason(&e)))?.join(item)
        };
        let trash = self.trash_for(&original);
        let files = trash.join("files");
        let info = trash.join("info");
        for folder in [&files, &info] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)
                .map_err(|e| failed(reason(&e)))?;
        }
        let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // The record is created exclusively, which claims the name in the Trash.
        let mut index = 1;
        let (stored, record, mut file) = loop {
            let candidate = trash_name(&name, index);
            index += 1;
            if exists(&files.join(&candidate)) {
                continue;
            }
            let record = info.join(format!("{candidate}.trashinfo"));
            match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&record) {
                Ok(file) => break (candidate, record, file),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(failed(reason(&e))),
            }
        };
        let text = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", percent_encode(&original), local_timestamp());
        if let Err(e) = file.write_all(text.as_bytes()) {
            let _ = fs::remove_file(&record);
            return Err(failed(reason(&e)));
        }
        let target = files.join(stored);
        if let Err(e) = rename_no_replace(&original, &target) {
            let _ = fs::remove_file(&record);
            return Err(failed(reason(&e)));
        }
        Ok(target)
    }

    fn put_back(&self, trashed: &Path, original: &Path) -> Result<(), FileIssue> {
        rename_no_replace(trashed, original).map_err(|e| FileIssue::io(&e, original))?;
        if let Some(folder) = trashed.parent()
            && folder.file_name().is_some_and(|n| n == "files")
            && let (Some(trash), Some(name)) = (folder.parent(), trashed.file_name())
        {
            let _ = fs::remove_file(trash.join("info").join(format!("{}.trashinfo", name.to_string_lossy())));
        }
        Ok(())
    }
}

/// "name", then "name.2.ext", "name.3.ext", … as freedesktop file managers number clashes in the Trash.
#[cfg(unix)]
fn trash_name(name: &str, index: usize) -> String {
    if index <= 1 {
        return name.to_string();
    }
    match naming::split_extension(name) {
        (base, Some(ext)) => format!("{base}.{index}.{ext}"),
        (base, None) => format!("{base}.{index}"),
    }
}

/// A path as a `.trashinfo` Path= value: bytes outside the URL path characters are %-escaped.
#[cfg(unix)]
pub fn percent_encode(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Undoes [`percent_encode`].
pub fn percent_decode(text: &str) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(hi), Some(lo)) = (hex(hi), hex(lo))
        {
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Now, as local time "YYYY-MM-DDThh:mm:ss" (the `.trashinfo` DeletionDate).
#[cfg(unix)]
fn local_timestamp() -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as libc::time_t;
    // SAFETY: an all-zero `tm` is a valid value for localtime_r to overwrite.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers refer to live, properly aligned locals for the duration of the call.
    if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
        return "1970-01-01T00:00:00".to_string();
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

// MARK: Directory listing

/// What an explorer row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    Link,
    /// Devices, sockets, pipes.
    Other,
}

/// One item in a folder, as the explorer lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    /// The item itself (a link is `Link`, whatever it points at).
    pub kind: EntryKind,
    /// Double-click opens it in the explorer: folders and links to folders, but not macOS packages (apps).
    pub opens_as_folder: bool,
    /// A link whose target is a folder.
    pub is_link_to_folder: bool,
    /// A folder that macOS treats as one document or app (`.app`, `.bundle`, …).
    pub is_package: bool,
    /// Bytes, for files and links to files; None for folders.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// A dot name, or (on macOS) Finder's Hidden flag.
    pub hidden: bool,
    /// Permission bits including setuid, setgid and sticky (0o7777); 0 where there are none (Windows).
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// The owner's and group's names, or their numbers when the account has no name here.
    pub owner: String,
    pub group: String,
}

/// The items in `folder`: folders first, then by name as Finder sorts (case-insensitive, numbers by value).
/// Hidden items are left out unless `show_hidden`.
pub fn list_dir(folder: &Path, show_hidden: bool) -> Result<Vec<DirEntry>, FileIssue> {
    let reader = fs::read_dir(folder).map_err(|e| FileIssue::io_listing(&e, folder))?;
    let mut names = Names::default();
    let mut entries: Vec<DirEntry> = reader
        .flatten()
        .filter_map(|e| entry_with(&e.path(), &mut names).ok())
        .filter(|e| show_hidden || !e.hidden)
        .collect();
    sort_entries(&mut entries);
    Ok(entries)
}

/// One item's listing row.
pub fn dir_entry(path: &Path) -> Result<DirEntry, FileIssue> {
    entry_with(path, &mut Names::default())
}

/// Folders and links to folders open in the explorer; packages such as apps open with their own app.
pub fn opens_as_folder(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) && !is_package(path)
}

/// Folders first, then names in Finder's order.
pub fn sort_entries(entries: &mut [DirEntry]) {
    entries.sort_by(|a, b| b.opens_as_folder.cmp(&a.opens_as_folder).then_with(|| natural_cmp(&a.name, &b.name)));
}

/// Finder-style name order: case-insensitive, with runs of digits compared by value ("file 2" < "file 10").
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(ch) = it.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(ch);
                        it.next();
                    }
                    digits
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m_trim, n_trim) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = m_trim.len().cmp(&n_trim.len()).then_with(|| m_trim.cmp(n_trim));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                let order = c.to_lowercase().cmp(d.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Owner and group names looked up once per listing.
#[derive(Default)]
struct Names {
    users: HashMap<u32, String>,
    groups: HashMap<u32, String>,
}

impl Names {
    fn user(&mut self, uid: u32) -> String {
        self.users
            .entry(uid)
            .or_insert_with(|| crate::permissions::user_name(uid).unwrap_or_else(|| uid.to_string()))
            .clone()
    }

    fn group(&mut self, gid: u32) -> String {
        self.groups
            .entry(gid)
            .or_insert_with(|| crate::permissions::group_name(gid).unwrap_or_else(|| gid.to_string()))
            .clone()
    }
}

fn entry_with(path: &Path, names: &mut Names) -> Result<DirEntry, FileIssue> {
    let meta = fs::symlink_metadata(path).map_err(|e| FileIssue::io(&e, path))?;
    let name = display_name(path);
    let file_type = meta.file_type();
    let target = if file_type.is_symlink() { fs::metadata(path).ok() } else { None };
    let kind = if file_type.is_symlink() {
        EntryKind::Link
    } else if meta.is_dir() {
        EntryKind::Folder
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let is_link_to_folder = target.as_ref().is_some_and(|t| t.is_dir());
    let is_package = (meta.is_dir() || is_link_to_folder) && is_package(path);
    let opens_as_folder = (meta.is_dir() || is_link_to_folder) && !is_package;
    let size = match kind {
        EntryKind::File => Some(meta.len()),
        EntryKind::Link => target.as_ref().filter(|t| t.is_file()).map(|t| t.len()),
        _ => None,
    };
    let (mode, uid, gid) = ownership(&meta);
    Ok(DirEntry {
        hidden: name.starts_with('.') || has_hidden_flag(&meta),
        name,
        path: path.to_path_buf(),
        kind,
        opens_as_folder,
        is_link_to_folder,
        is_package,
        size,
        modified: meta.modified().ok(),
        mode,
        uid,
        gid,
        owner: if cfg!(unix) { names.user(uid) } else { String::new() },
        group: if cfg!(unix) { names.group(gid) } else { String::new() },
    })
}

#[cfg(unix)]
fn ownership(meta: &fs::Metadata) -> (u32, u32, u32) {
    use std::os::unix::fs::MetadataExt;
    (meta.mode() & 0o7777, meta.uid(), meta.gid())
}

#[cfg(not(unix))]
fn ownership(_meta: &fs::Metadata) -> (u32, u32, u32) {
    (0, 0, 0)
}

#[cfg(target_os = "macos")]
fn has_hidden_flag(meta: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    meta.st_flags() & libc::UF_HIDDEN != 0
}

#[cfg(not(target_os = "macos"))]
fn has_hidden_flag(_meta: &fs::Metadata) -> bool {
    false
}

/// macOS packages: folders Finder opens as one item.
fn is_package(path: &Path) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    const PACKAGES: &[&str] = &[
        "app", "appex", "bundle", "framework", "plugin", "kext", "pkg", "mpkg", "prefpane", "qlgenerator", "saver",
        "xpc", "rtfd", "photoslibrary", "musiclibrary", "tvlibrary", "imovielibrary", "fcpbundle", "pages",
        "numbers", "key", "playground", "xcodeproj", "xcworkspace", "xcarchive", "scptd", "workflow",
    ];
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| PACKAGES.contains(&e.as_str()))
}

// MARK: Places

/// A row in the Places side pane. `icon` is a generic name the window maps to its own symbol: home, desktop,
/// documents, downloads, movies, music, pictures, videos, computer, trash, drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
}

impl Place {
    fn new(name: impl Into<String>, icon: &'static str, path: impl Into<PathBuf>) -> Self {
        Place { name: name.into(), icon, path: path.into() }
    }
}

/// The Places section for this computer's home folder ([`crate::paths::home`]).
pub fn standard_places() -> Vec<Place> {
    standard_places_in(&crate::paths::home())
}

/// macOS: Home, Desktop, Documents, Downloads, Movies, Music, Pictures (those that exist), Computer, Trash.
#[cfg(target_os = "macos")]
pub fn standard_places_in(home: &Path) -> Vec<Place> {
    let folders = [
        ("Desktop", "desktop"),
        ("Documents", "documents"),
        ("Downloads", "downloads"),
        ("Movies", "movies"),
        ("Music", "music"),
        ("Pictures", "pictures"),
    ];
    let mut places = vec![Place::new("Home", "home", home)];
    places.extend(folders.iter().map(|(name, icon)| Place::new(*name, icon, home.join(name))).filter(|p| p.path.exists()));
    places.push(Place::new("Computer", "computer", "/"));
    places.push(Place::new("Trash", "trash", home.join(".Trash")));
    places
}

/// Linux: Home, the XDG folders that exist (as `~/.config/user-dirs.dirs` names them), Computer, Trash.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn standard_places_in(home: &Path) -> Vec<Place> {
    let text = fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    let dirs = xdg_user_dirs(&text, home);
    let folders = [
        ("DESKTOP", "Desktop", "desktop"),
        ("DOCUMENTS", "Documents", "documents"),
        ("DOWNLOAD", "Downloads", "downloads"),
        ("MUSIC", "Music", "music"),
        ("PICTURES", "Pictures", "pictures"),
        ("VIDEOS", "Videos", "videos"),
    ];
    let mut places = vec![Place::new("Home", "home", home)];
    for (key, fallback, icon) in folders {
        let path = dirs.get(key).cloned().unwrap_or_else(|| home.join(fallback));
        if path != home && path.exists() {
            places.push(Place::new(display_name(&path), icon, path));
        }
    }
    places.push(Place::new("Computer", "computer", "/"));
    places.push(Place::new("Trash", "trash", home.join(".local/share/Trash/files")));
    places
}

/// Windows: Home and the known folders that exist, then This PC. (No Recycle Bin place yet.)
#[cfg(windows)]
pub fn standard_places_in(home: &Path) -> Vec<Place> {
    let folders = [
        ("Desktop", "desktop"),
        ("Documents", "documents"),
        ("Downloads", "downloads"),
        ("Music", "music"),
        ("Pictures", "pictures"),
        ("Videos", "videos"),
    ];
    let mut places = vec![Place::new("Home", "home", home)];
    places.extend(folders.iter().map(|(name, icon)| Place::new(*name, icon, home.join(name))).filter(|p| p.path.exists()));
    places
}

/// `~/.config/user-dirs.dirs` as key → folder: `XDG_DOCUMENTS_DIR="$HOME/Dokumente"` gives DOCUMENTS →
/// home/Dokumente.
pub fn xdg_user_dirs(text: &str, home: &Path) -> HashMap<String, PathBuf> {
    let home_text = home.to_string_lossy();
    let mut result = HashMap::new();
    for line in text.lines().map(str::trim).filter(|l| l.starts_with("XDG_")) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let Some(key) = key.strip_prefix("XDG_").and_then(|k| k.strip_suffix("_DIR")) else { continue };
        let value = value.trim().trim_matches('"').replace("$HOME", &home_text);
        if value.starts_with('/') {
            result.insert(key.to_string(), PathBuf::from(value));
        }
    }
    result
}

/// The Devices section: mounted volumes.
#[cfg(target_os = "macos")]
pub fn devices() -> Vec<Place> {
    use std::os::unix::fs::MetadataExt;
    let root = fs::metadata("/").map(|m| m.dev()).ok();
    let mut places: Vec<Place> = fs::read_dir("/Volumes")
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                // The start-up disk appears as a link to / (or as / itself); it's already Computer.
                .filter(|e| e.file_type().map(|t| !t.is_symlink()).unwrap_or(false))
                .filter(|e| fs::metadata(e.path()).map(|m| Some(m.dev()) != root && m.is_dir()).unwrap_or(false))
                // System volumes (Recovery, Preboot…) are mounted "don't browse"; Finder leaves them out too.
                .filter(|e| browsable(&e.path()))
                .map(|e| Place::new(e.file_name().to_string_lossy(), "drive", e.path()))
                .collect()
        })
        .unwrap_or_default();
    places.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    places
}

/// False for a volume mounted with MNT_DONTBROWSE, which macOS keeps out of Finder.
#[cfg(target_os = "macos")]
fn browsable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    let mut info: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a statfs buffer the call fills in.
    if unsafe { libc::statfs(name.as_ptr(), &mut info) } != 0 {
        return true;
    }
    info.f_flags & libc::MNT_DONTBROWSE as u32 == 0
}

/// The Devices section: drives under /run/media, /media and /mnt, as Linux file managers list them.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn devices() -> Vec<Place> {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).or_else(|| {
        // SAFETY: getuid has no preconditions and can't fail.
        crate::permissions::user_name(unsafe { libc::getuid() })
    });
    let mut bases = Vec::new();
    if let Some(user) = &user {
        bases.push(PathBuf::from(format!("/run/media/{user}")));
        bases.push(PathBuf::from(format!("/media/{user}")));
    }
    bases.push(PathBuf::from("/media"));
    bases.push(PathBuf::from("/mnt"));
    let mut places: Vec<Place> = Vec::new();
    for base in bases {
        let mut names: Vec<String> = fs::read_dir(&base)
            .map(|e| e.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        for name in names {
            if name.starts_with('.') || user.as_deref() == Some(name.as_str()) {
                continue;
            }
            let path = base.join(&name);
            if path.is_dir() && !places.iter().any(|p| p.path == path) {
                places.push(Place::new(name, "drive", path));
            }
        }
    }
    places
}

/// The Devices section: the drive letters that exist.
#[cfg(windows)]
pub fn devices() -> Vec<Place> {
    (b'A'..=b'Z')
        .map(|letter| format!("{}:\\", letter as char))
        .filter(|root| Path::new(root).exists())
        .map(|root| Place::new(drive_name(&root), "drive", root))
        .collect()
}

/// A drive as File Explorer names it: its label and letter, "Local Disk (C:)" when it has no label.
#[cfg(windows)]
fn drive_name(root: &str) -> String {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let wide: Vec<u16> = std::ffi::OsStr::new(root).encode_wide().chain([0]).collect();
    let mut label = [0u16; 261];
    // SAFETY: root is a NUL-terminated drive root; label is a writable buffer of the length passed; the other
    // outputs aren't asked for.
    let ok = unsafe {
        GetVolumeInformationW(wide.as_ptr(), label.as_mut_ptr(), label.len() as u32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0)
    };
    let length = label.iter().position(|&c| c == 0).unwrap_or(0);
    let label = if ok != 0 { String::from_utf16_lossy(&label[..length]) } else { String::new() };
    let letter = root.trim_end_matches('\\');
    format!("{} ({letter})", if label.trim().is_empty() { "Local Disk" } else { label.trim() })
}

// MARK: Bookmarks

/// The key for this computer's own bookmarks; remote hosts use a key such as "user@host:22".
pub const LOCAL_HOST: &str = "";

/// Bookmarked folders, kept separately for each host and saved as JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmarks {
    #[serde(default)]
    hosts: BTreeMap<String, Vec<String>>,
}

impl Bookmarks {
    /// The bookmarks saved at `file`; none when it is missing or unreadable.
    pub fn load(file: &Path) -> Self {
        fs::read(file).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    /// Writes the bookmarks to `file` in full, then renames them into place.
    pub fn save(&self, file: &Path) -> Result<(), FileIssue> {
        let data = serde_json::to_vec_pretty(self).map_err(|e| FileIssue(e.to_string()))?;
        let part = file.with_extension("json.part");
        fs::write(&part, data).map_err(|e| FileIssue::io(&e, file))?;
        fs::rename(&part, file).map_err(|e| {
            let _ = fs::remove_file(&part);
            FileIssue::io(&e, file)
        })
    }

    /// The host's bookmarks in the order they were added.
    pub fn paths(&self, host: &str) -> &[String] {
        self.hosts.get(host).map_or(&[], Vec::as_slice)
    }

    pub fn contains(&self, host: &str, path: &str) -> bool {
        self.paths(host).iter().any(|p| p == path)
    }

    /// Adds the folder, or removes it when already bookmarked; returns whether it is bookmarked now.
    pub fn toggle(&mut self, host: &str, path: &str) -> bool {
        if self.contains(host, path) {
            self.remove(host, path);
            false
        } else {
            self.hosts.entry(host.to_string()).or_default().push(path.to_string());
            true
        }
    }

    pub fn remove(&mut self, host: &str, path: &str) {
        if let Some(list) = self.hosts.get_mut(host) {
            list.retain(|p| p != path);
            if list.is_empty() {
                self.hosts.remove(host);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::naming::NewItem;

    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = fs::canonicalize(dir.path()).expect("canonical temp dir");
        (dir, root)
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).expect("readable")
    }

    /// A freedesktop Trash inside the test's own folder, so tests never touch the real one.
    #[cfg(unix)]
    fn test_trash(root: &Path) -> FreedesktopTrash {
        FreedesktopTrash { home_trash: root.join("Trash") }
    }

    #[test]
    fn destinations_get_finder_style_copy_names() {
        let (_dir, root) = scratch();
        fs::write(root.join("notes.txt"), "a").unwrap();
        fs::write(root.join("notes copy.txt"), "a").unwrap();
        assert_eq!(destination("notes.txt", &root), root.join("notes copy 2.txt"));
        assert_eq!(destination("fresh", &root), root.join("fresh"));
    }

    #[cfg(unix)]
    #[test]
    fn copy_move_and_trash_undo_and_redo_by_name() {
        let (_dir, root) = scratch();
        let trash = test_trash(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let file = a.join("report.txt");
        fs::write(&file, "hello").unwrap();
        let mut log = OperationLog::new();
        let job = Job::new();

        // Copy into the same folder keeps both.
        log.record(copy_items(std::slice::from_ref(&file), &a, &job).unwrap(), None);
        assert_eq!(read(&a.join("report copy.txt")), "hello");
        assert_eq!(job.done(), 5);
        assert_eq!(job.fraction(), Some(1.0));
        log.undo(&trash).unwrap();
        assert!(!exists(&a.join("report copy.txt")));
        assert_eq!(log.redo_title(), "Redo Copy");
        log.redo(&trash).unwrap();
        assert!(exists(&a.join("report copy.txt")));
        assert_eq!(log.undo_title(), "Undo Copy");

        // Move and undo it.
        log.record(move_items(std::slice::from_ref(&file), &b, &job).unwrap(), None);
        assert!(exists(&b.join("report.txt")));
        assert_eq!(log.undo_title(), "Undo Move");
        log.undo(&trash).unwrap();
        assert_eq!(read(&file), "hello");
        assert!(log.can_redo());

        // Moving or copying a folder into itself is refused.
        let inner = a.join("inner");
        fs::create_dir(&inner).unwrap();
        let moved = move_items(std::slice::from_ref(&a), &inner, &job);
        assert_eq!(moved, Err(FileIssue("“a” can't be moved into itself.".into())));
        let copied = copy_items(std::slice::from_ref(&a), &inner, &job);
        assert_eq!(copied, Err(FileIssue("“a” can't be copied into itself.".into())));
        assert!(copy_items(std::slice::from_ref(&a), &a, &job).is_err());

        // Move to Trash, Undo puts it back, Redo trashes it again, under the action's name throughout.
        log.record(trash_items(std::slice::from_ref(&file), &trash).unwrap(), None);
        assert!(!exists(&file));
        assert_eq!(log.undo_title(), "Undo Move to Trash");
        let record = root.join("Trash/info/report.txt.trashinfo");
        let info = read(&record);
        assert!(info.starts_with("[Trash Info]\nPath="), "{info}");
        assert!(info.contains(&format!("Path={}\n", percent_encode(&file))));
        assert!(info.contains("DeletionDate=20"));
        log.undo(&trash).unwrap();
        assert_eq!(read(&file), "hello");
        assert!(!exists(&record), "putting back forgets the Trash record");
        assert_eq!(log.redo_title(), "Redo Move to Trash");
        log.redo(&trash).unwrap();
        assert!(!exists(&file) && exists(&record));
        log.undo(&trash).unwrap();
        assert_eq!(read(&file), "hello");
        assert_eq!(fs::read_dir(root.join("Trash/files")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn trash_numbers_clashing_names() {
        let (_dir, root) = scratch();
        let trash = test_trash(&root);
        fs::write(root.join("x.txt"), "1").unwrap();
        let first = trash.trash(&root.join("x.txt")).unwrap();
        fs::write(root.join("x.txt"), "2").unwrap();
        let second = trash.trash(&root.join("x.txt")).unwrap();
        assert_eq!(first, root.join("Trash/files/x.txt"));
        assert_eq!(second, root.join("Trash/files/x.2.txt"));
        assert!(exists(&root.join("Trash/info/x.2.txt.trashinfo")));
        // Putting back refuses to replace something new at the old name.
        fs::write(root.join("x.txt"), "3").unwrap();
        let mut log = OperationLog::new();
        log.record(FileChange::Trashed(vec![Move { from: root.join("x.txt"), to: second }]), None);
        let refused = log.undo(&trash);
        assert_eq!(refused, Err(FileIssue("“x.txt” already exists, so it can't be put back.".into())));
        assert!(log.can_undo(), "a failed undo stays undoable");
        assert_eq!(read(&root.join("x.txt")), "3");
    }

    #[test]
    fn percent_encoding_round_trips() {
        #[cfg(unix)]
        assert_eq!(percent_encode(Path::new("/tmp/a b/ü%.txt")), "/tmp/a%20b/%C3%BC%25.txt");
        assert_eq!(percent_decode("/tmp/a%20b/%C3%BC%25.txt"), "/tmp/a b/ü%.txt".as_bytes());
        assert_eq!(percent_decode("100%"), b"100%");
    }

    #[cfg(unix)]
    #[test]
    fn new_folder_new_file_and_rename_are_undoable() {
        let (_dir, root) = scratch();
        let trash = test_trash(&root);
        let mut log = OperationLog::new();
        log.record(create_item(NewItem::Folder, Some("reports"), &root).unwrap(), Some("New Folder"));
        log.record(create_item(NewItem::File, None, &root).unwrap(), Some("New File"));
        assert!(root.join("reports").is_dir());
        assert!(root.join("untitled").is_file());
        assert_eq!(log.undo_title(), "Undo New File");
        // A second New Folder with the same name gets a free one.
        assert_eq!(create_item(NewItem::Folder, Some("reports"), &root).unwrap(), FileChange::Created(vec![root.join("reports copy")]));
        assert_eq!(create_item(NewItem::Folder, None, &root).unwrap(), FileChange::Created(vec![root.join("untitled folder")]));

        log.record(rename_item(&root.join("reports"), "2026").unwrap(), Some("Rename"));
        assert!(root.join("2026").is_dir());
        assert_eq!(rename_item(&root.join("2026"), "untitled"), Err(FileIssue("An item named “untitled” already exists here.".into())));
        assert_eq!(rename_item(&root.join("2026"), "a/b"), Err(FileIssue("Enter a single file or folder name.".into())));
        log.undo(&trash).unwrap();
        assert!(root.join("reports").is_dir());
        assert_eq!(log.redo_title(), "Redo Rename");
        // Undoing the new file moves it to the Trash; redo brings it back so nothing is left there.
        log.undo(&trash).unwrap();
        assert!(!exists(&root.join("untitled")));
        log.redo(&trash).unwrap();
        assert!(root.join("untitled").is_file());
        assert_eq!(fs::read_dir(root.join("Trash/files")).unwrap().count(), 0);
    }

    #[test]
    fn case_only_renames_work_where_names_ignore_case() {
        let (_dir, root) = scratch();
        fs::write(root.join("readme"), "x").unwrap();
        let change = rename_item(&root.join("readme"), "README").unwrap();
        assert_eq!(change, FileChange::Moved(vec![Move { from: root.join("readme"), to: root.join("README") }]));
        assert!(fs::read_dir(&root).unwrap().flatten().any(|e| e.file_name() == "README"));
    }

    #[cfg(unix)]
    #[test]
    fn copies_keep_trees_links_and_permissions_and_cancel_cleanly() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, root) = scratch();
        let tree = root.join("project");
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::write(tree.join("run.sh"), "echo").unwrap();
        fs::set_permissions(tree.join("run.sh"), fs::Permissions::from_mode(0o750)).unwrap();
        fs::write(tree.join("sub/n.txt"), "nested").unwrap();
        std::os::unix::fs::symlink("..", tree.join("sub/loop")).unwrap();
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        let job = Job::new();
        copy_items(std::slice::from_ref(&tree), &out, &job).unwrap();
        assert_eq!(read(&out.join("project/sub/n.txt")), "nested");
        assert_eq!(fs::metadata(out.join("project/run.sh")).unwrap().permissions().mode() & 0o777, 0o750);
        assert_eq!(fs::read_link(out.join("project/sub/loop")).unwrap(), PathBuf::from(".."));
        assert_eq!(job.total(), 10);
        // A cancelled copy leaves nothing behind.
        let cancelled = Job::new();
        cancelled.cancel();
        assert_eq!(copy_items(std::slice::from_ref(&tree), &out, &cancelled), Err(FileIssue(CANCELLED.into())));
        assert!(!exists(&out.join("project copy")));
    }

    #[test]
    fn jobs_run_on_another_thread_and_can_be_cancelled() {
        let (_dir, root) = scratch();
        let big = root.join("big.bin");
        fs::write(&big, vec![7u8; 5 << 20]).unwrap();
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        let job = Job::new();
        let worker = {
            let (job, big, out) = (job.clone(), big.clone(), out.clone());
            std::thread::spawn(move || copy_items(&[big], &out, &job))
        };
        let change = worker.join().unwrap().unwrap();
        assert_eq!(change, FileChange::Created(vec![out.join("big.bin")]));
        assert_eq!(job.done(), 5 << 20);
    }

    #[cfg(unix)]
    #[test]
    fn listings_sort_folders_first_and_resolve_links() {
        let (_dir, root) = scratch();
        fs::create_dir(root.join("real")).unwrap();
        fs::write(root.join("file 10.txt"), "1234").unwrap();
        fs::write(root.join("File 2.txt"), "").unwrap();
        fs::write(root.join(".hidden"), "").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("Documents")).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).unwrap();
        let names = |show: bool| list_dir(&root, show).unwrap().into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(false), ["Documents", "real", "dangling", "File 2.txt", "file 10.txt"]);
        assert!(names(true).contains(&".hidden".to_string()));
        let entries = list_dir(&root, true).unwrap();
        let get = |n: &str| entries.iter().find(|e| e.name == n).unwrap().clone();
        let docs = get("Documents");
        assert!(docs.kind == EntryKind::Link && docs.opens_as_folder && docs.is_link_to_folder && docs.size.is_none());
        let dangling = get("dangling");
        assert!(dangling.kind == EntryKind::Link && !dangling.opens_as_folder);
        let file = get("file 10.txt");
        assert_eq!((file.kind, file.size), (EntryKind::File, Some(4)));
        assert!(get(".hidden").hidden);
        assert!(file.modified.is_some());
        // SAFETY: getuid has no preconditions and can't fail.
        let uid = unsafe { libc::getuid() };
        assert_eq!(file.uid, uid);
        assert_eq!(file.owner, crate::permissions::user_name(uid).unwrap());
        assert_eq!(file.mode & 0o600, 0o600);
        assert!(list_dir(&root.join("nope"), false).unwrap_err().0.starts_with("“nope” couldn't be opened"));
    }

    #[test]
    fn natural_order_matches_finder() {
        let mut names = vec!["b", "A10", "a2", "a02x", "B1"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["a2", "a02x", "A10", "b", "B1"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_places_and_packages() {
        let (_dir, root) = scratch();
        fs::create_dir(root.join("Documents")).unwrap();
        let places = standard_places_in(&root);
        let names: Vec<_> = places.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Home", "Documents", "Computer", "Trash"]);
        assert_eq!(places[3].path, root.join(".Trash"));
        fs::create_dir(root.join("Tool.app")).unwrap();
        assert!(!opens_as_folder(&root.join("Tool.app")));
        assert!(dir_entry(&root.join("Tool.app")).unwrap().is_package);
        assert!(opens_as_folder(&root.join("Documents")));
        assert!(devices().iter().all(|d| d.path != Path::new("/")));
    }

    #[test]
    fn xdg_user_dirs_are_read_like_file_managers() {
        let home = Path::new("/home/herb");
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\nXDG_DOWNLOAD_DIR=\"$HOME/\"\nXDG_MUSIC_DIR=\"/srv/music\"\nbad\n";
        let dirs = xdg_user_dirs(text, home);
        assert_eq!(dirs["DESKTOP"], PathBuf::from("/home/herb/Schreibtisch"));
        assert_eq!(dirs["DOWNLOAD"], PathBuf::from("/home/herb/"));
        assert_eq!(dirs["MUSIC"], PathBuf::from("/srv/music"));
        assert_eq!(dirs.len(), 3);
    }

    #[test]
    fn bookmarks_are_kept_per_host_and_saved() {
        let (_dir, root) = scratch();
        let file = root.join("bookmarks.json");
        let mut marks = Bookmarks::load(&file);
        assert!(marks.paths(LOCAL_HOST).is_empty());
        assert!(marks.toggle(LOCAL_HOST, "/Users/herb/Projects"));
        assert!(marks.toggle("herb@server:22", "/srv"));
        assert!(!marks.contains("herb@other:22", "/srv"));
        marks.save(&file).unwrap();
        let mut loaded = Bookmarks::load(&file);
        assert_eq!(loaded, marks);
        assert_eq!(loaded.paths("herb@server:22"), ["/srv"]);
        assert!(!loaded.toggle(LOCAL_HOST, "/Users/herb/Projects"));
        assert!(loaded.paths(LOCAL_HOST).is_empty());
        fs::write(&file, "not json").unwrap();
        assert_eq!(Bookmarks::load(&file), Bookmarks::default());
    }

    /// The real macOS Trash: a temp file goes in, Undo brings it back, and nothing is left in the Trash.
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_trash_round_trips_through_the_real_trash() {
        let (_dir, root) = scratch();
        let name = format!("herbs-terminal-test-{}.txt", std::process::id());
        let file = root.join(&name);
        fs::write(&file, "trash me").unwrap();
        let mut log = OperationLog::new();
        log.record(trash_items(std::slice::from_ref(&file), &SystemTrash).unwrap(), None);
        let FileChange::Trashed(moves) = &log.undo_steps()[0].change else { panic!("not trashed") };
        let in_trash = moves[0].to.clone();
        assert!(!exists(&file) && exists(&in_trash), "{in_trash:?}");
        assert!(in_trash.to_string_lossy().contains(".Trash"));
        log.undo(&SystemTrash).unwrap();
        assert_eq!(read(&file), "trash me");
        assert!(!exists(&in_trash), "the Trash no longer holds it");
    }

    /// The real Recycle Bin: a temp file goes in, Undo brings it back, and neither the item nor its record is left.
    #[cfg(windows)]
    #[test]
    fn recycle_bin_round_trips_through_the_real_recycle_bin() {
        let (_dir, root) = scratch();
        let file = root.join(format!("herbs-terminal-test-{}.txt", std::process::id()));
        fs::write(&file, "recycle me").unwrap();
        let mut log = OperationLog::new();
        log.record(trash_items(std::slice::from_ref(&file), &SystemTrash).unwrap(), None);
        let FileChange::Trashed(moves) = &log.undo_steps()[0].change else { panic!("not trashed") };
        let in_bin = moves[0].to.clone();
        assert!(!exists(&file) && exists(&in_bin), "{in_bin:?}");
        assert!(in_bin.to_string_lossy().to_lowercase().contains("$recycle.bin"), "{in_bin:?}");
        let name = in_bin.file_name().unwrap().to_string_lossy().into_owned();
        let record = in_bin.with_file_name(name.replacen("$R", "$I", 1));
        assert!(exists(&record), "the Recycle Bin keeps a record of where it came from: {record:?}");
        log.undo(&SystemTrash).unwrap();
        assert_eq!(read(&file), "recycle me");
        assert!(!exists(&in_bin) && !exists(&record), "the Recycle Bin no longer holds it");
    }
}
