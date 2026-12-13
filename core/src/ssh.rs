//! OpenSSH connection sharing. The tab's interactive ssh is the master; SFTP, transfers, Administrator mode and
//! Run Command on Hosts ride its socket instead of opening new logins.
//!
//! Everything here runs the system ssh (`/usr/bin/ssh` on macOS and Linux, never one found on PATH) and waits with a
//! time limit, so it is safe on a background thread and never blocks for good.

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The system ssh client. Copies on PATH or from Homebrew are never used.
pub fn ssh_program() -> PathBuf {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        PathBuf::from(root).join("System32").join("OpenSSH").join("ssh.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/bin/ssh")
    }
}

/// Keeps a program the app runs in the background from opening a console window of its own on Windows (the app
/// has no console to share). Nothing elsewhere.
pub fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// A ProxyCommand that always fails: a channel that must ride the master never opens a new connection when the
/// master has gone.
#[cfg(not(windows))]
pub const FAILING_PROXY: &str = "ProxyCommand=/usr/bin/false";
/// A ProxyCommand that always fails: a channel that must ride the master never opens a new connection when the
/// master has gone.
#[cfg(windows)]
pub const FAILING_PROXY: &str = "ProxyCommand=cmd.exe /c exit 1";

/// Options for the interactive login (the master). The shared connection runs in the background (ControlPersist),
/// so `exit` ends the session at once even while the explorer still has a channel open. A host that goes away
/// without closing the connection is noticed within about 15 seconds (an answer asked for every 5 s, 2 missed).
/// Windows' ssh can't share a connection: there the login only keeps the keepalive options.
#[cfg(not(windows))]
pub const MASTER_OPTIONS: &[&str] = &[
    "-o",
    "ControlMaster=auto",
    "-o",
    "ControlPersist=10",
    "-o",
    "ServerAliveInterval=5",
    "-o",
    "ServerAliveCountMax=2",
];
#[cfg(windows)]
pub const MASTER_OPTIONS: &[&str] = &["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=2"];

/// How long a quick ssh question (`-G`, `-O check`, `-O exit`) may take.
pub const QUICK_TIMEOUT: Duration = Duration::from_secs(10);

/// This account's numeric user id.
#[cfg(unix)]
pub fn uid() -> u32 {
    // SAFETY: getuid takes no arguments, cannot fail and touches no memory of ours.
    unsafe { libc::getuid() }
}

/// The private folder for sockets, launchers, announcements and the password helper: `/tmp/herbs-<uid>`.
///
/// A Unix socket path must stay under 104 bytes and ssh adds a 17-character suffix to the 40-character `%C` hash
/// while it sets the master up, so the folder name is short. A feature-test copy (`--parity-scene`) gets a random
/// folder of its own, so it never reuses a connection another copy or the user's own app left open.
pub fn control_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| private_directory(&default_base()))
}

#[cfg(unix)]
fn default_base() -> String {
    if std::env::args().any(|a| a == "--parity-scene") {
        format!("/tmp/herbs-{}-t{}", uid(), rand::random::<u32>())
    } else {
        format!("/tmp/herbs-{}", uid())
    }
}

#[cfg(windows)]
fn default_base() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    std::env::temp_dir().join(format!("herbs-{user}")).to_string_lossy().into_owned()
}

/// The ControlPath ssh uses: `%C` hashes host, port and user, so the length doesn't depend on the destination.
pub fn control_path() -> String {
    format!("{}/cm-%C", control_dir().display())
}

/// The longest socket path ssh creates in `dir`: `/cm-`, the 40-character hash and ".XXXXXXXXXXXXXXXX".
pub fn longest_socket_path(dir: &Path) -> usize {
    dir.as_os_str().len() + "/cm-".len() + 40 + 17
}

/// True when `path` is a real folder (not a symlink) owned by this account and closed to everyone else.
#[cfg(unix)]
pub fn is_private_dir(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(info) => info.file_type().is_dir() && info.uid() == uid() && info.mode() & 0o077 == 0,
        Err(_) => false,
    }
}

