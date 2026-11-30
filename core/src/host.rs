//! The computer outside the Flatpak sandbox. In the Flatpak, shells, ssh, sudo and the system's SFTP server run on
//! the host through `flatpak-spawn --host`, so a tab is a real login on this computer with its own tools,
//! `~/.ssh/config` and SSH agent. Everywhere else (the Mac, Windows, the portable Linux binary) "the host" is this
//! process's own system and nothing here changes a command.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The Flatpak's application id.
pub const APP_ID: &str = "org.herbsterminal.app";

/// True inside the Flatpak sandbox. `HERBS_LOCAL_HOST=1` treats the sandbox as the host (a build run in the SDK).
pub fn in_flatpak() -> bool {
    #[cfg(target_os = "linux")]
    {
        static IN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *IN.get_or_init(|| Path::new("/.flatpak-info").exists() && std::env::var("HERBS_LOCAL_HOST").as_deref() != Ok("1"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// The program and arguments that run `program args` on the host, in `directory`, with `set` added to the host's
/// environment and `unset` taken out of it. Outside the Flatpak it is the command itself (the caller sets the rest).
pub fn argv(program: &Path, args: &[OsString], directory: Option<&Path>, set: &[(OsString, OsString)], unset: &[OsString]) -> Vec<OsString> {
    if !in_flatpak() {
        return std::iter::once(program.as_os_str().to_owned()).chain(args.iter().cloned()).collect();
    }
    spawn_argv(program, args, directory, set, unset)
}

/// The `flatpak-spawn --host` form of [`argv`].
fn spawn_argv(program: &Path, args: &[OsString], directory: Option<&Path>, set: &[(OsString, OsString)], unset: &[OsString]) -> Vec<OsString> {
    let mut out: Vec<OsString> = ["/usr/bin/flatpak-spawn", "--host", "--watch-bus"].map(OsString::from).to_vec();
    if let Some(directory) = directory {
        let mut flag = OsString::from("--directory=");
        flag.push(directory);
        out.push(flag);
    }
    // The host's own env sets and clears variables, so nothing about them depends on the flatpak-spawn version.
    if !set.is_empty() || !unset.is_empty() {
        out.push("/usr/bin/env".into());
        for name in unset {
            out.push("-u".into());
            out.push(name.clone());
        }
        for (name, value) in set {
            let mut pair = name.clone();
            pair.push("=");
            pair.push(value);
            out.push(pair);
        }
    }
    out.push(program.as_os_str().to_owned());
    out.extend(args.iter().cloned());
    out
}

/// `command` made to run on the host: its program, arguments, folder and the variables it sets or removes carry
/// over. Standard input and output are set on the result. Outside the Flatpak, `command` itself.
pub fn on_host(command: Command) -> Command {
    if !in_flatpak() {
        return command;
    }
    let args: Vec<OsString> = command.get_args().map(|a| a.to_owned()).collect();
    let mut set = Vec::new();
    let mut unset = Vec::new();
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => set.push((name.to_owned(), value.to_owned())),
            None => unset.push(name.to_owned()),
        }
    }
    let full = argv(Path::new(command.get_program()), &args, command.get_current_dir(), &set, &unset);
    let mut host = Command::new(&full[0]);
    host.args(&full[1..]);
    host
}

/// The argument that starts the app's executable as the sandbox's end of a terminal (see [`pty_helper_main`]).
pub const PTY_HELPER: &str = "--host-terminal";

/// The program and arguments that start `argv` (a `flatpak-spawn --host` command) as a tab's process in the
/// Flatpak: the app's own executable first lets go of the terminal (see [`pty_helper_main`]).
pub fn terminal_argv(argv: Vec<OsString>) -> Vec<OsString> {
    let executable = std::env::current_exe().map(|p| p.into_os_string()).unwrap_or_else(|_| "/app/bin/herbs-terminal".into());
    [executable, PTY_HELPER.into()].into_iter().chain(argv).collect()
}

/// The sandbox's end of a terminal tab, run as `herbs-terminal --host-terminal flatpak-spawn …`. The terminal
/// makes its child the leader of a session that owns the terminal, which leaves the shell on the host unable to
/// take it (no job control, no foreground program). So the leader gives the terminal up and runs flatpak-spawn as
/// its child, which can't take it back, and passes on the signals that end it. None unless started that way.
pub fn pty_helper_main() -> Option<i32> {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).is_none_or(|a| a != PTY_HELPER) || args.len() < 3 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        static CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
        extern "C" fn pass_on(signal: libc::c_int) {
            let child = CHILD.load(std::sync::atomic::Ordering::SeqCst);
            if child > 0 {
                // SAFETY: kill only sends a signal; it is safe to call in a signal handler.
                unsafe { libc::kill(child, signal) };
            }
        }
        // SAFETY: ignoring SIGHUP for the moment of giving up the terminal (the leader gets one), then a plain
        // ioctl on standard input.
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            libc::ioctl(0, libc::TIOCNOTTY);
        }
        let mut child = match Command::new(&args[2]).args(&args[3..]).spawn() {
            Ok(child) => child,
            Err(error) => {
                eprintln!("Herb's Terminal couldn't start the shell on this computer: {error}");
                return Some(127);
            }
        };
        CHILD.store(child.id() as i32, std::sync::atomic::Ordering::SeqCst);
        for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
            // SAFETY: installs a handler that only calls kill.
            unsafe { libc::signal(signal, pass_on as *const () as libc::sighandler_t) };
        }
        let status = child.wait().ok()?;
        Some(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The account's login shell as the host's account database has it; None outside the Flatpak (the caller asks
/// its own system) or when the host doesn't answer.
pub fn login_shell() -> Option<String> {
    if !in_flatpak() {
        return None;
    }
    static SHELL: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SHELL.get_or_init(host_login_shell).clone()
}

fn host_login_shell() -> Option<String> {
    let user = std::env::var("USER").ok()?;
    // output_with_timeout runs it on the host.
    let mut command = Command::new("/usr/bin/getent");
    command.args(["passwd", &user]);
    let (_, out) = crate::ssh::output_with_timeout(command, None, std::time::Duration::from_secs(5))?;
    let line = String::from_utf8_lossy(&out);
    let shell = line.trim().split(':').nth(6)?.to_string();
    (!shell.is_empty()).then_some(shell)
}

/// How a program on the host runs this app's own executable (ssh's password helper): a small script in the
/// private folder that starts the installed Flatpak's executable, which reads the same variables. Outside the
/// Flatpak, the executable itself.
pub fn helper_program(executable: PathBuf, private: &Path) -> PathBuf {
    if !in_flatpak() {
        return executable;
    }
    let script = private.join("helper");
    // flatpak finds a per-user install under $HOME, which the shell running ssh may have changed (a test copy's
    // shell has a home of its own), so the account's own Flatpak folder is named.
    let user_dir = std::env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share/flatpak")))
        .unwrap_or_default();
    let text = format!(
        "#!/bin/sh\nexport FLATPAK_USER_DIR='{}'\nexec /usr/bin/flatpak run --command=herbs-terminal {APP_ID} \"$@\"\n",
        user_dir.display().to_string().replace('\'', "'\\''")
    );
    if std::fs::read_to_string(&script).ok().as_deref() != Some(text.as_str()) {
        let _ = std::fs::write(&script, &text);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700));
    }
    script
}

