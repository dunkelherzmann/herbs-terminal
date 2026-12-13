//! What session restore keeps of each pane beside its place: its scrollback (written at quit) and its shell's own
//! history (written by the shell after each command, see `shellint.rs`), in files named after the pane's id in the
//! private `sessions` folder, readable only by this account. Terminal.app keeps the same two.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// How many of a session's newest commands are kept.
pub const HISTORY_LINES: usize = 1000;
/// How many of a pane's newest lines are kept.
pub const SCROLLBACK_LINES: usize = 10_000;

/// A new pane's id.
pub fn new_id() -> String {
    crate::ssh::random_hex(16)
}

fn folder() -> PathBuf {
    crate::paths::data_dir().join("sessions")
}

/// A file of the pane `id`; None for an id this app wouldn't make (the session file could name any path).
fn file(folder: &Path, id: &str, kind: &str) -> Option<PathBuf> {
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| folder.join(format!("{id}.{kind}")))
}

/// The pane's history file, made empty (and private) if it isn't there yet.
pub fn history_file(id: &str) -> Option<PathBuf> {
    let folder = folder();
    crate::paths::ensure_private_dir(&folder);
    let path = file(&folder, id, "history")?;
    if !path.exists() {
        crate::paths::create_private_file(&path).ok()?;
    }
    Some(path)
}

/// Writes the pane's scrollback, replacing what was there.
pub fn save_scrollback(id: &str, text: &[u8]) -> io::Result<()> {
    save_scrollback_in(&folder(), id, text)
}

fn save_scrollback_in(folder: &Path, id: &str, text: &[u8]) -> io::Result<()> {
    crate::paths::ensure_private_dir(folder);
    let path = file(folder, id, "scrollback").ok_or(io::ErrorKind::InvalidInput)?;
    let part = path.with_extension("part");
    let _ = std::fs::remove_file(&part);
    crate::paths::create_private_file(&part)?.write_all(text)?;
    std::fs::rename(&part, &path)
}

pub fn scrollback(id: &str) -> Option<Vec<u8>> {
    std::fs::read(file(&folder(), id, "scrollback")?).ok()
}

/// Removes the files of every pane but those in `keep`, and trims the histories kept.
pub fn clean(keep: &HashSet<String>) {
    clean_in(&folder(), keep);
}

fn clean_in(folder: &Path, keep: &HashSet<String>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if !keep.contains(name) {
            let _ = std::fs::remove_file(&path);
        } else if path.extension().is_some_and(|e| e == "history") {
            let _ = trim(&path);
        }
    }
}

fn trim(path: &Path) -> io::Result<()> {
    let text = std::fs::read(path)?;
    let lines: Vec<&[u8]> = text.split_inclusive(|&b| b == b'\n').collect();
    if lines.len() > HISTORY_LINES {
        let mut part = crate::paths::create_private_file(&path.with_extension("part"))?;
        part.write_all(&lines[lines.len() - HISTORY_LINES..].concat())?;
        // Windows renames no open file.
        drop(part);
        std::fs::rename(path.with_extension("part"), path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_private_cleaned_and_never_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (new_id(), new_id());
        assert_eq!(file(dir.path(), "../../etc/passwd", "history"), None);
        assert_eq!(file(dir.path(), "", "history"), None);
        save_scrollback_in(dir.path(), &a, b"one").unwrap();
        save_scrollback_in(dir.path(), &a, b"two").unwrap();
        save_scrollback_in(dir.path(), &b, b"other").unwrap();
        let path = file(dir.path(), &a, "scrollback").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let history = file(dir.path(), &a, "history").unwrap();
        std::fs::write(&history, (0..HISTORY_LINES + 5).map(|i| format!("cmd {i}\n")).collect::<String>()).unwrap();
        clean_in(dir.path(), &HashSet::from([a.clone()]));
        assert!(path.exists() && !file(dir.path(), &b, "scrollback").unwrap().exists());
        let kept = std::fs::read_to_string(&history).unwrap();
        assert!(kept.starts_with("cmd 5\n") && kept.ends_with(&format!("cmd {}\n", HISTORY_LINES + 4)));
    }
}