/// Makes `path` a folder only this account can change, closed to others when it's new. Refuses one that another
/// account owns or can write to, and a link.
pub fn own_folder(path: &Path) -> io::Result<()> {
    let made = make_private_dir(path);
    let info = std::fs::symlink_metadata(path).map_err(|e| made.err().unwrap_or(e))?;
    #[cfg(unix)]
    let own = {
        use std::os::unix::fs::MetadataExt;
        info.uid() == uid() && info.mode() & 0o022 == 0
    };
    #[cfg(not(unix))]
    let own = true;
    if info.file_type().is_dir() && own {
        return Ok(());
    }
    Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} isn't a folder that only this account can change.", path.display())))
}

/// On Windows the folder lives under the account's own temporary folder, which only it can use.
#[cfg(windows)]
pub fn is_private_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// A folder only this account can use, named `base` when possible. /tmp is shared, so an existing entry is
/// accepted only when [`is_private_dir`] holds; otherwise `base-1` … `base-20` are tried, then a random name.
pub fn private_directory(base: &str) -> PathBuf {
    let candidates = std::iter::once(base.to_string()).chain((1..=20).map(|n| format!("{base}-{n}")));
    for candidate in candidates {
        let path = PathBuf::from(candidate);
        let _ = make_private_dir(&path);
        if is_private_dir(&path) {
            return path;
        }
    }
    // Last resort: a fresh, still short, random name.
    let parent = Path::new(base).parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    for _ in 0..100 {
        let path = parent.join(format!("herbs-{}", random_hex(3)));
        if make_private_dir(&path).is_ok() && is_private_dir(&path) {
            return path;
        }
    }
    std::env::temp_dir()
}

fn make_private_dir(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut, reason = "only Unix sets the folder's mode"))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// `count` random bytes as lowercase hex.
pub fn random_hex(count: usize) -> String {
    use rand::RngCore;
    let mut bytes = vec![0u8; count];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Quotes a word for a POSIX shell command line.
pub fn shell_quote(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || "-_./=:@%,+".contains(c)) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Where a connection goes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub username: String,
}

/// How the connection reaches the host, for the connection details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// "Direct SSH"
    Direct,
}

impl Route {
    pub fn label(self) -> &'static str {
        match self {
            Route::Direct => "Direct SSH",
        }
    }
}

/// What the connection details show: account, host, port and route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionDetails {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub route: Route,
}

impl Endpoint {
    pub fn new(host: impl Into<String>, port: u16, username: impl Into<String>) -> Self {
        Endpoint { host: host.into(), port, username: username.into() }
    }

    /// The user name without a password typed into it (`user:pass@host`).
    pub fn user(&self) -> &str {
        self.username.split(':').next().unwrap_or(&self.username)
    }

    /// `user@host` for display; a password typed into the user name is never shown.
    pub fn label(&self) -> String {
        format!("{}@{}", self.user(), self.host)
    }

    /// ssh arguments that reach this endpoint through the tab's shared connection. `extra` comes first because
    /// ssh keeps the first value it sees for an option.
    pub fn ssh_args(&self, extra: &[&str]) -> Vec<String> {
        self.ssh_args_with(&control_path(), extra)
    }

    /// [`Endpoint::ssh_args`] with another ControlPath.
    pub fn ssh_args_with(&self, control_path: &str, extra: &[&str]) -> Vec<String> {
        let mut args = vec!["-p".to_string(), self.port.to_string()];
        args.extend(extra.iter().map(|s| s.to_string()));
        // Windows' ssh has no connection sharing, so no socket.
        if !cfg!(windows) {
            args.push("-o".into());
            args.push(format!("ControlPath={control_path}"));
        }
        // No user name: ssh takes the one ~/.ssh/config gives the host.
        args.push(if self.username.is_empty() { self.host.clone() } else { format!("{}@{}", self.username, self.host) });
        args
    }

    /// The connection details panel's rows.
    pub fn details(&self) -> ConnectionDetails {
        ConnectionDetails { user: self.user().to_string(), host: self.host.clone(), port: self.port, route: Route::Direct }
    }
}

