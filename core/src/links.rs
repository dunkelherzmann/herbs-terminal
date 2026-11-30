//! Links in terminal text: web addresses and file paths, found around a column so ⌘-click (Ctrl-click on Linux and
//! Windows) can open them, as in iTerm2, Terminal.app and Ptyxis.

use std::ops::Range;
use std::path::{Path, PathBuf};

/// What a stretch of text points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A web address or another scheme the system opens (`mailto:`, `ssh://`…).
    Url(String),
    /// A path as written; [`resolve`] finds it on this computer.
    Path(String),
}

/// Schemes a click opens at once; anything else with a scheme is asked about first, since opening it can start any
/// program on this computer.
const OPENED_AT_ONCE: [&str; 6] = ["http", "https", "mailto", "ftp", "ssh", "sftp"];

/// What a click on an address does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    AtOnce,
    /// The window asks, showing the whole address.
    Ask,
    /// Nothing: it names something on this computer, but the text comes from another one.
    Refused,
}

/// What a click on `target` does; `from_host` when the terminal shows another computer's text.
pub fn opening(target: &str, from_host: bool) -> Opening {
    match scheme(target).as_deref() {
        None => Opening::Refused,
        Some("file") if from_host => Opening::Refused,
        Some(scheme) if OPENED_AT_ONCE.contains(&scheme) => Opening::AtOnce,
        Some(_) => Opening::Ask,
    }
}

/// The scheme `target` starts with, in lower case. A single letter is a Windows drive, not a scheme.
pub fn scheme(target: &str) -> Option<String> {
    let (scheme, _) = target.split_once(':')?;
    let plain = scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    plain.then(|| scheme.to_ascii_lowercase())
}

/// Where an OSC 8 link goes: an address, or (without a scheme) a path, looked for like one in the text.
pub fn osc8_target(uri: &str) -> Target {
    if scheme(uri).is_some() { Target::Url(uri.to_string()) } else { Target::Path(uri.to_string()) }
}

