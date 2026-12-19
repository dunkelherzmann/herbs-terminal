//! Following a tab's SSH session: a thread watches the shared connection (`ssh -O check`) and reports when the
//! login succeeds (with the remote home, for the explorer) and when the link goes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ht_core::ssh::Endpoint;

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connected { home: String },
    Lost,
}

pub struct Tracker {
    pub endpoint: Endpoint,
    pub started: Instant,
    /// The tab's first shell has been seen running ssh (the launcher has handed over to it).
    pub seen_ssh: bool,
    pub connected: bool,
    /// The user typed this ssh: when it ends without a login (a remote command, `-N`), the tab just goes back.
    pub typed: bool,
    rx: Receiver<Status>,
    stop: Arc<AtomicBool>,
}

impl Tracker {
    pub fn start(endpoint: Endpoint, wake: Arc<dyn Fn() + Send + Sync>) -> Tracker {
        Self::watch(endpoint, None, wake)
    }

    /// Follows an ssh typed in a Windows tab (process `ssh_pid`): the login counts once ssh has put the tab's console
    /// in its session mode, so nothing else logs in while ssh asks its questions. The explorer then logs in on its
    /// own; when the user's key or agent isn't let in, the home is empty and the explorer asks for the password.
    #[cfg(windows)]
    pub fn start_typed(endpoint: Endpoint, ssh_pid: u32, wake: Arc<dyn Fn() + Send + Sync>) -> Tracker {
        Self::watch(endpoint, Some(ssh_pid), wake)
    }

    fn watch(endpoint: Endpoint, typed: Option<u32>, wake: Arc<dyn Fn() + Send + Sync>) -> Tracker {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let watched = endpoint.clone();
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("ssh-watch".into())
            .spawn(move || {
                let mut up = false;
                #[cfg(not(windows))]
                let _ = typed;
                #[cfg(windows)]
                let mut tries = 0u32;
                while !stopped.load(Ordering::SeqCst) {
                    #[cfg(windows)]
                    if !up && let Some(pid) = typed {
                        tries += 1;
                        match ht_core::shellint::console_input_mode(pid) {
                            Some(mode) if ht_core::shellint::in_ssh_session(mode) => {
                                up = true;
                                let home = remote_home(&watched).unwrap_or_default();
                                let _ = tx.send(Status::Connected { home });
                                wake();
                            }
                            // The console can't be read: a key or agent login is still found, a few times.
                            None if tries % 3 == 0 && tries <= 9 && let Some(home) = remote_home(&watched) => {
                                up = true;
                                let _ = tx.send(Status::Connected { home });
                                wake();
                            }
                            _ => {}
                        }
                    }
                    // Windows' ssh shares no connection to check: there the login counts once a second, quiet login
                    // (with the user's key or the tab's password) reaches the host; the window sees the end of the
                    // session when ssh stops running in the tab.
                    #[cfg(windows)]
                    if !up && typed.is_none() && let Some(home) = remote_home(&watched) {
                        up = true;
                        let _ = tx.send(Status::Connected { home });
                        wake();
                    }
                    #[cfg(windows)]
                    let alive = up;
                    #[cfg(not(windows))]
                    let alive = ht_core::ssh::is_connected(&watched);
                    if alive && !up {
                        up = true;
                        let home = remote_home(&watched).unwrap_or_else(|| "~".into());
                        let _ = tx.send(Status::Connected { home });
                        wake();
                    } else if !alive && up {
                        let _ = tx.send(Status::Lost);
                        wake();
                        return;
                    }
                    for _ in 0..10 {
                        if stopped.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .expect("start the ssh watcher");
        Tracker { endpoint, started: Instant::now(), seen_ssh: false, connected: false, typed: typed.is_some(), rx, stop }
    }

    pub fn poll(&mut self) -> Option<Status> {
        let status = self.rx.try_recv().ok();
        if let Some(Status::Connected { .. }) = status {
            self.connected = true;
        }
        status
    }

    pub fn label(&self) -> String {
        self.endpoint.label()
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// The remote home folder, asked over an SFTP channel through the shared connection.
fn remote_home(endpoint: &Endpoint) -> Option<String> {
    let mut client = ht_core::sftp::SftpClient::spawn(ht_core::ssh::sftp_command(endpoint), None).ok()?;
    let home = client.realpath(".").ok();
    client.stop();
    home
}

/// Ends the shared connection (Disconnect), off the window's thread. On Windows, where there is none, it ends the
/// tab's ssh (`ssh_pid`).
pub fn disconnect(endpoint: Endpoint, ssh_pid: Option<u32>) {
    ht_core::ssh::forget_session_password(&endpoint);
    std::thread::spawn(move || {
        #[cfg(windows)]
        if let Some(pid) = ssh_pid {
            crate::term::process::end(pid);
        }
        #[cfg(not(windows))]
        {
            let _ = ssh_pid;
            ht_core::ssh::close_master(&endpoint);
        }
    });
}