/// What `ssh -G` resolves a destination to through the user's SSH configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub user: Option<String>,
    pub hostname: Option<String>,
    pub port: Option<u16>,
}

/// Reads `ssh -G` output: one `key value` per line.
pub fn parse_ssh_g(text: &str) -> Resolved {
    let mut resolved = Resolved { user: None, hostname: None, port: None };
    for line in text.lines() {
        let Some((key, value)) = line.split_once(' ') else { continue };
        match key {
            "user" => resolved.user = Some(value.to_string()),
            "hostname" => resolved.hostname = Some(value.to_string()),
            "port" => resolved.port = value.trim().parse().ok(),
            _ => {}
        }
    }
    resolved
}

/// Resolves `endpoint` with `ssh -G` (no connection is made). None when ssh couldn't run or took too long.
pub fn resolve(endpoint: &Endpoint) -> Option<Resolved> {
    let mut command = Command::new(ssh_program());
    hidden(&mut command).arg("-G").args(endpoint.ssh_args(&[]));
    let (_, output) = output_with_timeout(command, None, QUICK_TIMEOUT)?;
    Some(parse_ssh_g(&String::from_utf8_lossy(&output)))
}

/// The `user@host` names ssh's password prompt can show for `endpoint`: as given, and as `~/.ssh/config` resolves
/// it.
pub fn password_logins(endpoint: &Endpoint) -> Vec<String> {
    password_logins_from(endpoint, resolve(endpoint).as_ref())
}

/// [`password_logins`] from an already resolved destination.
pub fn password_logins_from(endpoint: &Endpoint, resolved: Option<&Resolved>) -> Vec<String> {
    let user = endpoint.user().to_string();
    let mut logins = vec![format!("{user}@{}", endpoint.host)];
    if let Some(resolved) = resolved
        && let Some(host) = &resolved.hostname
    {
        let user = resolved.user.clone().unwrap_or(user);
        logins.push(format!("{user}@{host}"));
    }
    logins
}

/// True while a master connection for `endpoint` is up (`ssh -O check`).
pub fn is_connected(endpoint: &Endpoint) -> bool {
    run_ssh(&endpoint.ssh_args(&["-O", "check"]), &[], QUICK_TIMEOUT) == Some(0)
}

/// Asks the master for `endpoint` to close (`ssh -O exit`).
pub fn close_master(endpoint: &Endpoint) -> bool {
    run_ssh(&endpoint.ssh_args(&["-O", "exit"]), &[], QUICK_TIMEOUT) == Some(0)
}

/// Runs the system ssh with `args`, no input or output, extra `env`, and returns its exit status; None if it
/// couldn't start, was ended by a signal, or ran past `timeout` (it is then killed).
pub fn run_ssh(args: &[String], env: &[(String, String)], timeout: Duration) -> Option<i32> {
    let mut command = Command::new(ssh_program());
    command.args(args).envs(env.iter().cloned());
    let mut command = crate::host::on_host(command);
    hidden(&mut command).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    wait_with_timeout(&mut child, timeout)
}

/// Waits for `child` until `timeout`, killing it when it runs over. Its exit code, or None (signal, timeout).
pub fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<i32> {
    match wait_until(child, timeout) {
        Waited::Exited(code) => code,
        Waited::TimedOut => None,
    }
}

pub(crate) enum Waited {
    Exited(Option<i32>),
    TimedOut,
}

/// Waits for `child` until `timeout`; a child that runs over is killed.
pub(crate) fn wait_until(child: &mut Child, timeout: Duration) -> Waited {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Waited::Exited(status.code()),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Waited::TimedOut;
            }
            Err(_) => return Waited::Exited(None),
        }
    }
}

