//! Run Command on Hosts: one command on several machines at once, each over its own non-interactive `ssh -T`
//! channel. It never types into interactive sessions, never retries, refuses unknown host keys, and reports every
//! host on its own: outcome, exit code, duration and the first 64 KB of output.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::askpass::Broker;
use crate::ssh::{self, Endpoint};

/// Output kept per host; the rest is read and dropped.
pub const OUTPUT_LIMIT: usize = 64 * 1024;
/// Added to output that was cut.
pub const TRUNCATED_NOTE: &str = "\n… output truncated";

/// One destination: a saved login, or the tab's live connection.
#[derive(Clone, PartialEq, Eq)]
pub struct HostTarget {
    pub endpoint: Endpoint,
    /// A saved password, handed to ssh through the askpass broker; never in arguments.
    pub password: Option<String>,
    /// Where the target came from ("Saved login", "This tab").
    pub source: String,
}

/// Never shows the password.
impl std::fmt::Debug for HostTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostTarget")
            .field("endpoint", &self.endpoint.label())
            .field("password", &self.password.as_ref().map(|_| "•••"))
            .field("source", &self.source)
            .finish()
    }
}

impl HostTarget {
    pub fn id(&self) -> String {
        format!("{}@{}:{}", self.endpoint.username, self.endpoint.host, self.endpoint.port)
    }
}

/// How a host's run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Succeeded,
    /// The command ran there and exited with this status.
    Failed(i32),
    /// ssh itself failed (status 255): the command never ran there. The reason is ssh's last line.
    NotReached(String),
    /// Stopped.
    Cancelled,
    /// Ran past the time limit and was ended.
    TimedOut,
}

/// One host's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostResult {
    pub id: String,
    pub label: String,
    pub outcome: Outcome,
    pub exit_code: Option<i32>,
    /// Standard output and error together, at most [`OUTPUT_LIMIT`] bytes (plus the truncation note).
    pub output: String,
    pub truncated: bool,
    pub duration: Duration,
}

impl HostResult {
    fn running(target: &HostTarget) -> HostResult {
        HostResult {
            id: target.id(),
            label: target.endpoint.label(),
            outcome: Outcome::Running,
            exit_code: None,
            output: String::new(),
            truncated: false,
            duration: Duration::ZERO,
        }
    }

    /// The short line beside the host: "exit 0 · 1.2s", "not reached: …".
    pub fn summary(&self) -> String {
        let time = format!("{:.1}s", self.duration.as_secs_f64());
        match &self.outcome {
            Outcome::Running => "running…".into(),
            Outcome::Succeeded => format!("exit 0 · {time}"),
            Outcome::Failed(code) => format!("exit {code} · {time}"),
            Outcome::NotReached(reason) => format!("not reached: {reason}"),
            Outcome::Cancelled => "stopped".into(),
            Outcome::TimedOut => format!("timed out after {time}"),
        }
    }
}

/// Stops a run: every host still running is ended and reported as stopped.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn new() -> Stop {
        Stop::default()
    }
    pub fn stop(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// How a run is made.
pub struct Options {
    /// The ssh program: the system ssh, or a stand-in for tests.
    pub ssh: PathBuf,
    /// Ends a host's command after this long; None lets it run until it ends or is stopped.
    pub time_limit: Option<Duration>,
    /// Hands saved passwords to ssh; None asks for nothing (password logins then fail).
    pub broker: Option<&'static Broker>,
}

impl Default for Options {
    fn default() -> Options {
        Options { ssh: ssh::ssh_program(), time_limit: None, broker: Broker::shared() }
    }
}

/// The ssh arguments for one host: no terminal (`-T`, so nothing waits at a prompt), unknown host keys refused, a
/// 10 s connect limit and one password attempt. The command is the last argument.
pub fn ssh_arguments(target: &HostTarget, command: &str) -> Vec<String> {
    let mut args = target.endpoint.ssh_args(&[
        "-T",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "NumberOfPasswordPrompts=1",
        "-o",
        "ConnectionAttempts=1",
    ]);
    args.push(command.to_string());
    args
}

/// Runs `command` on every target at once and returns their results in the targets' order. `on_result` gets each
/// host's result as soon as it is done. Blocks until all are done, stopped or over the time limit.
pub fn run(
    targets: &[HostTarget],
    command: &str,
    options: &Options,
    stop: &Stop,
    on_result: impl Fn(&HostResult) + Sync,
) -> Vec<HostResult> {
    let command = command.trim();
    if command.is_empty() || targets.is_empty() {
        return Vec::new();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|target| {
                let on_result = &on_result;
                scope.spawn(move || {
                    let result = run_one(target, command, options, stop);
                    on_result(&result);
                    result
                })
            })
            .collect();
        handles
            .into_iter()
            .zip(targets)
            .map(|(handle, target)| {
                handle.join().unwrap_or_else(|_| HostResult {
                    outcome: Outcome::NotReached("The run ended unexpectedly.".into()),
                    ..HostResult::running(target)
                })
            })
            .collect()
    })
}

