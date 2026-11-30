//! The parity scene: a fixed, private state for screenshots and the feature tests.
//! Started with `--parity-scene main` (and `--test-bridge`); it keeps every file in a temporary folder, runs
//! `/bin/sh` with the prompt `$ ` in an empty home, and shows `parity@scene` as the title.

use std::collections::HashMap;
use std::path::PathBuf;

/// The shell a test copy runs: the same on every machine of a kind, without the user's startup files. The Mac's
/// /bin/sh is bash in POSIX mode; Linux runs bash the same way (Ubuntu's /bin/sh is dash, which has no line editing
/// or job control and takes Clear's redraw as part of the next command).
#[cfg(target_os = "macos")]
pub const SHELL: &str = "/bin/sh";
#[cfg(all(unix, not(target_os = "macos")))]
pub const SHELL: &str = "/bin/bash";
/// The test shell's arguments (see [`SHELL`]).
pub const SHELL_ARGS: &[&str] = if cfg!(all(unix, not(target_os = "macos"))) { &["--posix", "--norc", "--noprofile"] } else { &[] };
/// The shell a test copy runs: Command Prompt, which every Windows has.
#[cfg(windows)]
pub const SHELL: &str = "C:\\Windows\\System32\\cmd.exe";

#[derive(Clone, Debug)]
pub struct Scene {
    pub name: String,
    pub home: PathBuf,
    pub app_folder: PathBuf,
    pub test_bridge: bool,
    pub test_desktop: bool,
    /// A zsh or bash for new tabs, with the shell integration, instead of [`SHELL`] (the test bridge's
    /// `scene-shell`); its startup files are the scene's own, so none of the user's are read.
    pub shell: Option<String>,
}

pub const TITLE: &str = "parity@scene";

impl Scene {
    /// The scene the arguments ask for; None without one. Ends the app when its folder isn't safe to use.
    pub fn from_args(args: &[String]) -> Option<Scene> {
        let index = args.iter().position(|a| a == "--parity-scene")?;
        let name = args.get(index + 1)?.clone();
        let temp = std::env::temp_dir();
        let temp = ht_core::paths::canonical(&temp).unwrap_or(temp);
        let home = temp.join("herbs-parity");
        let app_folder = temp.join("herbs-parity-app");
        let _ = std::fs::create_dir_all(&home);
        // The bridge takes requests from this folder, so another account must not be able to write in it.
        if let Err(e) = ht_core::ssh::own_folder(&app_folder) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        let _ = std::fs::create_dir_all(app_folder.join("data"));
        Some(Scene {
            name,
            home,
            app_folder,
            test_bridge: args.iter().any(|a| a == "--test-bridge"),
            test_desktop: args.iter().any(|a| a == "--test-desktop"),
            shell: None,
        })
    }

    pub fn bridge_folder(&self) -> PathBuf {
        self.app_folder.join("bridge")
    }

    /// `/bin/sh` with no startup files, a fixed prompt and the scene's home.
    #[cfg(unix)]
    pub fn shell_env(&self) -> HashMap<String, String> {
        [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "HerbsTerminal"),
            ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
            ("LANG", "en_US.UTF-8"),
            ("PS1", "$ "),
            ("SHELL", "/bin/sh"),
            ("ENV", ""),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .chain([("HOME".to_string(), self.home.display().to_string())])
        .collect()
    }

    /// Command Prompt with the system's own environment, a fixed prompt and the scene's home.
    #[cfg(windows)]
    pub fn shell_env(&self) -> HashMap<String, String> {
        let mut env: HashMap<String, String> = std::env::vars().collect();
        // The prompt reports the folder (OSC 9;9), then shows "$ ".
        env.insert("PROMPT".into(), "$e]9;9;$p$e\\$$ ".into());
        env.insert("HOME".into(), self.home.display().to_string());
        env
    }
}
