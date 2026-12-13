//! File transfers and file actions over one SFTP channel: uploads and downloads of files and folder trees, copies,
//! moves, renames and deletes on the host, and Administrator mode's root SFTP session.
//!
//! Nothing is overwritten: clashes get Finder-style "name copy" names. Uploads land under an unguessable temporary
//! name opened exclusively and are renamed into place, so an interrupted upload never leaves a half-written file
//! under the real name and nothing planted at that name is written through.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::sftp::{self, Error, Result, SftpClient, file_name, normalize_path, parent_path, remote_join};
use crate::ssh::{self, Endpoint, shell_quote};

/// The message of a cancelled transfer.
pub const CANCELLED: &str = "Transfer cancelled.";

/// True when `error` is a cancel rather than a failure.
pub fn is_cancelled(error: &Error) -> bool {
    matches!(error, Error::Other(m) if m == CANCELLED)
}

/// A rename done by a move, kept for Undo and Redo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: String,
    pub to: String,
}

/// The `n`th free name for `name`: "a.txt" → "a copy.txt", "a copy 2.txt", … (`n` = 0 is the name itself).
fn copy_name(name: &str, n: usize) -> String {
    if n == 0 {
        return name.to_string();
    }
    // As Finder: the extension is what follows the last dot, unless the name starts with it or ends with it.
    let (base, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    if n == 1 { format!("{base} copy{ext}") } else { format!("{base} copy {n}{ext}") }
}

/// A local path in `folder` for `name` that doesn't exist yet, Finder style.
pub fn local_destination(name: &str, folder: &Path) -> PathBuf {
    (0..)
        .map(|n| folder.join(copy_name(name, n)))
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .unwrap_or_else(|| folder.join(name))
}

/// Bytes in a local file, or in a folder tree (links not followed).
pub fn local_size(path: &Path) -> u64 {
    let Ok(info) = std::fs::metadata(path) else { return 0 };
    if !info.is_dir() {
        return info.len();
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(t) if t.is_file() => total += entry.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    total
}

/// "Permission denied" from this computer or an SFTP server: the case Administrator mode solves.
pub fn is_permission_error(message: &str) -> bool {
    let text = message.to_lowercase();
    text.contains("permission") || text.contains("not permitted") || text.contains("sftp 3:")
}

fn local_error(error: std::io::Error, path: &Path) -> Error {
    Error::other(format!("{}: {error}", path.display()))
}

/// Streams files and folders over one SFTP channel, reporting bytes to `progress` and stopping when the cancel
/// flag is set.
pub struct Transfer<'a> {
    pub client: &'a mut SftpClient,
    progress: Box<dyn FnMut(u64) + 'a>,
    cancel: Option<&'a AtomicBool>,
}

impl<'a> Transfer<'a> {
    pub fn new(client: &'a mut SftpClient) -> Self {
        Transfer { client, progress: Box::new(|_| {}), cancel: None }
    }

    /// Gets the bytes moved by each step, as they go.
    pub fn with_progress(mut self, progress: impl FnMut(u64) + 'a) -> Self {
        self.progress = Box::new(progress);
        self
    }

    /// Stops the transfer at the next chunk once `flag` is set.
    pub fn with_cancel(mut self, flag: &'a AtomicBool) -> Self {
        self.cancel = Some(flag);
        self
    }

    fn check_cancelled(&self) -> Result<()> {
        check(self.cancel)
    }

    /// A remote path in `folder` for `name` that doesn't exist yet, Finder style.
    pub fn destination(&mut self, name: &str, folder: &str) -> Result<String> {
        for n in 0.. {
            let candidate = remote_join(folder, &copy_name(name, n));
            if self.client.existing(&candidate)?.is_none() {
                return Ok(candidate);
            }
        }
        unreachable!("the range never ends")
    }

    /// Uploads `local` (a file or a folder tree) into `folder` under a free name; returns where it went.
    pub fn upload_into(&mut self, local: &Path, folder: &str) -> Result<String> {
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        sftp::validate_file_name(&name)?;
        let target = self.destination(&name, folder)?;
        self.upload(local, &target)?;
        Ok(target)
    }

    /// Uploads `local` to `remote`, which must not exist. The picked item is followed if it is a link; inside a
    /// folder, links to folders are skipped (a link such as `loop -> ..` can't recurse forever) and links to files
    /// upload their contents.
    pub fn upload(&mut self, local: &Path, remote: &str) -> Result<()> {
        self.upload_item(local, remote, true)
    }

    fn upload_item(&mut self, local: &Path, remote: &str, top: bool) -> Result<()> {
        self.check_cancelled()?;
        let own = std::fs::symlink_metadata(local).map_err(|e| local_error(e, local))?;
        let followed = std::fs::metadata(local).map_err(|e| local_error(e, local))?;
        if followed.is_dir() {
            if own.file_type().is_symlink() && !top {
                return Ok(());
            }
            self.client.mkdir(remote, None)?;
            let mut children: Vec<PathBuf> =
                std::fs::read_dir(local).map_err(|e| local_error(e, local))?.flatten().map(|e| e.path()).collect();
            children.sort();
            for child in children {
                let name = child.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.upload_item(&child, &remote_join(remote, &name), false)?;
            }
            return Ok(());
        }
        // No setuid, setgid or sticky bits: an Administrator mode upload must not hand them to root's files.
        let mode = local_mode(&followed) & 0o777;
        // An unguessable name opened exclusively, so nothing planted at that name (a symlink, say) is written through.
        let part = remote_join(&parent_path(remote), &format!(".{}.{}.herbsterminal-part", file_name(remote), ssh::random_hex(4)));
        let mut source = File::open(local).map_err(|e| local_error(e, local))?;
        let handle = self.client.open(&part, sftp::WRITE | sftp::CREATE | sftp::EXCLUSIVE, mode)?;
        let cancel = self.cancel;
        let progress = &mut self.progress;
        let written = self.client.write_all(&handle, || {
            check(cancel)?;
            let mut chunk = vec![0u8; sftp::CHUNK as usize];
            let count = read_full(&mut source, &mut chunk).map_err(|e| local_error(e, local))?;
            chunk.truncate(count);
            progress(count as u64);
            Ok(Some(chunk))
        });
        let outcome = written
            .and_then(|_| self.client.close(&handle))
            .and_then(|_| self.client.rename(&part, remote, false));
        if outcome.is_err() {
            let _ = self.client.close(&handle);
            let _ = self.client.remove(&part);
        }
        outcome
    }

    /// Downloads `remote` into the local `folder` under a free name; returns where it went.
    pub fn download_into(&mut self, remote: &str, folder: &Path) -> Result<PathBuf> {
        sftp::validate_local_name(file_name(remote))?;
        let target = local_destination(file_name(remote), folder);
        self.download(remote, &target)?;
        Ok(target)
    }

    /// Downloads `remote` (a file or a folder tree) to `local`, which must not exist. Files are written beside it
    /// under a temporary name and moved into place when complete.
    pub fn download(&mut self, remote: &str, local: &Path) -> Result<()> {
        self.download_item(remote, local, true)
    }

    fn download_item(&mut self, remote: &str, local: &Path, top: bool) -> Result<()> {
        self.check_cancelled()?;
        let Some(attrs) = self.entry_attrs(remote, top)? else { return Ok(()) };
        if attrs.is_dir() {
            std::fs::create_dir(local).map_err(|e| local_error(e, local))?;
            for entry in self.client.list(remote)? {
                sftp::validate_local_name(&entry.name)?;
                self.download_item(&remote_join(remote, &entry.name), &local.join(&entry.name), false)?;
            }
            return Ok(());
        }
        if std::fs::symlink_metadata(local).is_ok() {
            return Err(Error::other(format!("“{}” already exists.", local.display())));
        }
        let part_name = format!(".{}.{}.herbsterminal-part", local.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), ssh::random_hex(4));
        let part = local.with_file_name(part_name);
        // Made before anything can fail, so a name that's already there is never the one cleaned up.
        let mut target = create_private(&part).map_err(|e| local_error(e, &part))?;
        let outcome = (|| -> Result<()> {
            let handle = self.client.open(remote, sftp::READ, 0)?;
            let cancel = self.cancel;
            let progress = &mut self.progress;
            let read = self.client.read_all(&handle, |chunk| {
                check(cancel)?;
                target.write_all(chunk).map_err(|e| local_error(e, &part))?;
                progress(chunk.len() as u64);
                Ok(())
            });
            let _ = self.client.close(&handle);
            read?;
            target.flush().map_err(|e| local_error(e, &part))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = downloaded_mode(attrs.mode, umask());
                target.set_permissions(std::fs::Permissions::from_mode(mode)).map_err(|e| local_error(e, &part))?;
            }
            std::fs::rename(&part, local).map_err(|e| local_error(e, local))
        })();
        drop(target);
        if outcome.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        outcome
    }

    /// Copies `source` (a file or folder tree) on the host to `target`, which must not exist. With OpenSSH's
    /// `copy-data` extension the host copies each file itself; otherwise the bytes pass through a private temporary
    /// file here (one channel can't read and write in the same pipeline).
    pub fn copy(&mut self, source: &str, target: &str) -> Result<()> {
        self.copy_item(source, target, true)
    }

    fn copy_item(&mut self, source: &str, target: &str, top: bool) -> Result<()> {
        self.check_cancelled()?;
        let Some(attrs) = self.entry_attrs(source, top)? else { return Ok(()) };
        if attrs.is_dir() {
            let children = self.client.list(source)?;
            self.client.mkdir(target, None)?;
            for entry in children {
                self.copy_item(&remote_join(source, &entry.name), &remote_join(target, &entry.name), false)?;
            }
            return Ok(());
        }
        let input = self.client.open(source, sftp::READ, 0)?;
        // The target is always a new name; opening it exclusively never writes through something already there.
        let output = match self.client.open(target, sftp::WRITE | sftp::CREATE | sftp::EXCLUSIVE, attrs.mode.unwrap_or(0o644) & 0o777) {
            Ok(output) => output,
            Err(error) => {
                let _ = self.client.close(&input);
                return Err(error);
            }
        };
        let copied = if self.client.has_extension("copy-data") {
            let done = self.client.copy_data(&input, &output);
            if done.is_ok() {
                (self.progress)(attrs.size.unwrap_or(0));
            }
            done
        } else {
            self.copy_through_here(&input, &output)
        };
        let _ = self.client.close(&input);
        // Some servers report a full disk or quota only when the file is closed.
        let closed = self.client.close(&output);
        copied.and(closed)
    }

    fn copy_through_here(&mut self, input: &sftp::Handle, output: &sftp::Handle) -> Result<()> {
        let staging = std::env::temp_dir().join(format!("herbsterminal-copy-{}", ssh::random_hex(8)));
        let mut file = create_private(&staging).map_err(|_| Error::other("Couldn't stage the copy on this computer."))?;
        let outcome = (|| -> Result<()> {
            let cancel = self.cancel;
            let progress = &mut self.progress;
            self.client.read_all(input, |chunk| {
                check(cancel)?;
                file.write_all(chunk).map_err(|e| local_error(e, &staging))?;
                progress(chunk.len() as u64 / 2);
                Ok(())
            })?;
            use std::io::Seek;
            file.seek(std::io::SeekFrom::Start(0)).map_err(|e| local_error(e, &staging))?;
            self.client.write_all(output, || {
                check(cancel)?;
                let mut chunk = vec![0u8; sftp::CHUNK as usize];
                let count = read_full(&mut file, &mut chunk).map_err(|e| local_error(e, &staging))?;
                chunk.truncate(count);
                progress(count as u64 - count as u64 / 2);
                Ok(Some(chunk))
            })?;
            Ok(())
        })();
        let _ = std::fs::remove_file(&staging);
        outcome
    }

    /// The item to transfer at `path`: `top` (the picked item) is followed if it is a link. Inside a tree, a link
    /// to a folder gives None (skipped) and a link to a file gives the file.
    fn entry_attrs(&mut self, path: &str, top: bool) -> Result<Option<sftp::Attrs>> {
        let own = self.client.stat(path, top)?;
        if top || !own.is_link() {
            return Ok(Some(own));
        }
        let target = self.client.stat(path, true)?;
        Ok(if target.is_dir() { None } else { Some(target) })
    }

    /// Copy then Paste on the host: duplicates each of `paths` into `folder` under a free name. A folder can't be
    /// copied into itself.
    pub fn copy_into(&mut self, paths: &[String], folder: &str) -> Result<Vec<String>> {
        let mut made = Vec::new();
        let target_folder = normalize_path(folder);
        for path in paths {
            let source = normalize_path(path);
            if target_folder == source || target_folder.starts_with(&format!("{source}/")) {
                return Err(Error::other(format!("“{}” can't be copied into itself.", file_name(path))));
            }
            let target = self.destination(file_name(path), folder)?;
            self.copy(path, &target)?;
            made.push(target);
        }
        Ok(made)
    }

    /// Cut then Paste on the host: renames each of `paths` into `folder` under a free name (items already there
    /// stay). A folder can't be moved into itself. The moves are returned for Undo.
    pub fn move_into(&mut self, paths: &[String], folder: &str) -> Result<Vec<Move>> {
        let mut moves = Vec::new();
        let target_folder = normalize_path(folder);
        for path in paths {
            if parent_path(path) == target_folder {
                continue;
            }
            if target_folder.starts_with(&format!("{}/", normalize_path(path))) || target_folder == normalize_path(path) {
                return Err(Error::other(format!("“{}” can't be moved into itself.", file_name(path))));
            }
            let target = self.destination(file_name(path), folder)?;
            self.client.rename(path, &target, false)?;
            moves.push(Move { from: path.clone(), to: target });
        }
        Ok(moves)
    }

    /// Renames `name` in `folder` to `new_name`, refusing a name that exists. The move is returned for Undo.
    pub fn rename(&mut self, folder: &str, name: &str, new_name: &str) -> Result<Move> {
        sftp::validate_file_name(new_name)?;
        let (from, to) = (remote_join(folder, name), remote_join(folder, new_name));
        if self.client.existing(&to)?.is_some() {
            return Err(Error::other(format!("An item named “{new_name}” already exists here.")));
        }
        self.client.rename(&from, &to, false)?;
        Ok(Move { from, to })
    }

    /// Undoes (or redoes) `moves`, newest first; returns the moves that reverse this.
    pub fn revert(&mut self, moves: &[Move]) -> Result<Vec<Move>> {
        let mut back = Vec::new();
        for step in moves.iter().rev() {
            if self.client.existing(&step.from)?.is_some() {
                return Err(Error::other(format!("“{}” already exists, so it can't be put back.", file_name(&step.from))));
            }
            self.client.rename(&step.to, &step.from, false)?;
            back.push(Move { from: step.to.clone(), to: step.from.clone() });
        }
        Ok(back)
    }

    /// New Folder: a folder under a free name; returns its path.
    pub fn new_folder(&mut self, name: &str, folder: &str) -> Result<String> {
        sftp::validate_file_name(name)?;
        let path = self.destination(name, folder)?;
        self.client.mkdir(&path, None)?;
        Ok(path)
    }

    /// New File: an empty file under a free name; returns its path.
    pub fn new_file(&mut self, name: &str, folder: &str) -> Result<String> {
        sftp::validate_file_name(name)?;
        let path = self.destination(name, folder)?;
        let handle = self.client.open(&path, sftp::WRITE | sftp::CREATE | sftp::EXCLUSIVE, 0o644)?;
        self.client.close(&handle)?;
        Ok(path)
    }

    /// Permanently deletes a remote file or folder tree (SFTP only removes empty folders, so children go first).
    /// Links are removed, never followed.
    ///
    /// `as_root` (Administrator mode): SFTP removes by path, so another account that could change a folder in the
    /// tree could swap it for a link mid-delete and point root's deletes elsewhere. As root, a folder is only emptied
    /// when root owns it and the folder holding it, and no other account can write to them; otherwise nothing more
    /// is deleted and the error says why.
    pub fn remove(&mut self, path: &str, as_root: bool) -> Result<()> {
        self.remove_item(path, as_root, true)
    }

    fn remove_item(&mut self, path: &str, as_root: bool, top: bool) -> Result<()> {
        self.check_cancelled()?;
        let attrs = self.client.lstat(path)?;
        if !attrs.is_dir() {
            return self.client.remove(path);
        }
        if as_root {
            if top {
                let parent = parent_path(path);
                let parent_attrs = self.client.lstat(&parent)?;
                require_root_only(&parent, &parent_attrs, path)?;
            }
            require_root_only(path, &attrs, path)?;
        }
        for entry in self.client.list(path)? {
            self.remove_item(&remote_join(path, &entry.name), as_root, false)?;
        }
        self.client.rmdir(path)
    }

    /// Bytes in a remote file or folder tree (links inside followed as the transfer would).
    pub fn size(&mut self, remote: &str) -> Result<u64> {
        let attrs = self.client.stat(remote, true)?;
        if !attrs.is_dir() {
            return Ok(attrs.size.unwrap_or(0));
        }
        let mut total = 0;
        for entry in self.client.list(remote)? {
            if entry.attrs.is_link() {
                continue;
            }
            total += self.size(&remote_join(remote, &entry.name))?;
        }
        Ok(total)
    }

    /// A whole remote file, for the text editor; refuses anything over `limit` bytes.
    pub fn read_file(&mut self, path: &str, limit: usize) -> Result<Vec<u8>> {
        let attrs = self.client.stat(path, true)?;
        if attrs.is_dir() {
            return Err(Error::other(format!("“{}” is a folder.", file_name(path))));
        }
        let too_big = || Error::other(format!("“{}” is larger than {} MB, too big to edit here.", file_name(path), limit / 1_048_576));
        if attrs.size.is_some_and(|s| s > limit as u64) {
            return Err(too_big());
        }
        let handle = self.client.open(path, sftp::READ, 0)?;
        let mut data = Vec::new();
        let read = self.client.read_all(&handle, |chunk| {
            data.extend_from_slice(chunk);
            if data.len() > limit { Err(too_big()) } else { Ok(()) }
        });
        let _ = self.client.close(&handle);
        read.map(|_| data)
    }

    /// Saves the text editor's file: written in full under an unguessable name next to it, then renamed over it,
    /// so a dropped connection never leaves it half written. Its permissions are kept.
    pub fn replace(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let mode = self.client.stat(path, true).ok().and_then(|a| a.mode).unwrap_or(0o644) & 0o777;
        let part = remote_join(&parent_path(path), &format!(".{}.{}.herbsterminal-part", file_name(path), ssh::random_hex(4)));
        let handle = self.client.open(&part, sftp::WRITE | sftp::CREATE | sftp::EXCLUSIVE, mode)?;
        let mut chunks = data.chunks(sftp::CHUNK as usize);
        let outcome = self
            .client
            .write_all(&handle, || Ok(chunks.next().map(<[u8]>::to_vec)))
            .and_then(|_| self.client.close(&handle))
            .and_then(|_| self.client.rename(&part, path, true));
        if outcome.is_err() {
            let _ = self.client.close(&handle);
            let _ = self.client.remove(&part);
        }
        outcome
    }
}

