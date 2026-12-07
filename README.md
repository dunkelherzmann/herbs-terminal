<p align="center">
  <img src="app/assets/icon-256.png" width="128" height="128" alt="Herb's Terminal icon: the text &gt; HT_ in light letters, centred on a black rounded square">
</p>

<h1 align="center">Herb's Terminal</h1>

<p align="center">
  <b>A terminal for administrators, on macOS, Linux and Windows.</b><br>
  Each tab pairs a shell with a file explorer. When the shell connects to another machine over SSH,<br>
  the explorer follows it to the same host and account: shell, files, transfers, editing and permissions in one tab.
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/core-Rust-b7410e?style=flat-square&logo=rust">
  <img alt="macOS · Linux · Windows" src="https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-1f6feb?style=flat-square">
  <a href="https://github.com/dunkelherzmann/herbs-terminal/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/dunkelherzmann/herbs-terminal?style=flat-square&label=release&color=3a3a3a"></a>
  <a href="https://github.com/dunkelherzmann/herbs-terminal/actions/workflows/build.yml"><img alt="Build" src="https://img.shields.io/github/actions/workflow/status/dunkelherzmann/herbs-terminal/build.yml?branch=main&style=flat-square&label=build"></a>
  <img alt="MIT licence" src="https://img.shields.io/badge/licence-MIT-3a3a3a?style=flat-square">
</p>

<p align="center">
  <a href="https://github.com/dunkelherzmann/herbs-terminal/releases/latest"><img alt="Get the latest release" src="https://img.shields.io/badge/Get%20the%20latest%20release-1f6feb?style=for-the-badge&logo=github&logoColor=white" height="40"></a>
</p>

<p align="center">
  <a href="#downloads"><b>Download Herb's Terminal</b></a> ·
  <a href="https://github.com/dunkelherzmann/herbs-terminal/releases">Releases</a> ·
  <a href="SPECIFICATION.md">Specification</a> ·
  <a href="#herbs-apps">Herb's apps</a>
</p>

<br>

<p align="center">
  <img src="design/main-window.png" alt="Herb's Terminal's main window on macOS: a toolbar of icon buttons, two tabs named web1 and db1, and a shell on web1 listing a site's folder and running a deploy script" width="100%">
  <br>
  <sub>The main window on a Mac, with a tab on each of two servers. Linux and Windows show the same window.</sub>
</p>

<p align="center">
  <a href="#how-it-works">How it works</a> ·
  <a href="#features">Features</a> ·
  <a href="#keyboard-shortcuts">Shortcuts</a> ·
  <a href="#downloads">Downloads</a> ·
  <a href="#before-you-use-it">Before you use it</a> ·
  <a href="#build-from-source">Build</a> ·
  <a href="#status">Status</a>
</p>

<br>

<table>
  <tr>
    <td width="25%" valign="top">
      <h3>🗂️&nbsp;&nbsp;Explorer</h3>
      A file explorer beside every shell, with a text editor, that follows the shell over SSH on the same connection.
    </td>
    <td width="25%" valign="top">
      <h3>🖧&nbsp;&nbsp;Many hosts</h3>
      Type into several terminals at once with MultiExec, or run one command on many machines and see each result.
    </td>
    <td width="25%" valign="top">
      <h3>🔐&nbsp;&nbsp;Login vault</h3>
      SSH logins, snippets and macros, encrypted with AES-256 under an Administrator Password.
    </td>
    <td width="25%" valign="top">
      <h3>🛡️&nbsp;&nbsp;Administrator</h3>
      Work on files as root, on this computer or on the host, over SFTP with sudo.
    </td>
  </tr>
</table>

<br>

## How it works

1. **Open a tab:** a shell on this computer, with the explorer showing the same folder.
2. **Connect:** type `ssh`, or use Connect via SSH or a saved login.
3. **Follow:** the explorer moves to the same host and account, and reuses the shell's connection, so you log in once.
4. **Work:** browse, upload, download, edit text and change permissions there, as yourself or as root.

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

How each part works is in [SPECIFICATION.md](SPECIFICATION.md).

## Keyboard shortcuts

The menus follow macOS Terminal and show each shortcut beside its command. On Linux and Windows most use Ctrl+Shift
with the same letter (New Tab is Ctrl+Shift+T).

