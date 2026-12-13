//! Where the app keeps its files.
//!
//! Settings, logins and the saved session live in one folder per account:
//! macOS `~/Library/Application Support/HerbsTerminal`, Linux `$XDG_CONFIG_HOME/herbs-terminal`,
//! Windows `%APPDATA%\HerbsTerminal`. A test copy (`HERBS_DATA_DIR` set) keeps everything in that folder instead,
//! so tests never read or write the user's own files.

use std::path::{Path, PathBuf};

/// The path with every link resolved, in the form people and shells read: on Windows `C:\Users\…`, never the
/// `\\?\C:\…` form the system returns, which Command Prompt and many programs refuse.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        let text = real.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return Ok(PathBuf::from(rest));
        }
    }
    Ok(real)
}

/// Creates a new file only this account can read and write, private from the moment it exists: mode 0600 on Unix;
/// on Windows an access list that grants this account alone and inherits nothing from the folder.
pub fn create_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
    }
    #[cfg(windows)]
    {
        windows_private::create(path)
    }
}

#[cfg(windows)]
mod windows_private {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW};
    use windows_sys::Win32::Security::{GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// This account's security id, as text (`S-1-5-21-…`).
    fn user_sid() -> std::io::Result<String> {
        // SAFETY: standard token query: the token handle is closed, the buffer is sized by the first call, and the
        // string ConvertSidToStringSidW allocates is freed with LocalFree.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut size = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut size);
            let mut buffer = vec![0u8; size as usize];
            let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size, &mut size);
            CloseHandle(token);
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let user = &*(buffer.as_ptr() as *const TOKEN_USER);
            let mut text: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let length = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    pub fn create(path: &Path) -> std::io::Result<std::fs::File> {
        // A protected list (P) with one entry: full access (FA) for this account.
        let sddl: Vec<u16> = format!("D:P(A;;FA;;;{})", user_sid()?).encode_utf16().chain([0]).collect();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the descriptor is built from a valid SDDL string and freed with LocalFree after CreateFileW has
        // copied it; the handle CreateFileW returns is owned by the File made from it.
        unsafe {
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let handle = CreateFileW(wide.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, &attributes, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut());
            LocalFree(descriptor);
            if handle == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error());
            }
            Ok(std::fs::File::from_raw_handle(handle))
        }
    }
}

/// The app's own data folder (created on first use, mode 0700 on Unix).
pub fn data_dir() -> PathBuf {
    let dir = match std::env::var_os("HERBS_DATA_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => default_data_dir(),
    };
    ensure_private_dir(&dir);
    dir
}

fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::data_dir().unwrap_or_else(home).join("HerbsTerminal")
    }
    #[cfg(windows)]
    {
        dirs::config_dir().unwrap_or_else(home).join("HerbsTerminal")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs::config_dir().unwrap_or_else(home).join("herbs-terminal")
    }
}

/// The user's home folder, or the scene's home in a test copy (`HERBS_HOME`).
pub fn home() -> PathBuf {
    match std::env::var_os("HERBS_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
    }
}

/// True in a private test copy: it never restores or saves the user's session and uses only `HERBS_DATA_DIR`.
pub fn is_test_copy() -> bool {
    std::env::var_os("HERBS_DATA_DIR").is_some_and(|d| !d.is_empty())
}

/// The login and snippet database.
pub fn logins_db() -> PathBuf {
    data_dir().join("logins.sqlite3")
}

/// Settings and profiles (JSON).
pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

/// The saved session (windows and tabs).
pub fn session_file() -> PathBuf {
    data_dir().join("session.json")
}

/// Creates `dir` if needed; on Unix makes it private to this account.
pub fn ensure_private_dir(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
}

/// Shows `path` with the home folder as `~`.
pub fn tilde(path: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    if path == home {
        "~".to_string()
    } else if let Some(rest) = path.strip_prefix(home).filter(|r| r.starts_with('/')) {
        format!("~{rest}")
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::tilde;

    #[test]
    fn home_shows_as_tilde() {
        assert_eq!(tilde("/Users/a", "/Users/a"), "~");
        assert_eq!(tilde("/Users/a/src", "/Users/a/"), "~/src");
        assert_eq!(tilde("/Users/ab", "/Users/a"), "/Users/ab");
        assert_eq!(tilde("/tmp", ""), "/tmp");
    }
}
