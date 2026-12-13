//! The folder a tab's shell is in on the host it's logged in to, so the explorer can open there after a `cd`, as
//! MobaXterm's browser does. Nothing is installed or typed on the host: a second channel of the tab's login runs a
//! few lines of `sh` that find the tab's own shell through `/proc` (so on Linux hosts). Its processes carry the
//! login's `SSH_CONNECTION`, which names this computer's port.

use std::time::Duration;

use crate::ssh::{self, Endpoint};

/// Prints the folder. `@PORT@` is the login's port on this computer, or nothing when this channel rides the same
/// login. When several shells share it, the one whose terminal was used last is the tab's.
const SCRIPT: &str = r#"want=@PORT@
[ -n "$want" ] || { set -- $SSH_CONNECTION; want=$2; }
[ -n "$want" ] && [ -d /proc/self ] || exit 1
ours() { tr '\0' '\n' < "/proc/$1/environ" 2>/dev/null | grep -q "^SSH_CONNECTION=[^ ]* $want "; }
best= tty=
for d in /proc/[0-9]*; do
  p=${d#/proc/}
  [ -O "$d" ] || continue
  t=$(readlink "$d/fd/0" 2>/dev/null)
  case $t in /dev/pts/*) ;; *) continue ;; esac
  ours "$p" || continue
  parent=$(sed -n 's/^PPid:[[:space:]]*//p' "$d/status" 2>/dev/null)
  ours "$parent" && continue
  if [ -z "$best" ] || [ -n "$(find "$t" -newer "$tty" 2>/dev/null)" ]; then best=$p tty=$t; fi
done
[ -n "$best" ] || exit 1
front=$(ps -o tpgid= -p "$best" 2>/dev/null | tr -d ' ')
readlink "/proc/$front/cwd" 2>/dev/null || readlink "/proc/$best/cwd"
"#;

/// The folder the tab's shell (or the program in front of it) is in on the host; None when it can't be told.
/// `ssh_pid` is the tab's ssh, needed on Windows only, where a second channel is a login of its own.
pub fn ask(endpoint: &Endpoint, ssh_pid: Option<u32>) -> Option<String> {
    #[cfg(windows)]
    let port = local_port(ssh_pid?, endpoint.port)?.to_string();
    #[cfg(not(windows))]
    let port = {
        let _ = ssh_pid;
        String::new()
    };
    let mut options = ssh::side_options(endpoint);
    options.push("-T".into());
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let mut command = std::process::Command::new(ssh::ssh_program());
    command.args(endpoint.ssh_args(&options)).arg("sh -s").envs(ssh::side_environment(endpoint));
    let (code, out) = ssh::output_with_timeout(command, Some(SCRIPT.replace("@PORT@", &port).as_bytes()), Duration::from_secs(8))?;
    (code == Some(0)).then(|| folder(&String::from_utf8_lossy(&out))).flatten()
}

/// The folder in the script's answer: its last line (a host's startup files may print others first).
fn folder(answer: &str) -> Option<String> {
    let line = answer.lines().next_back()?.trim_end_matches('\r');
    (line.starts_with('/') && !line.ends_with(" (deleted)")).then(|| line.to_string())
}

/// The folder in an OSC 7 report (`file://host/path`) from another machine; None from this one, whose shell may
/// have reported before the login.
pub fn reported(value: &str, local_host: &str) -> Option<String> {
    let rest = value.strip_prefix("file://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let short = |name: &str| name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    (!host.is_empty() && host != "localhost" && short(host) != short(local_host)).then(|| crate::title::percent_decode(path))
}

/// The port of this computer that process `pid` is connected from, to `remote` on the other end.
#[cfg(windows)]
fn local_port(pid: u32, remote: u16) -> Option<u16> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_ALL};
    // Rows of 32-bit numbers; where each holds the local port, the remote port and the process.
    for (family, row, local, far, owner) in [(2u32, 6usize, 2usize, 4usize, 5usize), (23, 14, 5, 11, 13)] {
        let mut size = 0u32;
        // SAFETY: a size query with no buffer, as the call documents.
        unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, family, TCP_TABLE_OWNER_PID_ALL, 0) };
        // Room for connections made meanwhile.
        let mut table = vec![0u32; size as usize / 4 + 512];
        size = (table.len() * 4) as u32;
        // SAFETY: the buffer is writable for the size given, and the call writes no more.
        if unsafe { GetExtendedTcpTable(table.as_mut_ptr().cast(), &mut size, 0, family, TCP_TABLE_OWNER_PID_ALL, 0) } != 0 {
            continue;
        }
        let port = |value: u32| u16::from_be((value & 0xffff) as u16);
        let found = table[1..].chunks_exact(row).take(table[0] as usize).find(|r| r[owner] == pid && port(r[far]) == remote);
        if let Some(r) = found {
            return Some(port(r[local]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_and_reports_give_a_folder_on_the_host_only() {
        assert_eq!(folder("Welcome!\n/srv/www files\n").as_deref(), Some("/srv/www files"));
        assert_eq!(folder("/srv/gone (deleted)\n"), None);
        assert_eq!(folder(""), None);
        assert_eq!(folder("sh: not found"), None);
        assert_eq!(reported("file://web1/srv/a%20b", "studio.local").as_deref(), Some("/srv/a b"));
        assert_eq!(reported("file://studio/Users/herb", "studio.local"), None);
        assert_eq!(reported("file:///Users/herb", "studio"), None);
    }
}
