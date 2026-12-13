//! Hands a saved password to ssh once, so it never appears in a command line, the
//! shell history or the terminal.
//!
//! ssh runs the app's own executable as `SSH_ASKPASS`, switched into helper mode by `HERBSTERMINAL_HELPER` (see
//! [`helper_main`]); the helper trades a one-time token for the secret over a private Unix socket in the private
//! folder. Any other prompt (host key, one-time code, a retry after a wrong password) is asked on the terminal.
//!
//! On Windows the broker listens on a loopback port instead (the token is what proves the helper is ours), and
//! questions are asked on the console ssh runs in.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Selects helper mode; its value is the mode.
pub const HELPER_VAR: &str = "HERBSTERMINAL_HELPER";
/// The broker's socket.
pub const SOCKET_VAR: &str = "HERBSTERMINAL_SECRET_SOCKET";
/// The one-time token.
pub const TOKEN_VAR: &str = "HERBSTERMINAL_SECRET_TOKEN";
/// "no": answer only saved passwords, never ask on the terminal (a helper that can't own the terminal).
pub const ASK_ON_TERMINAL_VAR: &str = "HERBSTERMINAL_ASK_ON_TERMINAL";

/// How long an issued token stays valid.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(300);
/// How long a client that connects may take to send its request.
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);

/// A secret and, for a password, the `user@host` names whose password prompt may receive it.
struct Grant {
    secret: String,
    logins: Option<Vec<String>>,
    issued: Instant,
}

type Grants = Arc<Mutex<HashMap<String, Grant>>>;

/// The app side: a Unix socket that answers one-time tokens.
pub struct Broker {
    socket_path: PathBuf,
    helper_path: PathBuf,
    grants: Grants,
    #[cfg(unix)]
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Broker {
    /// The app's broker, in the private socket folder, with this executable as the helper. None when it couldn't
    /// start (then saved passwords are asked on the terminal).
    pub fn shared() -> Option<&'static Broker> {
        static SHARED: OnceLock<Option<Broker>> = OnceLock::new();
        SHARED
            .get_or_init(|| {
                let helper = crate::host::helper_program(std::env::current_exe().ok()?, crate::ssh::control_dir());
                Broker::start(crate::ssh::control_dir(), helper).ok()
            })
            .as_ref()
    }

    /// The socket path ssh's helper connects to.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// The program ssh runs as `SSH_ASKPASS`.
    pub fn helper_path(&self) -> &Path {
        &self.helper_path
    }

    /// A one-time token the helper can exchange for `secret`; it expires after five minutes. With `logins`
    /// (`user@host` forms), only a password prompt for one of them gets it: a ProxyJump host asking first is asked
    /// on the terminal instead, and the token waits for the intended host.
    pub fn issue(&self, secret: &str, logins: Option<&[String]>) -> String {
        let token = crate::ssh::random_hex(24);
        let grant = Grant {
            secret: secret.to_string(),
            logins: logins.map(|l| l.iter().map(|s| s.to_lowercase()).collect()),
            issued: Instant::now(),
        };
        if let Ok(mut grants) = self.grants.lock() {
            grants.retain(|_, g| g.issued.elapsed() < TOKEN_LIFETIME);
            grants.insert(token.clone(), grant);
        }
        token
    }

    /// Environment that makes ssh ask this broker for the password. It holds the token, never the secret.
    pub fn environment(&self, token: &str) -> Vec<(String, String)> {
        vec![
            ("SSH_ASKPASS".into(), self.helper_path.to_string_lossy().into_owned()),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            (HELPER_VAR.into(), "askpass".into()),
            (SOCKET_VAR.into(), self.socket_path.to_string_lossy().into_owned()),
            (TOKEN_VAR.into(), token.into()),
        ]
    }

