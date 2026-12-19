//! Lets an `ssh` typed in a tab be followed like a Connect via SSH login.
//!
//! Each tab's zsh (through `ZDOTDIR`) or bash (through `--rcfile`) loads the user's own startup files first, then
//! defines an `ssh` function. It resolves the destination with `ssh -G`, announces it to the app in a file named
//! after the shell's PID in the private socket folder (`announce-<pid>`: user, host name and port, one per line),
//! and runs the real ssh as the master of a shared connection the explorer then uses. `ssh -G`, `-O`, `-V` and `-Q`
//! pass straight through. Other shells run unchanged.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::ssh::Endpoint;

/// Where the startup files live: the app's data folder, `shell-integration`.
pub fn folder() -> PathBuf {
    crate::paths::data_dir().join("shell-integration")
}

/// The file a tab's shell announces a typed ssh in; the app reads and removes it.
pub fn announcement_path(dir: &Path, shell_pid: u32) -> PathBuf {
    dir.join(format!("announce-{shell_pid}"))
}

/// How to start a shell with the integration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// The whole environment for the shell.
    pub env: HashMap<String, String>,
    /// Arguments after the program.
    pub args: Vec<String>,
    /// argv[0]: `-zsh` makes zsh a login shell.
    pub exec_name: String,
}

/// How to start `shell` (a path) with the integration installed in `folder`, announcing into `announce_dir`. None
/// for shells other than zsh and bash, or when the files couldn't be written: start those unchanged.
pub fn launch(shell: &str, env: &HashMap<String, String>, folder: &Path, announce_dir: &Path) -> Option<Launch> {
    install(folder).ok()?;
    let mut env = env.clone();
    env.insert("HERBS_ANNOUNCE_DIR".into(), announce_dir.to_string_lossy().into_owned());
    match Path::new(shell).file_name()?.to_str()? {
        "zsh" => {
            // zsh reads its startup files from ZDOTDIR; ours load the user's, then add the ssh function.
            let user = env.get("ZDOTDIR").cloned().unwrap_or_else(|| crate::paths::home().to_string_lossy().into_owned());
            env.insert("HERBS_USER_ZDOTDIR".into(), user);
            env.insert("ZDOTDIR".into(), folder.to_string_lossy().into_owned());
            Some(Launch { env, args: Vec::new(), exec_name: "-zsh".into() })
        }
        "bash" => {
            // A login bash ignores --rcfile, so start it interactive and load the login files from ours.
            let rcfile = folder.join("bashrc").to_string_lossy().into_owned();
            Some(Launch { env, args: vec!["--rcfile".into(), rcfile], exec_name: "bash".into() })
        }
        _ => None,
    }
}

/// Writes the startup files into `folder` (created if needed).
pub fn install(folder: &Path) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    for (name, text) in files(folder) {
        // Written beside and renamed over, so a shell starting meanwhile never reads half a file.
        let part = folder.join(format!(".{name}.{}", crate::ssh::random_hex(4)));
        std::fs::write(&part, text)?;
        std::fs::rename(&part, folder.join(name))?;
    }
    Ok(())
}

/// Parses an announcement: user, resolved host name and port, one per line, as printed by `ssh -G`. An empty user
/// is this account.
pub fn parse_announcement(text: &str) -> Option<Endpoint> {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() < 3 || lines[1].is_empty() {
        return None;
    }
    let port = lines[2].trim().parse().ok()?;
    let user = if lines[0].is_empty() { current_user() } else { lines[0].to_string() };
    Some(Endpoint::new(lines[1], port, user))
}

/// Reads and removes the shell's announcement, if it made one.
pub fn take_announcement(dir: &Path, shell_pid: u32) -> Option<Endpoint> {
    let path = announcement_path(dir, shell_pid);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    parse_announcement(&text)
}

/// The arguments of an ssh typed in a Windows tab (`argv`, program first) worth following: the rest of the command
/// line, unless it only asks ssh something (`-G`, `-O`, `-V` or `-Q`), as the zsh and bash function lets through.
pub fn typed_ssh_arguments(argv: &[String]) -> Option<Vec<String>> {
    let rest = argv.get(1..)?;
    if rest.is_empty() || rest.iter().any(|a| matches!(a.as_str(), "-G" | "-O" | "-V" | "-Q")) {
        return None;
    }
    Some(rest.to_vec())
}

