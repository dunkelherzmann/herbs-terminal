# Herb's Terminal

Herb's Terminal is a terminal for administrators. It manages local files and remote Linux, macOS and Windows machines over SSH.

Each tab pairs a shell with a file explorer. When the shell connects to another machine, the explorer follows it to the same host and account, so the shell, files, transfers, text editing and permissions are all in one tab.

<p align="center"><img src="design/main-window.png" width="520" alt="Herb's Terminal's main window on macOS, with two tabs"></p>

It runs on macOS 15 or later (Apple silicon), Windows 10 and 11 (64-bit) and Linux (x86_64, as a Flatpak or a single file), with the same window on all three.

## Features

- A file explorer in the style of Thunar, with a built-in text editor. It follows the shell when you SSH to another host, and reuses that connection, so you log in once.
- MultiExec: type into several terminals at once, as in MobaXterm.
- Run Command on Hosts: one command on several machines, with each host's result.
- A login vault for SSH logins, encrypted with AES-256 under an Administrator Password, and snippets it can type into the terminal for you.
- Administrator mode: work on files as root, on this Mac or on the host, over SFTP with sudo.
- Split panes, horizontal and vertical, in every tab.
- Keep on Top: keep the app's windows above other apps, full-screen ones included.
- Session restore: after a restart, tabs reopen where you left them.
- iTerm2 color presets: import any `.itermcolors` theme.
- Uploads and downloads with progress, cancel and retry.

- Macros: record what you type with its pauses and play it again, kept in the encrypted vault.
- Marks to jump between prompts, clickable links, a tab overview, printing, a read-only mode, and shortcuts you can change.

`SPECIFICATION.md` describes how everything works.

## Installing

