# Herb's Terminal

Herb's Terminal is a terminal for administrators. It manages local files and remote Linux, macOS and Windows machines over SSH.

Each tab pairs a shell with a file explorer. When the shell connects to another machine, the explorer follows it to the same host and account, so the shell, files, transfers, text editing and permissions for that machine are all in one tab.

It covers the everyday features of the stock macOS Terminal and Ptyxis, and adds:

- an SSH-aware file explorer in the style of Thunar, with a built-in text editor;
- MultiExec, which types into several terminals at once;
- an encrypted login vault, and snippets it can type for you;
- Administrator mode, for working on files as root.

## 1. Platform and building

- **Systems:** macOS 15 or later on Apple silicon, Windows 10 (1809) or 11, 64-bit, and Linux with a Wayland or X11 desktop (built and tested on Ubuntu 26.10 with GNOME on Wayland). The Mac version is the reference: the Windows and Linux versions are the same app, with the same window, and differ only where the system does (listed under Windows and Linux below). What Linux still lacks is in `linux/pending.md`.
- **Built with:** Rust, in a Cargo workspace. `core/` (`ht-core`) holds SSH, SFTP, the vault, settings, file operations and the shell integration; `app/` is the window, built with egui 0.37 and the alacritty_terminal emulator.
- **Self-contained:** nothing has to be installed separately. The app uses parts of macOS (`/usr/bin/ssh`, `/bin/sh`, `/usr/libexec/sftp-server`, `sudo`) and never picks up other copies of these tools from PATH or Homebrew. The SSH password helper is a mode of the app's own executable.
- **Building:**
  - `cargo build -p herbs-terminal` builds the app; `cargo test --workspace` runs the unit and window tests.
  - `macos/scripts/build.sh` builds a release binary and wraps it in a signed app bundle in `dist/`. `--install` then copies it to `/Applications`, and refuses while that copy is running.
  - The version comes from `scripts/version.sh`.
- **Signing:** without a certificate the bundle is signed ad hoc and runs only on the Mac that built it. With `SIGN_IDENTITY` set to a Developer ID certificate it is signed with the hardened runtime and a secure timestamp.
- **Local Network permission:** the bundle declares a Local Network usage description and is signed under its bundle identifier, so macOS can ask for that permission and SSH to machines on the LAN works.
- **Icon:** `macos/Assets/HerbsTerminal.icns`, a dark tile with a centered prompt that reads `> HT_`; on Windows the same picture as `windows/assets/HerbsTerminal.ico`, built into the `.exe`.
- **Windows:**
  - **Building** (on Windows): `windows\scripts\build.ps1` builds a release and writes three files to `dist\`: the portable `HerbsTerminal.exe`, which runs from any folder without installing; `Herbs-Terminal-<version>-Windows-Setup.exe`, the installer; and `Herbs-Terminal-<version>-Windows.zip`, which holds the installer with `install-windows.ps1` beside it. It also copies the portable program to the Desktop as `Herb's Terminal.exe`. `-Install` then installs it on that PC.
  - **Installing:** the installer puts the app in Program Files for every account, with a Start menu shortcut (a desktop one if chosen) and an uninstaller in Settings ▸ Apps ▸ Installed apps. It isn't code-signed, so a downloaded installer gets SmartScreen's "Windows protected your PC" the first time (More info ▸ Run anyway). `install-windows.ps1` installs it without that warning: it asks for administrator rights, removes the download mark from the installer and runs it silently, and changes no security setting. Smart App Control, when On, blocks every unsigned program; the script says so and stops.
  - **Parts of Windows it uses:** `ssh.exe` from `System32\OpenSSH`, Windows PowerShell for your tabs (with your own profile), Command Prompt for a test copy's tabs, Consolas for the terminal and Segoe UI for the window. It draws through Direct3D 12.
  - **Data folder:** `%APPDATA%\HerbsTerminal`, with the same files. An exported logins file gets an access list that lets only your account in.