/// A new file only this account can read; never one that's already there, nor through a link.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// A downloaded file's permissions: the host's under this account's umask, as an upload gets the host's umask, without
/// setuid, setgid or sticky bits. The owner can always read it.
#[cfg(unix)]
fn downloaded_mode(remote: Option<u32>, umask: u32) -> u32 {
    (remote.unwrap_or(0o666) & 0o777 & !umask) | 0o400
}

/// This process's umask, which can only be read by setting it; done once, and closed to others meanwhile.
#[cfg(unix)]
fn umask() -> u32 {
    static UMASK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *UMASK.get_or_init(|| {
        // SAFETY: umask only swaps the process's file mode mask and cannot fail.
        let mask = unsafe { libc::umask(0o077) };
        // SAFETY: as above.
        unsafe { libc::umask(mask) };
        u32::from(mask)
    })
}

fn check(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|f| f.load(Ordering::SeqCst)) { Err(Error::other(CANCELLED)) } else { Ok(()) }
}

fn read_full(source: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match source.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

#[cfg(unix)]
fn local_mode(info: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    info.permissions().mode()
}

#[cfg(not(unix))]
fn local_mode(info: &std::fs::Metadata) -> u32 {
    if info.permissions().readonly() { 0o444 } else { 0o644 }
}

/// Spec §5, deleting as root: `folder` must be owned by root and writable by no other account. Group write is fine
/// for root's group and the administrators' group (80), whose members can use sudo anyway.
fn require_root_only(folder: &str, attrs: &sftp::Attrs, deleting: &str) -> Result<()> {
    let mode = attrs.mode.unwrap_or(0o7777);
    let trusted_group = matches!(attrs.gid, Some(0) | Some(80));
    if attrs.uid == Some(0) && mode & 0o002 == 0 && (mode & 0o020 == 0 || trusted_group) {
        return Ok(());
    }
    Err(Error::other(format!(
        "“{}” wasn't deleted as root: {folder} can be changed by another account, which could redirect the deletion. Turn off Administrator mode to delete it with your own account's access.",
        file_name(deleting)
    )))
}

// MARK: Administrator mode

/// Where Administrator mode runs its root SFTP session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminTarget {
    /// This computer.
    Local,
    /// The tab's host, over its shared connection.
    Remote(Endpoint),
}