/// Runs `command` with `input` on standard input and returns its exit code and standard output (standard error is
/// dropped). None when it couldn't start or ran past `timeout` (it is then killed).
pub fn output_with_timeout(command: Command, input: Option<&[u8]>, timeout: Duration) -> Option<(Option<i32>, Vec<u8>)> {
    // In the Flatpak, the program runs on the host.
    let mut command = crate::host::on_host(command);
    hidden(&mut command);
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.unwrap_or_default().to_vec();
        // Written on its own thread, so a child that never reads can't hold this one up.
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(&input);
        });
    }
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut data = Vec::new();
        let _ = stdout.read_to_end(&mut data);
        let _ = sender.send(data);
    });
    match wait_until(&mut child, timeout) {
        Waited::TimedOut => None,
        // A process the child left behind may keep the pipe open: take what arrived within a moment.
        Waited::Exited(code) => Some((code, receiver.recv_timeout(Duration::from_secs(2)).unwrap_or_default())),
    }
}

/// Writes the one-shot launcher the app types the path of, in `dir`. It erases the echoed line, deletes itself,
/// exports `env` (one-time tokens only, never a password), says where it connects and execs the system ssh with
/// `args`, so tokens and options never show on screen or in the shell history.
#[cfg(not(windows))]
pub fn write_launcher(label: &str, env: &[(String, String)], args: &[String], dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join(format!("c-{}", random_hex(6)));
    let mut exports: Vec<&(String, String)> = env.iter().collect();
    exports.sort();
    let mut lines = vec!["#!/bin/sh".to_string(), "printf '\\033[1A\\r\\033[2K'".into(), "rm -f -- \"$0\"".into()];
    lines.extend(exports.iter().map(|(k, v)| format!("export {k}={}", shell_quote(v))));
    lines.push(format!("printf '%s\\n' {}", shell_quote(&format!("Connecting to {label}…"))));
    let program = ssh_program();
    let words: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
    lines.push(format!("exec {} {}", program.display(), words.join(" ")));
    let script = lines.join("\n") + "\n";

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o700);
    }
    use std::io::Write;
    let mut file = options
        .open(&path)
        .map_err(|e| io::Error::new(e.kind(), format!("Can't write the ssh launcher in {}.", dir.display())))?;
    file.write_all(script.as_bytes())?;
    Ok(path)
}

/// The Windows launcher: a `.cmd` file that sets the helper's variables, says where it connects, runs ssh and
/// deletes itself when ssh ends.
#[cfg(windows)]
pub fn write_launcher(label: &str, env: &[(String, String)], args: &[String], dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join(format!("c-{}.cmd", random_hex(6)));
    let mut exports: Vec<&(String, String)> = env.iter().collect();
    exports.sort();
    let mut lines = vec!["@echo off".to_string(), "chcp 65001 >nul".into()];
    lines.extend(exports.iter().map(|(k, v)| format!("set \"{k}={}\"", v.replace('%', "%%"))));
    lines.push(format!("echo Connecting to {}...", cmd_echo(label)));
    let words: Vec<String> = args.iter().map(|a| cmd_quote(a)).collect();
    lines.push(format!("\"{}\" {}", ssh_program().display(), words.join(" ")));
    // Deletes the file once ssh has ended; `(goto)` first lets the deletion happen after the script stops reading.
    lines.push("(goto) 2>nul & del \"%~f0\"".into());
    let script = lines.join("\r\n") + "\r\n";
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    use std::io::Write;
    let mut file = options
        .open(&path)
        .map_err(|e| io::Error::new(e.kind(), format!("Can't write the ssh launcher in {}.", dir.display())))?;
    file.write_all(script.as_bytes())?;
    Ok(path)
}

/// `text` as a batch file's `echo` prints it: a caret before each character cmd reads, `%` doubled, on one line.
#[cfg(any(windows, test))]
fn cmd_echo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '%' => out.push('%'),
            '^' | '&' | '|' | '<' | '>' | '(' | ')' | '"' | '!' => out.push('^'),
            _ => {}
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// A word for a Command Prompt line: in double quotes when it holds a space or a character cmd reads, with `%`
/// doubled as batch files need.
#[cfg(windows)]
fn cmd_quote(word: &str) -> String {
    let word = word.replace('%', "%%");
    if !word.is_empty() && !word.chars().any(|c| c.is_whitespace() || "&|<>^(),;=\"".contains(c)) {
        word
    } else {
        format!("\"{}\"", word.replace('"', "\"\""))
    }
}