/// Whether `path` is a network or device path on Windows (`\\server\share`, `\\?\`, `\\.\`, `\??\`, with either
/// slash). Only looking at one can sign this account in to another computer, so text a program printed must never
/// lead there.
pub fn leaves_this_computer(path: &str, windows: bool) -> bool {
    let start: String = path.chars().take(4).map(|c| if c == '/' { '\\' } else { c }).collect();
    windows && (start.starts_with(r"\\") || start == r"\??\")
}

/// Schemes taken as links without a `//` after them.
const BARE_SCHEMES: [&str; 2] = ["mailto:", "news:"];

/// The link that covers character `at` of `line` (a column, one character per cell), with the characters it
/// spans. Words without a scheme or a slash aren't links.
pub fn find_at(line: &[char], at: usize) -> Option<(Range<usize>, Target)> {
    if at >= line.len() || line[at].is_whitespace() {
        return None;
    }
    let mut start = at;
    while start > 0 && !line[start - 1].is_whitespace() {
        start -= 1;
    }
    let mut end = at + 1;
    while end < line.len() && !line[end].is_whitespace() {
        end += 1;
    }
    let word: String = line[start..end].iter().collect();
    // Inside the word, a web address starts at its scheme ("see:https://…", "(https://…)").
    if let Some((offset, len)) = url_in(&word) {
        let range = start + offset..start + offset + len;
        if range.contains(&at) {
            let text: String = line[range.clone()].iter().collect();
            return Some((range, Target::Url(text)));
        }
        return None;
    }
    if word.contains("://") {
        return None;
    }
    let (lead, len) = trimmed(&word);
    if len == 0 {
        return None;
    }
    let range = start + lead..start + lead + len;
    if !range.contains(&at) {
        return None;
    }
    let text: String = line[range.clone()].iter().collect();
    looks_like_path(&text).then_some((range, Target::Path(text)))
}

/// Where a web address starts in a word and how many characters it keeps once trailing punctuation is dropped.
fn url_in(word: &str) -> Option<(usize, usize)> {
    let chars: Vec<char> = word.chars().collect();
    let lower = word.to_ascii_lowercase();
    let byte_to_char = |b: usize| word[..b].chars().count();
    let begin = if let Some(sep) = lower.find("://") {
        // The scheme is the letters (and + - .) just before "://".
        let mut s = byte_to_char(sep);
        while s > 0 && (chars[s - 1].is_ascii_alphanumeric() || "+-.".contains(chars[s - 1])) {
            s -= 1;
        }
        while s < chars.len() && !chars[s].is_ascii_alphabetic() {
            s += 1;
        }
        if s >= byte_to_char(sep) {
            return None;
        }
        s
    } else {
        let b = BARE_SCHEMES.iter().filter_map(|scheme| lower.find(scheme)).min()?;
        byte_to_char(b)
    };
    let rest: String = chars[begin..].iter().collect();
    let (lead, len) = trimmed(&rest);
    // Nothing after the scheme isn't a link.
    let body: String = rest.chars().skip(lead).take(len).collect();
    let after = body.find("://").map(|i| i + 3).or_else(|| body.find(':').map(|i| i + 1)).unwrap_or(0);
    (lead == 0 && body.len() > after).then_some((begin, len))
}

/// Drops quotes and brackets around a word and punctuation after it: the first character kept and how many.
/// A closing bracket stays when the word opens one too (`https://en.wikipedia.org/wiki/Rust_(language)`).
fn trimmed(word: &str) -> (usize, usize) {
    let chars: Vec<char> = word.chars().collect();
    let mut lead = 0;
    while lead < chars.len() && "([{<\"'`".contains(chars[lead]) {
        lead += 1;
    }
    let mut end = chars.len();
    while end > lead {
        let c = chars[end - 1];
        let opener = match c {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            _ => None,
        };
        if let Some(open) = opener {
            let body = &chars[lead..end - 1];
            let opens = body.iter().filter(|&&x| x == open).count();
            let closes = body.iter().filter(|&&x| x == c).count();
            if opens > closes {
                break;
            }
        } else if !".,;:!?'\"`>".contains(c) {
            break;
        }
        end -= 1;
    }
    (lead, end - lead)
}

fn looks_like_path(text: &str) -> bool {
    text.contains('/') || text.contains('\\') || text.starts_with('~')
}

/// The file or folder a path in the terminal names on this computer, if it's there: `~` is the home folder, and a
/// relative path is taken from the shell's folder. A `:line` or `:line:column` after it (as compilers print) is
/// dropped when the path with it isn't there.
pub fn resolve(text: &str, folder: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    resolve_on(text, folder, home, cfg!(windows))
}

fn resolve_on(text: &str, folder: Option<&Path>, home: Option<&Path>, windows: bool) -> Option<PathBuf> {
    // What follows `~` can be a network path too: joined to the home folder, it would replace it.
    let after_home = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")).unwrap_or(text);
    if leaves_this_computer(after_home, windows) {
        return None;
    }
    let mut candidate = text.to_string();
    loop {
        let path = if let Some(rest) = candidate.strip_prefix("~/").or_else(|| candidate.strip_prefix("~\\")) {
            home?.join(rest)
        } else if candidate == "~" {
            home?.to_path_buf()
        } else if Path::new(&candidate).is_absolute() {
            PathBuf::from(&candidate)
        } else {
            folder?.join(&candidate)
        };
        if path.exists() {
            return Some(path);
        }
        // "src/main.rs:12:3" → "src/main.rs:12" → "src/main.rs".
        let (head, tail) = candidate.rsplit_once(':')?;
        if tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        candidate = head.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: &str, word: &str) -> Option<(String, Target)> {
        let chars: Vec<char> = line.chars().collect();
        let column = line.find(word).map(|b| line[..b].chars().count())?;
        find_at(&chars, column + 1).map(|(r, t)| (chars[r].iter().collect(), t))
    }

    #[test]
    fn a_web_address_is_found_from_any_of_its_characters() {
        let line: Vec<char> = "see https://example.com/a?b=1 now".chars().collect();
        for column in 4..29 {
            let (range, target) = find_at(&line, column).expect("a link");
            assert_eq!(range, 4..29);
            assert_eq!(target, Target::Url("https://example.com/a?b=1".into()));
        }
        assert_eq!(find_at(&line, 3), None);
        assert_eq!(find_at(&line, 30), None);
    }

    #[test]
    fn punctuation_and_brackets_around_a_link_are_left_out() {
        assert_eq!(at("(https://example.com/x).", "https").unwrap().0, "https://example.com/x");
        assert_eq!(at("\"https://example.com\",", "https").unwrap().0, "https://example.com");
        assert_eq!(at("<https://example.com>", "https").unwrap().0, "https://example.com");
        assert_eq!(at("https://en.wikipedia.org/wiki/Rust_(language)", "https").unwrap().0, "https://en.wikipedia.org/wiki/Rust_(language)");
        assert_eq!(at("url:https://example.com/a", "https").unwrap().0, "https://example.com/a");
    }

    #[test]
    fn other_schemes_are_links_too() {
        assert_eq!(at("mail mailto:someone@example.com", "mailto").unwrap().1, Target::Url("mailto:someone@example.com".into()));
        assert_eq!(at("ssh://admin@host:22", "ssh").unwrap().1, Target::Url("ssh://admin@host:22".into()));
        assert_eq!(at("FILE://localhost/etc", "FILE").unwrap().1, Target::Url("FILE://localhost/etc".into()));
    }

    #[test]
    fn only_known_schemes_open_without_asking() {
        for url in ["http://h/a", "HTTPS://h", "mailto:me@host", "ftp://h/a", "ssh://me@h", "sftp://h/a"] {
            assert_eq!((opening(url, false), opening(url, true)), (Opening::AtOnce, Opening::AtOnce), "{url}");
        }
        for url in ["ms-msdt:/id", "vscode://file/etc", "news:comp.lang", "javascript:alert(1)", "httpsx://h", "view-source:https://h"] {
            assert_eq!((opening(url, false), opening(url, true)), (Opening::Ask, Opening::Ask), "{url}");
        }
        for url in ["file:///etc/hosts", "FILE://h/x", "file:/etc"] {
            assert_eq!((opening(url, false), opening(url, true)), (Opening::Ask, Opening::Refused), "{url}");
        }
        for text in ["/etc/hosts", "-a Calculator", "c://x", "C:\\x.exe", "://x", ""] {
            assert_eq!((opening(text, false), opening(text, true)), (Opening::Refused, Opening::Refused), "{text}");
        }
    }

    #[test]
    fn an_osc8_target_without_a_scheme_is_a_path() {
        assert_eq!(osc8_target("https://h/a"), Target::Url("https://h/a".into()));
        assert_eq!(osc8_target("file:///etc"), Target::Url("file:///etc".into()));
        for path in ["/etc/hosts", "-aCalculator", "C:\\x.exe"] {
            assert_eq!(osc8_target(path), Target::Path(path.into()));
        }
    }

    #[test]
    fn network_paths_are_not_looked_at_on_windows() {
        for path in [r"\\evil\s\x", "//evil/s/x", r"\/evil\s", r"\\?\UNC\evil\s", r"\\.\pipe\x", r"\??\UNC\evil\s"] {
            assert!(leaves_this_computer(path, true), "{path}");
            assert!(!leaves_this_computer(path, false), "{path}");
        }
        for path in [r"C:\x", r"\x\y", "src/main.rs", "~/x", ""] {
            assert!(!leaves_this_computer(path, true), "{path}");
        }
        // The folder is there (Unix reads the double slash as one), so only the check itself can refuse it.
        let dir = tempfile::tempdir().unwrap();
        for text in [format!("/{}", dir.path().display()), format!("~//{}", dir.path().display())] {
            #[cfg(unix)]
            assert!(resolve_on(&text, None, Some(Path::new("/")), false).is_some(), "{text}");
            #[cfg(unix)]
            assert_eq!(resolve_on(&text, None, Some(Path::new("/")), true), None, "{text}");
            #[cfg(windows)]
            let _ = text;
        }
        assert_eq!(resolve_on(r"~\\\\evil\s", None, Some(dir.path()), true), None);
    }

    #[test]
    fn a_scheme_with_nothing_after_it_is_not_a_link() {
        assert_eq!(at("just https:// here", "https"), None);
        assert_eq!(at("://nothing", "://"), None);
    }

    #[test]
    fn paths_are_words_with_a_slash_or_a_tilde() {
        assert_eq!(at("open /etc/hosts please", "/etc").unwrap().1, Target::Path("/etc/hosts".into()));
        assert_eq!(at("edit ~/notes.txt.", "~/").unwrap().1, Target::Path("~/notes.txt".into()));
        assert_eq!(at("src/main.rs:12:3: error", "src").unwrap().1, Target::Path("src/main.rs:12:3".into()));
        assert_eq!(at("C:\\Windows\\win.ini", "C:").unwrap().1, Target::Path("C:\\Windows\\win.ini".into()));
        assert_eq!(at("plain words only", "words"), None);
    }

    #[test]
    fn a_path_is_found_from_the_shell_folder_or_home_and_loses_a_line_number() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let home = dir.path();
        assert_eq!(resolve("notes.txt", Some(dir.path()), None), Some(file.clone()));
        assert_eq!(resolve("~/notes.txt", None, Some(home)), Some(file.clone()));
        assert_eq!(resolve(&format!("{}:12:3", file.display()), None, None), Some(file.clone()));
        assert_eq!(resolve(&format!("{}:12", file.display()), None, None), Some(file.clone()));
        assert_eq!(resolve("missing.txt", Some(dir.path()), None), None);
        assert_eq!(resolve("notes.txt", None, None), None);
        assert_eq!(resolve(&format!("{}:x", file.display()), None, None), None);
    }
}
