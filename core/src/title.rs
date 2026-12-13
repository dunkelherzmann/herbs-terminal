//! The toolbar title: `user@host` and the location, like `user@host ~`.
//!
//! The title follows the titles the shell reports (OSC 0/2), adds ` — program args` while another program runs in
//! the foreground (secrets hidden), and ` (Exited)` once the shell has ended. The location follows the document
//! (OSC 6), then the folder (OSC 7), then the shell's working folder, with home shown as `~`. While a tab is
//! connected over SSH the title is the target and the location the remote folder.

use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

/// Shells whose name never appears in the title: while one of them is in front, the shell itself is.
pub const SHELLS: [&str; 7] = ["sh", "bash", "zsh", "fish", "ksh", "tcsh", "csh"];

static REDACTIONS: LazyLock<[(Regex, &'static str); 3]> = LazyLock::new(|| {
    let compile = |pattern: &str| Regex::new(pattern).unwrap_or_else(|e| panic!("bad pattern {pattern}: {e}"));
    [
        // `user:password@host`, in a destination or a URL.
        (compile(r"([A-Za-z][A-Za-z0-9+.-]*://)?([^\s:/@]+):[^\s@/]+@"), "${1}${2}:•••@"),
        // `--password=…`, `-token …`, `--api-key …`.
        (compile(r"(?i)(--?(?:pass(?:word)?|token|secret|api[-_]?key)[= ])\S+"), "${1}•••"),
        // `API_TOKEN=…`, `DB_PASSWORD=…`, `AWS_SECRET_ACCESS_KEY=…`.
        (compile(r"(?i)\b([A-Z0-9_]*(?:PASS(?:WORD)?|TOKEN|SECRET|KEY)=)\S+"), "${1}•••"),
    ]
});

/// Hides secrets a command line may carry before it is shown as the title: `user:password@host` in a destination
/// or URL, and the values of `--password`/`--token`/`*_TOKEN=`-style arguments.
pub fn redact_credentials(command_line: &str) -> String {
    let mut text = command_line.to_string();
    for (pattern, template) in REDACTIONS.iter() {
        text = pattern.replace_all(&text, *template).into_owned();
    }
    text
}

/// Whether `option` (the value after `-o`) is one Herb's Terminal itself adds to an ssh it starts or follows (the
/// shared connection and the keepalive): it isn't what was typed, so the title leaves it out.
fn own_ssh_option(option: &str) -> bool {
    let option = option.trim_matches('"');
    matches!(option, "ControlMaster=auto" | "ControlPersist=10" | "ServerAliveInterval=5" | "ServerAliveCountMax=2")
        || option.strip_prefix("ControlPath=").is_some_and(|p| p.ends_with("/cm-%C") && p.contains("/herbs-"))
}

/// A foreground command line as the title shows it: secrets hidden, and an ssh without the options the app added.
pub fn title_command(command_line: &str) -> String {
    let words: Vec<&str> = command_line.split_whitespace().collect();
    let is_ssh = words.first().is_some_and(|p| *p == "ssh" || p.ends_with("/ssh"));
    if !is_ssh {
        return redact_credentials(command_line);
    }
    let mut kept = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        if words[i] == "-o" && words.get(i + 1).is_some_and(|o| own_ssh_option(o)) {
            i += 2;
            continue;
        }
        kept.push(words[i]);
        i += 1;
    }
    redact_credentials(&kept.join(" "))
}

/// `user@host` with the host's short name, as the title shows before the shell names the tab.
pub fn local_title(user: &str, host_name: &str) -> String {
    format!("{user}@{}", host_name.split('.').next().unwrap_or(host_name))
}

/// A path with the home folder shown as `~`.
pub fn abbreviate_home(path: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') || (cfg!(windows) && rest.starts_with('\\')) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// A location the shell reported (OSC 6 or 7), for the title: a `file://` URL on this machine or a plain path
/// becomes a path with home as `~`; a URL from another host, or anything else, is shown as it came. Empty is none.
pub fn display_location(value: &str, home: &Path, local_host: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let Some(rest) = strip_prefix_ignore_case(value, "file://") else {
        let absolute = value.starts_with('/') || (cfg!(windows) && Path::new(value).is_absolute());
        return Some(if absolute { abbreviate_home(value, home) } else { value.to_string() });
    };
    let (host, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    };
    let short = local_host.split('.').next().unwrap_or(local_host);
    let local = host.is_empty() || [local_host, short, "localhost"].iter().any(|h| h.eq_ignore_ascii_case(host));
    if !local {
        return Some(value.to_string());
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    Some(abbreviate_home(&percent_decode(path), home))
}

fn strip_prefix_ignore_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &value[prefix.len()..])
}

pub(crate) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the terminal and the system say about a local tab right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Observed {
    /// The document the shell reported (OSC 6), if any.
    pub document: Option<String>,
    /// The folder the shell reported (OSC 7), if any.
    pub directory: Option<String>,
    /// The shell process's working folder, read from the system while it runs.
    pub working_directory: Option<String>,
    /// The program in the foreground, when it isn't the shell itself.
    pub foreground: Option<Foreground>,
}

