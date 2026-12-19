//! One terminal session: a shell in a pseudo-terminal, alacritty's terminal grid, and our own reader thread.
//!
//! The reader feeds the grid and also watches for the OSC reports our shell integration and the shells send
//! (OSC 7 for the current folder, and the integration's own codes), which the grid itself ignores.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config as TermConfig, Term, test::TermSize};
use alacritty_terminal::tty::{self, Options as PtyOptions, Shell};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor};

/// What a session tells the window.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// The program set the window title (OSC 0/2).
    Title(String),
    ResetTitle,
    /// An OSC the grid doesn't handle: (code, payload). OSC 7 is the folder, others come from the shell integration.
    Osc(String, String),
    Bell,
    /// Text a program asked to put on the clipboard (OSC 52).
    ClipboardStore(String),
    /// The shell ended.
    Exited,
}

/// Forwards the grid's events: replies go straight back to the program, the rest to the window.
#[derive(Clone)]
pub struct Listener {
    writer: Input,
    events: Sender<SessionEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    size: Arc<parking_lot::Mutex<WindowSize>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let forwarded = match event {
            TermEvent::Title(title) => Some(SessionEvent::Title(title)),
            TermEvent::ResetTitle => Some(SessionEvent::ResetTitle),
            TermEvent::Bell => Some(SessionEvent::Bell),
            TermEvent::ClipboardStore(_, text) => Some(SessionEvent::ClipboardStore(text)),
            TermEvent::PtyWrite(text) => {
                // The emulator's own replies (cursor position, device attributes) go only to this terminal.
                write_all(&self.writer, text.as_bytes());
                None
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let reply = format(*self.size.lock());
                write_all(&self.writer, reply.as_bytes());
                None
            }
            TermEvent::ChildExit(_) | TermEvent::Exit => Some(SessionEvent::Exited),
            _ => None,
        };
        if let Some(event) = forwarded {
            let _ = self.events.send(event);
        }
        (self.wake)();
    }
}

/// Where typed bytes go: the program's end of the terminal, until the session closes.
type Input = Arc<parking_lot::Mutex<Option<Box<dyn Write + Send>>>>;