    /// Answers one request: the secret when `token` is live and, for a password with logins, `prompt` asks for one
    /// of them. The token is used up only when it is answered.
    fn answer(grants: &Grants, token: &str, prompt: &str) -> Option<String> {
        let mut grants = grants.lock().ok()?;
        let grant = grants.get(token)?;
        if grant.issued.elapsed() >= TOKEN_LIFETIME {
            grants.remove(token);
            return None;
        }
        if let Some(logins) = &grant.logins
            && !logins.iter().any(|login| is_password_prompt(prompt, login))
        {
            return None;
        }
        grants.remove(token).map(|g| g.secret)
    }
}

/// Whether `prompt` asks for `login`'s password. ssh words it "user@host's password:" for password authentication
/// and "(user@host) Password:" for keyboard-interactive, which most PAM servers use. Only the start counts: what follows
/// "(user@host) " is the server's own text, so a jump host could put another login's prompt there.
pub fn is_password_prompt(prompt: &str, login: &str) -> bool {
    let prompt = prompt.to_lowercase();
    let login = login.to_lowercase();
    prompt.starts_with(&format!("{login}'s password")) || prompt.starts_with(&format!("({login}) password"))
}

/// Whether a prompt asks for something secret, so the terminal hides what's typed.
pub fn is_secret_prompt(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    ["password", "passphrase", "code", "pin", "otp", "token"].iter().any(|w| lower.contains(w))
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, Ordering};

    impl Broker {
        /// Starts a broker whose socket lives in `directory` (`askpass-<pid>.sock`, mode 0600), answering on a
        /// background thread. Stale files of earlier runs are removed first.
        pub fn start(directory: &Path, helper_path: PathBuf) -> io::Result<Broker> {
            let socket_path = directory.join(format!("askpass-{}.sock", std::process::id()));
            if socket_path.as_os_str().len() >= 104 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "The app's path is too long for the password helper. Move the app to a shorter path."));
            }
            remove_stale_files(directory);
            let _ = std::fs::remove_file(&socket_path);
            let listener = UnixListener::bind(&socket_path)
                .map_err(|e| io::Error::new(e.kind(), "The password helper can't start."))?;
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
            }
            let grants: Grants = Arc::default();
            let stop = Arc::new(AtomicBool::new(false));
            let (serve_grants, serve_stop) = (grants.clone(), stop.clone());
            std::thread::Builder::new()
                .name("askpass-broker".into())
                .spawn(move || serve(listener, serve_grants, serve_stop))?;
            Ok(Broker { socket_path, helper_path, grants, stop })
        }
    }

    impl Drop for Broker {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            // Wakes the accept so the thread sees the flag.
            let _ = UnixStream::connect(&self.socket_path);
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    /// Sockets of app processes that are gone, launchers older than a minute, and the old shell helper.
    fn remove_stale_files(directory: &Path) {
        let Ok(entries) = std::fs::read_dir(directory) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if let Some(pid) = name.strip_prefix("askpass-").and_then(|n| n.strip_suffix(".sock")) {
                if let Ok(pid) = pid.parse::<i32>()
                    && pid != std::process::id() as i32
                    && !process_exists(pid)
                {
                    let _ = std::fs::remove_file(&path);
                }
            } else if name == "askpass.sh" {
                let _ = std::fs::remove_file(&path);
            } else if name.starts_with("c-") {
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(60));
                if old {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    fn process_exists(pid: i32) -> bool {
        // SAFETY: kill with signal 0 only checks whether the process exists; no memory is involved.
        let result = unsafe { libc::kill(pid, 0) };
        result == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn serve(listener: UnixListener, grants: Grants, stop: Arc<AtomicBool>) {
        for client in listener.incoming() {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match client {
                Ok(client) => answer(client, &grants),
                // A broken listener must not spin a core.
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// The account id of the process at the other end of `stream`.
    pub(super) fn peer_uid(stream: &UnixStream) -> Option<u32> {
        use std::os::fd::AsRawFd;
        let fd = stream.as_raw_fd();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
        {
            let mut uid: libc::uid_t = 0;
            let mut gid: libc::gid_t = 0;
            // SAFETY: fd is a connected Unix socket we own for the duration of the call; uid and gid are valid
            // out-pointers to stack variables.
            let result = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
            (result == 0).then_some(uid)
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let mut credentials = libc::ucred { pid: 0, uid: 0, gid: 0 };
            let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            // SAFETY: fd is a connected Unix socket; credentials and length point to stack memory of the size
            // SO_PEERCRED writes.
            let result = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut credentials as *mut libc::ucred).cast(),
                    &mut length,
                )
            };
            (result == 0).then_some(credentials.uid)
        }
    }

    /// One request: "token\nprompt\n". Only this account's processes are answered, and a client that connects and
    /// sends nothing is dropped after two seconds instead of holding up every later login.
    fn answer(mut client: UnixStream, grants: &Grants) {
        if peer_uid(&client) != Some(crate::ssh::uid()) {
            return;
        }
        let deadline = Instant::now() + CLIENT_TIMEOUT;
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        while request.len() < 4096 && request.iter().filter(|&&b| b == b'\n').count() < 2 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || client.set_read_timeout(Some(left)).is_err() {
                break;
            }
            match client.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => request.extend_from_slice(&buffer[..count]),
            }
        }
        let text = String::from_utf8_lossy(&request);
        let mut lines = text.split('\n');
        let token = lines.next().unwrap_or("").trim();
        if token.is_empty() {
            return;
        }
        let prompt = lines.next().unwrap_or("").to_lowercase();
        if let Some(secret) = Broker::answer(grants, token, &prompt) {
            let _ = client.set_write_timeout(Some(CLIENT_TIMEOUT));
            let _ = client.write_all(format!("{secret}\n").as_bytes());
        }
    }

    /// The helper side: exchanges `token` for its secret, or None if it was used up, expired, or meant for another
    /// host's `prompt`.
    pub fn redeem(token: &str, socket: &Path, prompt: &str) -> Option<String> {
        let mut stream = UnixStream::connect(socket).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        stream.set_write_timeout(Some(Duration::from_secs(10))).ok()?;
        stream.write_all(format!("{token}\n{}\n", prompt.replace('\n', " ")).as_bytes()).ok()?;
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        if reply.is_empty() {
            return None;
        }
        let mut text = String::from_utf8_lossy(&reply).into_owned();
        if text.ends_with('\n') {
            text.pop();
        }
        Some(text)
    }

    /// Asks on the controlling terminal, hiding the answer for a secret; None when there is no terminal.
    pub fn ask_on_terminal(prompt: &str, secret: bool) -> Option<String> {
        use std::os::fd::AsRawFd;
        let mut tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
        let _ = tty.write_all(prompt.as_bytes());
        let fd = tty.as_raw_fd();
        // SAFETY: termios is plain data; zeroed is a valid value that tcgetattr overwrites.
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: fd is the open terminal; original is a valid out-pointer.
        let can_hide = secret && unsafe { libc::tcgetattr(fd, &mut original) } == 0;
        if can_hide {
            let mut hidden = original;
            hidden.c_lflag &= !libc::ECHO;
            // SAFETY: fd is the open terminal; hidden is a valid termios.
            unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &hidden) };
        }
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while let Ok(1) = tty.read(&mut byte) {
            if byte[0] == b'\n' || byte[0] == b'\r' {
                break;
            }
            line.push(byte[0]);
        }
        if can_hide {
            // SAFETY: as above, restoring the settings read earlier.
            unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &original) };
            let _ = tty.write_all(b"\n");
        }
        Some(String::from_utf8_lossy(&line).into_owned())
    }
}