| Keys | Does |
|---|---|
| ⌘T, ⌘N | New Tab, New Window |
| ⇧⌘K | Connect via SSH |
| ⌘D, ⇧⌘D | Split Vertically, Split Horizontally |
| ⌥⌘→, ⌥⌘← | Next, previous pane |
| ⇧⌘M | MultiExec |
| ⌘F | Search: files in the explorer, text in the scrollback |
| ⇧⌘T | Undo Close Tab |
| ⇧⌘O | Tab Overview |
| ⌘1–⌘8, ⌘9 | Show tab 1–8, the last tab |
| ⌘S, ⌥⌘S | Export Text As, Screenshot of Visible Screen |
| ⌘K, ⌥⌘K | Clear to Start, Clear Scrollback |
| ⌘+, ⌘−, ⌘0 | Bigger, Smaller, Default size |
| ⌃⌘T | Keep on Top |
| ⌘, | Settings |

## Downloads

Ready-made files for all three systems are on the [Releases](https://github.com/dunkelherzmann/herbs-terminal/releases) page, with their checksums in `SHA256SUMS.txt`. They aren't signed by Apple or Microsoft, so each system asks once before opening them, as described below. Or [build it yourself](#build-from-source).

### macOS

For macOS 15 or later on Apple silicon. Download `Herbs-Terminal-<version>-macOS.zip`, open it, and move **Herb's Terminal** to Applications. macOS refuses it the first time: go to System Settings ▸ Privacy & Security and click **Open Anyway**, or run

```sh
sudo xattr -cr "/Applications/Herb's Terminal.app"
```

It also runs from any other folder, without installing.

### Linux

For x86_64. Download `Herbs-Terminal-<version>-linux-x86_64.flatpak`, then run:

```sh
flatpak install --user Herbs-Terminal-<version>-linux-x86_64.flatpak
flatpak run org.herbsterminal.app
```

This also installs the GNOME 49 runtime from Flathub if you don't have it yet. To use it without installing, download `herbs-terminal-<version>-linux-x86_64` and make it executable (`chmod +x`). That file needs a recent system (glibc 2.44, as in Ubuntu 26.10), so use the Flatpak on older ones.

### Windows

For Windows 10 and 11, 64-bit. The simplest way is the install script. Open PowerShell as administrator (right-click Start ▸ **Terminal (Admin)**) and paste:

```powershell
irm https://github.com/dunkelherzmann/herbs-terminal/releases/latest/download/install-windows.ps1 | iex
```

It downloads the latest installer, checks it against the release's `SHA256SUMS.txt` and installs the app for every account in Program Files. SmartScreen doesn't step in, because it only checks files a browser marked as downloaded, and no security setting is changed. Run it again to update. Notes:

- **Administrator rights are needed.** If you start it without them, Windows asks.
- **Smart App Control** (Windows 11) blocks every unsigned program. If it's On, the script stops and says so. It doesn't turn it off for you.

Or download `Herbs-Terminal-<version>-Windows-Setup.exe` and open it: SmartScreen says "Windows protected your PC", so click **More info**, then **Run anyway**. The zip holds the same installer with the install script beside it. To use it without installing, download `Herbs-Terminal-<version>-Windows-portable.exe` and open it. Settings ▸ Apps removes the installed one.

### Updating

Quit a running copy before you update it. Settings and saved logins are kept. They live in `~/Library/Application Support/HerbsTerminal` on the Mac, `~/.config/herbs-terminal` on Linux (`~/.var/app/org.herbsterminal.app/config/herbs-terminal` for the Flatpak) and `%APPDATA%\HerbsTerminal` on Windows.

## Build from source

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

## Versioning

Versions are `major.minor.patch`. [`VERSION`](VERSION) holds the major and minor number, and the patch number is the count of commits since `VERSION` last changed, so it rises with every push to `main`. `scripts/version.sh` prints the current version, and the build uses it.

## Status

> [!IMPORTANT]
> - **Works today:** the app on macOS, Linux and Windows, with the explorer that follows SSH, the login vault,
>   MultiExec, Run Command on Hosts, Administrator mode, split panes, macros and session restore.
> - **Partly there:** on Windows the explorer follows Connect via SSH and saved logins, not an `ssh` typed into the
>   terminal; Keep on Top isn't on Linux yet; screen readers read the terminal but aren't told about new output.
> - **Not yet:** a portable Linux file for systems older than glibc 2.44, and language files.

Herb's Terminal is a testing app, shared publicly so others can benefit from it. It is provided as is: no support is
promised or given. Known problems and what's planned are tracked in the open: [bugs.md](bugs.md) and
[enhancements.md](enhancements.md).

---

## Herb's apps

Apps by dunkelherzmann, each for macOS, Linux and Windows unless it says otherwise.

| &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp; | App | What it's for | Status |
|:-:|---|---|---|
| <img src="app/assets/icon-256.png" alt="" width="40" height="40"> | **Herb's Terminal** | A terminal for administrators: every tab pairs a shell with a file explorer that follows it over SSH | [Available](https://github.com/dunkelherzmann/herbs-terminal/releases/latest) |
| <img src="https://raw.githubusercontent.com/dunkelherzmann/herbs-download-manager/main/app/assets/icon-128.png" alt="" width="40" height="40"> | **[Herb's Download Manager](https://github.com/dunkelherzmann/herbs-download-manager)** | Downloads over many connections and mirrors, with an Android app | [Available](https://github.com/dunkelherzmann/herbs-download-manager/releases/latest) |
| <img src="https://raw.githubusercontent.com/dunkelherzmann/ptz-control/main/linux/res/icons/128.png" alt="" width="40" height="40"> | **[PTZ Control](https://github.com/dunkelherzmann/ptz-control)** | Reads and sets pan, tilt and zoom on ONVIF and Axis cameras | [Available](https://github.com/dunkelherzmann/ptz-control/releases/latest) |
| <img src="https://raw.githubusercontent.com/dunkelherzmann/herbs-contacts-optimizer/main/app/assets/icon-256.png" alt="" width="40" height="40"> | **[Herb's Contacts Optimizer](https://github.com/dunkelherzmann/herbs-contacts-optimizer)** | Cleans up address books: duplicates, merges, repairs and country codes | [Available](https://github.com/dunkelherzmann/herbs-contacts-optimizer/releases/latest) |
| <img src="https://raw.githubusercontent.com/dunkelherzmann/gallery-syncer/main/app/assets/icon-256.png" alt="" width="40" height="40"> | **[Gallery Syncer](https://github.com/dunkelherzmann/gallery-syncer)** | Moves photos and videos, with their metadata, between a folder, Immich, iCloud Photos, Google Photos and Google Drive | [Available](https://github.com/dunkelherzmann/gallery-syncer/releases/latest) |
| <img src="https://raw.githubusercontent.com/dunkelherzmann/master-control/main/app/assets/icon.png" alt="" width="40" height="40"> | **[Master Control](https://github.com/dunkelherzmann/master-control)** | Lets AI coding agents see and drive a computer, and watch what an app does | [Available](https://github.com/dunkelherzmann/master-control/releases/latest) |
| <img src="https://raw.githubusercontent.com/dunkelherzmann/remixer/main/icon/preview/icon-192.png" alt="" width="40" height="40"> | **[Herb's Remixer](https://github.com/dunkelherzmann/remixer)** | Splits, identifies and tags music (Android) | Early work |

## Credits

| Dependency | Version | License |
|---|---|---|
| [egui and eframe](https://github.com/emilk/egui) | 0.37 | MIT or Apache-2.0 |
| [alacritty_terminal](https://github.com/alacritty/alacritty) | 0.26 | Apache-2.0 |
| [arboard](https://github.com/1Password/arboard) | 3.7 | MIT or Apache-2.0 |
| [rfd](https://github.com/PolyMeilex/rfd) | 0.18 | MIT |

The full list is in `Cargo.lock`; third-party notices are in [NOTICES](NOTICES).

MIT licence: use it, change it, share it, for personal or commercial work; keep the copyright and licence notice
with any copy. See [LICENSE](LICENSE). Copyright © 2026 Herbert Cisneros, developed with AI coding assistance.
By dunkelherzmann (github.com/dunkelherzmann).

<p align="center">
  <img src="app/assets/icon-256.png" alt="" width="28"><br>
  <sub>Herb's Terminal, one of Herb's apps.</sub>
</p>
