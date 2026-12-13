//! Quoting for dropped files and Paste Escaped Text, per shell.
//!
//! On the Mac and Linux every shell is POSIX; on Windows a tab may run PowerShell, Command Prompt, WSL, Git Bash or
//! ssh to a POSIX host. Dropped paths are always quoted; Paste Escaped Text leaves
//! words without spaces or special characters as they are.

/// How a tab's shell wants text quoted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// sh, bash, zsh, Git Bash, ssh to a POSIX host: single quotes, `'\''` inside.
    Posix,
    /// fish: single quotes too, but `\` and `'` inside them take a backslash.
    Fish,
    /// PowerShell 7 and Windows PowerShell: single quotes, doubled inside (the curly ones count as quotes too).
    PowerShell,
    /// cmd.exe: double quotes for paths; carets for Paste Escaped Text.
    CommandPrompt,
    /// wsl.exe and distribution launchers: POSIX quoting of the `/mnt/c/…` form.
    Wsl,
}

impl Shell {
    /// Picks the quoting from the command line a local tab started (Windows); anything unknown is PowerShell,
    /// the default shell there.
    pub fn from_command_line(command_line: &str) -> Shell {
        let first = match command_line.strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or(""),
            None => command_line.split(' ').next().unwrap_or(""),
        };
        let file = first.rsplit(['/', '\\']).next().unwrap_or("");
        let stem = match file.rfind('.') {
            Some(dot) if dot > 0 => &file[..dot],
            _ => file,
        };
        match stem.to_lowercase().as_str() {
            "cmd" => Shell::CommandPrompt,
            "wsl" | "ubuntu" | "debian" | "kali" => Shell::Wsl,
            "fish" => Shell::Fish,
            "bash" | "sh" | "zsh" | "ssh" => Shell::Posix,
            _ => Shell::PowerShell,
        }
    }

    /// The quoting of the shell a tab starts on the Mac or Linux.
    pub fn from_unix_program(program: &str) -> Shell {
        if program.rsplit('/').next() == Some("fish") { Shell::Fish } else { Shell::Posix }
    }

    /// The quoting while `program` runs in the pane: another shell started by hand in a Unix one takes over.
    pub fn running(self, program: Option<&str>) -> Shell {
        match (self, program.map(|p| p.trim_start_matches('-'))) {
            (Shell::Posix | Shell::Fish, Some("fish")) => Shell::Fish,
            (Shell::Posix | Shell::Fish, Some("bash" | "zsh" | "sh" | "dash" | "ksh")) => Shell::Posix,
            _ => self,
        }
    }

    /// One dropped path, always quoted, plain ones too: single quotes, or double quotes for Command Prompt.
    pub fn quote_path(self, path: &str) -> String {
        match self {
            Shell::PowerShell => powershell_quote(path),
            Shell::Fish => fish_quote(path),
            // Windows names can't contain a double quote, so wrapping in them is always safe.
            Shell::CommandPrompt => format!("\"{path}\""),
            Shell::Posix => single_quote(path),
            Shell::Wsl => single_quote(&wsl_path(path)),
        }
    }

    /// What a drop types: each path quoted, separated and followed by a space.
    pub fn dropped<S: AsRef<str>>(self, paths: &[S]) -> String {
        let quoted: Vec<String> = paths.iter().map(|p| self.quote_path(p.as_ref())).collect();
        quoted.join(" ") + " "
    }

    /// Paste Escaped Text: `text` quoted so the shell takes it literally. Command Prompt has no quoting that stops
    /// `%` expanding, so its special characters get a caret each. There and in PowerShell, line breaks (which would
    /// run the line) become spaces.
    pub fn paste_escaped(self, text: &str) -> String {
        match self {
            Shell::PowerShell => powershell_quote(&flat(text)),
            Shell::Fish if is_plain(text, "") => text.to_string(),
            Shell::Fish => fish_quote(text),
            Shell::Posix | Shell::Wsl => posix_quote(text),
            Shell::CommandPrompt => {
                let flat = flat(text);
                let mut out = String::with_capacity(flat.len());
                for c in flat.chars() {
                    if "^&|<>()%!\"".contains(c) {
                        out.push('^');
                    }
                    out.push(c);
                }
                out
            }
        }
    }
}