/// Facts about a host process, read from the host's /proc by one long-lived `sh` there (the sandbox has its own
/// process table and can't see the host's).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub directory: Option<String>,
    /// The terminal's foreground process group, 0 when unknown.
    pub foreground: u32,
    pub foreground_name: Option<String>,
    pub foreground_arguments: Option<Vec<String>>,
}

const REPORT_SCRIPT: &str = r#"while IFS= read -r pid; do
  cwd=$(readlink "/proc/$pid/cwd" 2>/dev/null)
  stat=$(cat "/proc/$pid/stat" 2>/dev/null)
  stat=${stat##*) }
  set -- $stat
  fg=${6:-0}
  comm=""; cmd=""
  if [ "$fg" -gt 0 ] 2>/dev/null; then
    comm=$(cat "/proc/$fg/comm" 2>/dev/null)
    cmd=$(tr '\000\n' '\037\037' < "/proc/$fg/cmdline" 2>/dev/null)
  fi
  printf '%s\036%s\036%s\036%s\n' "$cwd" "$fg" "$comm" "$cmd"
done"#;

/// What the host last said about process `pid` (a host process id), at most a moment old. The asking happens on a
/// thread of its own, so the window never waits for the host: the first call answers None and later calls the
/// newest answer. None outside the Flatpak.
pub fn report(pid: u32) -> Option<Report> {
    if !in_flatpak() || pid == 0 {
        return None;
    }
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    struct Cache {
        answers: HashMap<u32, (Instant, Option<Report>)>,
        pending: HashSet<u32>,
        asker: Option<std::sync::mpsc::Sender<u32>>,
    }
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    let mut guard = CACHE.lock().ok()?;
    let cache = guard.get_or_insert_with(|| Cache { answers: HashMap::new(), pending: HashSet::new(), asker: None });
    let known = cache.answers.get(&pid).cloned();
    if known.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(250)) || cache.pending.contains(&pid) {
        return known.and_then(|(_, r)| r);
    }
    if cache.asker.is_none() {
        let (sender, receiver) = std::sync::mpsc::channel::<u32>();
        std::thread::spawn(move || {
            for pid in receiver {
                let answer = ask(pid);
                if let Ok(mut guard) = CACHE.lock()
                    && let Some(cache) = guard.as_mut()
                {
                    cache.pending.remove(&pid);
                    cache.answers.insert(pid, (Instant::now(), answer));
                }
            }
        });
        cache.asker = Some(sender);
    }
    if cache.asker.as_ref().is_some_and(|a| a.send(pid).is_ok()) {
        cache.pending.insert(pid);
    }
    known.and_then(|(_, r)| r)
}