#[cfg(unix)]
pub use unix::{ask_on_terminal, redeem};

#[cfg(windows)]
mod windows {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    impl Broker {
        /// Listens on a loopback port that only this computer can reach. Its address takes the socket path's place
        /// in the helper's environment; only a live one-time token gets an answer.
        pub fn start(_directory: &Path, helper_path: PathBuf) -> io::Result<Broker> {
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            let socket_path = PathBuf::from(listener.local_addr()?.to_string());
            let grants: Grants = Arc::default();
            let served = grants.clone();
            std::thread::Builder::new().name("askpass-broker".into()).spawn(move || {
                for client in listener.incoming() {
                    match client {
                        Ok(client) => answer(client, &served),
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
            })?;
            Ok(Broker { socket_path, helper_path, grants })
        }
    }

    /// One request: "token\nprompt\n". A client that connects and sends nothing is dropped after two seconds.
    fn answer(mut client: TcpStream, grants: &Grants) {
        let deadline = Instant::now() + CLIENT_TIMEOUT;
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        while request.len() < 4096 && request.iter().filter(|&&b| b == b'\n').count() < 2 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || client.set_read_timeout(Some(left)).is_err() {
                break;
            }
            match client.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => request.extend_from_slice(&buffer[..count]),
            }
        }
        let text = String::from_utf8_lossy(&request);
        let mut lines = text.split('\n');
        let token = lines.next().unwrap_or("").trim();
        if token.is_empty() {
            return;
        }
        let prompt = lines.next().unwrap_or("").to_lowercase();
        if let Some(secret) = Broker::answer(grants, token, &prompt) {
            let _ = client.set_write_timeout(Some(CLIENT_TIMEOUT));
            let _ = client.write_all(format!("{secret}\n").as_bytes());
        }
    }