/// A foreground program: its name and, when it can be read, its full command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub program: String,
    pub command_line: Option<String>,
}

/// One tab's toolbar title and location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleState {
    initial: String,
    reported: String,
    exited: bool,
    remote_target: Option<String>,
    remote_location: Option<String>,
    title: String,
    subtitle: String,
}

impl TitleState {
    /// A new tab: `user@host` and `~`.
    pub fn new(user: &str, host_name: &str) -> TitleState {
        let initial = local_title(user, host_name);
        TitleState {
            title: initial.clone(),
            initial,
            reported: String::new(),
            exited: false,
            remote_target: None,
            remote_location: None,
            subtitle: "~".to_string(),
        }
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn subtitle(&self) -> &str {
        &self.subtitle
    }

    pub fn remote_target(&self) -> Option<&str> {
        self.remote_target.as_deref()
    }

    /// Both parts as the toolbar's hint reads them: `user@host ~`.
    pub fn full(&self) -> String {
        if self.subtitle.is_empty() { self.title.clone() } else { format!("{} {}", self.title, self.subtitle) }
    }

    /// While connected, the title is the target and the location the remote folder (`/` until known). When the
    /// session ends the tab is back on this machine: titles the remote shell reported are forgotten and it shows
    /// `user@host` and `~` until the local shell names it.
    pub fn set_remote(&mut self, target: Option<&str>, location: Option<&str>) {
        self.remote_target = target.map(str::to_string);
        self.remote_location = location.map(str::to_string);
        match target {
            Some(target) => {
                self.title = target.to_string();
                self.subtitle = location.unwrap_or("/").to_string();
            }
            None => {
                self.reported.clear();
                self.title = self.initial.clone();
                self.subtitle = "~".to_string();
            }
        }
    }

    /// A title the shell reported (OSC 0 or 2); takes effect at the next `refresh`.
    pub fn set_reported_title(&mut self, title: &str) {
        // Windows consoles put the running command line in the title, secrets and all.
        self.reported = redact_credentials(title);
    }

    /// The shell has ended.
    pub fn set_exited(&mut self) {
        self.exited = true;
    }

    /// Works out the title and location again from what is observed now.
    pub fn refresh(&mut self, observed: &Observed, home: &Path, local_host: &str) {
        if self.remote_target.is_some() {
            if let Some(location) = &self.remote_location {
                self.subtitle = location.clone();
            }
            return;
        }
        let mut next = if self.reported.is_empty() { self.initial.clone() } else { self.reported.clone() };
        if self.exited {
            next.push_str(" (Exited)");
        } else if let Some(foreground) = &observed.foreground
            && !SHELLS.contains(&foreground.program.as_str())
        {
            next.push_str(" — ");
            next.push_str(&title_command(foreground.command_line.as_deref().unwrap_or(&foreground.program)));
        }
        self.title = next;

        let location = |value: &Option<String>| value.as_deref().and_then(|v| display_location(v, home, local_host));
        let path = location(&observed.document)
            .or_else(|| location(&observed.directory))
            .or_else(|| {
                if self.exited {
                    None
                } else {
                    observed.working_directory.as_deref().filter(|p| !p.is_empty()).map(|p| abbreviate_home(p, home))
                }
            });
        if let Some(path) = path {
            self.subtitle = path;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/herb";
    const HOST: &str = "studio.local";

    #[test]
    fn titles_hide_credentials_in_command_lines() {
        assert_eq!(redact_credentials("ssh admin:s3cret@192.0.2.10"), "ssh admin:•••@192.0.2.10");
        // A typed ssh as the shell integration runs it shows as it was typed.
        let followed = "ssh -o ControlMaster=auto -o ControlPath=/tmp/herbs-1000-t27/cm-%C -o ControlPersist=10 \
                        -o ServerAliveInterval=5 -o ServerAliveCountMax=2 -p 2222 admin:pw@host";
        assert_eq!(title_command(followed), "ssh -p 2222 admin:•••@host");
        assert_eq!(title_command("ssh -o ControlMaster=no host"), "ssh -o ControlMaster=no host");
        assert_eq!(title_command("echo -o ControlPersist=10"), "echo -o ControlPersist=10");
        assert_eq!(redact_credentials("curl https://bob:hunter2@example.com/x"), "curl https://bob:•••@example.com/x");
        assert_eq!(redact_credentials("mysql --password=hunter2 db"), "mysql --password=••• db");
        assert_eq!(redact_credentials("API_TOKEN=abc123 make deploy"), "API_TOKEN=••• make deploy");
        assert_eq!(redact_credentials("ssh -p 2222 admin@host"), "ssh -p 2222 admin@host");
    }

    #[test]
    fn other_secret_shapes_are_hidden_too() {
        assert_eq!(redact_credentials("tool --token abc --secret=x"), "tool --token ••• --secret=•••");
        assert_eq!(redact_credentials("tool --api-key=K1 --API_KEY Z"), "tool --api-key=••• --API_KEY •••");
        assert_eq!(redact_credentials("tool -pass hunter2"), "tool -pass •••");
        assert_eq!(redact_credentials("db_password=pw AWS_SECRET_ACCESS_KEY=k run"), "db_password=••• AWS_SECRET_ACCESS_KEY=••• run");
        assert_eq!(redact_credentials("git clone https://ghp:tok@github.com/a/b"), "git clone https://ghp:•••@github.com/a/b");
        assert_eq!(redact_credentials("vim notes.txt"), "vim notes.txt");
    }

    #[test]
    fn local_title_uses_the_short_host_name() {
        assert_eq!(local_title("herb", "studio.local"), "herb@studio");
        assert_eq!(local_title("herb", "box"), "herb@box");
    }

    #[test]
    fn home_is_shown_as_tilde() {
        let home = Path::new(HOME);
        assert_eq!(abbreviate_home("/Users/herb", home), "~");
        assert_eq!(abbreviate_home("/Users/herb/Projects", home), "~/Projects");
        // A sibling folder that merely starts with the home folder's name isn't inside it.
        assert_eq!(abbreviate_home("/Users/herbie", home), "/Users/herbie");
        assert_eq!(abbreviate_home("/tmp", home), "/tmp");
    }

    #[test]
    fn reported_locations_follow_file_urls_on_this_machine() {
        let home = Path::new(HOME);
        let shown = |v: &str| display_location(v, home, HOST);
        assert_eq!(shown("file:///Users/herb/Project%20Files"), Some("~/Project Files".into()));
        assert_eq!(shown("file://studio/Users/herb/x"), Some("~/x".into()));
        assert_eq!(shown("file://STUDIO.local/tmp"), Some("/tmp".into()));
        assert_eq!(shown("file://localhost/Users/herb"), Some("~".into()));
        assert_eq!(shown("file://other/Users/herb"), Some("file://other/Users/herb".into()));
        assert_eq!(shown("/Users/herb/a"), Some("~/a".into()));
        assert_eq!(shown("notes"), Some("notes".into()));
        assert_eq!(shown(""), None);
    }

    fn observed() -> Observed {
        Observed::default()
    }

    #[test]
    fn title_follows_the_shell_folder_and_foreground_program() {
        let home = Path::new(HOME);
        let mut state = TitleState::new("herb", HOST);
        assert_eq!(state.full(), "herb@studio ~");

        let mut seen = observed();
        seen.working_directory = Some("/Users/herb/src".into());
        state.refresh(&seen, home, HOST);
        assert_eq!((state.title(), state.subtitle()), ("herb@studio", "~/src"));

        // OSC 2 and OSC 7 win over the system's view; OSC 6 (a document) over the folder.
        state.set_reported_title("Build host");
        seen.directory = Some("file:///Users/herb/Project%20Files".into());
        state.refresh(&seen, home, HOST);
        assert_eq!((state.title(), state.subtitle()), ("Build host", "~/Project Files"));
        seen.document = Some("file:///Users/herb/Project%20Files/notes.txt".into());
        state.refresh(&seen, home, HOST);
        assert_eq!(state.subtitle(), "~/Project Files/notes.txt");

        // A foreground program shows with its arguments, secrets hidden; shells don't show.
        seen.foreground = Some(Foreground { program: "zsh".into(), command_line: Some("zsh -l".into()) });
        state.refresh(&seen, home, HOST);
        assert_eq!(state.title(), "Build host");
        seen.foreground =
            Some(Foreground { program: "mysql".into(), command_line: Some("mysql --password=hunter2 db".into()) });
        state.refresh(&seen, home, HOST);
        assert_eq!(state.title(), "Build host — mysql --password=••• db");
        seen.foreground = Some(Foreground { program: "top".into(), command_line: None });
        state.refresh(&seen, home, HOST);
        assert_eq!(state.title(), "Build host — top");

        state.set_exited();
        state.refresh(&seen, home, HOST);
        assert_eq!(state.title(), "Build host (Exited)");
    }

    #[test]
    fn title_returns_to_this_machine_when_the_remote_session_ends() {
        let home = Path::new(HOME);
        let mut state = TitleState::new("herb", HOST);
        state.set_remote(Some("admin@server"), Some("/home/admin"));
        state.set_reported_title("admin@server: ~");
        state.refresh(&observed(), home, HOST);
        assert_eq!((state.title(), state.subtitle()), ("admin@server", "/home/admin"));
        assert_eq!(state.remote_target(), Some("admin@server"));
        state.set_remote(None, None);
        assert_eq!((state.title(), state.subtitle()), ("herb@studio", "~"));
        state.refresh(&observed(), home, HOST);
        assert_eq!(state.title(), "herb@studio");
    }

    #[test]
    fn remote_location_defaults_to_root() {
        let mut state = TitleState::new("herb", HOST);
        state.set_remote(Some("u@h"), None);
        assert_eq!(state.full(), "u@h /");
    }
}