/// Where a typed ssh's `arguments` go, resolved with `ssh -G` through the user's SSH configuration (aliases, `-F`,
/// `-p`, `-l`), as the zsh and bash function announces it. None when ssh can't resolve it.
pub fn resolve_typed(arguments: &[String]) -> Option<Endpoint> {
    let mut command = std::process::Command::new(crate::ssh::ssh_program());
    command.arg("-G").args(arguments);
    let (status, output) = crate::ssh::output_with_timeout(command, None, crate::ssh::QUICK_TIMEOUT)?;
    if status != Some(0) {
        return None;
    }
    endpoint_from_ssh_g(&String::from_utf8_lossy(&output))
}

/// The endpoint `ssh -G` printed: user (this account when none), host name and port (22 when none).
pub fn endpoint_from_ssh_g(text: &str) -> Option<Endpoint> {
    let resolved = crate::ssh::parse_ssh_g(text);
    let host = resolved.hostname.filter(|h| !h.is_empty())?;
    Some(Endpoint::new(host, resolved.port.unwrap_or(22), resolved.user.filter(|u| !u.is_empty()).unwrap_or_else(current_user)))
}

/// True when a console's input mode (`GetConsoleMode`) is the one Windows' ssh sets once its session is up: no line
/// input, terminal sequences on. While it asks a host-key question the console reads lines; while it waits for a
/// password it reads keys one by one with every mode off.
pub fn in_ssh_session(mode: u32) -> bool {
    const LINE_INPUT: u32 = 0x2;
    const VIRTUAL_TERMINAL_INPUT: u32 = 0x200;
    mode & LINE_INPUT == 0 && mode & VIRTUAL_TERMINAL_INPUT != 0
}

/// Set on the helper copy of the app that reads a console's input mode: the id of a process in that console.
pub const CONSOLE_MODE_VAR: &str = "HERBS_CONSOLE_MODE_OF";

/// The input mode of the console process `pid` is in, read by a helper copy of the app (attaching to another
/// console would take the window's own process off its standard handles). None when it can't be read.
#[cfg(windows)]
pub fn console_input_mode(pid: u32) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x8;
    let mut command = std::process::Command::new(std::env::current_exe().ok()?);
    command.env(CONSOLE_MODE_VAR, pid.to_string()).creation_flags(DETACHED_PROCESS);
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = command.spawn().ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return status.code().map(|c| c as u32).filter(|&mode| mode < 0x1_0000);
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// In the helper copy (see [`console_input_mode`]): attaches to the console, and exits with its input mode as the
/// exit code (-1 when it can't). None in every other copy of the app.
#[cfg(windows)]
pub fn console_mode_helper_main() -> Option<i32> {
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleMode};
    let pid: u32 = std::env::var(CONSOLE_MODE_VAR).ok()?.parse().ok()?;
    let name: Vec<u16> = "CONIN$".encode_utf16().chain(Some(0)).collect();
    // SAFETY: plain console calls; the name is NUL-terminated and the handle is checked and closed.
    unsafe {
        FreeConsole();
        if AttachConsole(pid) == 0 {
            return Some(-1);
        }
        let input = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if input == INVALID_HANDLE_VALUE {
            return Some(-1);
        }
        let mut mode = 0u32;
        let read = GetConsoleMode(input, &mut mode) != 0;
        CloseHandle(input);
        FreeConsole();
        Some(if read { mode as i32 } else { -1 })
    }
}

#[cfg(not(windows))]
pub fn console_mode_helper_main() -> Option<i32> {
    None
}

fn current_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}

/// Each of our zsh startup files loads the user's file of the same name with the user's ZDOTDIR in place, then
/// switches back so zsh keeps reading ours, until .zlogin hands ZDOTDIR back for good.
fn zsh_wrapper(file: &str, last: bool) -> String {
    let mut lines = vec![
        format!("# Herb's Terminal shell integration: load your own {file}, then continue with ours."),
        "HERBS_INTEGRATION_ZDOTDIR=$ZDOTDIR".into(),
        "ZDOTDIR=${HERBS_USER_ZDOTDIR:-$HOME}".into(),
        format!("[[ -r \"$ZDOTDIR/{file}\" ]] && source \"$ZDOTDIR/{file}\""),
        "HERBS_USER_ZDOTDIR=$ZDOTDIR".into(),
    ];
    if file == ".zshrc" {
        lines.push("source \"$HERBS_INTEGRATION_ZDOTDIR/herbs-ssh.sh\"".into());
        lines.push("source \"$HERBS_INTEGRATION_ZDOTDIR/herbs-history.zsh\"".into());
    }
    lines.push(if last { "unset HERBS_INTEGRATION_ZDOTDIR".into() } else { "ZDOTDIR=$HERBS_INTEGRATION_ZDOTDIR".into() });
    lines.join("\n") + "\n"
}