impl AdminTarget {
    pub fn label(&self) -> String {
        match self {
            AdminTarget::Local if cfg!(target_os = "macos") => "this Mac".into(),
            AdminTarget::Local => "this computer".into(),
            AdminTarget::Remote(endpoint) => endpoint.host.clone(),
        }
    }
}

/// Finds the system SFTP server, wherever its OpenSSH package put it.
pub const SERVER_SEARCH: &str = "for p in /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server /usr/lib/ssh/sftp-server \
/usr/libexec/sftp-server /usr/lib/sftp-server /usr/sbin/sftp-server; do \
if [ -x \"$p\" ]; then exec \"$p\"; fi; done; echo \"no sftp-server found\" >&2; exit 127";

/// How long a sudo check may take.
pub const SUDO_TIMEOUT: Duration = Duration::from_secs(20);

const SUDO: &str = "/usr/bin/sudo";

/// The program and arguments that run `sudo <sudo_args> <command>` on `target`: the system sudo here, or `sudo` on
/// the host over the tab's connection (never a new login). No password is ever among them.
pub fn admin_invocation(target: &AdminTarget, sudo_args: &[&str], command: &[&str]) -> (PathBuf, Vec<String>) {
    admin_invocation_with(Path::new(SUDO), target, sudo_args, command)
}