fn run_one(target: &HostTarget, command: &str, options: &Options, stop: &Stop) -> HostResult {
    let mut result = HostResult::running(target);
    let started = Instant::now();
    let mut child_command = Command::new(&options.ssh);
    ssh::hidden(&mut child_command).args(ssh_arguments(target, command)).stdin(Stdio::null());
    match (&target.password, options.broker) {
        (Some(password), Some(broker)) if !password.is_empty() => {
            let token = broker.issue(password, Some(&ssh::password_logins(&target.endpoint)));
            child_command.envs(broker.environment(&token));
        }
        _ => {
            // A connected tab's own host: on Windows its run logs in with the tab's password (see
            // ssh::side_environment); elsewhere it rides the tab's connection and needs none.
            let side = ssh::side_environment(&target.endpoint);
            if side.is_empty() {
                child_command.env("SSH_ASKPASS_REQUIRE", "never").env_remove("SSH_ASKPASS");
            } else {
                child_command.envs(side);
            }
        }
    }
    // In the Flatpak, ssh runs on the host.
    let mut child_command = crate::host::on_host(child_command);
    ssh::hidden(&mut child_command).stdin(Stdio::null());
    #[cfg(unix)]
    {
        // Its own process group, so stopping it ends everything it started.
        use std::os::unix::process::CommandExt;
        child_command.process_group(0);
    }
    let pipe = std::io::pipe().and_then(|(reader, writer)| Ok((reader, writer.try_clone()?, writer)));
    let (mut reader, err_writer, out_writer) = match pipe {
        Ok(pipe) => pipe,
        Err(error) => {
            result.outcome = Outcome::NotReached(error.to_string());
            return result;
        }
    };
    child_command.stdout(out_writer).stderr(err_writer);
    let spawned = child_command.spawn();
    drop(child_command);
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            result.outcome = Outcome::NotReached(error.to_string());
            return result;
        }
    };

    // Only the first OUTPUT_LIMIT bytes are kept; the rest is read and dropped, so a command that prints gigabytes
    // can't fill memory.
    let kept = Arc::new(Mutex::new((Vec::new(), false)));
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let sink = kept.clone();
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 65536];
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 {
                break;
            }
            if let Ok(mut kept) = sink.lock() {
                let room = OUTPUT_LIMIT - kept.0.len();
                kept.0.extend_from_slice(&buffer[..count.min(room)]);
                if count > room {
                    kept.1 = true;
                }
            }
        }
        let _ = done_tx.send(());
    });

    let mut ended_by_us = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        if ended_by_us.is_none() {
            if stop.is_stopped() {
                ended_by_us = Some(Outcome::Cancelled);
            } else if options.time_limit.is_some_and(|limit| started.elapsed() >= limit) {
                ended_by_us = Some(Outcome::TimedOut);
            }
            if ended_by_us.is_some() {
                end_group(&mut child);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Something the command left behind may hold the output open: take what arrived within a moment.
    let _ = done_rx.recv_timeout(Duration::from_secs(2));
    result.duration = started.elapsed();
    if let Ok(kept) = kept.lock() {
        result.output = String::from_utf8_lossy(&kept.0).into_owned();
        result.truncated = kept.1;
    }
    let code = status.and_then(|s| s.code());
    result.exit_code = code;
    result.outcome = match (ended_by_us, code) {
        (Some(outcome), _) => outcome,
        (None, Some(0)) => Outcome::Succeeded,
        (None, Some(255)) => {
            let reason = result.output.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("ssh couldn't connect.");
            Outcome::NotReached(reason.to_string())
        }
        (None, Some(code)) => Outcome::Failed(code),
        (None, None) => Outcome::Cancelled,
    };
    if result.truncated {
        result.output.push_str(TRUNCATED_NOTE);
    }
    result
}

/// Ends the child's process group: asked first, then forced after a second.
fn end_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let group = child.id() as i32;
        // SAFETY: kill only sends a signal to the process group the child leads; no memory is involved.
        unsafe { libc::kill(-group, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                // SAFETY: as above; anything left in the group is forced to end.
                unsafe { libc::kill(-group, libc::SIGKILL) };
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // SAFETY: as above.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A stand-in for ssh: logs its arguments and runs the last one (the command) with /bin/sh.
    fn fake_ssh(dir: &std::path::Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("ssh");
        std::fs::write(&path, "#!/bin/sh\necho \"$@\" >> \"$0.args\"\nfor last; do :; done\nexec /bin/sh -c \"$last\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn target(host: &str) -> HostTarget {
        HostTarget { endpoint: Endpoint::new(host, 22, "u"), password: None, source: "test".into() }
    }

    fn options(dir: &std::path::Path, limit: Option<Duration>) -> Options {
        Options { ssh: fake_ssh(dir), time_limit: limit, broker: None }
    }

    #[test]
    fn each_host_is_classified_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path(), None);
        let one = |command: &str| run(&[target("h")], command, &options, &Stop::new(), |_| {}).remove(0);
        let ok = one("echo up");
        assert_eq!((ok.outcome.clone(), ok.output.as_str(), ok.exit_code), (Outcome::Succeeded, "up\n", Some(0)));
        assert!(ok.summary().starts_with("exit 0 · "));
        assert_eq!(one("echo nope >&2; exit 3").outcome, Outcome::Failed(3));
        let unreached = one("echo 'ssh: connect to host h port 22: Connection refused' >&2; exit 255");
        assert_eq!(unreached.outcome, Outcome::NotReached("ssh: connect to host h port 22: Connection refused".into()));
        assert!(run(&[target("h")], "   ", &options, &Stop::new(), |_| {}).is_empty());
    }

    #[test]
    fn hosts_run_in_parallel_with_strict_non_interactive_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path(), None);
        let targets = [target("a"), target("b"), target("c")];
        let reported = Mutex::new(Vec::new());
        let started = Instant::now();
        let results = run(&targets, "sleep 1; echo done", &options, &Stop::new(), |r| reported.lock().unwrap().push(r.id.clone()));
        assert!(started.elapsed() < Duration::from_millis(2500), "{:?}", started.elapsed());
        assert_eq!(results.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["u@a:22", "u@b:22", "u@c:22"]);
        assert!(results.iter().all(|r| r.outcome == Outcome::Succeeded && r.duration >= Duration::from_secs(1)));
        assert_eq!(reported.lock().unwrap().len(), 3);
        let logged = std::fs::read_to_string(dir.path().join("ssh.args")).unwrap();
        let line = logged.lines().next().unwrap();
        for option in ["-T", "ConnectTimeout=10", "StrictHostKeyChecking=yes", "NumberOfPasswordPrompts=1", "ConnectionAttempts=1"] {
            assert!(line.contains(option), "{line}");
        }
        assert!(line.ends_with("sleep 1; echo done"));
        assert_eq!(logged.lines().count(), 3);
    }

    #[test]
    fn output_is_capped_at_64_kb_and_marked_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path(), None);
        let result = run(&[target("h")], "yes 0123456789 | head -c 1000000", &options, &Stop::new(), |_| {}).remove(0);
        assert_eq!(result.outcome, Outcome::Succeeded);
        assert!(result.truncated);
        assert!(result.output.ends_with(TRUNCATED_NOTE));
        assert_eq!(result.output.len(), OUTPUT_LIMIT + TRUNCATED_NOTE.len());
        let small = run(&[target("h")], "printf abc", &options, &Stop::new(), |_| {}).remove(0);
        assert!(!small.truncated && small.output == "abc");
    }

    #[test]
    fn a_time_limit_ends_a_host_that_runs_too_long() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path(), Some(Duration::from_millis(500)));
        let started = Instant::now();
        let results = run(&[target("slow"), target("fast")], "echo hi; sleep 30", &options, &Stop::new(), |_| {});
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert!(results.iter().all(|r| r.outcome == Outcome::TimedOut), "{results:?}");
        assert!(results[0].output.contains("hi"));
    }

    #[test]
    fn stop_ends_every_running_host() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path(), None);
        let stop = Stop::new();
        let stopper = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stopper.stop();
        });
        let started = Instant::now();
        let results = run(&[target("a"), target("b")], "sleep 30", &options, &stop, |_| {});
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(results.iter().all(|r| r.outcome == Outcome::Cancelled));
        assert_eq!(results[0].summary(), "stopped");
    }

    #[test]
    fn a_missing_ssh_is_reported_not_reached() {
        let options = Options { ssh: PathBuf::from("/nonexistent/ssh"), time_limit: None, broker: None };
        let result = run(&[target("h")], "true", &options, &Stop::new(), |_| {}).remove(0);
        assert!(matches!(result.outcome, Outcome::NotReached(_)));
    }
}
