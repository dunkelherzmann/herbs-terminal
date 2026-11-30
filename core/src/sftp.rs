//! Our own SFTP version 3 client (draft-ietf-secsh-filexfer-02) over any byte stream: normally the stdio of
//! `ssh … -s sftp` riding the tab's shared connection, or a system `sftp-server` started under sudo.
//!
//! Synchronous, for background threads. Packets are read and written by two helper threads, so every request waits
//! at most [`DEFAULT_TIMEOUT`] for its reply: a server that stops answering ends the request with
//! [`Error::Timeout`] and the channel is closed, never a hang. Transfers keep up to 16 requests in flight, as
//! OpenSSH's `sftp` does.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// How long a reply may take before the server counts as gone.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Requests kept in flight by [`SftpClient::read_all`] and [`SftpClient::write_all`].
pub const PIPELINE_DEPTH: usize = 16;
/// Bytes per read or write request.
pub const CHUNK: u32 = 32768;
/// The largest packet accepted from a server.
const MAX_PACKET: usize = 4 * 1024 * 1024;

/// Open flags (SSH_FXF_*).
pub const READ: u32 = 0x01;
pub const WRITE: u32 = 0x02;
pub const APPEND: u32 = 0x04;
pub const CREATE: u32 = 0x08;
pub const TRUNCATE: u32 = 0x10;
pub const EXCLUSIVE: u32 = 0x20;

/// Status codes (SSH_FX_*).
pub const FX_OK: u32 = 0;
pub const FX_EOF: u32 = 1;
pub const FX_NO_SUCH_FILE: u32 = 2;
pub const FX_PERMISSION_DENIED: u32 = 3;
pub const FX_FAILURE: u32 = 4;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ_REQ: u8 = 5;
const WRITE_REQ: u8 = 6;
const LSTAT: u8 = 7;
const FSTAT: u8 = 8;
const SETSTAT: u8 = 9;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const READLINK: u8 = 19;
const SYMLINK: u8 = 20;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED: u8 = 200;

const ATTR_SIZE: u32 = 0x1;
const ATTR_UIDGID: u32 = 0x2;
const ATTR_PERMISSIONS: u32 = 0x4;
const ATTR_ACMODTIME: u32 = 0x8;
const ATTR_EXTENDED: u32 = 0x8000_0000;

/// What went wrong with an SFTP request or a transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The server answered with a failure status.
    Status { code: u32, message: String },
    /// The channel ended (ssh exited, the master went away).
    Closed,
    /// The server sent nothing for this long; the channel was closed.
    Timeout(Duration),
    /// The server sent something that isn't SFTP v3.
    Protocol(String),
    /// A local problem or a refusal, with a message for the person.
    Other(String),
}

impl Error {
    pub fn other(message: impl Into<String>) -> Error {
        Error::Other(message.into())
    }

    /// The status code, when the server sent one.
    pub fn status_code(&self) -> Option<u32> {
        match self {
            Error::Status { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// True when the channel itself still works (the server just said no).
    pub fn channel_is_fine(&self) -> bool {
        matches!(self, Error::Status { .. } | Error::Other(_))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Status { code, message } if message.trim().is_empty() => f.write_str(match *code {
                FX_NO_SUCH_FILE => "No such file or folder.",
                FX_PERMISSION_DENIED => "Permission denied.",
                _ => "The server refused the request.",
            }),
            Error::Status { message, .. } => write!(f, "{message}"),
            Error::Closed => f.write_str("SFTP channel closed. Check the SSH session and whether the server permits SFTP."),
            Error::Timeout(waited) => write!(
                f,
                "The server stopped responding to SFTP for {} seconds, so the request was abandoned. Check the network and the SSH session, then try again.",
                waited.as_secs()
            ),
            Error::Protocol(message) | Error::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        Error::Other(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// File attributes as SFTP v3 carries them, plus the owner and group names a folder listing gives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attrs {
    pub size: Option<u64>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mode: Option<u32>,
    pub atime: Option<u32>,
    pub mtime: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

impl Attrs {
    pub fn kind(&self) -> u32 {
        self.mode.unwrap_or(0) & 0o170000
    }
    pub fn is_dir(&self) -> bool {
        self.kind() == 0o040000
    }
    pub fn is_link(&self) -> bool {
        self.kind() == 0o120000
    }
    pub fn is_file(&self) -> bool {
        self.kind() == 0o100000
    }
}

/// One folder entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// The `ls -l` style line the server sent.
    pub longname: String,
    pub attrs: Attrs,
}

/// What [`SftpClient::setstat`] changes; unset fields stay as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetAttrs {
    pub size: Option<u64>,
    pub owner: Option<(u32, u32)>,
    pub permissions: Option<u32>,
    /// (access, modified), seconds since 1970.
    pub times: Option<(u32, u32)>,
}

/// An open file or folder on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handle(pub Vec<u8>);

/// Joins a remote folder and a name.
pub fn remote_join(parent: &str, name: &str) -> String {
    if parent.ends_with('/') { format!("{parent}{name}") } else { format!("{parent}/{name}") }
}

/// Resolves `.` and `..` textually; always absolute.
pub fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    format!("/{}", parts.join("/"))
}

/// The folder holding `path`.
pub fn parent_path(path: &str) -> String {
    normalize_path(&format!("{path}/.."))
}

/// The last part of a remote path.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// Refuses anything but a single file or folder name.
pub fn validate_file_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(Error::other("Enter a single file or folder name."));
    }
    Ok(())
}

/// Whether a name a server gave can be one file or folder here. On Windows it must hold nothing that leads out of the
/// folder, names a device or would be saved under another name.
pub fn local_name_ok(name: &str, windows: bool) -> bool {
    let mut parts = std::path::Path::new(name).components();
    let single = matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(part)), None) if part == name);
    single && !name.contains('\0') && (!windows || windows_name_ok(name))
}