fn admin_invocation_with(sudo: &Path, target: &AdminTarget, sudo_args: &[&str], command: &[&str]) -> (PathBuf, Vec<String>) {
    match target {
        AdminTarget::Local => (sudo.to_path_buf(), sudo_args.iter().chain(command).map(|s| s.to_string()).collect()),
        AdminTarget::Remote(endpoint) => {
            let remote: Vec<String> = std::iter::once(&"sudo").chain(sudo_args).chain(command).map(|w| shell_quote(w)).collect();
            let mut options = ssh::side_options(endpoint);
            options.push("-T".into());
            let options: Vec<&str> = options.iter().map(String::as_str).collect();
            let mut args = endpoint.ssh_args(&options);
            args.push(remote.join(" "));
            (ssh::ssh_program(), args)
        }
    }
}

/// Environment for the command [`admin_invocation`] gives (the askpass helper on Windows, see
/// [`ssh::side_environment`]).
pub fn admin_environment(target: &AdminTarget) -> Vec<(String, String)> {
    match target {
        AdminTarget::Local => Vec::new(),
        AdminTarget::Remote(endpoint) => ssh::side_environment(endpoint),
    }
}

fn server_command(target: &AdminTarget) -> Vec<&'static str> {
    match target {
        AdminTarget::Local if cfg!(target_os = "macos") => vec!["/usr/libexec/sftp-server"],
        _ => vec!["/bin/sh", "-c", SERVER_SEARCH],
    }
}