/// Shell quoting: plain words stay as they are, anything else goes in single quotes.
pub fn posix_quote(word: &str) -> String {
    if is_plain(word, "") { word.to_string() } else { single_quote(word) }
}

/// `word` between single quotes, each `'` inside written `'\\''`.
fn single_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// `word` between single quotes for fish, the one shell where a backslash inside them escapes.
fn fish_quote(word: &str) -> String {
    format!("'{}'", word.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// `word` between single quotes for PowerShell, which ends a string at any of five quote characters.
fn powershell_quote(word: &str) -> String {
    let mut out = String::from("'");
    for c in word.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out + "'"
}

/// `text` on one line.
fn flat(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

/// `C:\Users\herb` → `/mnt/c/Users/herb`, as WSL mounts Windows drives; other paths only get forward slashes.
pub fn wsl_path(path: &str) -> String {
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_alphabetic() => {
            let rest = chars.as_str().replace('\\', "/");
            let rest = if rest.is_empty() { "/".to_string() } else { rest };
            format!("/mnt/{}{rest}", drive.to_lowercase())
        }
        _ => path.replace('\\', "/"),
    }
}

fn is_plain(word: &str, extra: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphabetic() || c.is_numeric() || "-_./=:@%,+".contains(c) || extra.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_leaves_plain_words_and_quotes_the_rest() {
        assert_eq!(posix_quote("plain-word"), "plain-word");
        assert_eq!(posix_quote("it's here"), "'it'\\''s here'");
        assert_eq!(posix_quote("/Users/herb/a,b+c@d=e:f%g"), "/Users/herb/a,b+c@d=e:f%g");
        assert_eq!(posix_quote("Ünïcode"), "Ünïcode");
        assert_eq!(posix_quote(""), "''");
        assert_eq!(posix_quote("$HOME"), "'$HOME'");
        assert_eq!(posix_quote("a\\b"), "'a\\b'");
    }

    #[test]
    fn drops_are_quoted_per_shell_and_end_with_a_space() {
        let spaced = "C:\\Users\\Herb\\My Files\\it's.txt";
        assert_eq!(
            Shell::PowerShell.dropped(&[spaced, "C:\\a.txt"]),
            "'C:\\Users\\Herb\\My Files\\it''s.txt' 'C:\\a.txt' "
        );
        assert_eq!(Shell::CommandPrompt.quote_path("C:\\My Files"), "\"C:\\My Files\"");
        assert_eq!(Shell::CommandPrompt.quote_path("C:\\plain.txt"), "\"C:\\plain.txt\"");
        assert_eq!(Shell::Wsl.quote_path("C:\\My Files\\x"), "'/mnt/c/My Files/x'");
        assert_eq!(Shell::Wsl.quote_path("D:\\"), "'/mnt/d/'");
        assert_eq!(Shell::Posix.quote_path("it's"), "'it'\\''s'");
        // Every dropped path goes between single quotes, plain ones too.
        assert_eq!(Shell::Posix.dropped(&["/tmp/a b", "/tmp/c"]), "'/tmp/a b' '/tmp/c' ");
        assert_eq!(Shell::Posix.dropped(&["/Users/herb/Documents"]), "'/Users/herb/Documents' ");
    }

    #[test]
    fn wsl_paths_mount_drives() {
        assert_eq!(wsl_path("C:\\Users\\herb"), "/mnt/c/Users/herb");
        assert_eq!(wsl_path("C:"), "/mnt/c/");
        assert_eq!(wsl_path("\\\\server\\share"), "//server/share");
    }

    #[test]
    fn shell_is_picked_from_the_command_line() {
        assert_eq!(
            Shell::from_command_line("\"C:\\Program Files\\PowerShell\\7\\pwsh.exe\" -NoLogo"),
            Shell::PowerShell
        );
        assert_eq!(Shell::from_command_line("\"C:\\WINDOWS\\system32\\cmd.exe\""), Shell::CommandPrompt);
        assert_eq!(Shell::from_command_line("\"C:\\WINDOWS\\system32\\wsl.exe\""), Shell::Wsl);
        assert_eq!(
            Shell::from_command_line("\"C:\\Program Files\\Git\\bin\\bash.exe\" --login -i"),
            Shell::Posix
        );
        assert_eq!(Shell::from_command_line("C:\\WINDOWS\\system32\\CMD.EXE /k"), Shell::CommandPrompt);
        assert_eq!(Shell::from_command_line("ubuntu.exe"), Shell::Wsl);
        assert_eq!(Shell::from_command_line("/bin/zsh -l"), Shell::Posix);
        assert_eq!(Shell::from_command_line("powershell.exe"), Shell::PowerShell);
    }

    #[test]
    fn paste_escaped_is_literal_for_each_shell() {
        assert_eq!(Shell::Posix.paste_escaped("echo $HOME; rm *"), "'echo $HOME; rm *'");
        assert_eq!(Shell::Wsl.paste_escaped("C:\\x y"), "'C:\\x y'");
        assert_eq!(Shell::PowerShell.paste_escaped("it's $env:PATH"), "'it''s $env:PATH'");
        assert_eq!(Shell::CommandPrompt.paste_escaped("echo %PATH% & dir | more"), "echo ^%PATH^% ^& dir ^| more");
        assert_eq!(Shell::CommandPrompt.paste_escaped("a\r\nb\nc\rd"), "a b c d");
        assert_eq!(
            Shell::PowerShell.paste_escaped("a\u{2018};b\u{2019};c\u{201A};d\u{201B};e'"),
            "'a\u{2018}\u{2018};b\u{2019}\u{2019};c\u{201A}\u{201A};d\u{201B}\u{201B};e'''"
        );
        assert_eq!(Shell::PowerShell.quote_path("C:\\it\u{2019}s"), "'C:\\it\u{2019}\u{2019}s'");
        assert_eq!(Shell::PowerShell.paste_escaped("a\r\nb\nc\rd"), "'a b c d'");
        assert_eq!(Shell::CommandPrompt.paste_escaped("(\"x\")!<>^"), "^(^\"x^\"^)^!^<^>^^");
    }

    #[test]
    fn fish_takes_backslashes_before_quotes_and_backslashes() {
        assert_eq!(Shell::Fish.paste_escaped("plain-word"), "plain-word");
        assert_eq!(Shell::Fish.paste_escaped("x\\'; rm y"), "'x\\\\\\'; rm y'");
        assert_eq!(Shell::Fish.quote_path("/tmp/it's\\"), "'/tmp/it\\'s\\\\'");
        assert_eq!(Shell::from_unix_program("/opt/homebrew/bin/fish"), Shell::Fish);
        assert_eq!(Shell::from_unix_program("/bin/zsh"), Shell::Posix);
        assert_eq!(Shell::from_command_line("fish.exe"), Shell::Fish);
    }

    #[test]
    fn a_shell_started_in_the_pane_decides_the_quoting() {
        assert_eq!(Shell::Posix.running(Some("fish")), Shell::Fish);
        assert_eq!(Shell::Fish.running(Some("-bash")), Shell::Posix);
        assert_eq!(Shell::Fish.running(Some("vim")), Shell::Fish);
        assert_eq!(Shell::Posix.running(None), Shell::Posix);
        assert_eq!(Shell::PowerShell.running(Some("bash")), Shell::PowerShell);
    }
}