Ready-made files for all three systems are on the [Releases](https://github.com/dunkelherzmann/herbs-terminal/releases) page, with their checksums in `SHA256SUMS.txt`. They aren't signed by Apple or Microsoft, so each system asks once before opening them, as described below. Or build it yourself (further down).

**macOS** (15 or later, Apple silicon): download `Herbs-Terminal-<version>-macOS.zip`, open it, and move **Herb's Terminal** to Applications. macOS refuses it the first time: go to System Settings ▸ Privacy & Security and click **Open Anyway**, or run

```sh
sudo xattr -cr "/Applications/Herb's Terminal.app"
```

It also runs from any other folder, without installing.

**Linux** (x86_64): download `Herbs-Terminal-<version>-linux-x86_64.flatpak`, then run:

```sh
flatpak install --user Herbs-Terminal-<version>-linux-x86_64.flatpak
flatpak run org.herbsterminal.app
```

This also installs the GNOME 49 runtime from Flathub if you don't have it yet. To use it without installing, download `herbs-terminal-<version>-linux-x86_64` and make it executable (`chmod +x`). That file needs a recent system (glibc 2.44, as in Ubuntu 26.10), so use the Flatpak on older ones.

**Windows** (10 or 11, 64-bit): the simplest way is the install script. Open PowerShell as administrator (right-click Start ▸ **Terminal (Admin)**) and paste:

```powershell
irm https://github.com/dunkelherzmann/herbs-terminal/releases/latest/download/install-windows.ps1 | iex
```

It downloads the latest installer, checks it against the release's `SHA256SUMS.txt` and installs the app for every account in Program Files. SmartScreen doesn't step in, because it only checks files a browser marked as downloaded, and no security setting is changed. Run it again to update. Notes:

- **Administrator rights are needed.** If you start it without them, Windows asks.
- **Smart App Control** (Windows 11) blocks every unsigned program. If it's On, the script stops and says so. It doesn't turn it off for you.

Or download `Herbs-Terminal-<version>-Windows-Setup.exe` and open it: SmartScreen says "Windows protected your PC", so click **More info**, then **Run anyway**. The zip holds the same installer with the install script beside it. To use it without installing, download `Herbs-Terminal-<version>-Windows-portable.exe` and open it. Settings ▸ Apps removes the installed one.

Quit a running copy before you update it. Settings and saved logins are kept. They live in `~/Library/Application Support/HerbsTerminal` on the Mac, `~/.config/herbs-terminal` on Linux (`~/.var/app/org.herbsterminal.app/config/herbs-terminal` for the Flatpak) and `%APPDATA%\HerbsTerminal` on Windows.

### Building it yourself

You need git and [Rust](https://rustup.rs) on every system. Clone it first:

```sh
git clone https://github.com/dunkelherzmann/herbs-terminal.git
cd herbs-terminal
```

- **macOS:** `xcode-select --install` once, then `macos/scripts/build.sh --install`. An app built on your own Mac opens without a warning.
- **Linux:** `sh linux/scripts/flatpak.sh --install`, which fetches the Flatpak builder and the GNOME 49 SDK if they're missing. `sh linux/scripts/portable.sh` makes the single file.
- **Windows:** the Visual Studio Build Tools (C++) and [Inno Setup 6](https://jrsoftware.org/isinfo.php), then `powershell -ExecutionPolicy Bypass -File windows\scripts\build.ps1 -Install`.

## Before you use it

- **It's a testing app.** Keep another way into your servers, and back up anything you edit or delete as root.
- **It isn't signed** by Apple or Microsoft. If you pass your build on, macOS and Windows warn whoever opens it. On Windows, Smart App Control blocks it while that's On.
- **A forgotten Administrator Password can't be recovered.** You would have to enter your logins again. Without one, logins are stored as plain text, after the app asks you twice.
- **Administrator mode is root.** What you delete there on a host is gone; there's no Trash.
- **What it needs from the system:** `ssh`, `sftp-server` and `sudo` on macOS and Linux, and Windows' own OpenSSH client. It never uses other copies of them from Homebrew or PATH, so your `~/.ssh/config` and SSH agent work as usual.
- **Windows:** the explorer follows a connection made with Connect via SSH or a saved login. An `ssh` typed into the terminal isn't followed yet.
- **Linux:** Keep on Top isn't available yet; use your desktop's Always on Top. In the Flatpak, the explorer shows the sandbox's own `/usr` and `/etc`. The terminal itself runs on your computer.
- **Screen readers** can read the terminal's text, but new output isn't announced yet.

Known problems and what's planned are in [bugs.md](bugs.md) and [enhancements.md](enhancements.md).

## Development

```sh
cargo build -p herbs-terminal                  # build the app
cargo test --workspace                         # unit and window tests
scripts/check.sh mac                           # what's checked before a merge: lints, tests, secrets, advisories
python3 parity/tests/run.py                    # the feature tests, through the app's test bridge
```

The feature tests start private copies of the app that never touch your own settings, logins or clipboard.

## Project layout

```
core/            ht-core: SSH, SFTP, the login vault, settings, file operations, shell integration
app/             the window: egui and alacritty_terminal
macos/scripts/   build.sh, which builds and signs the app bundle
macos/Assets/    the app icon
linux/           the Flatpak, the portable build and the test session
windows/         build.ps1, the installer and its install script
parity/          the feature list and the feature tests
scripts/         version.sh, check.sh, mutants.sh and release.sh
dist/            build output (gitignored)
```

## Built with

| Dependency | Version | License |
|---|---|---|
| [egui and eframe](https://github.com/emilk/egui) | 0.37 | MIT or Apache-2.0 |
| [alacritty_terminal](https://github.com/alacritty/alacritty) | 0.26 | Apache-2.0 |
| [arboard](https://github.com/1Password/arboard) | 3.7 | MIT or Apache-2.0 |
| [rfd](https://github.com/PolyMeilex/rfd) | 0.18 | MIT |

The full list is in `Cargo.lock`; third-party notices are in [NOTICES](NOTICES).

## Versioning

Versions are `major.minor.patch`. [`VERSION`](VERSION) holds the major and minor number, and the patch number is the count of commits since `VERSION` last changed, so it rises with every push to `main`. `scripts/version.sh` prints the current version, and the build uses it.

## License

Herb's Terminal is free and open source under the [MIT License](LICENSE): use it, change it and share it, for personal or commercial work. Keep the copyright and license notice with any copy. Third-party components keep their own licenses.

## Support

Herb's Terminal is a testing app, shared publicly so others can benefit from it. It is provided as is: no support is promised or given.

Copyright © 2026 Herbert Cisneros, developed with AI coding assistance.