/// What the app types into the tab to run a launcher: Ctrl-U drops anything half-typed at the prompt, and the
/// leading space keeps the line out of history in shells that ignore space-prefixed commands.
#[cfg(not(windows))]
pub fn launcher_line(launcher: &Path) -> String {
    format!("\u{15} {}\n", shell_quote(&launcher.to_string_lossy()))
}

/// What the app types into the tab to run a launcher: Escape clears anything half-typed (in PowerShell and Command
/// Prompt alike), and `cmd /d /c` runs it the same way from either.
#[cfg(windows)]
pub fn launcher_line(launcher: &Path) -> String {
    format!("\u{1b}cmd /d /c \"{}\"\r", launcher.display())
}

/// The arguments of the interactive login: the master options, then the endpoint's.
pub fn master_args(endpoint: &Endpoint) -> Vec<String> {
    let mut args: Vec<String> = MASTER_OPTIONS.iter().map(|s| s.to_string()).collect();
    args.extend(endpoint.ssh_args(&[]));
    args
}

/// Options for a second channel to the tab's host (the explorer, transfers, Administrator mode). On the Mac and
/// Linux it rides the tab's connection (`-S … -o ControlMaster=no`); the failing ProxyCommand and BatchMode keep it
/// from making a new connection or asking anything if that connection has gone. Windows' ssh can't share a
/// connection, so there it is a login of its own: with the user's key, or with the password the tab logged in with
/// (handed over by the askpass helper, see [`side_environment`]), and nothing is ever asked.
pub fn side_options(endpoint: &Endpoint) -> Vec<String> {
    #[cfg(not(windows))]
    {
        let _ = endpoint;
        ["-S", &control_path(), "-o", "ControlMaster=no", "-o", FAILING_PROXY, "-o", "BatchMode=yes"].map(String::from).to_vec()
    }
    #[cfg(windows)]
    {
        let mut options = ["-o", "StrictHostKeyChecking=yes", "-o", "NumberOfPasswordPrompts=1", "-o", "ConnectTimeout=10"].map(String::from).to_vec();
        if session_password(endpoint).is_none() {
            options.extend(["-o", "BatchMode=yes"].map(String::from));
        }
        options
    }
}

/// Environment for a second channel's ssh: on Windows, the askpass helper with a fresh one-time token for the
/// tab's password (never the password itself), answering nothing else. Nothing elsewhere.
pub fn side_environment(endpoint: &Endpoint) -> Vec<(String, String)> {
    #[cfg(windows)]
    if let Some(password) = session_password(endpoint)
        && let Some(broker) = crate::askpass::Broker::shared()
    {
        let token = broker.issue(&password, Some(&password_logins(endpoint)));
        let mut env = broker.environment(&token);
        env.push((crate::askpass::ASK_ON_TERMINAL_VAR.into(), "no".into()));
        return env;
    }
    let _ = endpoint;
    Vec::new()
}

/// Passwords of the tabs' logins, kept in memory only while the tab is connected, for its second channels. Only
/// Windows needs them: elsewhere those channels ride the tab's own connection.
#[cfg(windows)]
static SESSION_PASSWORDS: std::sync::Mutex<Option<HashMap<Endpoint, String>>> = std::sync::Mutex::new(None);

/// Keeps the password `endpoint`'s tab logged in with, for its second channels (Windows only; a no-op elsewhere).
pub fn remember_session_password(endpoint: &Endpoint, password: &str) {
    #[cfg(windows)]
    if let Ok(mut passwords) = SESSION_PASSWORDS.lock() {
        passwords.get_or_insert_with(HashMap::new).insert(endpoint.clone(), password.to_string());
    }
    let _ = (endpoint, password);
}

/// Forgets `endpoint`'s password once its tab has disconnected.
pub fn forget_session_password(endpoint: &Endpoint) {
    #[cfg(windows)]
    if let Ok(mut passwords) = SESSION_PASSWORDS.lock()
        && let Some(passwords) = passwords.as_mut()
    {
        passwords.remove(endpoint);
    }
    let _ = endpoint;
}

#[cfg(windows)]
fn session_password(endpoint: &Endpoint) -> Option<String> {
    SESSION_PASSWORDS.lock().ok()?.as_ref()?.get(endpoint).cloned()
}