    /// The helper side: exchanges `token` for its secret at the broker's address.
    pub fn redeem(token: &str, socket: &Path, prompt: &str) -> Option<String> {
        let address: std::net::SocketAddr = socket.to_str()?.parse().ok()?;
        if !address.ip().is_loopback() {
            return None;
        }
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        stream.set_write_timeout(Some(Duration::from_secs(10))).ok()?;
        stream.write_all(format!("{token}\n{}\n", prompt.replace('\n', " ")).as_bytes()).ok()?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        if reply.is_empty() {
            return None;
        }
        let mut text = String::from_utf8_lossy(&reply).into_owned();
        if text.ends_with('\n') {
            text.pop();
        }
        Some(text)
    }

    /// Asks on the console ssh runs in (the app is a windowed program, so the helper first joins its parent's
    /// console), hiding the answer for a secret; None when there is no console.
    pub fn ask_on_terminal(prompt: &str, secret: bool) -> Option<String> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, ENABLE_ECHO_INPUT, GetConsoleMode, SetConsoleMode,
        };
        // SAFETY: joins the parent's console; fails harmlessly when there is none or one is already attached.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        let mut output = std::fs::OpenOptions::new().write(true).open("CONOUT$").ok()?;
        let mut input = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$").ok()?;
        let _ = output.write_all(prompt.as_bytes());
        let handle = input.as_raw_handle();
        let mut original = 0u32;
        // SAFETY: handle is the open console input; original is a valid out-pointer.
        let can_hide = secret && unsafe { GetConsoleMode(handle, &mut original) } != 0;
        if can_hide {
            // SAFETY: as above; turns echo off for the answer.
            unsafe { SetConsoleMode(handle, original & !ENABLE_ECHO_INPUT) };
        }
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while let Ok(1) = input.read(&mut byte) {
            if byte[0] == b'\n' || byte[0] == b'\r' {
                break;
            }
            line.push(byte[0]);
        }
        if can_hide {
            // SAFETY: restores the mode read earlier.
            unsafe { SetConsoleMode(handle, original) };
            let _ = output.write_all(b"\r\n");
        }
        Some(String::from_utf8_lossy(&line).into_owned())
    }
}

#[cfg(windows)]
pub use windows::{ask_on_terminal, redeem};