/// The `ssh` function both shells get.
pub const SSH_FUNCTION: &str = r#"# Herb's Terminal: follow a typed ssh in the file explorer. The real ssh runs unchanged apart from
# sharing its connection (ControlMaster), which the explorer and transfers then reuse, and ending
# within about 15 seconds when the host goes away (ServerAlive).
ssh() {
  case " $* " in
    *" -G "*|*" -O "*|*" -V "*|*" -Q "*) command ssh "$@"; return ;;
  esac
  if [ -n "$HERBS_ANNOUNCE_DIR" ] && [ -d "$HERBS_ANNOUNCE_DIR" ] && [ -O "$HERBS_ANNOUNCE_DIR" ]; then
    command ssh -G "$@" 2>/dev/null | awk '$1=="user"{u=$2} $1=="hostname"{h=$2} $1=="port"{p=$2} END{if (h != "") printf "%s\n%s\n%s\n", u, h, p}' \
      > "$HERBS_ANNOUNCE_DIR/announce-$$.tmp" && mv -f "$HERBS_ANNOUNCE_DIR/announce-$$.tmp" "$HERBS_ANNOUNCE_DIR/announce-$$"
    command ssh -o ControlMaster=auto -o "ControlPath=$HERBS_ANNOUNCE_DIR/cm-%C" -o ControlPersist=10 \
        -o ServerAliveInterval=5 -o ServerAliveCountMax=2 "$@"
  else
    command ssh "$@"
  fi
}"#;