/// Writes all of `bytes`, waiting while the terminal's buffer is full (for at most two seconds).
fn write_all(writer: &parking_lot::Mutex<Option<Box<dyn Write + Send>>>, bytes: &[u8]) {
    if let Some(file) = writer.lock().as_mut() {
        let mut rest = bytes;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !rest.is_empty() && std::time::Instant::now() < deadline {
            match file.write(rest) {
                Ok(0) => std::thread::sleep(std::time::Duration::from_millis(2)),
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    }
}

/// The Windows console's output, read the way a pipe is: waits for text, and ends once the shell has exited and
/// everything it printed has been read. The console itself belongs to the session; this only borrows it.
#[cfg(windows)]
struct ConsoleOutput {
    pty: std::sync::Weak<parking_lot::Mutex<tty::Pty>>,
    exited: bool,
    /// The shell's exit code once the console says it has ended.
    code: Arc<parking_lot::Mutex<Option<i32>>>,
}

#[cfg(windows)]
impl Read for ConsoleOutput {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use alacritty_terminal::tty::{EventedPty, EventedReadWrite};
        loop {
            let Some(pty) = self.pty.upgrade() else { return Ok(0) };
            {
                let mut pty = pty.lock();
                let n = pty.reader().read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                if self.exited {
                    return Ok(0);
                }
                if let Some(tty::ChildEvent::Exited(status)) = pty.next_child_event() {
                    self.exited = true;
                    *self.code.lock() = status.and_then(|s| s.code());
                }
            }
            if !self.exited {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

/// The Windows console's input.
#[cfg(windows)]
struct ConsoleInput(std::sync::Weak<parking_lot::Mutex<tty::Pty>>);

#[cfg(windows)]
impl Write for ConsoleInput {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use alacritty_terminal::tty::EventedReadWrite;
        match self.0.upgrade() {
            Some(pty) => pty.lock().writer().write(buf),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// How to start the shell.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    pub program: Option<String>,
    pub args: Vec<String>,
    pub directory: Option<PathBuf>,
    pub env: HashMap<String, String>,
    pub columns: u16,
    pub rows: u16,
    pub scrollback: usize,
    /// Session restore's text, shown above the new shell's prompt (see `termview::restorable`).
    pub restored: Option<Vec<u8>>,
    /// The pane's id for session restore.
    pub keep: String,
}

/// What ends a word for a double-click, as in Ptyxis (VTE): letters, digits and `- # % & + , . / = ? @ \ _ ~`
/// belong to a word, so a path, a URL or `a,b` selects whole; spaces, quotes, brackets, `: ; | $ ! * ^` and the
/// like end it.
pub const WORD_BREAKS: &str = " \t!\"$'()*:;<>[]^`{|}│“”‘’«»";

pub struct Session {
    pub term: Arc<FairMutex<Term<Listener>>>,
    writer: Input,
    pub events: Receiver<SessionEvent>,
    pub exited: Arc<AtomicBool>,
    pty: Option<Arc<parking_lot::Mutex<tty::Pty>>>,
    size: Arc<parking_lot::Mutex<WindowSize>>,
    pub child_pid: u32,
    /// The shell's exit code, once it's known.
    exit_code: Arc<parking_lot::Mutex<Option<i32>>>,
    /// In the Flatpak, where the shell on the host writes its own process id (see [`Session::shell_pid`]).
    host_pid: Option<HostPid>,
    /// Everything the program printed, kept for the test bridge's text reads and Export Text As.
    pub columns: u16,
    pub rows: u16,
    /// How the shell quotes words, for dropped paths and Paste Escaped Text: POSIX or fish on the Mac and Linux; on
    /// Windows, the kind of the shell started (PowerShell or Command Prompt).
    pub shell: ht_core::quote::Shell,
    /// Read-Only: nothing the person types, pastes, drops or clicks reaches the program.
    pub read_only: bool,
    /// Keeps what is sent, while a macro is being recorded here.
    pub recorder: parking_lot::Mutex<Option<ht_core::macros::Recorder>>,
    /// Session restore's text while it waits to be put in the scrollback (Windows, see `restore_when_settled`).
    pub restoring: Option<Vec<u8>>,
    started: std::time::Instant,
}

impl Session {
    pub fn start(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Session> {
        let shell = match &launch.program {
            Some(program) if cfg!(windows) => ht_core::quote::Shell::from_command_line(&format!("\"{program}\"")),
            Some(program) => ht_core::quote::Shell::from_unix_program(program),
            None => ht_core::quote::Shell::Posix,
        };
        let columns = launch.columns.max(2);
        let rows = launch.rows.max(1);
        let window_size = WindowSize { num_lines: rows, num_cols: columns, cell_width: 8, cell_height: 16 };
        let mut env = launch.env.clone();
        env.entry("TERM".into()).or_insert_with(|| "xterm-256color".into());
        env.entry("COLORTERM".into()).or_insert_with(|| "truecolor".into());
        env.entry("TERM_PROGRAM".into()).or_insert_with(|| "HerbsTerminal".into());
        let (shell_command, working_directory, host_pid) = match (&launch.program, ht_core::host::in_flatpak()) {
            (Some(program), true) => {
                let (command, pid) = on_host(program, &launch, &mut env);
                (Some(command), None, Some(pid))
            }
            (program, _) => (program.clone().map(|p| Shell::new(p, launch.args.clone())), launch.directory.clone(), None),
        };
        let options = PtyOptions {
            shell: shell_command,
            working_directory,
            drain_on_exit: true,
            env,
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, window_size, 0)?;
        // The reader thread owns its own copy of the descriptor, so the one it waits on stays open while it runs.
        #[cfg(unix)]
        let (child_pid, reader, reader_fd, input): (u32, Box<dyn Read + Send>, Option<i32>, Box<dyn Write + Send>) = {
            use std::os::fd::AsRawFd;
            let reader = pty.file().try_clone()?;
            let fd = reader.as_raw_fd();
            (pty.child().id(), Box::new(reader), Some(fd), Box::new(pty.file().try_clone()?))
        };
        #[cfg(not(unix))]
        let reader_fd: Option<i32> = None;
        let pty = Arc::new(parking_lot::Mutex::new(pty));
        let exit_code = Arc::new(parking_lot::Mutex::new(None));
        #[cfg(windows)]
        let (child_pid, reader, input): (u32, Box<dyn Read + Send>, Box<dyn Write + Send>) = (
            pty.lock().child_watcher().pid().map_or(0, |pid| pid.get()),
            Box::new(ConsoleOutput { pty: Arc::downgrade(&pty), exited: false, code: exit_code.clone() }),
            Box::new(ConsoleInput(Arc::downgrade(&pty))),
        );
        let writer: Input = Arc::new(parking_lot::Mutex::new(Some(input)));
        let (sender, events) = channel();
        let size = Arc::new(parking_lot::Mutex::new(window_size));
        let listener = Listener { writer: writer.clone(), events: sender.clone(), wake: wake.clone(), size: size.clone() };
        let config = TermConfig {
            scrolling_history: launch.scrollback.max(100),
            default_cursor_style: CursorStyle { shape: CursorShape::Block, blinking: false },
            semantic_escape_chars: WORD_BREAKS.to_owned(),
            ..TermConfig::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &TermSize::new(columns as usize, rows as usize), listener)));
        if let Some(text) = launch.restored.as_ref().filter(|_| !cfg!(windows)) {
            Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut *term.lock(), text);
        }
        let exited = Arc::new(AtomicBool::new(false));
        spawn_reader(reader, reader_fd, term.clone(), sender, wake, exited.clone());
        Ok(Session { term, writer, events, exited, pty: Some(pty), size, child_pid, exit_code, host_pid, columns, rows, shell, read_only: false, recorder: Default::default(), restoring: launch.restored.filter(|_| cfg!(windows)), started: std::time::Instant::now() })
    }

    /// The shell's exit code once it has ended (None while it runs or when the system hasn't said yet). A shell
    /// ended by a signal counts as 128 plus the signal, as shells write it.
    pub fn exit_code(&self) -> Option<i32> {
        #[cfg_attr(windows, allow(unused_mut, reason = "only Unix fills it in here"))]
        let mut code = self.exit_code.lock();
        #[cfg(unix)]
        if code.is_none() && self.child_pid > 0 {
            // SAFETY: a zeroed siginfo_t is a valid out-parameter; WNOWAIT only looks at this session's own child
            // and leaves it to be reaped as before, so its process id can't be taken by another program meanwhile.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            if unsafe { libc::waitid(libc::P_PID, self.child_pid as libc::id_t, &mut info, flags) } == 0 {
                #[cfg(target_os = "linux")]
                let (pid, status) = unsafe { (info.si_pid(), info.si_status()) };
                #[cfg(not(target_os = "linux"))]
                let (pid, status) = (info.si_pid, info.si_status);
                if pid == self.child_pid as i32 {
                    *code = Some(if info.si_code == libc::CLD_EXITED { status } else { 128 + status });
                }
            }
        }
        *code
    }

    /// On Windows the console draws its screen itself, again after each change of size, over any row that came back
    /// down from the scrollback. So what's restored goes into the scrollback, above what the console shows, once the
    /// pane has had a second to get its size.
    pub fn restore_when_settled(&mut self) {
        if self.restoring.is_none() || self.started.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        let Some(text) = self.restoring.take() else { return };
        put_above(&mut *self.term.lock(), &text);
    }

    /// Shows a line of the app's own in the terminal, as if printed ("[Process completed]"); it isn't sent to
    /// the program.
    pub fn show_note(&self, text: &str) {
        let mut parser = Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        let mut term = self.term.lock();
        parser.advance(&mut *term, format!("\r\n{text}").as_bytes());
    }

    /// Sends bytes to the program, as typing does; nothing while the terminal is read-only. (The emulator's own
    /// replies to the program don't come through here.)
    pub fn write(&self, bytes: &[u8]) {
        if self.read_only {
            return;
        }
        write_all(&self.writer, bytes);
    }

    /// Sends what the user typed, pasted or chose to send: a macro being recorded here keeps it too. Mouse reports
    /// and the app's own commands go through `write`.
    pub fn send(&self, bytes: &[u8]) {
        if self.read_only {
            return;
        }
        if let Some(recorder) = self.recorder.lock().as_mut() {
            recorder.add(bytes, std::time::Instant::now());
        }
        self.write(bytes);
    }

    pub fn resize(&mut self, columns: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let columns = columns.max(2);
        let rows = rows.max(1);
        if columns == self.columns && rows == self.rows {
            return;
        }
        self.columns = columns;
        self.rows = rows;
        let size = WindowSize { num_lines: rows, num_cols: columns, cell_width, cell_height };
        *self.size.lock() = size;
        if let Some(pty) = self.pty.as_ref() {
            use alacritty_terminal::event::OnResize;
            pty.lock().on_resize(size);
        }
        self.term.lock().resize(TermSize::new(columns as usize, rows as usize));
    }

    pub fn screen_lines(&self) -> usize {
        self.term.lock().screen_lines()
    }

    /// The controlling terminal's file descriptor, for asking which program is in the foreground.
    #[cfg(unix)]
    pub fn master_fd(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        self.pty.as_ref().map(|p| p.lock().file().as_raw_fd())
    }

    /// The shell's process id: in the Flatpak its id on the host, 0 until the shell has written it.
    pub fn shell_pid(&self) -> u32 {
        match &self.host_pid {
            Some(host) => host.get(),
            None => self.child_pid,
        }
    }

    /// The shell's current folder (from the process, independent of what the shell reports).
    pub fn shell_directory(&self) -> Option<String> {
        if self.host_pid.is_some() {
            return ht_core::host::report(self.shell_pid())?.directory;
        }
        process::current_directory(self.child_pid)
    }

    /// The foreground program's command line (program and arguments), for the title.
    pub fn foreground_arguments(&self, pid: u32) -> Option<Vec<String>> {
        if self.host_pid.is_some() {
            return ht_core::host::report(self.shell_pid()).filter(|r| r.foreground == pid)?.foreground_arguments;
        }
        process::arguments(pid)
    }

    /// The foreground process group's leader: (pid, name), when it isn't the shell itself.
    pub fn foreground(&self) -> Option<(u32, String)> {
        if self.host_pid.is_some() {
            let shell = self.shell_pid();
            let report = ht_core::host::report(shell)?;
            if report.foreground == 0 || report.foreground == shell {
                return None;
            }
            return Some((report.foreground, report.foreground_name?));
        }
        #[cfg(unix)]
        {
            let fd = self.master_fd()?;
            // SAFETY: tcgetpgrp only reads the terminal's foreground group; fd is our open PTY master.
            let group = unsafe { libc::tcgetpgrp(fd) };
            if group <= 0 || group as u32 == self.child_pid {
                return None;
            }
            let name = process::name(group as u32)?;
            Some((group as u32, name))
        }
        #[cfg(windows)]
        {
            process::foreground_child(self.child_pid)
        }
    }

    /// Ends the shell. Dropping the PTY hangs it up; the wait happens on a background thread.
    pub fn close(&mut self) {
        *self.writer.lock() = None;
        if let Some(pty) = self.pty.take() {
            std::thread::spawn(move || drop(pty));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// Empties a scrollback that holds only blank lines: Windows' console clears the screen as it starts, and the terminal
/// keeps the blank screen's first line for that.
fn drop_blank_history<T: EventListener>(term: &mut Term<T>) {
    use alacritty_terminal::index::{Column, Line};
    let blank = (1..=term.history_size() as i32).all(|l| (0..term.columns()).all(|c| term.grid()[Line(-l)][Column(c)].c == ' '));
    if blank {
        term.grid_mut().clear_history();
    }
}

/// Puts `text` into the scrollback, above the screen, which stays as it is.
fn put_above<T: EventListener>(term: &mut Term<T>, text: &[u8]) {
    use alacritty_terminal::index::Line;
    use alacritty_terminal::vte::ansi::Handler;
    let lines = term.screen_lines() as i32;
    let screen: Vec<_> = (0..lines).map(|l| term.grid()[Line(l)].clone()).collect();
    let cursor = term.grid().cursor.clone();
    // Written over the screen from the top, then scrolled off it.
    for line in 0..lines {
        term.grid_mut()[Line(line)].reset(&Default::default());
    }
    term.goto(0, 0);
    Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(term, text);
    let used = term.grid().cursor.point.line.0.max(0) as usize;
    term.scroll_up(used);
    for (line, row) in (0..lines).zip(screen) {
        term.grid_mut()[Line(line)] = row;
    }
    term.grid_mut().cursor = cursor;
}

/// The host process id of a shell started in the Flatpak, read once from the file the shell writes it to.
struct HostPid {
    file: PathBuf,
    pid: std::sync::OnceLock<u32>,
}

impl HostPid {
    fn get(&self) -> u32 {
        if let Some(pid) = self.pid.get() {
            return *pid;
        }
        let Some(pid) = std::fs::read_to_string(&self.file).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return 0 };
        let _ = std::fs::remove_file(&self.file);
        *self.pid.get_or_init(|| pid)
    }
}

/// The shell started on the host through `flatpak-spawn --host`, in the launch's folder, with the variables the app
/// sets (the sandbox's own environment stays behind; the host's session gives the rest). The shell first writes its
/// process id to a file in the private folder, so the app can ask the host about it.
fn on_host(program: &str, launch: &Launch, env: &mut HashMap<String, String>) -> (Shell, HostPid) {
    let file = ht_core::ssh::control_dir().join(format!("pid-{}", ht_core::ssh::random_hex(8)));
    // Job control and the foreground checks need the PTY as the shell's controlling terminal. Some Flatpak versions
    // hand it over already, and taking it again fails; otherwise setsid --ctty takes it on the host.
    let claim = "if (exec </dev/tty) 2>/dev/null || ! command -v setsid >/dev/null 2>&1; then exec \"$@\"; else exec setsid --ctty --wait \"$@\"; fi";
    let record = "printf %s \"$$\" > \"$1\"; shift; exec \"$@\"";
    let mut args: Vec<std::ffi::OsString> = ["-c", claim, "sh", "/bin/sh", "-c", record, "sh"].map(Into::into).to_vec();
    args.push(file.clone().into());
    args.push(program.into());
    args.extend(launch.args.iter().map(Into::into));
    let ours: Vec<(std::ffi::OsString, std::ffi::OsString)> = env
        .iter()
        .filter(|(name, value)| std::env::var(name).ok().as_ref() != Some(*value))
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
    let full = ht_core::host::terminal_argv(ht_core::host::argv(Path::new("/bin/sh"), &args, launch.directory.as_deref(), &ours, &[]));
    env.clear();
    let shell = Shell::new(full[0].to_string_lossy().into_owned(), full[1..].iter().map(|a| a.to_string_lossy().into_owned()).collect());
    (shell, HostPid { file, pid: std::sync::OnceLock::new() })
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    reader_fd: Option<i32>,
    term: Arc<FairMutex<Term<Listener>>>,
    events: Sender<SessionEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    exited: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("pty-reader".into())
        .spawn(move || {
            let mut parser: Processor = Processor::new();
            let mut scanner = OscScanner::default();
            let mut buffer = vec![0u8; 65536];
            // Reads still taken as the console starting up.
            let mut starting = 4u8;
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        let bytes = &buffer[..n];
                        for (code, payload) in scanner.feed(bytes) {
                            let _ = events.send(SessionEvent::Osc(code, payload));
                        }
                        {
                            let mut term = term.lock();
                            let untouched = cfg!(windows) && starting > 0 && term.history_size() == 0;
                            parser.advance(&mut *term, bytes);
                            starting = starting.saturating_sub(1);
                            if untouched {
                                drop_blank_history(&mut term);
                            }
                        }
                        wake();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        #[cfg(unix)]
                        if let Some(fd) = reader_fd {
                            let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                            // SAFETY: one valid pollfd for the terminal's descriptor, kept open by the session while
                            // this thread reads it; waits at most 500 ms.
                            unsafe { libc::poll(&mut poll, 1, 500) };
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = reader_fd;
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                    }
                    Err(_) => break,
                }
            }
            exited.store(true, Ordering::SeqCst);
            let _ = events.send(SessionEvent::Exited);
            wake();
        })
        .expect("start the terminal's reader thread");
}

/// Picks OSC sequences (`ESC ] code ; payload BEL` or `… ESC \`) out of a byte stream, across reads.
#[derive(Default)]
pub struct OscScanner {
    state: u8, // 0 text, 1 after ESC, 2 in OSC, 3 ESC inside OSC
    current: Vec<u8>,
}

const INTERESTING: &[&str] = &["6", "7", "9", "1337", "6973", "633", "133"];

impl OscScanner {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for &b in bytes {
            match self.state {
                0 => {
                    if b == 0x1b {
                        self.state = 1;
                    } else if b == 0x9d {
                        self.state = 2;
                        self.current.clear();
                    }
                }
                1 => {
                    if b == b']' {
                        self.state = 2;
                        self.current.clear();
                    } else {
                        self.state = if b == 0x1b { 1 } else { 0 };
                    }
                }
                2 => match b {
                    0x07 | 0x9c => {
                        self.finish(&mut found);
                        self.state = 0;
                    }
                    0x1b => self.state = 3,
                    _ => {
                        if self.current.len() < 16384 {
                            self.current.push(b);
                        }
                    }
                },
                _ => {
                    if b == b'\\' {
                        self.finish(&mut found);
                        self.state = 0;
                    } else {
                        // Not a terminator: the OSC was cut off; start over at this ESC.
                        self.current.clear();
                        self.state = if b == b']' { 2 } else { 0 };
                    }
                }
            }
        }
        found
    }

    fn finish(&mut self, found: &mut Vec<(String, String)>) {
        let text = String::from_utf8_lossy(&self.current).into_owned();
        self.current.clear();
        let (code, payload) = match text.split_once(';') {
            Some((c, p)) => (c.to_string(), p.to_string()),
            None => (text, String::new()),
        };
        if INTERESTING.contains(&code.as_str()) {
            found.push((code, payload));
        }
    }
}

/// Facts about other processes, read from the system.
pub mod process {
    #[cfg(target_os = "macos")]
    pub fn current_directory(pid: u32) -> Option<String> {
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
        // SAFETY: info is a zeroed buffer of exactly `size` bytes, which proc_pidinfo fills for this flavor.
        let n = unsafe {
            libc::proc_pidinfo(pid as i32, libc::PROC_PIDVNODEPATHINFO, 0, (&mut info as *mut libc::proc_vnodepathinfo).cast(), size)
        };
        if n != size {
            return None;
        }
        // SAFETY: vip_path is a NUL-terminated C string inside the struct the kernel filled.
        let path = unsafe { std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        Some(path.to_string_lossy().into_owned()).filter(|p| !p.is_empty())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn current_directory(pid: u32) -> Option<String> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok().map(|p| p.to_string_lossy().into_owned())
    }

    #[cfg(not(unix))]
    pub fn current_directory(_pid: u32) -> Option<String> {
        None
    }

    #[cfg(target_os = "macos")]
    pub fn name(pid: u32) -> Option<String> {
        let mut buffer = [0u8; 4096];
        // SAFETY: buffer is writable for its full length, which we pass.
        let n = unsafe { libc::proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        if n <= 0 {
            return None;
        }
        let path = String::from_utf8_lossy(&buffer[..n as usize]).into_owned();
        Some(path.rsplit('/').next().unwrap_or(&path).to_string())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn name(pid: u32) -> Option<String> {
        std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
    }

    /// The process's command line (program and arguments), for the title.
    #[cfg(target_os = "macos")]
    pub fn arguments(pid: u32) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as i32];
        let mut size: libc::size_t = 0;
        // SAFETY: a size query with a null buffer, as sysctl documents.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
            return None;
        }
        let mut buffer = vec![0u8; size];
        // SAFETY: buffer has `size` writable bytes.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) } != 0 {
            return None;
        }
        buffer.truncate(size);
        if buffer.len() < 4 {
            return None;
        }
        let argc = i32::from_ne_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]) as usize;
        let mut rest = &buffer[4..];
        // Skip the executable path and its padding.
        let end = rest.iter().position(|&b| b == 0)?;
        rest = &rest[end..];
        let start = rest.iter().position(|&b| b != 0)?;
        rest = &rest[start..];
        let args: Vec<String> = rest.split(|&b| b == 0).take(argc).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        Some(args)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn arguments(pid: u32) -> Option<Vec<String>> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(raw.split(|&b| b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
    }

    /// Every running process: (id, parent id, program file name), from the system's process snapshot.
    #[cfg(windows)]
    pub fn all() -> Vec<(u32, u32, String)> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        };
        let mut out = Vec::new();
        // SAFETY: a snapshot of the process list; the handle is checked and closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        // SAFETY: PROCESSENTRY32W is plain data; dwSize is set as the API requires before the first call.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: snapshot is valid and entry is a properly sized, writable PROCESSENTRY32W.
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while more {
            let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            out.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..length])));
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }
        // SAFETY: closes the snapshot handle opened above.
        unsafe { CloseHandle(snapshot) };
        out
    }

    /// The program's name without ".exe", as the title shows it.
    #[cfg(windows)]
    pub fn name(pid: u32) -> Option<String> {
        all().into_iter().find(|p| p.0 == pid).map(|p| program_name(&p.2))
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn program_name(file: &str) -> String {
        let lower = file.to_ascii_lowercase();
        if lower.ends_with(".exe") { file[..file.len() - 4].to_string() } else { file.to_string() }
    }

    /// The program the shell `shell` is running, if any: its newest child, and that one's newest child, down to the
    /// last (so `cmd /c ssh …` shows as ssh), leaving out the console host Windows starts beside console programs.
    /// Like the job a terminal has in front on the Mac and Linux.
    #[cfg(windows)]
    pub fn foreground_child(shell: u32) -> Option<(u32, String)> {
        let own = std::env::current_exe().ok().and_then(|e| e.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
        foreground_in(&all(), shell, &own)
    }

    /// The walk `foreground_child` makes over `processes` (id, parent id, program file name). It stops at ssh when
    /// ssh's child is this app (`own`): that is ssh's password helper, and the tab still runs ssh while it asks.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn foreground_in(processes: &[(u32, u32, String)], shell: u32, own: &str) -> Option<(u32, String)> {
        let newest_child = |parent: u32| {
            processes.iter().rfind(|(pid, p, file)| *p == parent && *pid != parent && !is_console_host(file))
        };
        let mut found = newest_child(shell)?;
        for _ in 0..16 {
            match newest_child(found.0) {
                Some(next) if program_name(&found.2).eq_ignore_ascii_case("ssh") && next.2.eq_ignore_ascii_case(own) => break,
                Some(next) => found = next,
                None => break,
            }
        }
        Some((found.0, program_name(&found.2)))
    }

    /// Ends a process at once (Disconnect ending the tab's ssh).
    #[cfg(windows)]
    pub fn end(pid: u32) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
        // SAFETY: opens the process only to end it; the handle is checked and closed.
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() {
                TerminateProcess(handle, 1);
                CloseHandle(handle);
            }
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn is_console_host(file: &str) -> bool {
        let lower = file.to_ascii_lowercase();
        lower == "conhost.exe" || lower == "openconsole.exe"
    }

    /// The process's parent, from the system's process snapshot.
    #[cfg(windows)]
    pub fn parent(pid: u32) -> Option<u32> {
        all().into_iter().find(|p| p.0 == pid).map(|p| p.1)
    }

    /// The title shows a Windows program by its name only: its arguments can hold what the app passed it (the
    /// password helper's prompt names the host it asks for).
    #[cfg(windows)]
    pub fn arguments(_pid: u32) -> Option<Vec<String>> {
        None
    }

    /// The process's command line, asked of the system (ProcessCommandLineInformation, Windows 8.1 and later) and
    /// split as programs split their own (CommandLineToArgvW): a typed ssh's, to follow it.
    #[cfg(windows)]
    pub fn command_line(pid: u32) -> Option<Vec<String>> {
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtQueryInformationProcess(process: *mut core::ffi::c_void, class: u32, info: *mut core::ffi::c_void, length: u32, returned: *mut u32) -> i32;
        }
        const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
        /// UNICODE_STRING: length in bytes, capacity, then the text (which follows it in the buffer).
        #[repr(C)]
        struct Text {
            length: u16,
            capacity: u16,
            buffer: *const u16,
        }
        // SAFETY: the handle is checked and closed; the buffer is sized as the system asks and holds a UNICODE_STRING
        // whose text lies inside it; CommandLineToArgvW's array is read for the count it gives, then freed.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut size = 0u32;
            NtQueryInformationProcess(process, PROCESS_COMMAND_LINE_INFORMATION, std::ptr::null_mut(), 0, &mut size);
            let mut buffer = vec![0u64; (size as usize).div_ceil(8).max(2)];
            let status = NtQueryInformationProcess(process, PROCESS_COMMAND_LINE_INFORMATION, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut size);
            CloseHandle(process);
            if status < 0 {
                return None;
            }
            let text = &*(buffer.as_ptr() as *const Text);
            if text.buffer.is_null() || text.length == 0 {
                return None;
            }
            let mut line: Vec<u16> = std::slice::from_raw_parts(text.buffer, text.length as usize / 2).to_vec();
            line.push(0);
            let mut count = 0i32;
            let argv = CommandLineToArgvW(line.as_ptr(), &mut count);
            if argv.is_null() {
                return None;
            }
            let args = (0..count as usize)
                .map(|i| {
                    let word = *argv.add(i);
                    let length = (0..).take_while(|&n| *word.add(n) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(word, length))
                })
                .collect();
            LocalFree(argv.cast());
            Some(args)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OscScanner;

    #[test]
    fn ssh_stays_in_front_while_its_password_helper_asks() {
        let own = "herbs-terminal.exe";
        let mut processes = vec![(10, 1, "cmd.exe".to_string()), (11, 10, "conhost.exe".to_string()), (20, 10, "ssh.exe".to_string())];
        assert_eq!(super::process::foreground_in(&processes, 10, own), Some((20, "ssh".into())));
        processes.push((30, 20, "herbs-terminal.exe".to_string()));
        assert_eq!(super::process::foreground_in(&processes, 10, own), Some((20, "ssh".into())));
        // Another program's child is still followed down, and so is this app run from the shell.
        processes.push((40, 10, "cmd.exe".to_string()));
        processes.push((41, 40, "herbs-terminal.exe".to_string()));
        assert_eq!(super::process::foreground_in(&processes, 10, own), Some((41, "herbs-terminal".into())));
        processes.push((50, 1, "powershell.exe".to_string()));
        processes.push((51, 50, "ssh.exe".to_string()));
        processes.push((52, 51, "plink.exe".to_string()));
        assert_eq!(super::process::foreground_in(&processes, 50, own), Some((52, "plink".into())));
    }

    #[test]
    fn what_is_restored_goes_above_a_screen_that_stays_as_it_is() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::index::{Column, Line, Point};
        use alacritty_terminal::grid::Dimensions;
        use alacritty_terminal::term::{Config, Term, test::TermSize};
        let mut term = Term::new(Config::default(), &TermSize::new(20, 3), VoidListener);
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, b"PS> ");
        super::put_above(&mut term, b"one\r\ntwo\r\nthree\r\nfour\r\n[Restored]\r\n");
        let text = term.bounds_to_string(Point::new(term.topmost_line(), Column(0)), Point::new(term.bottommost_line(), term.last_column()));
        let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
        assert_eq!(&lines[..6], ["one", "two", "three", "four", "[Restored]", "PS>"]);
        assert_eq!(term.grid().cursor.point, Point::new(Line(0), Column(4)));
    }

    #[test]
    fn the_blank_line_a_starting_console_leaves_is_dropped_and_printed_lines_stay() {
        use alacritty_terminal::grid::Dimensions;
        struct Size;
        impl Dimensions for Size {
            fn total_lines(&self) -> usize {
                5
            }
            fn screen_lines(&self) -> usize {
                5
            }
            fn columns(&self) -> usize {
                20
            }
        }
        let mut term = alacritty_terminal::Term::new(Default::default(), &Size, alacritty_terminal::event::VoidListener);
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, b"\x1b[2J\x1b[HMicrosoft");
        assert_eq!(term.history_size(), 1, "the library keeps a blank line for the clear");
        super::drop_blank_history(&mut term);
        assert_eq!(term.history_size(), 0);
        parser.advance(&mut term, b"\x1b[2J\x1b[H");
        let kept = term.history_size();
        assert!(kept > 0);
        super::drop_blank_history(&mut term);
        assert_eq!(term.history_size(), kept, "a line with text stays");
    }

    #[test]
    fn a_double_click_word_follows_ptyxis() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::index::{Column, Line, Point};
        use alacritty_terminal::term::{Config, Term, test::TermSize};
        let config = Config { semantic_escape_chars: super::WORD_BREAKS.to_owned(), ..Config::default() };
        let mut term = Term::new(config, &TermSize::new(60, 2), VoidListener);
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, b"a,b foo;bar /etc/hosts x:y ~/n-1_2.txt");
        let word = |column: usize| {
            let start = term.semantic_search_left(Point::new(Line(0), Column(column)));
            let end = term.semantic_search_right(Point::new(Line(0), Column(column)));
            (start.column.0..=end.column.0).map(|c| term.grid()[Line(0)][Column(c)].c).collect::<String>()
        };
        assert_eq!(word(0), "a,b");
        assert_eq!(word(4), "foo");
        assert_eq!(word(9), "bar");
        assert_eq!(word(14), "/etc/hosts");
        assert_eq!(word(23), "x");
        assert_eq!(word(28), "~/n-1_2.txt");
    }

    #[test]
    fn finds_osc_across_reads_and_terminators() {
        let mut s = OscScanner::default();
        assert!(s.feed(b"hello \x1b]7;file://h/tmp").is_empty());
        assert_eq!(s.feed(b"\x07 more"), vec![("7".to_string(), "file://h/tmp".to_string())]);
        assert_eq!(s.feed(b"\x1b]1337;CurrentDir=/x\x1b\\"), vec![("1337".to_string(), "CurrentDir=/x".to_string())]);
        // Titles are the grid's business, not ours.
        assert!(s.feed(b"\x1b]0;title\x07").is_empty());
    }
}