/// The saved password for ssh's first password prompt; everything else goes to `terminal`.
pub fn askpass(prompt: &str, token: &str, socket: &Path, terminal: impl FnOnce(&str, bool) -> Option<String>) -> Option<String> {
    if prompt.to_lowercase().contains("password")
        && !token.is_empty()
        && let Some(secret) = redeem(token, socket, prompt)
    {
        return Some(secret);
    }
    terminal(prompt, is_secret_prompt(prompt))
}

/// Helper mode, for the app's `main` to call first thing: `Some(exit status)` when ssh started this process as its
/// askpass helper (`HERBSTERMINAL_HELPER` set), None when it is the app itself.
pub fn helper_main() -> Option<i32> {
    let env: HashMap<String, String> = std::env::vars().collect();
    let args: Vec<String> = std::env::args().collect();
    run_helper_mode(&env, &args, |answer| {
        use std::io::Write;
        let mut out = std::io::stdout();
        let _ = out.write_all(format!("{answer}\n").as_bytes());
        let _ = out.flush();
    })
}

/// [`helper_main`] with its inputs given: `print` writes the answer ssh reads.
pub fn run_helper_mode(
    env: &HashMap<String, String>,
    args: &[String],
    print: impl FnOnce(&str),
) -> Option<i32> {
    let mode = env.get(HELPER_VAR)?;
    let token = env.get(TOKEN_VAR).map(String::as_str).unwrap_or("");
    let socket = PathBuf::from(env.get(SOCKET_VAR).map(String::as_str).unwrap_or(""));
    match mode.as_str() {
        "askpass" => {
            let prompt = args.get(1).map(String::as_str).unwrap_or("Password: ");
            let on_terminal = env.get(ASK_ON_TERMINAL_VAR).is_none_or(|v| v != "no");
            let answer = askpass(prompt, token, &socket, |prompt, secret| {
                if on_terminal { ask_on_terminal(prompt, secret) } else { None }
            });
            match answer {
                Some(answer) => {
                    print(&answer);
                    Some(0)
                }
                None => Some(1),
            }
        }
        _ => Some(2),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn broker() -> (tempfile::TempDir, Broker) {
        let dir = tempfile::Builder::new().prefix("herbs-ask-").tempdir_in("/tmp").unwrap();
        let broker = Broker::start(dir.path(), PathBuf::from("/Applications/Herb's Terminal.app/Contents/MacOS/HerbsTerminal")).unwrap();
        (dir, broker)
    }

    fn env_map(pairs: Vec<(String, String)>) -> HashMap<String, String> {
        pairs.into_iter().collect()
    }

    #[test]
    fn hands_over_the_password_once_and_never_for_other_prompts() {
        let (_dir, broker) = broker();
        let secret = "p@ss, \"word\" 'x'";
        let env = env_map(broker.environment(&broker.issue(secret, None)));
        assert_eq!(env["SSH_ASKPASS"], "/Applications/Herb's Terminal.app/Contents/MacOS/HerbsTerminal");
        assert_eq!(env[HELPER_VAR], "askpass");
        assert_eq!(env["SSH_ASKPASS_REQUIRE"], "force");
        assert!(!env.values().any(|v| v.contains(secret)));
        let (token, socket) = (env[TOKEN_VAR].clone(), PathBuf::from(&env[SOCKET_VAR]));
        assert_eq!(token.len(), 48);

        let mut asked = Vec::new();
        assert_eq!(askpass("me@host's password: ", &token, &socket, |p, _| { asked.push(p.to_string()); None }).as_deref(), Some(secret));
        // Single use: a retry after a wrong password is asked on the terminal instead.
        assert_eq!(askpass("me@host's password: ", &token, &socket, |p, _| { asked.push(p.to_string()); None }), None);
        // A host-key question never receives the saved password.
        let fresh = broker.issue("secret", None);
        let question = "Are you sure you want to continue connecting (yes/no)? ";
        assert_eq!(askpass(question, &fresh, &socket, |p, s| { asked.push(format!("{p}{s}")); None }), None);
        assert_eq!(asked.len(), 2);
        assert!(asked[1].ends_with("false"));
        assert_eq!(redeem(&fresh, &socket, "").as_deref(), Some("secret"));
        assert!(is_secret_prompt("Verification code: ") && !is_secret_prompt("(yes/no)? "));
        assert_eq!(redeem("not-a-token", &socket, "x's password:"), None);
    }

    #[test]
    fn answers_only_the_saved_logins_own_password_prompt() {
        let (_dir, broker) = broker();
        let logins = vec!["Me@Box".to_string(), "ops@10.0.0.5".to_string()];
        let token = broker.issue("pw", Some(&logins));
        let socket = broker.socket_path().to_path_buf();
        // A ProxyJump host asking first gets nothing, and the token waits for the intended host.
        assert_eq!(redeem(&token, &socket, "jump@bastion's password: "), None);
        assert_eq!(redeem(&token, &socket, "(ops@10.0.0.5) Password: ").as_deref(), Some("pw"));
        let token = broker.issue("pw", Some(&logins));
        assert_eq!(redeem(&token, &socket, "me@box's password: ").as_deref(), Some("pw"));
        assert!(is_password_prompt("(me@box) Password:", "me@box"));
        assert!(!is_password_prompt("Password:", "me@box"));
        assert!(!is_password_prompt("(me@jump) (me@target) password:", "me@target"));
        assert!(!is_password_prompt("(me@jump) me@target's password:", "me@target"));
        assert!(!is_password_prompt("not-me@box's password:", "me@box"));
    }

    #[test]
    fn a_silent_client_is_dropped_after_two_seconds() {
        let (_dir, broker) = broker();
        let socket = broker.socket_path().to_path_buf();
        let token = broker.issue("pw", None);
        let started = Instant::now();
        let mut silent = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        silent.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buffer = [0u8; 8];
        // The broker hangs up on it (EOF) within about two seconds and answers nothing.
        assert_eq!(silent.read(&mut buffer).unwrap_or(0), 0);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(1500) && waited < Duration::from_secs(4), "{waited:?}");
        // The next login is answered at once.
        assert_eq!(redeem(&token, &socket, "").as_deref(), Some("pw"));
        let _ = silent.write_all(b"late\n");
    }

    #[test]
    fn socket_is_private_and_removed_with_the_broker() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, broker) = broker();
        let path = broker.socket_path().to_path_buf();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let peer = std::os::unix::net::UnixStream::connect(&path).unwrap();
        assert_eq!(unix::peer_uid(&peer), Some(crate::ssh::uid()));
        drop(peer);
        drop(broker);
        assert!(!path.exists());
        // A stale socket of a process that's gone is cleaned up by the next broker.
        let stale = dir.path().join("askpass-999999.sock");
        std::fs::write(&stale, b"").unwrap();
        let again = Broker::start(dir.path(), PathBuf::from("/bin/true")).unwrap();
        assert!(!stale.exists());
        drop(again);
    }

    #[test]
    fn helper_mode_is_chosen_by_the_environment() {
        let (_dir, broker) = broker();
        assert_eq!(run_helper_mode(&HashMap::new(), &["Herb's Terminal".into()], |_| {}), None);
        let mut env = env_map(broker.environment(&broker.issue("s3cret", Some(&["me@h".to_string()]))));
        env.insert(ASK_ON_TERMINAL_VAR.into(), "no".into());
        let mut printed = String::new();
        let args = vec!["helper".to_string(), "me@h's password: ".to_string()];
        assert_eq!(run_helper_mode(&env, &args, |a| printed = a.to_string()), Some(0));
        assert_eq!(printed, "s3cret");
        // Used up: the second time it has nothing to say and fails, as ssh expects.
        assert_eq!(run_helper_mode(&env, &args, |_| {}), Some(1));
        env.insert(HELPER_VAR.into(), "unknown".into());
        assert_eq!(run_helper_mode(&env, &args, |_| {}), Some(2));
    }
}