fn windows_name_ok(name: &str) -> bool {
    if name.ends_with(['.', ' ']) || name.chars().any(|c| c.is_control() || "\\/:<>\"|?*".contains(c)) {
        return false;
    }
    // A device name stays one with an extension ("nul.txt"), and with spaces before it.
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_uppercase();
    let numbered = |device: &str| {
        stem.strip_prefix(device).is_some_and(|n| n.chars().count() == 1 && n.starts_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)))
    };
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") && !numbered("COM") && !numbered("LPT")
}

/// Refuses a server's name that can't be saved under here.
pub fn validate_local_name(name: &str) -> Result<()> {
    if local_name_ok(name, cfg!(windows)) {
        return Ok(());
    }
    let shown = name.replace(char::is_control, "?");
    Err(Error::other(format!("“{shown}” wasn't downloaded: this computer can't use that name. Rename it on the host first.")))
}

struct Packet {
    data: Vec<u8>,
}

impl Packet {
    fn new(kind: u8, id: u32) -> Packet {
        let mut p = Packet { data: Vec::with_capacity(64) };
        p.u8(kind);
        p.u32(id);
        p
    }
    fn u8(&mut self, n: u8) {
        self.data.push(n);
    }
    fn u32(&mut self, n: u32) {
        self.data.extend_from_slice(&n.to_be_bytes());
    }
    fn u64(&mut self, n: u64) {
        self.data.extend_from_slice(&n.to_be_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.data.extend_from_slice(b);
    }
    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    fn set_attrs(&mut self, a: &SetAttrs) {
        let mut flags = 0;
        if a.size.is_some() {
            flags |= ATTR_SIZE;
        }
        if a.owner.is_some() {
            flags |= ATTR_UIDGID;
        }
        if a.permissions.is_some() {
            flags |= ATTR_PERMISSIONS;
        }
        if a.times.is_some() {
            flags |= ATTR_ACMODTIME;
        }
        self.u32(flags);
        if let Some(size) = a.size {
            self.u64(size);
        }
        if let Some((uid, gid)) = a.owner {
            self.u32(uid);
            self.u32(gid);
        }
        if let Some(mode) = a.permissions {
            self.u32(mode);
        }
        if let Some((atime, mtime)) = a.times {
            self.u32(atime);
            self.u32(mtime);
        }
    }
    /// The packet with its length in front.
    fn framed(self) -> Vec<u8> {
        let mut frame = Vec::with_capacity(self.data.len() + 4);
        frame.extend_from_slice(&(self.data.len() as u32).to_be_bytes());
        frame.extend_from_slice(&self.data);
        frame
    }
}

struct Reply {
    data: Vec<u8>,
    pos: usize,
}

impl Reply {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.data.len() - self.pos < n {
            return Err(Error::Protocol("The server's reply was cut short. Reload to try again.".into()));
        }
        let start = self.pos;
        self.pos += n;
        Ok(&self.data[start..self.pos])
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_be_bytes(a))
    }
    fn bytes(&mut self) -> Result<Vec<u8>> {
        let n = self.u32()? as usize;
        if n > self.data.len() - self.pos {
            return Err(Error::Protocol("Incomplete SFTP string.".into()));
        }
        Ok(self.take(n)?.to_vec())
    }
    fn text(&mut self) -> Result<String> {
        String::from_utf8(self.bytes()?).map_err(|_| Error::Protocol("Non-UTF-8 server filename.".into()))
    }
    fn lossy(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.bytes()?).into_owned())
    }
    fn attrs(&mut self) -> Result<Attrs> {
        let flags = self.u32()?;
        let mut a = Attrs::default();
        if flags & ATTR_SIZE != 0 {
            a.size = Some(self.u64()?);
        }
        if flags & ATTR_UIDGID != 0 {
            a.uid = Some(self.u32()?);
            a.gid = Some(self.u32()?);
        }
        if flags & ATTR_PERMISSIONS != 0 {
            a.mode = Some(self.u32()?);
        }
        if flags & ATTR_ACMODTIME != 0 {
            a.atime = Some(self.u32()?);
            a.mtime = Some(self.u32()?);
        }
        if flags & ATTR_EXTENDED != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Ok(a)
    }
    fn done(&self) -> bool {
        self.pos >= self.data.len()
    }
}