fn run_sudo(sudo: &Path, target: &AdminTarget, sudo_args: &[&str], input: Option<&str>) -> Option<i32> {
    let (program, args) = admin_invocation_with(sudo, target, sudo_args, &[]);
    let mut command = std::process::Command::new(program);
    ssh::hidden(&mut command).args(args).envs(admin_environment(target));
    let (code, _) = ssh::output_with_timeout(command, Some(input.unwrap_or("").as_bytes()), SUDO_TIMEOUT)?;
    code
}

/// True unless sudo works without a password for this account on `target`.
pub fn admin_needs_password(target: &AdminTarget) -> bool {
    run_sudo(Path::new(SUDO), target, &["-n", "-v"], None) != Some(0)
}

/// Checks the password on its own first: a wrong one must never reach the SFTP session, where sudo would wait for
/// another attempt. The password goes to `sudo -S` on standard input.
pub fn admin_check_password(target: &AdminTarget, password: &str) -> bool {
    check_password_with(Path::new(SUDO), target, password)
}

fn check_password_with(sudo: &Path, target: &AdminTarget, password: &str) -> bool {
    run_sudo(sudo, target, &["-S", "-k", "-v", "-p", ""], Some(&format!("{password}\n"))) == Some(0)
}

/// Starts the root SFTP session: the system `sftp-server` under sudo. `password` (None for password-free sudo)
/// reaches `sudo -S` once on standard input before the handshake, and isn't kept.
pub fn admin_open_session(target: &AdminTarget, password: Option<&str>) -> Result<SftpClient> {
    open_session_with(Path::new(SUDO), target, password)
}

