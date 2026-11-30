//! Names that never collide: Finder-style "name copy" names, free "untitled" names for new items, and the
//! "Terminal N" tab numbers. Everything here is pure, so the local explorer, the SFTP explorer and the window
//! share it: callers pass an `exists` predicate (or a set of taken names) for wherever the names live.

use std::collections::HashSet;

/// The name and extension of a file name, split as Finder does: the extension follows the last dot, unless
/// that dot starts the name (`.bashrc` has none) or ends it (`notes.` has none).
pub fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => (&name[..dot], Some(&name[dot + 1..])),
        _ => (name, None),
    }
}

/// The `index`th candidate for `name`: 0 is the name itself, 1 is "name copy", 2 and up "name copy 2", …,
/// with the suffix before the extension ("notes copy 2.txt").
pub fn copy_name(name: &str, index: usize) -> String {
    if index == 0 {
        return name.to_string();
    }
    let (base, ext) = split_extension(name);
    let suffix = if index == 1 { " copy".to_string() } else { format!(" copy {index}") };
    match ext {
        Some(ext) => format!("{base}{suffix}.{ext}"),
        None => format!("{base}{suffix}"),
    }
}

/// `name` if it is free, otherwise the first free "name copy", "name copy 2", … `exists` gets each candidate
/// name (not a path).
pub fn free_name(name: &str, mut exists: impl FnMut(&str) -> bool) -> String {
    (0..)
        .map(|index| copy_name(name, index))
        .find(|candidate| !exists(candidate))
        .unwrap_or_else(|| name.to_string())
}

/// [`free_name`] against a set of names already taken.
pub fn free_name_in(name: &str, taken: &HashSet<String>) -> String {
    free_name(name, |candidate| taken.contains(candidate))
}

/// What New Folder / New File creates, and the "untitled" name it starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewItem {
    Folder,
    File,
    TextFile,
}

impl NewItem {
    pub fn untitled(self) -> &'static str {
        match self {
            NewItem::Folder => "untitled folder",
            NewItem::File => "untitled",
            NewItem::TextFile => "untitled.txt",
        }
    }
}

/// A free "untitled" name ("untitled folder", "untitled folder copy", …) for a new item.
pub fn untitled_name(kind: NewItem, exists: impl FnMut(&str) -> bool) -> String {
    free_name(kind.untitled(), exists)
}

/// A single file or folder name: not empty, not `.` or `..`, no `/` and no NUL.
pub fn validate_file_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err("Enter a single file or folder name.".to_string());
    }
    Ok(())
}

/// The lowest tab number no terminal tab uses, so closing tabs frees their numbers again.
pub fn lowest_free_number(used: impl IntoIterator<Item = u32>) -> u32 {
    let used: HashSet<u32> = used.into_iter().collect();
    (1..).find(|n| !used.contains(n)).unwrap_or(1)
}

/// A terminal tab's title: its own name when renamed, otherwise "Terminal N".
pub fn terminal_title(number: u32, custom: Option<&str>) -> String {
    match custom {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => format!("Terminal {number}"),
    }
}

/// After a tab closes: once a single terminal tab is left it becomes number 1 again. `numbers` are the
/// terminal tabs' numbers (editor tabs don't count). A renamed tab keeps showing its name, since the title
/// prefers it; returns whether anything changed.
pub fn renumber_after_close(numbers: &mut [u32]) -> bool {
    if let [only] = numbers
        && *only != 1
    {
        *only = 1;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_split_like_finder() {
        assert_eq!(split_extension("notes.txt"), ("notes", Some("txt")));
        assert_eq!(split_extension("a.tar.gz"), ("a.tar", Some("gz")));
        assert_eq!(split_extension(".bashrc"), (".bashrc", None));
        assert_eq!(split_extension("Makefile"), ("Makefile", None));
        assert_eq!(split_extension("notes."), ("notes.", None));
    }

    #[test]
    fn copies_get_finder_style_names_before_the_extension() {
        let taken: HashSet<String> = ["notes.txt", "notes copy.txt"].iter().map(|s| s.to_string()).collect();
        assert_eq!(free_name_in("notes.txt", &taken), "notes copy 2.txt");
        assert_eq!(free_name_in("fresh", &taken), "fresh");
        assert_eq!(copy_name("project", 1), "project copy");
        assert_eq!(copy_name(".zshrc", 3), ".zshrc copy 3");
        // A predicate works the same way, so remote callers can ask their host.
        let mut asked = Vec::new();
        let name = free_name("a.md", |n| {
            asked.push(n.to_string());
            n != "a copy 2.md"
        });
        assert_eq!(name, "a copy 2.md");
        assert_eq!(asked, ["a.md", "a copy.md", "a copy 2.md"]);
    }

    #[test]
    fn new_items_get_free_untitled_names() {
        let taken: HashSet<String> = ["untitled folder".to_string(), "untitled".to_string()].into();
        assert_eq!(untitled_name(NewItem::Folder, |n| taken.contains(n)), "untitled folder copy");
        assert_eq!(untitled_name(NewItem::File, |n| taken.contains(n)), "untitled copy");
        assert_eq!(untitled_name(NewItem::TextFile, |n| taken.contains(n)), "untitled.txt");
    }

    #[test]
    fn file_names_must_be_single_names() {
        for bad in ["", ".", "..", "a/b", "nul\0"] {
            assert_eq!(validate_file_name(bad), Err("Enter a single file or folder name.".to_string()));
        }
        assert!(validate_file_name("2026 report.txt").is_ok());
        assert!(validate_file_name(".hidden").is_ok());
    }

    #[test]
    fn tabs_take_the_lowest_free_number() {
        assert_eq!(lowest_free_number([]), 1);
        assert_eq!(lowest_free_number([1, 2, 3]), 4);
        assert_eq!(lowest_free_number([3, 1]), 2);
        assert_eq!(terminal_title(2, None), "Terminal 2");
        assert_eq!(terminal_title(2, Some("Logs")), "Logs");
        assert_eq!(terminal_title(2, Some("")), "Terminal 2");
    }

    #[test]
    fn the_last_terminal_tab_becomes_terminal_one() {
        let mut left = [3];
        assert!(renumber_after_close(&mut left));
        assert_eq!(left, [1]);
        let mut two = [2, 3];
        assert!(!renumber_after_close(&mut two));
        assert_eq!(two, [2, 3]);
        let mut one = [1];
        assert!(!renumber_after_close(&mut one));
    }
}