/// Asks the host about `pid` and waits for the answer, at most a second.
fn ask(pid: u32) -> Option<Report> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Stdio};
    struct Asker {
        child: Child,
        input: ChildStdin,
        output: std::sync::mpsc::Receiver<String>,
    }
    // Only the asking thread uses it.
    static ASKER: std::sync::Mutex<Option<Asker>> = std::sync::Mutex::new(None);
    let mut asker = ASKER.lock().ok()?;
    if asker.as_mut().is_none_or(|a| a.child.try_wait().ok().flatten().is_some()) {
        let mut command = on_host({
            let mut c = Command::new("/bin/sh");
            c.args(["-c", REPORT_SCRIPT]);
            c
        });
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn().ok()?;
        let input = child.stdin.take()?;
        let stdout: ChildStdout = child.stdout.take()?;
        let (sender, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        *asker = Some(Asker { child, input, output });
    }
    let a = asker.as_mut()?;
    // Answers left over from a question that timed out belong to nobody.
    while a.output.try_recv().is_ok() {}
    if writeln!(a.input, "{pid}").is_err() {
        *asker = None;
        return None;
    }
    let Ok(line) = a.output.recv_timeout(std::time::Duration::from_secs(1)) else {
        if let Some(mut old) = asker.take() {
            let _ = old.child.kill();
        }
        return None;
    };
    parse_report(&line)
}

fn parse_report(line: &str) -> Option<Report> {
    let fields: Vec<&str> = line.split('\u{1e}').collect();
    let [directory, foreground, name, arguments] = fields[..] else { return None };
    let arguments: Vec<String> = arguments.split('\u{1f}').filter(|a| !a.is_empty()).map(String::from).collect();
    Some(Report {
        directory: (!directory.is_empty()).then(|| directory.to_string()),
        foreground: foreground.parse().unwrap_or(0),
        foreground_name: (!name.is_empty()).then(|| name.to_string()),
        foreground_arguments: (!arguments.is_empty()).then_some(arguments),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_the_flatpak_commands_are_left_as_they_are() {
        if in_flatpak() {
            return;
        }
        let args = vec![OsString::from("-G"), OsString::from("box")];
        assert_eq!(argv(Path::new("/usr/bin/ssh"), &args, Some(Path::new("/tmp")), &[], &[]), vec!["/usr/bin/ssh", "-G", "box"]);
        let mut command = Command::new("/usr/bin/ssh");
        command.arg("box").env("A", "1");
        let same = on_host(command);
        assert_eq!(same.get_program(), "/usr/bin/ssh");
        assert_eq!(same.get_envs().count(), 1);
        assert_eq!(report(1), None);
        assert_eq!(login_shell(), None);
        assert_eq!(helper_program(PathBuf::from("/app/x"), Path::new("/tmp")), PathBuf::from("/app/x"));
    }

    #[test]
    fn in_the_flatpak_a_command_runs_on_the_host_with_its_folder_and_variables() {
        let args = vec![OsString::from("-G"), OsString::from("box")];
        let set = vec![(OsString::from("SSH_ASKPASS_REQUIRE"), OsString::from("never"))];
        let unset = vec![OsString::from("SSH_ASKPASS")];
        let full = spawn_argv(Path::new("/usr/bin/ssh"), &args, Some(Path::new("/home/me")), &set, &unset);
        assert_eq!(
            full,
            [
                "/usr/bin/flatpak-spawn", "--host", "--watch-bus", "--directory=/home/me", "/usr/bin/env", "-u", "SSH_ASKPASS",
                "SSH_ASKPASS_REQUIRE=never", "/usr/bin/ssh", "-G", "box",
            ]
        );
        let plain = spawn_argv(Path::new("/bin/sh"), &[], None, &[], &[]);
        assert_eq!(plain, ["/usr/bin/flatpak-spawn", "--host", "--watch-bus", "/bin/sh"]);
    }

    #[test]
    fn a_host_report_line_is_read_field_by_field() {
        let line = "/home/me/src\u{1e}4242\u{1e}vim\u{1e}vim\u{1f}notes.txt\u{1f}";
        assert_eq!(
            parse_report(line),
            Some(Report {
                directory: Some("/home/me/src".into()),
                foreground: 4242,
                foreground_name: Some("vim".into()),
                foreground_arguments: Some(vec!["vim".into(), "notes.txt".into()]),
            })
        );
        assert_eq!(parse_report("\u{1e}0\u{1e}\u{1e}"), Some(Report::default()));
        assert_eq!(parse_report("garbage"), None);
    }
}