fn open_session_with(sudo: &Path, target: &AdminTarget, password: Option<&str>) -> Result<SftpClient> {
    let sudo_args: &[&str] = if password.is_some() { &["-S", "-k", "-p", ""] } else { &["-n"] };
    let (program, args) = admin_invocation_with(sudo, target, sudo_args, &server_command(target));
    let mut command = std::process::Command::new(program);
    ssh::hidden(&mut command).args(args).envs(admin_environment(target));
    let preamble = password.map(|p| format!("{p}\n").into_bytes());
    SftpClient::spawn(command, preamble.as_deref())
        .map_err(|e| Error::other(format!("Couldn't start the administrator session on {}: {e}", target.label())))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        (dir, path)
    }

    fn s(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn tree(root: &Path) {
        std::fs::create_dir_all(root.join("sub/deeper")).unwrap();
        std::fs::write(root.join("a.txt"), b"alpha").unwrap();
        std::fs::write(root.join("sub/b.bin"), vec![7u8; 200_000]).unwrap();
        std::fs::write(root.join("sub/deeper/c"), b"").unwrap();
        std::os::unix::fs::symlink("..", root.join("sub/loop")).unwrap();
        std::os::unix::fs::symlink("a.txt", root.join("link-to-file")).unwrap();
    }

    fn listing(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned();
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    stack.push(entry.path());
                    out.push(format!("{rel}/"));
                } else {
                    out.push(format!("{rel}={}", std::fs::read(entry.path()).map(|d| d.len()).unwrap_or(0)));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn copy_names_follow_finder() {
        assert_eq!(copy_name("a.txt", 1), "a copy.txt");
        assert_eq!(copy_name("a.txt", 3), "a copy 3.txt");
        assert_eq!(copy_name("folder", 2), "folder copy 2");
        assert_eq!(copy_name(".bashrc", 1), ".bashrc copy");
        assert_eq!(copy_name("x.tar.gz", 1), "x.tar copy.gz");
        let (_d, root) = scratch();
        std::fs::write(root.join("a.txt"), b"").unwrap();
        assert_eq!(local_destination("a.txt", &root), root.join("a copy.txt"));
        assert_eq!(local_destination("b.txt", &root), root.join("b.txt"));
    }

    #[test]
    fn trees_round_trip_skipping_links_to_folders() {
        let (_d, root) = scratch();
        let source = root.join("src");
        tree(&source);
        let remote = root.join("remote");
        std::fs::create_dir(&remote).unwrap();
        let mut client = sftp::local_server();
        let sent = AtomicU64::new(0);
        let uploaded = Transfer::new(&mut client)
            .with_progress(|n| {
                sent.fetch_add(n, Ordering::SeqCst);
            })
            .upload_into(&source, &s(&remote))
            .unwrap();
        assert_eq!(uploaded, s(&remote.join("src")));
        assert_eq!(sent.load(Ordering::SeqCst), 5 + 200_000 + 5);
        // The link to a folder is skipped; the link to a file uploads its contents. No staging files are left.
        assert_eq!(
            listing(&remote.join("src")),
            ["a.txt=5", "link-to-file=5", "sub/", "sub/b.bin=200000", "sub/deeper/", "sub/deeper/c=0"]
        );
        // A second upload gets a "copy" name, never an overwrite.
        assert_eq!(Transfer::new(&mut client).upload_into(&source, &s(&remote)).unwrap(), s(&remote.join("src copy")));

        // Download it back next to the original.
        let back = root.join("back");
        std::fs::create_dir(&back).unwrap();
        let mut transfer = Transfer::new(&mut client);
        let got = transfer.download_into(&s(&remote.join("src")), &back).unwrap();
        assert_eq!(got, back.join("src"));
        assert_eq!(listing(&got), listing(&remote.join("src")));
        assert_eq!(transfer.download_into(&s(&remote.join("src/a.txt")), &back).unwrap(), back.join("a.txt"));
        assert_eq!(transfer.download_into(&s(&remote.join("src/a.txt")), &back).unwrap(), back.join("a copy.txt"));
        assert_eq!(transfer.size(&s(&remote.join("src"))).unwrap(), 200_010);
        assert_eq!(local_size(&source), 200_005);
    }

    #[test]
    fn uploads_drop_setuid_and_setgid_bits() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, root) = scratch();
        let file = root.join("tool");
        std::fs::write(&file, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o6755)).unwrap();
        let mut client = sftp::local_server();
        let target = s(&root.join("uploaded"));
        Transfer::new(&mut client).upload(&file, &target).unwrap();
        assert_eq!(client.stat(&target, true).unwrap().mode.unwrap() & 0o7777, 0o755);
    }

    #[test]
    fn uploads_are_staged_and_cancel_leaves_nothing_behind() {
        let (_d, root) = scratch();
        let big = root.join("big.bin");
        std::fs::write(&big, vec![1u8; sftp::CHUNK as usize * 50]).unwrap();
        let target = root.join("out");
        std::fs::create_dir(&target).unwrap();
        let mut client = sftp::local_server();
        let flag = AtomicBool::new(false);
        let mut seen = Vec::new();
        let outcome = Transfer::new(&mut client)
            .with_cancel(&flag)
            .with_progress(|n| {
                // The staging file has an unguessable name while it's written, never the real one.
                if seen.is_empty() {
                    seen = std::fs::read_dir(&target).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                }
                if n > 0 {
                    flag.store(true, Ordering::SeqCst);
                }
            })
            .upload(&big, &s(&target.join("big.bin")));
        assert!(is_cancelled(&outcome.unwrap_err()));
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with(".big.bin.") && seen[0].ends_with(".herbsterminal-part"), "{seen:?}");
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        // The channel is still usable after the cancel.
        Transfer::new(&mut client).upload(&big, &s(&target.join("big.bin"))).unwrap();
        assert_eq!(std::fs::metadata(target.join("big.bin")).unwrap().len(), sftp::CHUNK as u64 * 50);

        // A cancelled download leaves no partial file either.
        flag.store(true, Ordering::SeqCst);
        let local = root.join("dl.bin");
        let outcome = Transfer::new(&mut client).with_cancel(&flag).download(&s(&target.join("big.bin")), &local);
        assert!(is_cancelled(&outcome.unwrap_err()));
        assert!(!local.exists());
        let left: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains("part")).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn downloads_are_staged_privately_under_an_unguessable_name() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, root) = scratch();
        let source = root.join("secret");
        std::fs::write(&source, b"data").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o6640)).unwrap();
        let out = root.join("out");
        std::fs::create_dir(&out).unwrap();
        // A link planted at a guessable name is neither written through nor in the way.
        let victim = root.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, out.join(".secret.herbsterminal-part")).unwrap();
        let mut client = sftp::local_server();
        let mut seen = Vec::new();
        Transfer::new(&mut client)
            .with_progress(|_| {
                for entry in std::fs::read_dir(&out).unwrap().flatten().filter(|e| e.file_type().unwrap().is_file()) {
                    seen.push((entry.file_name().to_string_lossy().into_owned(), entry.metadata().unwrap().permissions().mode() & 0o777));
                }
            })
            .download(&s(&source), &out.join("secret"))
            .unwrap();
        assert!(!seen.is_empty());
        for (name, mode) in &seen {
            assert!(name.len() == ".secret.12345678.herbsterminal-part".len() && name.ends_with(".herbsterminal-part"), "{seen:?}");
            assert_eq!(*mode, 0o600);
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert_eq!(std::fs::read(out.join("secret")).unwrap(), b"data");
        let mode = std::fs::metadata(out.join("secret")).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, (0o640 & !umask()) | 0o400);
        assert_eq!(downloaded_mode(Some(0o100777), 0o022), 0o755);
        assert_eq!(downloaded_mode(Some(0o106755), 0o077), 0o700);
        assert_eq!(downloaded_mode(None, 0o022), 0o644);
        assert_eq!(downloaded_mode(Some(0o100000), 0o022), 0o400);
        assert!(create_private(&out.join(".secret.herbsterminal-part")).is_err());
    }

    #[test]
    fn a_name_that_cannot_be_used_here_is_refused_before_anything_is_written() {
        let (_d, root) = scratch();
        let mut client = sftp::local_server();
        let refused = Transfer::new(&mut client).download_into("/srv/..", &root).unwrap_err().to_string();
        assert!(refused.contains("“..” wasn't downloaded"), "{refused}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn staging_never_writes_through_a_planted_link() {
        let (_d, root) = scratch();
        let victim = root.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let mut client = sftp::local_server();
        // Exclusive open refuses an existing name, even a link pointing elsewhere.
        std::os::unix::fs::symlink(&victim, root.join("planted")).unwrap();
        let refused = client.open(&s(&root.join("planted")), sftp::WRITE | sftp::CREATE | sftp::EXCLUSIVE, 0o600);
        assert!(refused.is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
    }

    #[test]
    fn copies_moves_renames_and_deletes_on_the_host() {
        let (_d, root) = scratch();
        tree(&root.join("t"));
        std::fs::create_dir(root.join("dest")).unwrap();
        let mut client = sftp::local_server();
        let mut transfer = Transfer::new(&mut client);
        let t = s(&root.join("t"));
        let dest = s(&root.join("dest"));

        // Copy a tree on the host, twice: the second gets a copy name.
        assert_eq!(transfer.copy_into(std::slice::from_ref(&t), &dest).unwrap(), [s(&root.join("dest/t"))]);
        assert_eq!(transfer.copy_into(std::slice::from_ref(&t), &dest).unwrap(), [s(&root.join("dest/t copy"))]);
        assert_eq!(listing(&root.join("dest/t")), ["a.txt=5", "link-to-file=5", "sub/", "sub/b.bin=200000", "sub/deeper/", "sub/deeper/c=0"]);
        // A folder can't go into itself.
        let inside = s(&root.join("t/sub"));
        assert!(transfer.copy_into(std::slice::from_ref(&t), &inside).unwrap_err().to_string().contains("can't be copied into itself"));
        assert!(transfer.move_into(std::slice::from_ref(&t), &inside).unwrap_err().to_string().contains("can't be moved into itself"));

        // Move, then undo and redo it.
        let a = s(&root.join("t/a.txt"));
        let moves = transfer.move_into(std::slice::from_ref(&a), &dest).unwrap();
        assert_eq!(moves, [Move { from: a.clone(), to: s(&root.join("dest/a.txt")) }]);
        let back = transfer.revert(&moves).unwrap();
        assert!(root.join("t/a.txt").exists() && !root.join("dest/a.txt").exists());
        transfer.revert(&back).unwrap();
        assert!(root.join("dest/a.txt").exists());
        // Moving into the folder it's already in does nothing.
        assert!(transfer.move_into(&[s(&root.join("dest/a.txt"))], &dest).unwrap().is_empty());

        // Rename refuses a name that exists.
        assert!(transfer.rename(&dest, "a.txt", "t").unwrap_err().to_string().contains("already exists"));
        assert_eq!(transfer.rename(&dest, "a.txt", "renamed.txt").unwrap().to, s(&root.join("dest/renamed.txt")));
        assert_eq!(transfer.new_folder("untitled folder", &dest).unwrap(), s(&root.join("dest/untitled folder")));
        assert_eq!(transfer.new_folder("untitled folder", &dest).unwrap(), s(&root.join("dest/untitled folder copy")));
        assert_eq!(transfer.new_file("note.txt", &dest).unwrap(), s(&root.join("dest/note.txt")));

        // Editor saves keep the mode and replace in place.
        let note = s(&root.join("dest/note.txt"));
        transfer.replace(&note, b"edited").unwrap();
        assert_eq!(transfer.read_file(&note, 1024).unwrap(), b"edited");
        assert!(transfer.read_file(&note, 3).is_err());
        assert_eq!(client_mode(&mut transfer, &note), 0o644);

        // Recursive delete removes links without following them.
        transfer.remove(&s(&root.join("dest/t")), false).unwrap();
        assert!(!root.join("dest/t").exists());
        assert!(root.join("t/sub/b.bin").exists());
        // As root, a folder this account owns is refused before anything is deleted.
        let refused = transfer.remove(&s(&root.join("dest/t copy")), true).unwrap_err();
        assert!(refused.to_string().contains("wasn't deleted as root"), "{refused}");
        assert!(root.join("dest/t copy/sub/b.bin").exists());
    }

    fn client_mode(transfer: &mut Transfer, path: &str) -> u32 {
        transfer.client.stat(path, true).unwrap().mode.unwrap() & 0o777
    }

    #[test]
    fn root_delete_rule_trusts_only_root_owned_closed_folders() {
        let attrs = |uid: u32, gid: u32, mode: u32| sftp::Attrs { uid: Some(uid), gid: Some(gid), mode: Some(0o040000 | mode), ..Default::default() };
        assert!(require_root_only("/x", &attrs(0, 0, 0o755), "/x/y").is_ok());
        assert!(require_root_only("/x", &attrs(0, 80, 0o775), "/x/y").is_ok());
        assert!(require_root_only("/x", &attrs(0, 20, 0o775), "/x/y").is_err());
        assert!(require_root_only("/x", &attrs(0, 0, 0o1777), "/x/y").is_err());
        assert!(require_root_only("/x", &attrs(501, 0, 0o700), "/x/y").is_err());
    }

    #[test]
    fn administrator_mode_gives_the_password_once_on_standard_input() {
        let (_d, root) = scratch();
        // A stand-in for sudo: refuses -n, checks the -S password line, then runs the command as given.
        let fake = root.join("sudo");
        std::fs::write(
            &fake,
            "#!/bin/sh\nlog=\"$0.args\"; echo \"$*\" >> \"$log\"\nwhile [ $# -gt 0 ]; do case \"$1\" in -n) exit 1;; -S) read -r pw; [ \"$pw\" = 'open sesame' ] || exit 1;; -p) shift;; -*) ;; *) break;; esac; shift; done\n[ $# -eq 0 ] && exit 0\nexec \"$@\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(!check_password_with(&fake, &AdminTarget::Local, "wrong"));
        assert!(check_password_with(&fake, &AdminTarget::Local, "open sesame"));
        assert!(open_session_with(&fake, &AdminTarget::Local, None).is_err());
        let mut session = open_session_with(&fake, &AdminTarget::Local, Some("open sesame")).unwrap();
        assert!(session.stat(&s(&root), true).unwrap().is_dir());
        let logged = std::fs::read_to_string(root.join("sudo.args")).unwrap();
        assert!(!logged.contains("open sesame"), "{logged}");
        assert!(logged.contains("-S -k -p  /usr/libexec/sftp-server"), "{logged}");
    }

    #[test]
    fn administrator_mode_on_a_host_rides_the_tab_connection() {
        let endpoint = Endpoint::new("host", 22, "me");
        let (program, args) = admin_invocation(&AdminTarget::Remote(endpoint), &["-S", "-k", "-p", ""], &["/bin/sh", "-c", SERVER_SEARCH]);
        assert_eq!(program, ssh::ssh_program());
        let joined = args.join(" ");
        assert!(joined.contains(&format!("-o {} -o BatchMode=yes -T", ssh::FAILING_PROXY)));
        assert!(joined.contains(&format!("ControlPath={}", ssh::control_path())));
        assert!(args.last().unwrap().starts_with("sudo -S -k -p '' /bin/sh -c 'for p in"));
        assert_eq!(AdminTarget::Local.label(), "this Mac");
        let (local, local_args) = admin_invocation(&AdminTarget::Local, &["-n", "-v"], &[]);
        assert_eq!((local, local_args), (PathBuf::from("/usr/bin/sudo"), vec!["-n".to_string(), "-v".to_string()]));
        assert!(is_permission_error("SFTP 3: Permission denied"));
    }

    #[test]
    fn copies_pass_through_here_when_the_host_cant_copy_itself() {
        let (_d, root) = scratch();
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(root.join("in"), &data).unwrap();
        let mut client = sftp::local_server();
        let input = client.open(&s(&root.join("in")), sftp::READ, 0).unwrap();
        let output = client.open(&s(&root.join("out")), sftp::WRITE | sftp::CREATE | sftp::EXCLUSIVE, 0o600).unwrap();
        let moved = AtomicU64::new(0);
        let mut transfer = Transfer::new(&mut client).with_progress(|n| {
            moved.fetch_add(n, Ordering::SeqCst);
        });
        transfer.copy_through_here(&input, &output).unwrap();
        transfer.client.close(&input).unwrap();
        transfer.client.close(&output).unwrap();
        drop(transfer);
        assert_eq!(std::fs::read(root.join("out")).unwrap(), data);
        assert_eq!(moved.load(Ordering::SeqCst), data.len() as u64);
    }

    /// Live: with `HERBS_TEST_SSH` set to a host this account reaches with a key (an alias works), a real master
    /// connection is opened with the app's options, checked, used for SFTP and a tree round trip, then closed.
    #[test]
    fn live_shared_connection_carries_sftp() {
        let Ok(host) = std::env::var("HERBS_TEST_SSH") else { return };
        let resolved = ssh::resolve(&Endpoint::new(host.clone(), 22, "")).unwrap();
        let endpoint = Endpoint::new(host, resolved.port.unwrap_or(22), resolved.user.unwrap_or_default());
        let mut args = ssh::master_args(&endpoint);
        args.splice(0..0, ["-o", "BatchMode=yes", "-N", "-f"].map(String::from));
        assert_eq!(ssh::run_ssh(&args, &[], Duration::from_secs(30)), Some(0));
        assert!(ssh::is_connected(&endpoint));
        let outcome = std::panic::catch_unwind(|| {
            let mut client = SftpClient::connect(&endpoint).unwrap();
            let home = client.realpath(".").unwrap();
            let remote = remote_join(&home, &format!(".herbs-live-{}", ssh::random_hex(4)));
            client.mkdir(&remote, None).unwrap();
            let (_d, root) = scratch();
            tree(&root.join("t"));
            let mut transfer = Transfer::new(&mut client);
            let up = transfer.upload_into(&root.join("t"), &remote).unwrap();
            let back = transfer.download_into(&up, &root).unwrap();
            assert_eq!(back, root.join("t copy"));
            assert_eq!(listing(&back), ["a.txt=5", "link-to-file=5", "sub/", "sub/b.bin=200000", "sub/deeper/", "sub/deeper/c=0"]);
            transfer.remove(&remote, false).unwrap();
            assert_eq!(transfer.client.existing(&remote).unwrap(), None);
        });
        assert!(ssh::close_master(&endpoint));
        assert!(!ssh::is_connected(&endpoint));
        // Without the master, a channel fails at once instead of logging in again.
        assert!(SftpClient::connect(&endpoint).is_err());
        outcome.unwrap();
    }
}