- **Linux:**
  - **Building** (on Linux): `linux/scripts/flatpak.sh` vendors the crates and builds the Flatpak
    (`org.herbsterminal.app`, GNOME 51 runtime) as `dist/Herbs-Terminal-<version>-linux-<arch>.flatpak`; `--install`
    installs it for your account, and refuses while a copy of the Flatpak is running. `linux/scripts/portable.sh` builds
    the portable version, one executable (`dist/herbs-terminal-<version>-linux-<arch>`) that runs from any folder and
    needs only glibc and the desktop's graphics libraries.
  - **Inside the Flatpak** your shells, ssh, sudo and the system's SFTP server run on the computer itself (through
    `flatpak-spawn --host`), not in the sandbox: a tab is a real login with your own tools, `~/.ssh/config` and SSH
    agent. The app asks the system about each shell's folder and foreground program the same way. The portable version
    runs them directly.
  - **Parts of Linux it uses:** `/usr/bin/ssh`, your login shell, `sudo` and the system's `sftp-server`, and the
    desktop's fonts: Adwaita Sans and Mono where installed, otherwise Ubuntu Sans and Ubuntu Sans Mono.
  - **The window:** the app draws its own title row, with GNOME's round minimize, maximize and close buttons where the
    desktop's button layout puts them, and a hairline frame with resize edges. Settings, Get Info, Manage Logins and
    Manage Snippets get the same title band. Colours are GNOME's own (libadwaita, with Ubuntu's blue accent), light or
    dark as the desktop is.
  - **Keep on Top** is greyed out: GNOME on Wayland lets only you keep a window above the others (Alt+Space ▸ Always
    on Top), and its hover text says so. Get Info has no Hidden and Locked row (Finder's flags), so it is shorter.
  - **Data folder:** `~/.local/share/HerbsTerminal` (the Flatpak's is `~/.var/app/org.herbsterminal.app/data/HerbsTerminal`), with the same files.
- **Data folder:** settings and logins live in `~/Library/Application Support/HerbsTerminal`, a folder only your account can open (mode 0700):
  - `settings.json`: settings and profiles;
  - `logins.sqlite3`: saved logins and snippets (mode 0600);
  - `session.json`: the windows and tabs to reopen;
  - `bookmarks.json`, the Keep on Top choice, and the shell startup files the tabs use.

## 2. Window, tabs and toolbar

- **Questions** the window asks (closing a busy tab, Rename Tab, a program setting the clipboard) open near its top, under the toolbar and the tabs, and end at their last line; their default button is blue with white text.

### Toolbar

- **The toolbar is the window's title row** on every system: dragging an empty part moves the window, and a
  double-click there maximizes it. On the Mac the traffic lights sit at its left end. On Windows the window keeps
  Windows' own frame (shadow, rounded corners, resize edges, snapping) without a separate caption, and Windows'
  minimize, maximize and close buttons sit at the toolbar's right end, with ☰ and the right-hand group just left of
  them. Settings, Get Info and the other small windows keep their own title bars, which follow the Color scheme.
  A main window can't be made narrower than its toolbar needs, so the button groups never overlap.
  The toolbar and the tab strip share one colour (light grey in light mode, near-black in dark) with a hairline under
  them, so they read as the title bar, apart from the content.
- **Left:** after the traffic lights come **New Tab**, the **SSH** button and **Snippets** (a lock; section 6).
  - While the tab is connected, the SSH button is highlighted and opens the connection details instead of Connect via SSH: account, host, port, route, remote home, and when it connected (for example `14:05 (3 minutes ago)`). From there, **Disconnect** ends the session, **New Connection…** connects to another host in a new tab, and **Close** leaves things as they are. Its hover text names the host.
- **Center:** the tab's title and location, for example `user@host ~`.
  - It follows the titles the shell reports, the current folder and the program in the foreground, and shows home as `~`. While the tab is connected it shows the remote account and folder.
  - Passwords and tokens in a command line (`user:pass@host`, `--password=`, `*_TOKEN=`) are hidden before the title is shown.
  - The location is grey, after the title. When the row is short of room, the title is cut first and ends in "…", so the location stays in view; at least 10 points stay free before each button group.
  - Double-click the title to return the window to its default size and the text to its default zoom. Right-click it for **Restore Default Size** and **Make Current Size the Default**.
- **Right**, from left to right:
  - **Export Text As…** (⌘S; the toolbar's Export Text): saves everything in the focused terminal, scrollback included, to a text file named after the tab and the time in Unix seconds, for example `Terminal 2 1794474300.txt`.
  - **Take Screenshot** (the camera): opens a small menu with two entries, also in the Shell menu. **Screenshot of Visible Screen** (⌥⌘S; Ctrl+Alt+Shift+C on Linux and Windows, where Ctrl+Alt+S exports the selected text) copies the lines in view of the focused terminal, as they are on screen, scrolled back or not. **Screenshot of Whole Session** (⌥⇧⌘S; Ctrl+Alt+Shift+S) copies the whole session as one tall picture: every line of scrollback and the screen, the same lines Export Text As saves as text, with the blank lines above the first text and below the last left out. That picture is at most 32,768 pixels tall, about 1,000 lines at the standard text size on a Retina screen; a longer session keeps its newest lines. Both are drawn in the terminal's own font and colors and go on the clipboard as PNG: lossless, and smaller than a JPEG of the same quality for text (2.1 MB against 2.5 MB for a 300-line session; TIFF, what the Mac's clipboard takes by default, would be 38 MB). The button shows a check mark for a moment once it's done.
  - **Show File Explorer / Show Terminal**: switches the tab between its shell and its explorer.
  - **MultiExec** (⇧⌘M).
  - **Keep on Top** (⌃⌘T): a pin that keeps every window of the app above other apps' windows, full-screen ones included. While it's on, the pin is filled and tinted. The choice is remembered between launches. Hover text: "Keep Herb's Terminal above every other app's windows."
  - **Search** (⌘F): finds files while the explorer is showing, and text in the scrollback otherwise.
  - The **Main Menu**.
- An empty part of the toolbar moves the window, and double-clicking it zooms the window.

### Main Menu

- New Tab (⌘T), New Window (⌘N), Connect via SSH… (⇧⌘K), and Open Tabs (a list of tabs to jump to).
- Find in Terminal… (⌘F).
- **Zoom:** Bigger (⌘+), Smaller (⌘−), Default (⌘0).
- **Appearance:** Color scheme (System, Light, Dark), Color preset (the theme list), Import iTerm2 Color Preset…, Restore Defaults.
- Toggle Full Screen (⌃⌘F).
- Keep on Top (⌃⌘T), with a check mark while it's on.
- **Edit:** Undo, Redo, Cut, Copy, Paste, Paste Escaped Text, Select All (Ctrl+Shift+A on Linux and Windows), Select None, Paste Selection, Find Next, Find Previous, Use Selection for Find, Jump to Selection, Clear to Start (⌘K), Clear Scrollback (⌥⌘K).
- **Shell:** the commands listed under Menus and shortcuts below.
- **Window:** Minimize (⌘M), Zoom, Show Tab 1–8 (⌘1–⌘8) and Show Last Tab (⌘9).
- Settings… (⌘,), and About Herb's Terminal, which shows the app's icon, the version of the build, what the app is, the author (dunkelherzmann) and a link to the project on GitHub.
- Hide Herb's Terminal (⌘H) and Quit Herb's Terminal (⌘Q); the last item is Quit on Linux and Exit on Windows.

Every item has a hover hint, and the menus show each shortcut beside its item.

### Tabs

- Each tab has its own shell, scrollback, explorer and connection. Switching tabs keeps every session running. A new tab opens after the current one; on Linux it opens at the end of the strip, as in Ptyxis.
- **The tab strip** appears under the toolbar once there's more than one tab. Each tab has a close box, the selected one is bold on a tinted tile, and a middle-click closes a tab.
- **Names:** a tab takes the title its shell sets, as Ptyxis does (a long one ends in "…"; on Windows, a console title that only names cmd or PowerShell doesn't count). A tab whose shell sets none is numbered "Terminal 1", "Terminal 2" and so on. A new tab takes the lowest free number, and once a single terminal tab is left it becomes "Terminal 1" again (a tab you renamed keeps its name). Double-click a tab to rename it in place, or use its right-click menu or Shell ▸ Rename Tab… (⇧⌘I), which asks for the name. An empty name goes back to the number.
- **Order:** drag tabs to reorder them, or use Move Tab Left and Move Tab Right (Shell menu or the tab's right-click menu).
- **Duplicate Tab** (Shell menu, the tab's right-click menu), as in MobaXterm, opens a tab beside it with the same profile and folder; a connected tab's duplicate logs in to the same account and host, asking for a password in the terminal unless a key or agent answers.
- **Close Other Tabs** (Shell menu, the tab's right-click menu), as in Ptyxis, closes every other tab of the window, asking first while one of them runs a program, an SSH session or has unsaved changes.
- **Pin Tab** (Shell menu, the tab's right-click menu, where it reads Unpin Tab once pinned), as in Ptyxis, keeps a tab at the start of the strip, before the others, with a pin where its close box was. A middle-click and Close Other Tabs leave it open; ⌘W and `exit` still close it. Session restore keeps the pin, and pinned tabs come back at launch even with session restore off.
- **Move Tab to New Window** (Shell menu, the tab's right-click menu), as in Ptyxis and MobaXterm, puts a tab in a window of its own, as big as the one it left. Its panes, programs, SSH connection, explorer or editor move with it and keep running. A window's only tab stays where it is.
- **Undo Close Tab** (Shell menu, ⇧⌘T as in iTerm2; Ctrl+Shift+Alt+T on Linux and Windows, as in Ptyxis) opens the last closed tab again in its place, with its name, folders, splits, explorer and zoom; a tab that was connected logs in to the same host again. Each window remembers its last ten closed tabs. The programs that ran in a closed tab have ended, so it starts with fresh shells.
- **Tab Overview** (Window menu, ⇧⌘O; Ctrl+Shift+O on Linux and Windows, as in Ptyxis) shows every tab of the window in a grid of small live pictures, in place of the terminal, each with its name, its pin when it's pinned, and its account and host while it's connected. An explorer or editor tab shows its folder or file instead. A click or Return goes to a tab, the arrow keys move between them, a middle-click or the ✕ that shows under the pointer closes one, and Esc goes back. Nothing typed meanwhile reaches a terminal.
- **Switching:** ⌘1–⌘8 pick a tab by position and ⌘9 picks the last one. On Linux Alt+1–Alt+9 pick tabs 1–9, as in Ptyxis. ⇧⌘[ and ⇧⌘] go to the previous and next tab, wrapping around.
- **Closing:**
  - ⌘W closes the focused pane while the tab has several, as in iTerm2, and otherwise the current tab. When only one tab is left, ⌘W closes the window.
  - On Linux Ctrl+Shift+Q closes the window (Window ▸ Close Window), as in Ptyxis; Quit has no shortcut there. On Windows Ctrl+Shift+Q quits.
  - Typing `exit` closes the pane, then the tab, then the window when it was the window's last tab. Closing the last window quits the app. In an SSH session, `exit` ends the session and the tab returns to the local shell.
  - With **Ask before closing** on (the default), closing a tab, a window or the app asks first while a shell runs another program or an SSH session. Cancel is the default.
  - Closing a text editor tab with unsaved changes asks first, with **Don't Save** and **Cancel**.
- **Where new tabs start:** in the current tab's folder (for a local tab) or in your home folder, as set in Settings. A profile's start folder comes first.
- **Session restore** (on by default): when the app quits, each window's terminal tabs are saved with their folder, their panes (each with its folder and profile), whether the explorer was showing and its folder, the tab's name and which tab was selected. They reopen at the next launch.
  - Remote tabs reopen as local shells; logins are never replayed.
  - **Scrollback,** as in Terminal.app: each pane's newest 10,000 lines come back with their colors and styles above its new prompt, followed by a dim line such as `[Restored 30 Nov 2026 at 9:05]`. A full-screen program's own screen isn't kept; the one behind it is.
  - **Shell history,** as in Terminal.app: each pane's shell keeps its own last 1,000 commands, so ↑ in a reopened pane brings back that pane's commands first. It works in zsh, bash and Windows PowerShell; other shells keep only their usual history. Your shell's own history file is written as before, without the old commands again. What your settings keep out of the history (a leading space, `HISTCONTROL`, `HISTORY_IGNORE`) stays out, and so do PowerShell commands that name a password, token, key or secret. Undo Close Tab brings the history back too.
  - Both are kept in the app's data folder (`sessions`), in files readable only by your account, and removed with the pane: at the next quit only the panes of the saved session have files. With session restore off neither is kept.
  - Text editor tabs aren't saved.

### Split panes

- Shell ▸ **Split Vertically** (⌘D) places a new pane beside the focused one; **Split Horizontally** (⇧⌘D; Ctrl+Shift+D on Linux and Windows) places it below. Panes can be split again.
- A new pane starts in the focused pane's folder, with its profile.
- **Close Pane** is ⌥⌘W, and typing `exit` also closes a pane. **Select Next / Previous Pane** are ⌥⌘→ and ⌥⌘←. Clicking a pane focuses it.
- With more than one pane, the focused one is outlined. Zoom, Find, Clear, Reset, Copy and Paste act on it.
- A tab's SSH connection and explorer belong to its first pane. If that pane closes, the tab goes back to local and the next pane becomes the first.

### Terminal behavior

- **Right-click menu:**
  - Copy, Paste, Paste Escaped Text, Select All, Select None, Find….
  - With **Right-click pastes** on (Settings ▸ Terminal, off by default), a right-click pastes the clipboard instead, and Shift+right-click opens this menu.
  - Clear to Start, Clear Scrollback, Reset.
  - Split Vertically, Split Horizontally, Close Pane (when the tab has another pane), New Tab, Show File Explorer.
  - Connect via SSH…, or Disconnect from user@host while connected.
  - Bigger, Smaller, Settings….
- **Selecting:** drag to select, double-click for a word (as in Ptyxis, letters, digits and `- # % & + , . / = ? @ \ _ ~` belong to a word, so a path, a URL or `a,b` selects whole, while `foo;bar` splits), triple-click for a line, Shift-click to extend, and Option-drag for a rectangle (Ctrl-drag on Linux and Windows, as in Ptyxis). With **Copy text when it's selected** on (Settings ▸ Terminal, off by default), finishing a selection with the mouse copies it.
- **Copying** shows "Copied to clipboard" at the bottom of the terminal for a second and a half, then it fades (at once with Reduce Motion), as in Ptyxis.
- **A program setting the clipboard** (OSC 52, as vim or tmux do over ssh) asks first: "Let a program set the clipboard?" names the tab, how many characters, and shows the first lines. **Don't Allow** is the default (Return and Esc); **Allow** copies this once; **Always Allow in This Tab** copies and stops asking for that tab.
- **Marks,** as in Terminal.app: Return marks the line it's pressed on (outside full-screen programs such as vim or less), so every command typed at a prompt has one, local or over SSH. Edit ▸ **Jump to Previous Mark** (⌘↑; Ctrl+Shift+↑ on Linux and Windows) and **Jump to Next Mark** (⌘↓; Ctrl+Shift+↓) scroll the mark before or after to the top of the view, with a moment's tint on its line; past the last mark the view goes back to the bottom. **Select Last Command** selects the last command and everything it printed, and **Clear to Previous Mark** (⌘L) takes them away, so the lines before run straight into the prompt. When there's no mark to go to, the system's alert sounds. A mark goes with its line when the line is cleared or written over.
- **Italics and wide characters:** italic text leans; Chinese, Japanese and Korean characters fill two columns and stand on the line of the letters beside them.
- **Links:** ⌘-click (Ctrl+click on Linux and Windows, as in Ptyxis) opens a web address with this computer's browser or handler, and a file or folder path with its own app, as iTerm2 and Terminal.app do. A path counts when it's there: `~` is the home folder, a relative path is taken from the shell's folder, and a `:12` or `:12:3` after it (as compilers print) is dropped; in a connected tab, or while `ssh` runs in one, paths and `file:` addresses aren't links, since they'd open things on this computer from the host's text. `http`, `https`, `mailto`, `ftp`, `ssh` and `sftp` addresses open at once; any other scheme asks "Open this link?" first, showing the whole address, with **Cancel** (Return or Esc) and **Open**. On Windows, network and device paths (`\\server\share`, `\\?\…`) are never links and never looked at. While the key is held, the link under the pointer is underlined, the pointer turns into a hand, and a hover text shows the target. Links a program sets with OSC 8 follow the same rules (one without a scheme counts as a path); they're underlined on hover and show their target without the key. Trailing punctuation and quotes or brackets around a link are left out. A drag with the key still selects a rectangle.
- **The primary selection (Linux):** as in Ptyxis and xterm, selecting text with the mouse makes it the primary selection, without touching the clipboard, and a middle-click on a terminal pastes it there. While a program takes the mouse, the middle button goes to it; Shift+middle-click still pastes.
- **Ctrl+C and Ctrl+X** reach the program on Linux and Windows as on the Mac; Ctrl+V pastes there, as Ctrl+Shift+V does.
- **Macros (Shell ▸ Macros):** **Start Recording** keeps what is typed, pasted and sent into the focused terminal, with the pauses between (2 seconds at most); a Recording badge with a red mark shows while it runs. **Stop Recording…** (or a click on the badge) asks for a name: **Save** (Return), **Keep Recording** (Esc) or **Discard**; an empty recording just ends. Choosing a macro types it again with its pauses into the terminals that typing reaches at that moment, and only those, whichever tab is in front later; a Playing badge shows, and Esc or a click on it stops. Macros can hold passwords, so they're kept in the vault with the logins and snippets, encrypted once there is an Administrator Password (the first save explains it, as saving a login does); while they're locked the menu offers **Unlock…**. Mouse reports and the app's own commands aren't recorded. **Manage Macros…** opens a window that lists each macro's name, how much it types and how it's stored, with **Rename** and **Delete** (asks first). A recording ends, with a notice, when its terminal closes.
- **Pasting** goes between bracketed-paste marks when the program asked for them, and pasted text loses its control characters (Esc, Ctrl+C, DEL and the like) except Tab and line breaks, as VTE and xterm do.
- **Copy** puts plain text on the clipboard, as iTerm2's and Ptyxis's do. **Copy as HTML** (⌥⌘C), as in Ptyxis, copies the selection with its colors, bold, italics and underlines as HTML on the terminal's background, beside the plain text for apps that take only text.
- **A paste with line breaks** shows the text first, as MobaXterm warns, since a shell may run each line as it arrives: "Paste 3 lines?" holds the text in a box where it can be changed, with **Paste** (⌘Return) and **Cancel** (Esc). It covers Paste, Paste Selection, a right-click paste and a middle-click paste. Settings ▸ Terminal ▸ **Ask before pasting several lines** (on by default) turns it off. **Advanced Paste…** (⌥⌘V), as in iTerm2, shows the same box for any paste, so the text can be changed first.
- **Paste Escaped Selection** types the selected text quoted for the shell, without copying it.
- **Paste Escaped Text** (⌃⌘V) quotes the text for the shell before typing it (sh, zsh, bash, fish, PowerShell or Command Prompt; in the last two, line breaks become spaces). Pasting files from the clipboard types their paths, quoted.
- **Clear to Start** (⌘K) clears the screen and the scrollback above the prompt and moves the prompt line to the top. **Reset** (⌥⌘R) resets the terminal's modes; **Hard Reset** (⌃⌥⌘R) also clears the scrollback and the screen.
- **Find in Terminal** (⌘F) opens a bar at the top right of the pane. The first match is the one nearest the prompt; then Return finds the next match (below) and Shift+Return the previous one (above), as in iTerm2 and Terminal. ⌘G and ⇧⌘G do the same from anywhere (Ctrl+Shift+G and Ctrl+Shift+H on Linux and Windows). **Use Selection for Find** (⌘E; Ctrl+Alt+E) searches for the selected text, starting at the selection, and **Jump to Selection** (⌘J; Ctrl+Shift+J) scrolls the selected text into view. **Aa** matches case exactly, **.*** searches with a regular expression and **Word** finds whole words only. The ⓧ in the field empties it; Esc or the ✕ closes the bar.
- **Hidden windows:** a window that is minimized, covered by others or on another desktop keeps working: titles, bells, connections, transfers, macros and closing go on. Only drawing waits until it's shown.
- **Dropping files:** dropping files or folders on the terminal types their paths as a paste (bracketed when the program asked for it), each between single quotes (double quotes in Command Prompt), separated by spaces and followed by one, on the pane they're dropped on. A drop from another app carries no position on the Mac or Windows, so it goes to the pane under the last pointer position, or the focused one. Under Wayland the app takes `text/uri-list` drops itself; on a second window they go to the window most recently in front.
- **Print…** (Shell menu, ⌘P; Ctrl+Shift+P on Linux and Windows) prints the focused terminal's whole session, scrollback included, through the system's own print panel (the desktop's print portal on Linux). Pages are black on white, with colored text in its color unless that's too pale to read on paper; the text is 9 points, or as large as the terminal's width fits, and each page ends with the tab's name and the page number. The pages are drawn as pictures at 300 dots an inch, so the text in a saved PDF can't be selected; Export Text As saves text.
- **Read-Only** (Shell menu, with a check mark), as in iTerm2 and Ptyxis, keeps typing, pastes, drops, snippets and mouse reports from the focused pane's program, which keeps running and printing. A "Read-only" badge shows at the pane's top right corner; a click on it turns Read-Only off. Typing meanwhile sounds the system's alert.
- **Terminal Inspector** (Shell menu, ⌘I as in Terminal.app; Ctrl+Alt+I on Linux and Windows) opens a small window that follows the focused terminal and shows its tab and profile, size, cell, cursor and scrollback, shell process, the program in front, folder, connection, and the modes programs set (alternate screen, mouse reporting, bracketed paste, cursor keys, focus reporting, line wrap). Its values can be selected and copied. In the explorer ⌘I is Get Info.
- **Bell:** sounds and flashes (the default, as in Ptyxis), only sounds, only flashes, or does nothing. The flash fades over a quarter of a second and happens at most twice a second. With the system's Reduce Motion on (GNOME's Animations off, Windows' animation effects off), it is softer and fades over half a second, and the app's own animations stop.
- **Mouse in full-screen programs:** a program that asks for mouse events (vim, htop, tmux, mc) gets clicks, drags, movement and the wheel at the cell under the pointer. Shift+click and Shift+drag still select text. Without mouse reporting, the wheel scrolls back, or sends arrow keys in full-screen programs that ask for alternate scrolling. Shell ▸ **Allow Mouse Reporting** (⌘R, as in Terminal; checked by default) turns it off for the focused pane, so the mouse always selects there.
- **Input methods:** Chinese, Japanese and Korean input methods work in the terminal. The candidate list opens under the cursor's line, and the result is typed like keys.
- **Copying from programs:** a program can put text on the clipboard with the OSC 52 escape sequence.
- **Size badge:** while the window is being resized, each pane shows its size in columns × rows (Settings ▸ Window).

### Menus and shortcuts

These follow macOS Terminal. A submenu opens on the side of its menu with more room, once the pointer has rested on its row for a second, or at once when the row is clicked. A menu taller than the window moves up to fit and scrolls, with an arrow at each cut edge that scrolls it while the pointer rests on it, as the Mac's own menus do when they're taller than the screen.

- **Shell:**
  - New Tab ⌘T, Export Text As… ⌘S, Export Selected Text As… ⇧⌘S (as in Terminal; greyed out while nothing is selected), Screenshot of Visible Screen ⌥⌘S, Screenshot of Whole Session ⌥⇧⌘S, Print… ⌘P. Export Selected Text As saves the selection to a text file named like Export Text As's, readable only by you.
  - Split Vertically ⌘D, Split Horizontally ⇧⌘D, Close Pane ⌥⌘W, Select Next / Previous Pane ⌥⌘→ / ⌥⌘←.
  - MultiExec ⇧⌘M, Run Command on Hosts…, Macros (see Terminal behavior).
  - New Tab with Profile, and Use Profile (for the focused pane).
  - Connect via SSH… ⇧⌘K, Disconnect.
  - Show Previous / Next Tab ⇧⌘[ / ⇧⌘], Rename Tab… ⇧⌘I, Move Tab Left / Right.
  - Duplicate Tab, Close Other Tabs, Pin Tab (with a check mark), Move Tab to New Window, Undo Close Tab ⇧⌘T.
  - Reset ⌥⌘R, Hard Reset ⌃⌥⌘R.
  - Use Option as Meta Key ⌥⌘O (Use Alt as Meta Key on Linux and Windows; the focused pane's profile) Allow Mouse Reporting ⌘R, Read-Only and Terminal Inspector ⌘I, with check marks.
  - Secure Keyboard Entry, last (Mac only), with a check mark while it's on. As in Terminal.app, it stays on when the app is opened again.
- **Edit:** Copy ⌘C (plain text), Copy as HTML ⌥⌘C, Paste ⌘V, Paste Escaped Text ⌃⌘V, Advanced Paste… ⌥⌘V (Ctrl+Shift+Alt+V on Linux and Windows), Select All ⌘A, Select None ⇧⌘A, Paste Selection ⇧⌘V (Shift+Insert on Linux and Windows, as in xterm: types the selected text without copying it), Paste Escaped Selection, Find Next ⌘G, Find Previous ⇧⌘G, Use Selection for Find ⌘E, Jump to Selection ⌘J, Clear to Start ⌘K, Clear Scrollback ⌥⌘K. In a text field, ⌘C, ⌘X, ⌘V and ⌘A act on the field.
- **View:** Bigger ⌘+, Smaller ⌘−, Default ⌘0. ⌘+wheel (Ctrl+wheel on Linux and Windows) zooms one step per notch, as in Ptyxis and Hyper. The zoom is saved in the focused pane's profile, so text keeps its size across sessions. ⌘0 clears it. On Linux the zoom belongs to the tab instead, as in Ptyxis: each tab keeps its own, a new tab starts at the current tab's, and session restore brings it back.
- **Window:** Tab Overview ⇧⌘O, Show Tab 1–8 ⌘1–⌘8, Show Last Tab ⌘9 (on Linux Show Tab 1–9 Alt+1–Alt+9, Show Last Tab, and Close Window Ctrl+Shift+Q).
- When two shortcuts share a key, the one with more modifiers wins: ⇧⌘S never runs ⌘S's command.
- **The explorer and the editor** take their own keys first while they're showing (section 5).

## 3. Profiles, appearance and Settings

### Profiles

- Each pane uses a named profile, and new tabs and panes keep the focused pane's profile.
- **A profile holds:**
  - text: font, size, zoom, and cursor shape and blink;
  - colors: the color preset and the background opacity;
  - keyboard: whether Option acts as the Meta key;
  - scrollback length and the bell;
  - a startup command and a start folder.
- **Startup command:** typed into each new shell that uses the profile (new tabs, new panes and restored tabs), followed by Return. It goes only to that shell; MultiExec never copies it.
- **Default look:** the macOS Terminal **Basic** profile, in SF Mono Terminal 13 pt (read from Terminal itself) with Terminal's light and dark colors and ANSI palette, a blinking block cursor, 10,000 lines of scrollback and a bell that sounds and flashes. On Linux a blinking cursor blinks only while GNOME's cursors do (its cursor-blink setting, followed live), as in Ptyxis.

### Color presets

- macOS Terminal Basic, Gruvbox Dark, Nord, Solarized Dark, Solarized Light, Tango Dark and Tango Light.
- **iTerm2 import:** an `.itermcolors` file sets the foreground, background, cursor, cursor text, selection and selected text, and the 16 ANSI colors.
  - A damaged file is rejected with a message, and the current colors stay as they were.
  - Imported presets can be removed in Settings ▸ Colors.
- **Restore Defaults** (Main Menu ▸ Appearance) asks first, with Cancel as the default. It then returns the profile's font, size, zoom, cursor, colors and transparency, and the app's color scheme, to the Basic look.

### Settings (⌘,)

Settings has six pages; the window's title is the page shown. Every change applies at once and is saved.

- **Profiles:** the list of profiles, **New Profile**, **Duplicate**, **Delete Profile** (asks first; the last profile can't be deleted), the profile's **Name**, **Run command** (the startup command), **Start in** (the start folder) and **Use as Default**. The profile chosen here is the one the other pages edit.
- **Text:** the font (SF Mono Terminal or any installed monospaced font), size 6–72 pt, cursor shape (Block, Underline, Bar), blinking cursor, background opacity (20–100%), a live preview, and **Restore Defaults**, which puts the font, size and cursor back to Terminal's Basic ones.
- **Terminal:**
  - Use Option as Meta key ("Use Alt as Meta key" on Linux and Windows; off by default, as in Terminal; on by default on Linux, as in Ptyxis, so Alt+b and Alt+f move by words at a shell prompt). A key that sends Esc and a letter types the letter only once;
  - scrollback of 100–1,000,000 lines;
  - the bell: Audible, Visual (flash), Audible and visual, or Off;
  - New tabs open in: the same folder as the current tab, or the home folder;
  - restoring windows and tabs when the app opens;
  - when the shell exits (the profile's, as in Terminal): **Close the tab** (the default), **Close if the shell exited cleanly**, or **Keep the tab open**; a tab kept open shows "[Process completed]", or "[Process exited with code N]" after an error, and closes with ⌘W;
  - asking before closing a tab with running processes, **Except for** the programs listed, whose work isn't lost by closing (Terminal's list: screen, tmux, less, more, view, mandoc, tail, log, top, htop), separated by commas;
  - copying text when it's selected (off by default);
  - right-click pastes (off by default);
  - asking before pasting several lines (on by default).
- **Window:**
  - showing columns × rows while resizing;
  - the size of new windows in **columns × rows** (20–1000 × 5–500, default 100 × 30; 80 × 24 on Linux, as in Ptyxis), the same numbers the size badge shows;
  - **Apply to Open Windows**, **Use Front Window's Size** and **Reset**.
  - Windows are sized against the terminal's real grid, so a new window opens with exactly that many columns and rows.
- **Colors:** the color scheme (System, Light, Dark), the profile's color preset, **Import iTerm2 Preset…**, and **Remove** for an imported preset.
- **Shortcuts:** every command of the Main Menu and its submenus with its keys; the ones you changed show brighter. Click a command and press its new keys; Esc keeps the old ones. Keys another command has are refused, naming it, and so are keys the terminal needs (plain typing, Ctrl+letter and the like, Esc). **Clear** leaves the command without a shortcut, **Use Default** gives it the stock one back, and **Restore Defaults** puts every shortcut back after asking (Cancel is the default). Menus and hover texts show the keys in use. The explorer and the text editor keep their own keys, and ⌘Q and ⌘H stay with macOS. A letter's shortcut needs exactly its own modifiers.

A settings file that can't be read is set aside as `settings.json.unreadable-<time>` rather than overwritten, and the app starts with the defaults.

## 4. SSH: connect once, follow the host

| You do | Herb's Terminal does |
|---|---|
| Open a tab | Starts your login shell; the explorer shows this Mac's files. |
| **Connect via SSH** (⇧⌘K) | Takes a host, port (22 by default), username, and a password or a saved login. You can save the login or use it once. It logs in in the current tab when that's a local shell with nothing running, otherwise in a new tab. Once the login succeeds, the explorer moves to the same host and account. |
| Type `ssh user@host` or `ssh alias` in zsh or bash, or in Command Prompt or PowerShell on Windows | Resolves the destination through your SSH configuration and follows it like a Connect via SSH login. |
| Exit the remote shell, or **Disconnect** | Returns the tab, its title and its explorer to this Mac. |
| A login fails or the link drops | ssh ends, and the tab, its title and its explorer return to this Mac. File actions never go to any host other than the one the tab is connected to. |

**Connect via SSH**

- **Saved Logins** (shown once there are some) fills in the form from a saved login; **Manual Entry** clears it.
- **Host or IP Address** accepts a name, an address or a `~/.ssh/config` alias. Leave **Password** empty to use your SSH keys or agent.
- **Save credentials** keeps the login in the vault. Its wording says how it will be stored: encrypted with the Administrator Password, or as plain text.
- **Manage Logins…** opens the Manage Logins window (section 6).
- **Connect** (Return) and **Cancel** (Esc).
- The first time, if no choice has been made about protecting saved logins, an explanation of the Administrator Password comes first. While saved logins are locked, the sheet asks for the Administrator Password, and an **Unlock…** button stays beside the notice.

**How a connection is made**

- The app types only the path of a private launcher, with a leading space and after clearing anything half-typed at the prompt. The launcher erases that line from the screen, deletes itself, shows "Connecting to …" and starts the system `ssh` as the master of an OpenSSH shared connection.
- **Shared-connection settings:**
  - `ControlMaster=auto`, `ControlPersist=10`.
  - `ServerAliveInterval=5`, `ServerAliveCountMax=2`: when the host is switched off, restarts or drops off the network, the session ends within about 15 seconds and the tab returns to this Mac.
  - The socket lives in `/tmp/herbs-<uid>`, which must be a real folder owned by you and closed to everyone else. Unix socket paths must stay under 104 bytes, which is why the folder name is short.
- No command line, password or token appears on screen or in shell history.
- **Saved passwords:** a saved password reaches ssh through `SSH_ASKPASS`, which is the app itself in helper mode. The helper trades a one-time token for the password over a private socket.
  - The token only answers a password prompt for the saved login's own `user@host` (as given, or as `~/.ssh/config` resolves it). A ProxyJump host that asks first is asked on the terminal instead.
  - The socket answers only processes of your own account, and a client that connects and stays silent is dropped after two seconds. A token is good for five minutes.
- Host-key questions, one-time codes and retries are asked in the terminal as usual.
- The tab watches the shared connection. It attaches the explorer at the remote home folder once the login succeeds, and detaches when ssh exits or the link drops.

**Typed ssh**

- Each tab's zsh or bash first loads your own startup files, then adds a small `ssh` function: zsh through `ZDOTDIR`, bash through its own `--rcfile`, which loads what a login bash would (`/etc/profile`, then the first of `~/.bash_profile`, `~/.bash_login` or `~/.profile`).
- The function resolves the destination with `ssh -G`, tells the app where it's going, and runs the real ssh as the master of a shared connection.
- `ssh -G`, `-O`, `-V` and `-Q` pass straight through. Other shells run unchanged.

**On Windows**

- Windows' ssh can't share one connection between several programs. So the tab's own login is a normal ssh, and the explorer, transfers, Administrator mode and Run Command on Hosts each log in again on their own, quietly: with your SSH key or agent, or with the password the tab logged in with, handed over through the same one-time-token helper. That password stays in memory only while the tab is connected. Without a key and without a password in Connect via SSH, the explorer can't follow the tab to the host.
- The launcher is a `.cmd` file run with `cmd /d /c`, so it works the same from PowerShell and Command Prompt; Escape clears the prompt first.
- The tab counts as connected once that quiet login reaches the host, and returns to this computer when ssh stops running in it. Disconnect ends the tab's ssh.
- The password helper listens on a port only this computer can reach; only a live one-time token gets an answer. Host-key questions are asked in the terminal.
- **Typed ssh on Windows:** Command Prompt and PowerShell have no ssh function, so the tab watches for an ssh its shell starts, reads that ssh's command line and resolves it with `ssh -G`, as the function does elsewhere. An ssh another program starts (git, scp) isn't followed; `-G`, `-O`, `-V` and `-Q` pass straight through.
- The tab counts as connected once ssh has started the remote session (it switches the console to its session mode), so nothing else logs in while ssh asks about the host key or the password. Then the explorer logs in on its own with your SSH key or agent. When neither is let in, it shows **Sign in to user@host** with a password field and **Sign In** in place of the files (switch back to the terminal to leave it): that password stays in memory only while the tab is connected, and transfers and Administrator mode use it too.
- Options that `ssh -G` doesn't report, such as `-i` or `-J` typed on the command line, don't reach the explorer's own login; put them in `~/.ssh/config` to have both use them.

**Your SSH setup is respected.** Aliases, ports, identity files, the SSH agent, multi-factor prompts, host-key checks and jump hosts all come from your own `~/.ssh/config` and the system ssh client. The explorer, transfers and the editor reuse the shell's connection, so you log in only once.

## 5. File explorer

The explorer follows Thunar's design and works the same on this Mac and on SSH hosts. Switching to it shows the shell's current folder for a local tab, or the remote home folder for a connected one. After a `cd` on the host, switching to the explorer opens it in the shell's folder, as MobaXterm's browser can; while the shell hasn't moved, the explorer stays where you left it. A second channel of the login reads the folder from the host's `/proc` (so on Linux hosts), and nothing is typed or installed there; on other hosts it follows a shell that reports its folder (OSC 7). From Windows, whose ssh can't share a connection, the host finds the login by this computer's port, so behind a router that changes it the explorer opens at the remote home.

### Navigating

- **Side pane** (when the window is at least 560 points wide, so Linux's smallest window, 502 points, gives the path its room):
  - This Mac: **Places** (Home, Desktop, Documents, Downloads, Movies, Music, Pictures, Computer, Trash), **Devices** (mounted volumes) and **Bookmarks**.
  - This PC on Windows: **Places** (Home, Desktop, Documents, Downloads, Music, Pictures, Videos), **Devices** (each drive as File Explorer names it, such as "Local Disk (C:)") and **Bookmarks**. Paths are Windows paths (`C:\Users\…`).
  - A host: Home and File System, then that host's Bookmarks.
  - A name too long for the pane ends in "…"; its hover text has the whole name, then its path, broken after its separators as the path's folders' hover texts are.
- **Bookmarks:** ⌥⌘D or the bookmark button adds or removes the current folder; a folder's right-click menu does the same. Bookmarks are kept separately for each host, and right-clicking one offers **Remove Bookmark**.
- **The navigation row:** Back (⌘[), Forward (⌘]), Parent folder (⌘↑), Home (⇧⌘H), the clickable path, **Edit location** (⌘L), which opens with the current folder selected, so what you type replaces it, and accepts absolute paths, `~/…` and paths relative to the current folder, **Reload** (⌘R), **Show hidden files** (⇧⌘., remembered), **Bookmark**, the **Administrator mode** lock (not in a local tab's explorer on Windows, which has no `sudo`; there Show hidden files keeps that place) and **File Actions**. In a narrow window (Linux opens at 80 × 24, 605 points) the path keeps at least 150 points: Edit location, then Reload, Show hidden files, Administrator mode and Bookmark leave the row in that order (Bookmark shows whether the folder is bookmarked, so it stays longest; while Administrator mode is on, its lock stays longer still) and appear at the top of File Actions, which always stays. A path too long for its room shortens the folders before the current one, the farthest first, down to their first letter and "…", as the Mac's Finder does; each keeps its full name in its hover text. When that isn't enough, the farthest folders fold into one **…** button, whose hover text and menu list them by name, as Finder, Files and File Explorer do. Rather than leave every folder before the current one at its first letter, more of the farthest fold, so the nearest one reads whole (or at least past its first letter), and once it does, no farther folder shows as its first letter alone; no folder's button is ever drawn cut off. File Actions opens below its button and scrolls when the window is too short for it.
- **Keys:** Return or ⌘↓ opens the selection, Delete goes back, ↑ and ↓ move the selection (with Shift to extend it), and ⌘I opens Get Info. ⌘-click and Shift-click select several items.
- **Opening:** double-click or Return opens an item: folders in the explorer, text files in the text editor, and other files on this Mac in their usual app.
- **Find** (⌘F) filters the folder by name; Esc closes the filter.
- **The status line** shows how many items there are and how many are selected, and "· as root" in Administrator mode.

### File Actions

The File Actions button holds:

- Upload File/Folder… and Download File/Folder… (on a host);
- Undo ⌘Z and Redo ⇧⌘Z, named after the change they undo or redo;
- Cut ⌘X, Copy ⌘C, Paste ⌘V and Delete ⌘⌫;
- Select All ⌘A and Find ⌘F.

These shortcuts act on the file list while the explorer is showing. In the terminal, ⌘C and ⌘V still copy and paste text.

### Right-click menus

- **On an item:** Open, Open in Text Editor, Open with Default App (on this Mac), Rename (one item), Add or Remove Bookmark (a folder), Get Info…, Show in Finder (on this Mac), Copy Path, Open in New Terminal Tab (a folder on this Mac), Cut, Copy, Paste, and Move to Trash (Move to Recycle Bin on Windows) or Delete… (on a host or as root).
- **On an empty area:** New Folder, New File, Paste, and Open in New Terminal Tab (on this Mac).

### Changing files

- **Creating and renaming:** New Folder, New File and Rename ask for the name in a small dialog with **OK** (Return) and **Cancel** (Esc). New items start with a free "untitled" name, and the name is selected without its extension, ready to type over. A new file then opens in the text editor.
- **On this Mac:**
  - Copy, move, create, rename and move to Trash, with Finder-style "name copy" names that never overwrite anything.
  - Undo and Redo cover all of these, Move to Trash included.
  - On Windows the items go to the Recycle Bin, as File Explorer sends them, so its Restore brings them back too.
  - The Finder clipboard works both ways: files copied in the explorer paste into Finder, and files copied in Finder paste into the explorer.
- **On a host:**
  - Moving and renaming are undoable. Copying happens on the host when its SFTP server can copy files itself, and otherwise passes through a private temporary file.
  - Deleting asks first, with Cancel as the default, and removes whole folders.
  - Pasting files from this Mac uploads them, and items copied on a host and pasted into this Mac's explorer are downloaded.
  - Items copied on one host can't be pasted on another; the app says to download them first.
- Long work (copying, moving, deleting, undoing) runs in the background with a note such as "Copying…", so large folders never freeze the window.

### Transfers

- Uploads and downloads work for single files and whole folder trees.
- A **Transfers** strip under the file list shows each transfer with its progress, a **Cancel** button while it runs, and **Retry** after it failed or was cancelled. Cancel shows at once; the transfer stops at its next piece and removes its partial copy. Retry runs it again from the start. **Clear Finished** removes the ones that are done.
- **Speed:** up to 16 requests are kept in flight, as OpenSSH's `sftp` does, so transfers stay fast on slow or distant links.
- **Hung links:** a server that stops answering for 30 seconds ends the request with an error instead of stalling; the next request opens a fresh channel, so Reload works again.
- **Uploads are staged:** each file is written under an unguessable temporary name, opened exclusively, then renamed into place. A dropped connection never leaves a half-written file, and nothing already at that name is written through.
- **Downloads are staged too:** each file is written under an unguessable temporary name that only this account can read, then gets its real name and the host's permissions, less what this account's umask takes away (never setuid, setgid or sticky). A file or folder whose name this computer can't use safely isn't downloaded, and the message names it.
- Name clashes get new names, never overwrites.
- Links to folders inside a tree are skipped, so a link that loops back can't make a transfer run forever.

### Text editor

- Text files open in a built-in editor, as a tab in the terminal window: double-click them, or right-click and choose **Open in Text Editor**. Opening a file that's already open switches to its tab.
  - "Text" covers plain text, Markdown, source code, scripts, configuration files, JSON, YAML, XML, CSV and logs.
  - It also covers files with no extension, or an unfamiliar one, whose content looks like text.
- The toolbar shows the file's name and its location (`user@host:/path` on a host, with "(root)" in Administrator mode).
- **Editing:** a monospaced font, undo, **Find**, **Wrap Lines**, and a status line with the line and column, line count, encoding and line endings (for example `Line 1, Column 1 · 3 lines · UTF-8 · LF`).
- **Saving:**
  - ⌘S or the **Save** button saves. The tab's name shows a • while there are unsaved changes.
  - If the file changed elsewhere since it was opened, you're asked before it's replaced (**Save Anyway**).
  - Files keep their encoding (UTF-8, UTF-16 or Latin-1), line endings and permissions. Links are edited at their target.
  - Saves are written in full under a temporary name and then renamed into place.
- **Limits:** files larger than 20 MB, and files that look binary, aren't opened. A message explains why.

### Get Info: permissions and attributes

Right-click one or more items and choose **Get Info…** (or press ⌘I). Each Get Info opens in its own window.

- **Shown:** name, where it is, kind, size, the date modified, and the current permissions as `ls -l` shows them, with the octal value. A long location is shortened in the middle to fit the window; its hover text shows all of it.
- **Permissions (chmod):**
  - Read, write and execute for the owner, the group and others (for folders, execute reads "Open").
  - Set user ID, set group ID and sticky.
  - An octal field (644, 755, …) that stays in step with the checkboxes.
- **Owner and group (chown):** by name or number. On a host, names are looked up on the host itself. Giving an item to another owner needs Administrator mode.
- **This Mac only:** **Hidden** and **Locked**.
- **Apply to enclosed items:** changes everything inside a folder too. Folders inside keep their search permission wherever they're readable, so they stay openable. Links inside are left alone.
- **Apply** (Return) changes only what you edited, on every selected item. **Revert** goes back to the values on disk.

### Administrator mode

- The lock button in the explorer starts Administrator mode for that tab. After you enter the sudo password, the explorer works as root: on this Mac or this Linux computer, or on the connected host over the tab's own SSH connection. Windows has no `sudo`, so there the lock shows only in a tab on a host. A folder that can't be opened for lack of permission offers **Open with Administrator Mode…**.
- **How it works:**
  - It starts the system SFTP server under `sudo`.
  - Every explorer action runs as root: browsing, creating, renaming, cut, copy and paste, deleting, transfers, editing and Get Info.
  - This is what makes it possible to give a file to another owner.
- **The password:**
  - It goes to `sudo -S` once, on standard input.
  - It's checked first, so a wrong password can't hang the session.
  - It's never stored.
  - Accounts with password-free sudo aren't asked.
- **Deleting as root:** a folder is only emptied when root owns it and the folder holding it, and no other account can write to them. Otherwise another account could swap part of the tree for a link mid-delete. The delete stops with an explanation; turn off Administrator mode to delete it with your own access.
- A red bar marks Administrator mode until you leave it. On a host, it ends with the SSH session it runs over.

## 6. Saved logins and snippets

**Storage**

- Logins are kept in the app's own database, `logins.sqlite3` in the data folder (section 1), mode 0600. The macOS Keychain isn't used.
- Each login has a host, port, username and password, and a host can have several logins. A username holds no spaces, `@`, `:` or characters a shell reads (``& | < > ^ ; ` $ ( ) { } ' "``); `DOMAIN\user` is taken.

**Administrator Password**

- With an Administrator Password, every password is encrypted with AES-256-GCM. The key is derived from the Administrator Password with PBKDF2-HMAC-SHA256: 600,000 rounds and a random 16-byte salt.
- Only the salt, the round count and an encrypted check value are stored; the Administrator Password itself never is.
- A stored round count below 100,000 is refused. Setting the Administrator Password rewrites the database file, and replaced or deleted entries are overwritten, so old plain-text passwords don't stay in it.
- Saved logins are locked when the app starts and unlock once per session.
- Changing the Administrator Password re-encrypts every login and snippet in one step.

**Plain text**

- Without an Administrator Password, logins are stored as plain text.
- This needs an explicit choice and a second confirmation.

**First use**

- The first time you save a login or open Manage Logins, an explanation appears. It says an Administrator Password is needed to encrypt saved logins, and that plain text is a security risk.
- It offers **Create Administrator Password**, **Store as Plain Text** or **Not Now**.
- Nothing is saved until you choose.

**Manage Logins** (the **Manage Logins…** button in Connect via SSH) opens a window listing every saved login, with host, port, username, a hidden password, and whether the login is encrypted or plain text.

- **Opening it:** with an Administrator Password set, the window asks for it first. **Skip** still opens the window, showing only plain-text logins, with a bar to unlock the rest.
- **Top bar:**
  - **New** and **Edit**: a form for host, port, username and password. **Show password** shows the stored password as text, for plain-text logins or once the Administrator Password has been entered.
  - **Import**.
  - **Export**: exports only the ticked logins.
  - **Create Administrator Password** (or **Change Administrator Password** once one is set). Leaving both new password fields blank removes the Administrator Password, after a confirmation; saved logins are then stored as plain text.
- **In the list:**
  - The first column has a checkbox for each login that ticks it for Export; the checkbox in its heading ticks or unticks them all.
  - Double-click a login to edit it.
  - Right-click, or press Delete, to remove one after a confirmation whose default is Cancel.

**Import and export**

- The format is CSV with the header `host,port,username,password`, in UTF-8. Commas, quotes and line breaks are quoted.
- Importing is all-or-nothing: every record is checked first, and a rejected file leaves the saved logins as they were.
- **Export** writes readable passwords, so it needs the Administrator Password (or a confirmation for plain-text logins).
  - The file is suggested as `logins_export.csv`.
  - Only your account can read it.

**Snippets** keeps text you type often, such as commands or sudo passwords, and types it for you.

- **The button:** a lock in the toolbar, right after the SSH button (`toolbar.snippets`; hover: "Type a saved snippet, such as a command or a sudo password, into the terminal."). Clicking it opens a menu of saved snippets by name, each with its description as its hover hint, then **Manage Snippets…**.
  - Choosing a name types its text into the focused terminal without pressing Return, so it can answer a `sudo` or `ssh` prompt or wait to be edited. With MultiExec on, it goes to every included terminal, as typing does.
  - While snippets are locked, the menu offers **Unlock…** (the Administrator Password) instead, then opens again with them. With none saved it shows "No Snippets".
- **Storage:** the `passwords` table in the same database, separate from the logins but under the same protection: encrypted with the Administrator Password (unlocking either unlocks both), or plain text after that same choice. Names and descriptions are stored as plain text; a snippet's text never is when an Administrator Password is set.
- **Manage Snippets** lists the snippets with their name, description, hidden text (the **Snippets** column) and how each is stored. **New** and **Edit** open a form with **Name** (required, unique, case ignored), **Snippets** (the text, required, hidden while typed), **Description** (optional) and **Show snippet**. Double-click edits; Delete or right-click removes one after a confirmation whose default is Cancel. While locked it shows a bar to unlock.
- The first save asks how to protect snippets, as the first saved login does, when neither has been chosen.

**Privacy and recovery**

- Passwords never appear in process arguments, terminal output, shell history or logs. SSH private keys never go into the CSV. A snippet reaches only the terminals you choose it for.
- A forgotten Administrator Password can't be recovered; the logins have to be deleted and entered again.
- To move to another Mac, export the logins and import them there.
- If the database can't be opened, the app keeps working with an in-memory store, Connect via SSH says saved logins are unavailable, and Manage Logins is turned off.

## 7. MultiExec and Run Command on Hosts

**MultiExec** (the toolbar button, or Shell ▸ MultiExec ⇧⌘M) works like MobaXterm's.

- **The grid:** every terminal pane in the window appears as a live terminal in a grid. Each has a caption with its number, its title or remote `user@host` (and its pane number in a split tab), and an include checkbox.
- **Typing:** what you type or paste into an included terminal goes to every included terminal. An unchecked terminal takes only its own typing.
- **Keys:**
  - ⌘1–⌘9 pick a terminal by its number; clicking one picks it too.
  - ⌘W closes only the active terminal.
- **The bar** says how many terminals receive typing ("typing goes to 3 of 4 terminals") and has **New Tab**, **Connect via SSH…**, **Include All**, **Close All** and **Exit MultiExec**.
  - Close All asks first, ends every terminal in the grid, and leaves MultiExec with one new terminal.
- **What isn't broadcast:** only your own input is sent to the others. Text the app types itself (a startup command, the SSH launcher) stays in its own terminal.
- MultiExec types into live sessions, so it reaches whatever each one is running, including a password prompt or an editor. Leave a terminal out with its checkbox to protect it.

**Run Command on Hosts** (Shell menu) runs one command on several machines without typing into any session. Its sheet has the same title.

- **Targets:** any of the saved logins, and the tab's live connection, all at the same time. Each runs in the account's login shell over its own non-interactive ssh channel (no TTY), with strict host-key checking and a single connection attempt. While saved logins are locked, the sheet offers to unlock them.
- **Run** (⌘Return) sends the command to every selected host at once; **Stop** ends it on hosts still running it; **Close** (Esc).
- **Results:** each host's outcome (Running, Succeeded, Failed, Not reached, Stopped), exit code, duration and output. Output is kept up to 64 KB per host; the rest is dropped and marked as truncated.

## 8. Accessibility and tests

### Accessibility

- Every control has a name for VoiceOver and a hover hint that says what it does, with its shortcut.
- **States VoiceOver announces:**
  - which tab is selected; the selected tab's title is also bold;
  - whether toggle buttons (MultiExec, Keep on Top, Show hidden files, Bookmark, Administrator mode) are on or off;
  - each MultiExec checkbox, named after its terminal.
- **Password fields** in dialogs have visible labels.
- **New output is announced:** once a terminal's screen has been still for a quarter of a second, screen readers hear the lines it printed (VoiceOver, Orca and Narrator through a polite live region). The command line you typed isn't read again, and nothing is announced while a full-screen program (vim, top) has the screen or for a pane without the focus.
- **Identifiers:** the controls carry accessibility identifiers the tests use: the toolbar's `toolbar.newTab`, `toolbar.connect`, `toolbar.snippets`, `toolbar.exportSession`, `toolbar.takeScreenshot`, `toolbar.switchView`, `toolbar.multiExec`, `toolbar.keepOnTop`, `toolbar.search` and `toolbar.mainMenu`; the tabs `tabStrip.tab.1`, `tabStrip.tab.2` and on; the window buttons `window.minimize`, `window.maximize` and `window.close`; the explorer's `explorer.back`, `explorer.forward`, `explorer.up`, `explorer.home`, `explorer.location`, `explorer.reload`, `explorer.hiddenFiles`, `explorer.bookmarkFolder`, `explorer.administrator`, `explorer.actions` and its places `explorer.place.1` and on (list items, reported as selected when current); the find bar's `findBar.previous`, `findBar.next`, `findBar.close`, `findBar.matchCase`, `findBar.regularExpression` and `findBar.wholeWord`; each terminal, `terminal`, named after its tab, with the screen's text as its value; and its live region of new output, `terminal.announcement`.
- Screen readers get a control's hover hint without its first line, which repeats the name, and its shortcut on its own. UI Automation has no place for the shortcut, so on Windows the description ends with it ("Shortcut: Ctrl+Shift+T."). Hints on Windows and Linux name keys the PC way: Ctrl+F, Shift+Enter, and Enter for Return.
- A dimmed button still tells screen readers how to do what it can't (Keep on Top on Linux). The window's move and resize areas take no keyboard focus.

### Tests

- **Unit and window tests:** `cargo test --workspace`. The window tests in `app/tests` draw each part off screen with `egui_kittest` and click by accessibility label.
- **Feature tests:** `parity/features.md` lists every feature with an id. `python3 parity/tests/run.py` runs the tests in `parity/tests/suite.py` against the app and records whether each feature works, is broken, is missing, or still needs a person (with the reason). A fault already handed to a piece of work of its own is listed in `run.py`'s known-broken list (feature, system, the piece that owes the fix): it stays in the results, marked with that piece, but doesn't fail the run; any other fault does.
- **A test copy:** every test starts a fresh copy of the app with `--parity-scene main --test-bridge --test-desktop`. It keeps every file in a private folder (`HERBS_DATA_DIR`), never reads or writes your settings, logins or session, and runs `/bin/sh` with the prompt `$ ` in an empty home, titled `parity@scene ~`.
- **The test bridge:** a test copy reads requests from `request.json` in its private folder and answers in `response.json` (`parity/tests/BRIDGE.md`). It reports the app's state (windows, tabs, panes and their text, the explorer, MultiExec, open dialogs and windows) and runs the same commands the menus and buttons run: it types into the focused terminal the way the keyboard does, picks explorer items, answers dialogs, fills in Settings, Get Info and the SSH forms, and stands in for the open and save dialogs. Tests never use synthetic keys or the user's clipboard.
- **A private clipboard:** a test copy keeps its clipboard text, files and pictures in memory, so Copy, Paste, Take Screenshot and the explorer's file clipboard are tested for real without touching yours.
- **A test desktop:** `--test-desktop` moves each window the test copy shows to the run's own desktop, so tests never run on a desktop in use. The test runner adds that desktop in Mission Control before the first test (so you can switch to it and watch) and removes it after the last; its number reaches the test copy as `HERBS_TEST_SPACE`. Started without one, the test copy makes a private desktop of its own and removes it when it quits.
- **SSH test host:** the SSH tests log in to a test account named in `HERBS_TEST_SSH` or in `~/.config/herbs-terminal/test-ssh` (`user@host:port:password`, a private file outside the repository). The account may use sudo with its password, for the Administrator mode tests.

## 9. Security summary

- **One-line installs.** Each release includes `install-windows.ps1`, `install-macos.sh` and `install-linux.sh` alongside the packages. The scripts check the latest or selected package against that release's `SHA256SUMS.txt` before asking the installed copy to exit. They keep settings and saved logins and reopen a running copy after updating. Windows uses the all-users installer, macOS replaces the app in Applications (the user's Applications folder if necessary), and Linux installs the Flatpak for the current user.

- **Secrets stay hidden:** passwords never appear in command lines, on screen, in history or in logs, and secrets in a command line are hidden from the title.
- **Private folders:** the data folder is mode 0700. The SSH socket folder is checked to be a real folder owned by you and closed to everyone else; a symlink placed there by someone else is refused.
- **Administrator mode uploads:**
  - Uploads use unguessable temporary names opened exclusively.
  - Copies never write through existing files.
  - Uploaded files don't carry setuid, setgid or sticky bits.
- **No silent data loss:**
  - A settings file that can't be read is set aside rather than overwritten.
  - If the login database can't be opened, the app keeps working with an in-memory store and turns Manage Logins off.
  - Settings and session files are written through a temporary file and a rename.
- **Exports:** files with passwords are created readable by your account only.
- **Disconnects:** a dropped connection ends the session and returns the tab to this Mac; it never stops the app.

## References

| Reference | Used for |
|---|---|
| [macOS Terminal User Guide](https://support.apple.com/guide/terminal/welcome/mac) | Menus, shortcuts and the Basic profile |
| [Ptyxis](https://devsuite.app/ptyxis/) and [iTerm2 documentation](https://iterm2.com/documentation.html) | Terminal features, split panes and profiles |
| [MobaXterm](https://mobaxterm.mobatek.net/features.html) | MultiExec and the SSH-linked explorer |
| [Xfce Thunar](https://docs.xfce.org/xfce/thunar/the-file-manager-window) | File manager navigation and layout |
| [OpenSSH ssh_config](https://man.openbsd.org/ssh_config) | Shared connections, askpass and host routing |
| [iTerm2 color presets](https://iterm2.com/documentation-preferences-profiles-colors.html) | The color preset format |