/// The command that opens an SFTP channel to the tab's host (see [`side_options`]).
pub fn sftp_command(endpoint: &Endpoint) -> Command {
    let mut command = Command::new(ssh_program());
    hidden(&mut command).args(sftp_args(endpoint)).envs(side_environment(endpoint));
    command
}

/// The arguments of [`sftp_command`].
pub fn sftp_args(endpoint: &Endpoint) -> Vec<String> {
    let mut options = side_options(endpoint);
    options.extend(["-T", "-s"].map(String::from));
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let mut args = endpoint.ssh_args(&options);
    args.push("sftp".into());
    args
}

/// Environment for children: the current one with `extra` laid over it.
pub fn environment_with(extra: &[(String, String)]) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.extend(extra.iter().cloned());
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn scratch() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("herbs-test-").tempdir_in("/tmp").unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn socket_paths_fit_unix_limits() {
        assert!(longest_socket_path(control_dir()) < 104);
        assert!(control_path().ends_with("/cm-%C"));
        assert!(is_private_dir(control_dir()));
    }

    #[cfg(windows)]
    #[test]
    fn the_private_folder_is_in_the_accounts_own_temp_folder() {
        let dir = control_dir();
        assert!(dir.starts_with(std::env::temp_dir()), "{dir:?}");
        assert!(is_private_dir(dir));
    }

    #[cfg(unix)]
    #[test]
    fn an_own_folder_is_neither_a_link_nor_open_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch();
        let folder = root.path().join("app");
        let mode = |m: u32| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(m)).unwrap();
        own_folder(&folder).unwrap();
        assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        mode(0o755);
        own_folder(&folder).unwrap();
        for open in [0o775, 0o757, 0o777] {
            mode(open);
            assert!(own_folder(&folder).is_err(), "{open:o}");
        }
        mode(0o700);
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        assert!(own_folder(&link).is_err());
        // Another account's folder.
        assert!(uid() == 0 || own_folder(Path::new("/usr")).is_err());
        std::fs::write(root.path().join("file"), "").unwrap();
        assert!(own_folder(&root.path().join("file")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn private_folder_refuses_a_symlink_planted_in_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let target = scratch();
        let base = format!("/tmp/herbs-trap-{}", random_hex(3));
        std::os::unix::fs::symlink(target.path(), &base).unwrap();
        let chosen = private_directory(&base);
        let _ = std::fs::remove_file(&base);
        let _ = std::fs::remove_dir(format!("{base}-1"));
        assert_eq!(chosen, PathBuf::from(format!("{base}-1")));
        let mode = std::fs::symlink_metadata(&chosen).map(|m| m.permissions().mode()).unwrap_or(0o700);
        assert_eq!(mode & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn private_folder_refuses_one_open_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let base = format!("/tmp/herbs-open-{}", random_hex(3));
        std::fs::create_dir(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
        let chosen = private_directory(&base);
        let _ = std::fs::remove_dir(&base);
        let _ = std::fs::remove_dir(format!("{base}-1"));
        assert_eq!(chosen, PathBuf::from(format!("{base}-1")));
    }

    #[test]
    fn ssh_arguments_share_the_tab_connection_and_let_callers_override() {
        let direct = Endpoint::new("h", 2222, "u");
        let args = direct.ssh_args(&["-o", FAILING_PROXY]);
        assert_eq!(&args[..2], ["-p", "2222"]);
        assert_eq!(args.last().unwrap(), "u@h");
        // Windows' ssh can't share a connection, so it gets no socket.
        assert_eq!(args.contains(&format!("ControlPath={}", control_path())), !cfg!(windows));
        assert_eq!(shell_quote("plain-word"), "plain-word");
        assert_eq!(shell_quote("it's here"), "'it'\\''s here'");
        assert_eq!(shell_quote(""), "''");
    }

    #[cfg(unix)]
    #[test]
    fn master_and_sftp_channel_options() {
        let endpoint = Endpoint::new("host", 22, "me");
        let master = master_args(&endpoint);
        assert_eq!(
            &master[..8],
            ["-o", "ControlMaster=auto", "-o", "ControlPersist=10", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=2"]
        );
        let sftp = sftp_args(&endpoint);
        let joined = sftp.join(" ");
        assert!(joined.contains(&format!("-S {} -o ControlMaster=no", control_path())));
        assert!(joined.contains("-o BatchMode=yes -T -s"));
        assert!(joined.ends_with("me@host sftp"));
        assert_eq!(ssh_program(), PathBuf::from("/usr/bin/ssh"));
    }

    /// Windows: the login keeps only the keepalive options, and a second channel logs in on its own, never asking:
    /// with the key (BatchMode) or, once the tab's password is known, with that through the helper.
    #[cfg(windows)]
    #[test]
    fn master_and_sftp_channel_options() {
        let endpoint = Endpoint::new("win-options-host", 22, "me");
        let master = master_args(&endpoint);
        assert_eq!(&master[..4], ["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=2"]);
        assert!(!master.iter().any(|a| a.starts_with("ControlMaster") || a.starts_with("ControlPath")), "{master:?}");
        let joined = sftp_args(&endpoint).join(" ");
        assert!(joined.contains("-o StrictHostKeyChecking=yes -o NumberOfPasswordPrompts=1 -o ConnectTimeout=10 -o BatchMode=yes -T -s"), "{joined}");
        assert!(joined.ends_with("me@win-options-host sftp"), "{joined}");
        assert!(side_environment(&endpoint).is_empty());

        remember_session_password(&endpoint, "test-password");
        let with_password = sftp_args(&endpoint).join(" ");
        forget_session_password(&endpoint);
        assert!(!with_password.contains("BatchMode"), "{with_password}");
        assert!(sftp_args(&endpoint).join(" ").contains("BatchMode=yes"));
        assert!(ssh_program().ends_with("System32\\OpenSSH\\ssh.exe"), "{:?}", ssh_program());
    }

    #[test]
    fn labels_and_details_never_show_a_typed_password() {
        let endpoint = Endpoint::new("192.0.2.10", 22, "admin:asdf");
        assert_eq!(endpoint.label(), "admin@192.0.2.10");
        let details = endpoint.details();
        assert_eq!((details.user.as_str(), details.route), ("admin", Route::Direct));
    }

    #[test]
    fn ssh_g_output_resolves_aliases() {
        let resolved = parse_ssh_g("user ops\nhostname 10.0.0.5\nport 2200\nidentityfile ~/.ssh/id\n");
        assert_eq!(resolved, Resolved { user: Some("ops".into()), hostname: Some("10.0.0.5".into()), port: Some(2200) });
        let endpoint = Endpoint::new("box", 22, "me:pw");
        assert_eq!(password_logins_from(&endpoint, Some(&resolved)), ["me@box", "ops@10.0.0.5"]);
        assert_eq!(password_logins_from(&endpoint, None), ["me@box"]);
    }

    #[test]
    fn real_ssh_g_resolves_without_connecting() {
        let resolved = resolve(&Endpoint::new("127.0.0.1", 2201, "nobody")).unwrap();
        assert_eq!(resolved.hostname.as_deref(), Some("127.0.0.1"));
        assert_eq!(resolved.port, Some(2201));
        assert_eq!(resolved.user.as_deref(), Some("nobody"));
        // No master is running for this made-up destination.
        assert!(!is_connected(&Endpoint::new("127.0.0.1", 1, "nobody")));
    }

    #[cfg(unix)]
    #[test]
    fn launcher_keeps_tokens_off_screen_and_deletes_itself() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch();
        let env = vec![("HERBSTERMINAL_SECRET_TOKEN".to_string(), "abc123".to_string())];
        let args: Vec<String> = ["-p", "22", "me@host"].iter().map(|s| s.to_string()).collect();
        let path = write_launcher("me@host", &env, &args, dir.path()).unwrap();
        let script = std::fs::read_to_string(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(script.contains("export HERBSTERMINAL_SECRET_TOKEN=abc123"));
        assert!(script.contains("exec /usr/bin/ssh -p 22 me@host"));
        assert!(script.contains("rm -f -- \"$0\""));
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("c-"));
        assert_eq!(launcher_line(Path::new("/tmp/herbs-1/c-ab")), "\u{15} /tmp/herbs-1/c-ab\n");

        // Run it with a stand-in for ssh: it erases the typed line, deletes itself and says where it goes.
        std::fs::write(&path, script.replace("exec /usr/bin/ssh", "echo ran")).unwrap();
        let out = Command::new("/bin/sh").arg(&path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.starts_with("\u{1b}[1A\r\u{1b}[2K"), "{text:?}");
        assert!(text.contains("Connecting to me@host…\nran -p 22 me@host"), "{text:?}");
        assert!(!path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn launcher_keeps_tokens_off_screen_and_deletes_itself() {
        let dir = tempfile::tempdir().unwrap();
        let env = vec![("HERBSTERMINAL_SECRET_TOKEN".to_string(), "abc%123".to_string())];
        let args: Vec<String> = ["-p", "22", "-o", "ProxyCommand=a b", "me@host"].iter().map(|s| s.to_string()).collect();
        let path = write_launcher("me@host", &env, &args, dir.path()).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("c-") && name.ends_with(".cmd"), "{name}");
        let script = std::fs::read_to_string(&path).unwrap();
        assert!(script.contains("set \"HERBSTERMINAL_SECRET_TOKEN=abc%%123\""), "{script}");
        assert!(script.contains(&format!("\"{}\" -p 22 -o \"ProxyCommand=a b\" me@host", ssh_program().display())), "{script}");
        assert!(script.contains("del \"%~f0\""), "{script}");
        assert_eq!(launcher_line(Path::new("C:\\t\\c-ab.cmd")), "\u{1b}cmd /d /c \"C:\\t\\c-ab.cmd\"\r");

        // Run it with a stand-in for ssh: it says where it goes, runs, and deletes itself.
        let stand_in = script.replace(&format!("\"{}\"", ssh_program().display()), "echo ran");
        std::fs::write(&path, stand_in).unwrap();
        let out = Command::new("cmd.exe").args(["/d", "/c"]).arg(&path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("Connecting to me@host...") && text.contains("ran -p 22"), "{text:?}");
        assert!(!path.exists());
    }

    #[test]
    fn the_windows_launcher_echoes_every_character_as_text() {
        assert_eq!(cmd_echo("me@host"), "me@host");
        assert_eq!(cmd_echo("DOMAIN\\me@host"), "DOMAIN\\me@host");
        assert_eq!(cmd_echo("a&b|c<d>e^f(g)\"h\"!%i%\r\nj"), "a^&b^|c^<d^>e^^f^(g^)^\"h^\"^!%%i%%  j");
    }

    #[cfg(windows)]
    #[test]
    fn waits_never_last_past_their_limit() {
        use std::os::windows::process::CommandExt;
        let mut child = Command::new("cmd.exe").raw_arg("/d /c ping -n 6 127.0.0.1 >nul").spawn().unwrap();
        let started = Instant::now();
        assert_eq!(wait_with_timeout(&mut child, Duration::from_millis(200)), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = child.kill();
        let mut quick = Command::new("cmd.exe");
        quick.raw_arg("/d /v:on /c \"set /p x=&echo got !x!&exit 3\"");
        let (code, out) = output_with_timeout(quick, Some(b"one\r\n"), Duration::from_secs(5)).unwrap();
        assert_eq!((code, out.as_slice()), (Some(3), b"got one\r\n".as_slice()));
    }

    #[cfg(unix)]
    #[test]
    fn waits_never_last_past_their_limit() {
        let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let started = Instant::now();
        assert_eq!(wait_with_timeout(&mut child, Duration::from_millis(200)), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        let mut quick = Command::new("/bin/sh");
        quick.args(["-c", "read x; echo got $x; exit 3"]);
        let (code, out) = output_with_timeout(quick, Some(b"one\n"), Duration::from_secs(5)).unwrap();
        assert_eq!((code, out.as_slice()), (Some(3), b"got one\n".as_slice()));
    }
}