/// The session's own history in zsh: the first prompt reads it (after your history, so ↑ brings this session's
/// commands first), and each command run is added to it. Commands your settings keep out of the history stay out.
const ZSH_HISTORY: &str = r#"# Herb's Terminal: this session's own history, for when the session is restored.
if [[ -n $HERBS_SESSION_HISTORY ]]; then
  typeset -g _herbs_history_file=$HERBS_SESSION_HISTORY _herbs_history_line=
  unset HERBS_SESSION_HISTORY
  autoload -Uz add-zsh-hook
  _herbs_history_seen() {
    _herbs_history_line=${1%$'\n'}
    return 0
  }
  _herbs_history_prompt() {
    if (( ! ${+_herbs_history_loaded} )); then
      typeset -g _herbs_history_loaded=1
      [[ -s $_herbs_history_file ]] && fc -R "$_herbs_history_file"
      return 0
    fi
    local line=$_herbs_history_line
    _herbs_history_line=
    [[ -z ${line//[[:space:]]/} ]] && return 0
    [[ -o hist_ignore_space && $line == ' '* ]] && return 0
    [[ -n $HISTORY_IGNORE && $line == ${~HISTORY_IGNORE} ]] && return 0
    (umask 077; print -r -- "${line//$'\n'/\\$'\n'}" >> "$_herbs_history_file") 2>/dev/null
    return 0
  }
  add-zsh-hook zshaddhistory _herbs_history_seen
  add-zsh-hook precmd _herbs_history_prompt
fi
"#;

/// The same in bash.
const BASH_HISTORY: &str = r#"# Herb's Terminal: this session's own history, for when the session is restored.
if [ -n "$HERBS_SESSION_HISTORY" ]; then
  herbs_history_file=$HERBS_SESSION_HISTORY
  unset HERBS_SESSION_HISTORY
  herbs_history() {
    local herbs_status=$? entry number
    if [ -z "$herbs_history_number" ]; then
      [ -s "$herbs_history_file" ] && history -r "$herbs_history_file"
    fi
    entry=$(HISTTIMEFORMAT= history 1)
    [[ $entry =~ ^\ *([0-9]+)[\*\ ]\ (.*)$ ]] || { herbs_history_number=${herbs_history_number:-0}; return $herbs_status; }
    number=${BASH_REMATCH[1]}
    if [ -n "$herbs_history_number" ] && [ "$number" != "$herbs_history_number" ]; then
      (umask 077; printf '%s\n' "${BASH_REMATCH[2]}" >> "$herbs_history_file") 2>/dev/null
    fi
    herbs_history_number=$number
    return $herbs_status
  }
  PROMPT_COMMAND="herbs_history${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
fi
"#;

/// The startup files (name, contents) for an integration installed in `folder`.
pub fn files(folder: &Path) -> Vec<(&'static str, String)> {
    let bashrc = format!(
        r#"# Herb's Terminal shell integration: what a login bash would load, then the ssh function.
# This bash isn't a login shell, so while the login files load, `shopt -q login_shell` answers as a
# login shell would; otherwise Fedora's /etc/bashrc runs every /etc/profile.d script a second time.
shopt() {{ if [ "$#" = 2 ] && [ "$1" = -q ] && [ "$2" = login_shell ]; then return 0; fi; builtin shopt "$@"; }}
[ -r /etc/profile ] && . /etc/profile
for herbs_file in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
  if [ -r "$herbs_file" ]; then . "$herbs_file"; break; fi
done
unset herbs_file
unset -f shopt
. "{0}/herbs-ssh.sh"
. "{0}/herbs-history.bash"
"#,
        folder.display()
    );
    vec![
        (".zshenv", zsh_wrapper(".zshenv", false)),
        (".zprofile", zsh_wrapper(".zprofile", false)),
        (".zshrc", zsh_wrapper(".zshrc", false)),
        (".zlogin", zsh_wrapper(".zlogin", true)),
        ("herbs-ssh.sh", format!("{SSH_FUNCTION}\n")),
        ("herbs-history.zsh", ZSH_HISTORY.to_string()),
        ("herbs-history.bash", BASH_HISTORY.to_string()),
        ("bashrc", bashrc),
    ]
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Duration;

    fn scratch() -> tempfile::TempDir {
        // Short, under /tmp: ssh puts its ControlPath socket in the announce folder.
        let dir = tempfile::Builder::new().prefix("herbs-t").tempdir_in("/tmp").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    /// Runs a shell with a throwaway HOME, failing after 30 s instead of hanging.
    fn run(shell: &str, args: &[&str], env: &[(&str, &Path)]) -> String {
        let mut command = Command::new(shell);
        command.args(args).env_clear().env("PATH", "/usr/bin:/bin").env("TERM", "dumb");
        for (key, value) in env {
            command.env(key, value);
        }
        let (_, out) = crate::ssh::output_with_timeout(command, None, Duration::from_secs(30)).expect("the shell finishes");
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn announcements_parse_and_labels_never_show_a_password() {
        let endpoint = parse_announcement("admin:asdf\n192.0.2.10\n22\n").unwrap();
        assert_eq!((endpoint.host.as_str(), endpoint.port), ("192.0.2.10", 22));
        assert_eq!(endpoint.label(), "admin@192.0.2.10");
        assert_eq!(parse_announcement("\n\n\n"), None);
        assert_eq!(parse_announcement("me\nhost\n"), None);
        assert_eq!(parse_announcement("\nhost\n2222\n").unwrap().username, current_user());
        let dir = scratch();
        std::fs::write(announcement_path(dir.path(), 42), "ops\nbox\n2200\n").unwrap();
        assert_eq!(take_announcement(dir.path(), 42), Some(Endpoint::new("box", 2200, "ops")));
        assert_eq!(take_announcement(dir.path(), 42), None);
    }

    #[test]
    fn launch_sets_up_zsh_and_bash_and_leaves_other_shells_alone() {
        let (folder, announce) = (scratch(), scratch());
        let mut env = HashMap::new();
        env.insert("ZDOTDIR".to_string(), "/Users/me/zdot".to_string());
        let zsh = launch("/bin/zsh", &env, folder.path(), announce.path()).unwrap();
        assert_eq!(zsh.exec_name, "-zsh");
        assert_eq!(zsh.env["ZDOTDIR"], folder.path().to_string_lossy());
        assert_eq!(zsh.env["HERBS_USER_ZDOTDIR"], "/Users/me/zdot");
        assert_eq!(zsh.env["HERBS_ANNOUNCE_DIR"], announce.path().to_string_lossy());
        let bash = launch("/bin/bash", &HashMap::new(), folder.path(), announce.path()).unwrap();
        assert_eq!(bash.args, ["--rcfile".to_string(), folder.path().join("bashrc").to_string_lossy().into_owned()]);
        assert_eq!(launch("/usr/bin/fish", &HashMap::new(), folder.path(), announce.path()), None);
        for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin", "herbs-ssh.sh", "herbs-history.zsh", "herbs-history.bash", "bashrc"] {
            assert!(folder.path().join(name).exists(), "{name}");
        }
    }

    #[test]
    fn zsh_loads_your_startup_files_then_follows_typed_ssh() {
        // zsh is the Mac's shell; on Linux it's there only where someone installed it.
        if !Path::new("/bin/zsh").exists() {
            eprintln!("zsh isn't installed here: skipped");
            return;
        }
        let (folder, home, announce) = (scratch(), scratch(), scratch());
        install(folder.path()).unwrap();
        std::fs::write(home.path().join(".zshrc"), "export HERBS_TEST_MARKER=from-your-zshrc\n").unwrap();
        let script = "print -r -- \"marker=$HERBS_TEST_MARKER\"\nprint -r -- \"zdotdir=$ZDOTDIR\"\nwhence -w ssh\n\
                      ssh -o BatchMode=yes -o ConnectTimeout=2 -p 1 nobody@127.0.0.1 true\n\
                      ssh -G -p 1 nobody@127.0.0.1 >/dev/null && echo passed-through\n\
                      cat \"$HERBS_ANNOUNCE_DIR/announce-$$\"";
        let output = run(
            "/bin/zsh",
            &["-l", "-i", "-c", script],
            &[("HOME", home.path()), ("ZDOTDIR", folder.path()), ("HERBS_USER_ZDOTDIR", home.path()), ("HERBS_ANNOUNCE_DIR", announce.path())],
        );
        assert!(output.contains("marker=from-your-zshrc"), "{output}");
        // Your ZDOTDIR is back after startup.
        assert!(output.contains(&format!("zdotdir={}", home.path().display())), "{output}");
        assert!(output.contains("ssh: function"), "{output}");
        assert!(output.contains("passed-through"), "{output}");
        assert!(output.contains("nobody\n127.0.0.1\n1\n"), "{output}");
    }

    #[test]
    fn bash_loads_your_profile_then_follows_typed_ssh() {
        let (folder, home, announce) = (scratch(), scratch(), scratch());
        install(folder.path()).unwrap();
        std::fs::write(home.path().join(".bash_profile"), "export HERBS_TEST_MARKER=from-your-profile\n").unwrap();
        let script = "echo \"marker=$HERBS_TEST_MARKER\"\ntype -t ssh\n\
                      ssh -o BatchMode=yes -o ConnectTimeout=2 -p 1 nobody@127.0.0.1 true\n\
                      cat \"$HERBS_ANNOUNCE_DIR/announce-$$\"";
        let rcfile = folder.path().join("bashrc");
        let output = run(
            "/bin/bash",
            &["--rcfile", &rcfile.to_string_lossy(), "-i", "-c", script],
            &[("HOME", home.path()), ("HERBS_ANNOUNCE_DIR", announce.path())],
        );
        assert!(output.contains("marker=from-your-profile"), "{output}");
        assert!(output.contains("function"), "{output}");
        assert!(output.contains("nobody\n127.0.0.1\n1\n"), "{output}");
    }

    #[test]
    fn without_a_private_announce_folder_ssh_runs_unchanged() {
        let (folder, home) = (scratch(), scratch());
        install(folder.path()).unwrap();
        let missing = home.path().join("nope");
        let script = "ssh -o BatchMode=yes -o ConnectTimeout=2 -p 1 nobody@127.0.0.1 true; ls \"$HERBS_ANNOUNCE_DIR\" 2>&1 | head -1";
        let rcfile = folder.path().join("bashrc");
        let output = run(
            "/bin/bash",
            &["--rcfile", &rcfile.to_string_lossy(), "-i", "-c", script],
            &[("HOME", home.path()), ("HERBS_ANNOUNCE_DIR", &missing)],
        );
        assert!(!missing.exists());
        assert!(output.contains("No such file"), "{output}");
    }

    /// A session's history in `shell`: commands from before come back with the first prompt, new ones are added, and
    /// the user's own history file is left as the shell keeps it.
    fn keeps_its_history(shell: &str, args: &[&str], env: &[(&str, &Path)]) {
        use std::io::Write;
        let history = env.iter().find(|(k, _)| *k == "HERBS_SESSION_HISTORY").unwrap().1;
        std::fs::write(history, "echo from-before\n").unwrap();
        let mut command = Command::new(shell);
        command.args(args).env_clear().env("PATH", "/usr/bin:/bin").env("TERM", "dumb").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"echo one; echo two\necho 'a  b'\nfc -ln -30 | sed 's/^/LISTED /'\nexit\n").unwrap();
        let out = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned();
        assert!(out.lines().any(|l| l.starts_with("LISTED") && l.contains("echo from-before")), "{shell}: {out}");
        let kept = std::fs::read_to_string(history).unwrap();
        let lines: Vec<&str> = kept.lines().collect();
        assert_eq!(&lines[..3], ["echo from-before", "echo one; echo two", "echo 'a  b'"], "{shell}");
    }

    #[test]
    fn bash_keeps_a_sessions_own_history() {
        let (folder, home) = (scratch(), scratch());
        install(folder.path()).unwrap();
        std::fs::write(home.path().join(".bash_profile"), "PS1='$ '\n").unwrap();
        let rc = folder.path().join("bashrc");
        keeps_its_history("/bin/bash", &["--rcfile", &rc.to_string_lossy(), "-i"], &[("HOME", home.path()), ("HERBS_SESSION_HISTORY", &home.path().join("h"))]);
    }

    #[test]
    fn zsh_keeps_a_sessions_own_history() {
        if !Path::new("/bin/zsh").exists() {
            eprintln!("zsh isn't installed here: skipped");
            return;
        }
        let (folder, home) = (scratch(), scratch());
        install(folder.path()).unwrap();
        std::fs::write(home.path().join(".zshrc"), "HISTFILE=$HOME/.zsh_history HISTSIZE=100 SAVEHIST=100\nsetopt append_history\n").unwrap();
        std::fs::write(home.path().join(".zsh_history"), "echo shared\n").unwrap();
        keeps_its_history("/bin/zsh", &["-i"], &[("HOME", home.path()), ("ZDOTDIR", folder.path()), ("HERBS_USER_ZDOTDIR", home.path()), ("HERBS_SESSION_HISTORY", &home.path().join("h"))]);
        let shared = std::fs::read_to_string(home.path().join(".zsh_history")).unwrap();
        assert!(!shared.contains("from-before"), "the session's old commands were written to the shared history: {shared}");
    }
}

#[cfg(test)]
mod typed_tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    #[test]
    fn a_typed_ssh_is_followed_unless_it_only_asks_ssh_something() {
        assert_eq!(typed_ssh_arguments(&words("ssh -p 2222 me@host")), Some(words("-p 2222 me@host")));
        assert_eq!(typed_ssh_arguments(&words("C:\\Windows\\System32\\OpenSSH\\ssh.exe -F cfg alias")), Some(words("-F cfg alias")));
        for asks in ["ssh -G host", "ssh -O check host", "ssh -V", "ssh -Q cipher", "ssh"] {
            assert_eq!(typed_ssh_arguments(&words(asks)), None, "{asks}");
        }
    }

    #[test]
    fn ssh_g_gives_the_host_its_user_and_port() {
        let e = endpoint_from_ssh_g("user herbs-test\nhostname 192.168.1.20\nport 2222\nidentityfile ~/.ssh/id_ed25519\n").unwrap();
        assert_eq!((e.user(), e.host.as_str(), e.port), ("herbs-test", "192.168.1.20", 2222));
        let e = endpoint_from_ssh_g("hostname h\n").unwrap();
        assert_eq!((e.host.as_str(), e.port), ("h", 22));
        assert_eq!(endpoint_from_ssh_g("user x\n"), None);
    }

    #[test]
    fn the_session_mode_of_windows_ssh_is_told_from_its_questions() {
        // cmd's own mode, and ssh reading a host-key answer: lines.
        assert!(!in_ssh_session(0x1f7));
        // ssh waiting for a password (the C runtime's _getwch turns every mode off).
        assert!(!in_ssh_session(0));
        // ConEnterRawMode: no line, echo, processed or mouse input; window input and terminal sequences on.
        assert!(in_ssh_session((0x1f7 & !(0x1 | 0x2 | 0x4 | 0x10)) | 0x8 | 0x200));
    }
}