/// One SFTP v3 channel. Not shared between threads: one request (or one pipelined transfer) at a time.
pub struct SftpClient {
    outgoing: Option<Sender<Vec<u8>>>,
    replies: Receiver<Result<Vec<u8>>>,
    child: Option<Child>,
    next_id: u32,
    extensions: Vec<(String, String)>,
    timeout: Duration,
    broken: Option<Error>,
}

impl SftpClient {
    /// Starts a client over `reader` (the server's output) and `writer` (its input). `preamble` is written before
    /// the handshake, e.g. the password line `sudo -S` reads.
    pub fn new<R, W>(reader: R, writer: W, preamble: Option<&[u8]>) -> Result<SftpClient>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        Self::start(reader, writer, preamble, None)
    }

    /// Starts `command` with its standard input and output as the channel (standard error is dropped) and shakes
    /// hands. The process ends with the client.
    pub fn spawn(command: Command, preamble: Option<&[u8]>) -> Result<SftpClient> {
        // In the Flatpak, ssh, sudo and sftp-server run on the host.
        let mut command = crate::host::on_host(command);
        crate::ssh::hidden(&mut command);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn().map_err(|e| Error::other(format!("Couldn't start SFTP: {e}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Closed);
        };
        Self::start(stdout, stdin, preamble, Some(child))
    }

    /// An SFTP channel to `endpoint` through the tab's shared connection; it fails rather than log in again when the
    /// master has gone.
    pub fn connect(endpoint: &crate::ssh::Endpoint) -> Result<SftpClient> {
        Self::spawn(crate::ssh::sftp_command(endpoint), None)
    }

    fn start<R, W>(mut reader: R, mut writer: W, preamble: Option<&[u8]>, child: Option<Child>) -> Result<SftpClient>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
        let (in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>>>();
        let write_failed = in_tx.clone();
        std::thread::Builder::new().name("sftp-writer".into()).spawn(move || {
            for frame in out_rx {
                if writer.write_all(&frame).and_then(|_| writer.flush()).is_err() {
                    let _ = write_failed.send(Err(Error::Closed));
                    return;
                }
            }
        })?;
        std::thread::Builder::new().name("sftp-reader".into()).spawn(move || {
            loop {
                let packet = read_packet(&mut reader);
                let failed = packet.is_err();
                if in_tx.send(packet).is_err() || failed {
                    return;
                }
            }
        })?;
        let mut client = SftpClient {
            outgoing: Some(out_tx),
            replies: in_rx,
            child,
            next_id: 0,
            extensions: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            broken: None,
        };
        if let Some(preamble) = preamble {
            client.send_raw(preamble.to_vec())?;
        }
        client.handshake()?;
        Ok(client)
    }

    fn handshake(&mut self) -> Result<()> {
        let mut init = Packet { data: Vec::new() };
        init.u8(INIT);
        init.u32(3);
        self.send_raw(init.framed())?;
        let mut version = self.receive()?;
        if version.u8()? != VERSION || version.u32()? != 3 {
            self.stop();
            return Err(Error::Protocol("This server does not provide SFTP version 3.".into()));
        }
        while !version.done() {
            let name = version.lossy()?;
            let data = version.lossy()?;
            self.extensions.push((name, data));
        }
        Ok(())
    }

    /// How long each reply may take (30 s unless changed).
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The server's extensions (name, data), e.g. `posix-rename@openssh.com`.
    pub fn extensions(&self) -> &[(String, String)] {
        &self.extensions
    }

    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions.iter().any(|(n, _)| n == name)
    }

    /// Ends the channel: closes the server's input and ends its process.
    pub fn stop(&mut self) {
        self.outgoing = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn send_raw(&mut self, frame: Vec<u8>) -> Result<()> {
        if let Some(error) = &self.broken {
            return Err(error.clone());
        }
        match &self.outgoing {
            Some(out) if out.send(frame).is_ok() => Ok(()),
            _ => Err(self.fail(Error::Closed)),
        }
    }

    fn fail(&mut self, error: Error) -> Error {
        self.broken = Some(error.clone());
        self.stop();
        error
    }

    fn receive(&mut self) -> Result<Reply> {
        if let Some(error) = &self.broken {
            return Err(error.clone());
        }
        match self.replies.recv_timeout(self.timeout) {
            Ok(Ok(data)) => Ok(Reply { data, pos: 0 }),
            Ok(Err(error)) => Err(self.fail(error)),
            Err(RecvTimeoutError::Timeout) => {
                let timeout = self.timeout;
                Err(self.fail(Error::Timeout(timeout)))
            }
            Err(RecvTimeoutError::Disconnected) => Err(self.fail(Error::Closed)),
        }
    }

    fn id(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    /// Sends one request and returns its reply, checked to be `expected` (a status other than OK is an error).
    fn call(&mut self, kind: u8, expected: u8, fill: impl FnOnce(&mut Packet)) -> Result<Reply> {
        let id = self.id();
        let mut packet = Packet::new(kind, id);
        fill(&mut packet);
        self.send_raw(packet.framed())?;
        let mut reply = self.receive()?;
        let got = reply.u8()?;
        if reply.u32()? != id {
            return Err(self.fail(Error::Protocol("The server sent a reply the app didn't expect. Reload to try again.".into())));
        }
        if got == STATUS {
            let code = reply.u32()?;
            if code != FX_OK {
                return Err(Error::Status { code, message: reply.lossy().unwrap_or_default() });
            }
        }
        if got != expected {
            return Err(Error::Protocol("The server sent a reply the app didn't expect. Reload to try again.".into()));
        }
        Ok(reply)
    }

    /// The server's absolute form of `path` (`.` is the login's home folder).
    pub fn realpath(&mut self, path: &str) -> Result<String> {
        let mut reply = self.call(REALPATH, NAME, |p| p.str(path))?;
        if reply.u32()? != 1 {
            return Err(Error::Protocol("The remote path can't be found.".into()));
        }
        reply.text()
    }

    /// Attributes of `path`, following a link when `follow` (stat) or of the link itself (lstat).
    pub fn stat(&mut self, path: &str, follow: bool) -> Result<Attrs> {
        self.call(if follow { STAT } else { LSTAT }, ATTRS, |p| p.str(path))?.attrs()
    }

    /// The link's own attributes.
    pub fn lstat(&mut self, path: &str) -> Result<Attrs> {
        self.stat(path, false)
    }

    /// Attributes of an open file.
    pub fn fstat(&mut self, handle: &Handle) -> Result<Attrs> {
        self.call(FSTAT, ATTRS, |p| p.bytes(&handle.0))?.attrs()
    }

    /// The link's own attributes, or None when nothing is at `path`.
    pub fn existing(&mut self, path: &str) -> Result<Option<Attrs>> {
        match self.lstat(path) {
            Ok(attrs) => Ok(Some(attrs)),
            Err(Error::Status { code: FX_NO_SUCH_FILE, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn opendir(&mut self, path: &str) -> Result<Handle> {
        Ok(Handle(self.call(OPENDIR, HANDLE, |p| p.str(path))?.bytes()?))
    }

    /// The next batch of entries, `.` and `..` included as the server sends them; None at the end.
    pub fn readdir(&mut self, handle: &Handle) -> Result<Option<Vec<Entry>>> {
        let mut reply = match self.call(READDIR, NAME, |p| p.bytes(&handle.0)) {
            Ok(reply) => reply,
            Err(Error::Status { code: FX_EOF, .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let count = reply.u32()?;
        if count == 0 {
            return Err(Error::Protocol("Empty SFTP directory response.".into()));
        }
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let name = reply.text()?;
            let longname = reply.lossy()?;
            let mut attrs = reply.attrs()?;
            // The long name reads like `ls -l`: mode, links, owner, group, …
            let columns: Vec<&str> = longname.split_whitespace().collect();
            if columns.len() > 4 {
                attrs.owner = Some(columns[2].to_string());
                attrs.group = Some(columns[3].to_string());
            }
            entries.push(Entry { name, longname, attrs });
        }
        Ok(Some(entries))
    }

    /// A folder's entries without `.` and `..`, in the server's order.
    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let handle = self.opendir(path)?;
        let listed = self.list_open(&handle);
        let closed = self.close(&handle);
        let entries = listed?;
        closed?;
        Ok(entries)
    }

    fn list_open(&mut self, handle: &Handle) -> Result<Vec<Entry>> {
        let mut items = Vec::new();
        while let Some(page) = self.readdir(handle)? {
            for entry in page {
                if entry.name == "." || entry.name == ".." {
                    continue;
                }
                validate_file_name(&entry.name)?;
                items.push(entry);
            }
        }
        Ok(items)
    }

    pub fn setstat(&mut self, path: &str, attrs: &SetAttrs) -> Result<()> {
        self.call(SETSTAT, STATUS, |p| {
            p.str(path);
            p.set_attrs(attrs);
        })
        .map(|_| ())
    }

    /// chmod: the permission bits of `mode` (setuid, setgid and sticky included).
    pub fn chmod(&mut self, path: &str, mode: u32) -> Result<()> {
        self.setstat(path, &SetAttrs { permissions: Some(mode & 0o7777), ..SetAttrs::default() })
    }

    /// chown by number; SFTP always sets both.
    pub fn chown(&mut self, path: &str, uid: u32, gid: u32) -> Result<()> {
        self.setstat(path, &SetAttrs { owner: Some((uid, gid)), ..SetAttrs::default() })
    }

    /// Makes a folder, with `mode` when given (the server's default otherwise).
    pub fn mkdir(&mut self, path: &str, mode: Option<u32>) -> Result<()> {
        self.call(MKDIR, STATUS, |p| {
            p.str(path);
            p.set_attrs(&SetAttrs { permissions: mode, ..SetAttrs::default() });
        })
        .map(|_| ())
    }

    /// Removes an empty folder.
    pub fn rmdir(&mut self, path: &str) -> Result<()> {
        self.call(RMDIR, STATUS, |p| p.str(path)).map(|_| ())
    }

    /// Removes a file or link.
    pub fn remove(&mut self, path: &str) -> Result<()> {
        self.call(REMOVE, STATUS, |p| p.str(path)).map(|_| ())
    }

    /// Renames `old` to `new`. Plain SFTP rename never replaces; with `replace`, OpenSSH's `posix-rename` does, and
    /// a server without it is refused.
    pub fn rename(&mut self, old: &str, new: &str, replace: bool) -> Result<()> {
        if !replace {
            return self.call(RENAME, STATUS, |p| {
                p.str(old);
                p.str(new);
            })
            .map(|_| ());
        }
        if !self.has_extension("posix-rename@openssh.com") {
            return Err(Error::other("This server cannot safely replace an existing file. Choose a new name."));
        }
        self.call(EXTENDED, STATUS, |p| {
            p.str("posix-rename@openssh.com");
            p.str(old);
            p.str(new);
        })
        .map(|_| ())
    }

    /// Where a link points.
    pub fn readlink(&mut self, path: &str) -> Result<String> {
        let mut reply = self.call(READLINK, NAME, |p| p.str(path))?;
        if reply.u32()? != 1 {
            return Err(Error::Protocol("The link can't be read.".into()));
        }
        reply.text()
    }

    /// Makes `link` point at `target`. OpenSSH's server reads the two paths in the opposite order to the draft
    /// (target first), and every server this app talks to is OpenSSH's, so they are sent that way.
    pub fn symlink(&mut self, target: &str, link: &str) -> Result<()> {
        self.call(SYMLINK, STATUS, |p| {
            p.str(target);
            p.str(link);
        })
        .map(|_| ())
    }

    /// Opens a file with `flags` (READ, WRITE, CREATE, TRUNCATE, EXCLUSIVE…); `mode` applies when it is created.
    pub fn open(&mut self, path: &str, flags: u32, mode: u32) -> Result<Handle> {
        let mut reply = self.call(OPEN, HANDLE, |p| {
            p.str(path);
            p.u32(flags);
            p.set_attrs(&SetAttrs { permissions: Some(mode), ..SetAttrs::default() });
        })?;
        Ok(Handle(reply.bytes()?))
    }

    /// Closes a file or folder handle. Some servers report a full disk only here.
    pub fn close(&mut self, handle: &Handle) -> Result<()> {
        self.call(CLOSE, STATUS, |p| p.bytes(&handle.0)).map(|_| ())
    }

    /// Up to `length` bytes at `offset`; empty at the end of the file.
    pub fn read(&mut self, handle: &Handle, offset: u64, length: u32) -> Result<Vec<u8>> {
        match self.call(READ_REQ, DATA, |p| {
            p.bytes(&handle.0);
            p.u64(offset);
            p.u32(length);
        }) {
            Ok(mut reply) => reply.bytes(),
            Err(Error::Status { code: FX_EOF, .. }) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn write(&mut self, handle: &Handle, offset: u64, data: &[u8]) -> Result<()> {
        self.call(WRITE_REQ, STATUS, |p| {
            p.bytes(&handle.0);
            p.u64(offset);
            p.bytes(data);
        })
        .map(|_| ())
    }

    fn post_read(&mut self, handle: &Handle, offset: u64, length: u32) -> Result<u32> {
        let id = self.id();
        let mut p = Packet::new(READ_REQ, id);
        p.bytes(&handle.0);
        p.u64(offset);
        p.u32(length);
        self.send_raw(p.framed())?;
        Ok(id)
    }

    /// Reads `handle` to its end with up to 16 requests in flight, so a slow link costs one round trip per 16 chunks
    /// instead of per chunk. `sink` gets the bytes in order; if it fails (a cancel), the replies still on their way
    /// are drained so the channel stays usable.
    pub fn read_all(&mut self, handle: &Handle, mut sink: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        use std::collections::HashMap;
        let mut pending: HashMap<u32, (u64, u32)> = HashMap::new();
        let mut received: HashMap<u64, Vec<u8>> = HashMap::new();
        let (mut next, mut delivered) = (0u64, 0u64);
        let mut reached_end = false;
        let outcome = (|| -> Result<()> {
            loop {
                while !reached_end && pending.len() < PIPELINE_DEPTH {
                    let id = self.post_read(handle, next, CHUNK)?;
                    pending.insert(id, (next, CHUNK));
                    next += CHUNK as u64;
                }
                if pending.is_empty() {
                    break;
                }
                let mut reply = self.receive()?;
                let kind = reply.u8()?;
                let Some((offset, length)) = pending.remove(&reply.u32()?) else {
                    return Err(self.fail(Error::Protocol("The server sent a reply the app didn't expect. Reload to try again.".into())));
                };
                if kind == STATUS {
                    let code = reply.u32()?;
                    if code != FX_EOF {
                        return Err(Error::Status { code, message: reply.lossy().unwrap_or_default() });
                    }
                    reached_end = true;
                    continue;
                }
                if kind != DATA {
                    return Err(Error::Protocol("The server sent a reply the app didn't expect. Reload to try again.".into()));
                }
                let bytes = reply.bytes()?;
                if bytes.is_empty() {
                    reached_end = true;
                    continue;
                }
                // A short read: ask again for the rest of that range.
                if (bytes.len() as u32) < length {
                    let rest = offset + bytes.len() as u64;
                    let id = self.post_read(handle, rest, length - bytes.len() as u32)?;
                    pending.insert(id, (rest, length - bytes.len() as u32));
                }
                received.insert(offset, bytes);
                while let Some(ready) = received.remove(&delivered) {
                    sink(&ready)?;
                    delivered += ready.len() as u64;
                }
            }
            Ok(())
        })();
        if let Err(error) = outcome {
            self.drain(pending.len());
            return Err(error);
        }
        if !received.is_empty() {
            return Err(Error::other("The server skipped part of the file; nothing was saved."));
        }
        Ok(())
    }

    /// Writes what `source` returns (None or empty at the end) from offset 0, with up to 16 writes in flight. On an
    /// error the outstanding replies are drained first.
    pub fn write_all(&mut self, handle: &Handle, mut source: impl FnMut() -> Result<Option<Vec<u8>>>) -> Result<u64> {
        use std::collections::HashSet;
        let mut pending: HashSet<u32> = HashSet::new();
        let mut offset = 0u64;
        let mut finished = false;
        let outcome = (|| -> Result<()> {
            loop {
                while !finished && pending.len() < PIPELINE_DEPTH {
                    let bytes = match source()? {
                        Some(bytes) if !bytes.is_empty() => bytes,
                        _ => {
                            finished = true;
                            break;
                        }
                    };
                    let id = self.id();
                    let mut p = Packet::new(WRITE_REQ, id);
                    p.bytes(&handle.0);
                    p.u64(offset);
                    p.bytes(&bytes);
                    self.send_raw(p.framed())?;
                    pending.insert(id);
                    offset += bytes.len() as u64;
                }
                if pending.is_empty() {
                    return Ok(());
                }
                let mut reply = self.receive()?;
                let kind = reply.u8()?;
                if !pending.remove(&reply.u32()?) || kind != STATUS {
                    return Err(self.fail(Error::Protocol("The server sent a reply the app didn't expect. Reload to try again.".into())));
                }
                let code = reply.u32()?;
                if code != FX_OK {
                    return Err(Error::Status { code, message: reply.lossy().unwrap_or_default() });
                }
            }
        })();
        if let Err(error) = outcome {
            self.drain(pending.len());
            return Err(error);
        }
        Ok(offset)
    }

    fn drain(&mut self, count: usize) {
        for _ in 0..count {
            if self.receive().is_err() {
                return;
            }
        }
    }

    /// Copies a whole file on the server itself (OpenSSH's `copy-data` extension), when the server has it.
    pub fn copy_data(&mut self, from: &Handle, to: &Handle) -> Result<()> {
        if !self.has_extension("copy-data") {
            return Err(Error::other("This server can't copy files itself."));
        }
        self.call(EXTENDED, STATUS, |p| {
            p.str("copy-data");
            p.bytes(&from.0);
            p.u64(0);
            p.u64(0);
            p.bytes(&to.0);
            p.u64(0);
        })
        .map(|_| ())
    }
}

impl Drop for SftpClient {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_packet(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header).map_err(|_| Error::Closed)?;
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_PACKET {
        return Err(Error::Protocol("The server sent a reply the app can't read. Reload to try again.".into()));
    }
    let mut data = vec![0u8; length];
    reader.read_exact(&mut data).map_err(|_| Error::Closed)?;
    Ok(data)
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn local_server() -> SftpClient {
    SftpClient::spawn(Command::new("/usr/libexec/sftp-server"), None).expect("the system sftp-server starts")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn scratch() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().to_string_lossy().into_owned();
        (dir, path)
    }

    #[test]
    fn paths_join_and_normalize() {
        assert_eq!(remote_join("/", "a"), "/a");
        assert_eq!(remote_join("/srv", "a"), "/srv/a");
        assert_eq!(normalize_path("/a/./b/../c/"), "/a/c");
        assert_eq!(normalize_path("/.."), "/");
        assert_eq!(parent_path("/a/b"), "/a");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(file_name("/a/b.txt"), "b.txt");
        assert!(validate_file_name("ok.txt").is_ok());
        for bad in ["", ".", "..", "a/b", "a\0b"] {
            assert!(validate_file_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_servers_name_never_leads_out_of_the_folder() {
        for name in ["ok.txt", "My File (1).txt", ".bashrc", "con-notes.txt", "COM10", "company", "ünï"] {
            assert!(local_name_ok(name, true) && local_name_ok(name, false), "{name}");
        }
        for name in ["", ".", "..", "a/b", "/a", "a/", "a\0b"] {
            assert!(!local_name_ok(name, true) && !local_name_ok(name, false), "{name:?}");
        }
        let windows_only = [
            r"..\..\x", r"C:\x", "C:x", "a:stream", "a<b", "a>b", "a\"b", "a|b", "a?", "a*", "a\nb", "a.", "a ", "CON", "nul.txt", "Aux .log",
            "com1", "LPT9.tar.gz", "COM¹", "conin$",
        ];
        for name in windows_only {
            assert!(!local_name_ok(name, true), "{name:?}");
        }
        assert!(validate_local_name("a/b").unwrap_err().to_string().contains("“a/b”"));
    }

    #[test]
    fn talks_to_the_system_sftp_server() {
        let (_dir, root) = scratch();
        let mut c = local_server();
        assert!(c.has_extension("posix-rename@openssh.com"));
        assert_eq!(c.realpath(&root).unwrap(), root);
        assert!(!c.realpath(".").unwrap().is_empty());

        // mkdir, open/write/close, stat, read back.
        let folder = remote_join(&root, "dir");
        c.mkdir(&folder, Some(0o750)).unwrap();
        assert!(c.stat(&folder, true).unwrap().is_dir());
        let file = remote_join(&folder, "a.txt");
        let h = c.open(&file, WRITE | CREATE | EXCLUSIVE, 0o640).unwrap();
        c.write(&h, 0, b"hello ").unwrap();
        c.write(&h, 6, b"world").unwrap();
        c.close(&h).unwrap();
        // Exclusive refuses a name that exists.
        assert_eq!(c.open(&file, WRITE | CREATE | EXCLUSIVE, 0o600).unwrap_err().status_code(), Some(FX_FAILURE));
        let attrs = c.stat(&file, false).unwrap();
        assert_eq!((attrs.size, attrs.mode.map(|m| m & 0o777)), (Some(11), Some(0o640)));
        assert!(attrs.is_file() && attrs.uid.is_some() && attrs.mtime.is_some());
        let h = c.open(&file, READ, 0).unwrap();
        assert_eq!(c.read(&h, 0, 100).unwrap(), b"hello world");
        assert!(c.read(&h, 100, 100).unwrap().is_empty());
        assert!(c.fstat(&h).unwrap().is_file());
        c.close(&h).unwrap();

        // Listing with long names (owner and group), setstat, links.
        c.chmod(&file, 0o600).unwrap();
        assert_eq!(c.stat(&file, true).unwrap().mode.unwrap() & 0o7777, 0o600);
        let me = c.stat(&file, true).unwrap();
        c.chown(&file, me.uid.unwrap(), me.gid.unwrap()).unwrap();
        c.setstat(&file, &SetAttrs { times: Some((1_000_000, 1_000_000)), ..SetAttrs::default() }).unwrap();
        assert_eq!(c.stat(&file, true).unwrap().mtime, Some(1_000_000));
        let link = remote_join(&folder, "link");
        c.symlink("a.txt", &link).unwrap();
        assert_eq!(c.readlink(&link).unwrap(), "a.txt");
        assert!(c.lstat(&link).unwrap().is_link());
        assert!(c.stat(&link, true).unwrap().is_file());
        let listed = c.list(&folder).unwrap();
        let mut names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "link"]);
        let entry = listed.iter().find(|e| e.name == "a.txt").unwrap();
        assert!(entry.attrs.owner.is_some() && entry.attrs.group.is_some(), "{}", entry.longname);

        // Rename never replaces unless asked; posix-rename does.
        let other = remote_join(&folder, "b.txt");
        c.rename(&file, &other, false).unwrap();
        assert_eq!(c.existing(&file).unwrap(), None);
        let h = c.open(&file, WRITE | CREATE | EXCLUSIVE, 0o600).unwrap();
        c.close(&h).unwrap();
        assert!(c.rename(&file, &other, false).is_err());
        c.rename(&file, &other, true).unwrap();
        assert_eq!(c.stat(&other, true).unwrap().size, Some(0));

        // Remove, rmdir; errors carry the server's status.
        assert!(c.rmdir(&folder).is_err());
        c.remove(&other).unwrap();
        c.remove(&link).unwrap();
        c.rmdir(&folder).unwrap();
        let missing = c.stat(&folder, false).unwrap_err();
        assert_eq!(missing.status_code(), Some(FX_NO_SUCH_FILE));
        assert!(missing.channel_is_fine());
        assert!(!missing.to_string().is_empty() && !missing.to_string().starts_with("SFTP"));
        assert!(c.list(&folder).is_err());
        // The channel still works after errors.
        assert!(c.stat(&root, true).unwrap().is_dir());
    }

    #[test]
    fn pipelined_transfers_round_trip_large_files() {
        let (_dir, root) = scratch();
        let mut c = local_server();
        let data: Vec<u8> = (0..(CHUNK as usize * 40 + 123)).map(|i| (i * 7 % 251) as u8).collect();
        let path = remote_join(&root, "big.bin");
        let h = c.open(&path, WRITE | CREATE | TRUNCATE, 0o600).unwrap();
        let mut chunks = data.chunks(CHUNK as usize).map(|c| c.to_vec());
        assert_eq!(c.write_all(&h, || Ok(chunks.next())).unwrap(), data.len() as u64);
        c.close(&h).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), data);
        let h = c.open(&path, READ, 0).unwrap();
        let mut back = Vec::new();
        c.read_all(&h, |b| {
            back.extend_from_slice(b);
            Ok(())
        })
        .unwrap();
        assert_eq!(back, data);
        // A sink that gives up mid-way (a cancel) leaves the channel usable.
        let mut seen = 0;
        let stopped = c.read_all(&h, |b| {
            seen += b.len();
            if seen > CHUNK as usize * 3 { Err(Error::other("Transfer cancelled.")) } else { Ok(()) }
        });
        assert_eq!(stopped, Err(Error::other("Transfer cancelled.")));
        c.close(&h).unwrap();
        assert_eq!(c.stat(&path, true).unwrap().size, Some(data.len() as u64));
    }

    #[test]
    fn a_server_that_stops_answering_times_out_and_closes_the_channel() {
        // A fake server that answers the handshake and then goes silent.
        let (server_out, client_in) = std::io::pipe().unwrap();
        let (mut client_out_reader, client_out) = std::io::pipe().unwrap();
        let mut writer = client_in;
        std::thread::spawn(move || {
            let mut header = [0u8; 4];
            let _ = client_out_reader.read_exact(&mut header);
            let mut init = vec![0u8; u32::from_be_bytes(header) as usize];
            let _ = client_out_reader.read_exact(&mut init);
            let _ = writer.write_all(&[0, 0, 0, 5, VERSION, 0, 0, 0, 3]);
            // Silence: keep reading requests, never answer.
            let mut sink = Vec::new();
            let _ = client_out_reader.read_to_end(&mut sink);
            drop(writer);
        });
        let mut c = SftpClient::new(server_out, client_out, None).unwrap();
        c.set_timeout(Duration::from_millis(300));
        let started = Instant::now();
        assert_eq!(c.stat("/", true), Err(Error::Timeout(Duration::from_millis(300))));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(c.stat("/", true).unwrap_err().to_string().contains("stopped responding"));
    }

    #[test]
    fn uploads_keep_at_most_sixteen_writes_in_flight() {
        // A fake server that answers the handshake, then answers one write at a time, only after the client has
        // stopped sending for a moment: how many it sent before stopping is how many it keeps in flight.
        let (server_out, client_in) = std::io::pipe().unwrap();
        let (mut requests, client_out) = std::io::pipe().unwrap();
        let mut replies = client_in;
        let (sent, arrived) = std::sync::mpsc::channel::<u32>();
        std::thread::spawn(move || {
            let packet = |r: &mut std::io::PipeReader| -> Option<Vec<u8>> {
                let mut header = [0u8; 4];
                r.read_exact(&mut header).ok()?;
                let mut body = vec![0u8; u32::from_be_bytes(header) as usize];
                r.read_exact(&mut body).ok()?;
                Some(body)
            };
            packet(&mut requests);
            while let Some(body) = packet(&mut requests) {
                if sent.send(u32::from_be_bytes([body[1], body[2], body[3], body[4]])).is_err() {
                    break;
                }
            }
        });
        let answering = std::thread::spawn(move || {
            let _ = replies.write_all(&[0, 0, 0, 5, VERSION, 0, 0, 0, 3]);
            let (mut waiting, mut most) = (std::collections::VecDeque::new(), 0);
            loop {
                match arrived.recv_timeout(Duration::from_millis(50)) {
                    Ok(id) => {
                        waiting.push_back(id);
                        most = most.max(waiting.len());
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => match waiting.pop_front() {
                        Some(id) => {
                            let mut reply = vec![0, 0, 0, 17, STATUS];
                            reply.extend_from_slice(&id.to_be_bytes());
                            reply.extend_from_slice(&[0; 12]);
                            let _ = replies.write_all(&reply);
                        }
                        None => return most,
                    },
                    Err(_) => return most,
                }
            }
        });
        let mut c = SftpClient::new(server_out, client_out, None).unwrap();
        let mut chunks = (0..40).map(|_| vec![7u8; CHUNK as usize]);
        assert_eq!(c.write_all(&Handle(b"h".to_vec()), || Ok(chunks.next())).unwrap(), 40 * CHUNK as u64);
        drop(c);
        assert_eq!(answering.join().unwrap(), PIPELINE_DEPTH);
        assert_eq!(PIPELINE_DEPTH, 16);
    }

    #[test]
    fn a_channel_that_ends_reports_closed() {
        let mut c = SftpClient::spawn(Command::new("/usr/libexec/sftp-server"), None).unwrap();
        c.stop();
        assert_eq!(c.stat("/", true), Err(Error::Closed));
        let refused = SftpClient::spawn(Command::new("/usr/bin/true"), None);
        assert_eq!(refused.err(), Some(Error::Closed));
    }

    #[test]
    fn the_preamble_reaches_the_server_before_the_handshake() {
        // A stand-in for `sudo -S`: reads one password line from standard input, then becomes the server.
        let script = "read -r pw; [ \"$pw\" = 'right pw' ] || exit 1; exec /usr/libexec/sftp-server";
        let mut ok = Command::new("/bin/sh");
        ok.args(["-c", script]);
        let mut c = SftpClient::spawn(ok, Some(b"right pw\n")).unwrap();
        assert!(c.stat("/", true).unwrap().is_dir());
        let mut wrong = Command::new("/bin/sh");
        wrong.args(["-c", script]);
        assert!(SftpClient::spawn(wrong, Some(b"wrong\n")).is_err());
    }
}
