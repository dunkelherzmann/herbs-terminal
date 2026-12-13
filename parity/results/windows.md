# Feature check: Windows

What the GUI tests found for each of the 203 features in `parity/features.md`, from the run of 2026-11-30 09:08. Each test starts a fresh private copy of the app and drives it through its test bridge (`parity/tests/BRIDGE.md`). `parity/tests/report.py` writes this page; rerun the tests and the report rather than editing it.

<!-- status -->
**The debug build is slow at its encryption on this computer:** L3 (and sometimes L2) keeps the window busy long enough for the watcher to call it stopped. Both work in the release build.
<!-- /status -->

**Statuses:** Works (every check passed) · Works (partly checked: some checks passed, the rest need a person) · **Broken** (a check failed) · Missing (no such command, or greyed out) · Not checked (needs a person or something the bridge can't reach; the reason is given) · Test error (the test itself failed) · No test.

## Summary

| Works | Works (partly checked) | Broken | Not checked | N/A |
|---|---|---|---|---|
| 176 | 3 | 3 | 9 | 12 |

## W: Window and toolbar

| Id | Feature | Result |
|---|---|---|
| W1 | New Tab button. | Works |
| W2 | Connect via SSH button; highlighted while connected, then shows the connection details… | Not checked: checked as S10 |
| W3 | Title in the middle: `the test host ~`, following the shell's title, current folder and… | Works |
| W4 | Secrets in a command line (`user:pass@`, `--password=`, `*_TOKEN=`) hidden in the title. | Works |
| W5 | Double-click the title: default window size and text zoom. Right-click: make the current… | Works |
| W6 | Export Session button and shortcut: whole scrollback to `<tab> <Unix time>.txt`, the… | Works |
| W7 | Take Screenshot button and shortcut: the focused terminal's whole session, scrollback… | Works |
| W8 | Show File Explorer / Show Terminal button. | Works |
| W9 | MultiExec button (toggle). | Works |
| W11 | Search button: searches files in the explorer, the scrollback otherwise. | Works |
| W12 | Main Menu: New Tab, New Window, Connect via SSH…, Open Tabs list. | Works |
| W13 | Main Menu: Find in Terminal…. | Works |
| W14 | Main Menu ▸ Zoom: Bigger, Smaller, Default. | Works |
| W15 | Main Menu ▸ Appearance: System / Light / Dark, color preset list, Import iTerm2 Color… | Works |
| W16 | Main Menu: Toggle Full Screen, Settings…, About (author and GitHub link). | Works |
| W17 | Hover hints on every control after about half a second, also in the background; screen… | Not checked: checked by hand: the bridge doesn't report hover texts |
| W18 | New Window. | Works |
| W19 | Every menu in the window: on the Mac the system menu bar holds only the app menu, the… | Works |
| W20 | A closed window leaves the session: after New Window and closing that window with its… | Works |
| W21 | On Linux Ctrl+Shift+Q closes the window (Window ▸ Close Window), as in Ptyxis; the app… | N/A: Ctrl+Shift+Q quits on Windows; ⌘Q quits on the Mac |
| W22 | Export Selected Text (⇧⌘S) saves the selection to a private text file; Take Screenshot… | Works |
| W23 | A window that is minimized, covered or on another desktop keeps working: output, titles,… | Works |

## T: Tabs

| Id | Feature | Result |
|---|---|---|
| T1 | Each tab keeps its own shell, scrollback, explorer location and connection; switching… | Works |
| T2 | Tabs numbered "Terminal N", lowest free number; the only terminal tab left becomes… | Works |
| T3 | Rename a tab: double-click, right-click menu, Rename Tab shortcut. | Works |
| T4 | Reorder: drag, Move Tab Left / Right. | Works |
| T5 | Show Tab 1–8 and Last Tab shortcuts; keyboard focus follows. | Works |
| T6 | Previous / Next Tab shortcuts. | Works |
| T7 | Close Tab shortcut; on the last tab it closes the window. | Works |
| T8 | Typing `exit` closes pane, then tab, then window; in the last window it quits; in SSH it… | Works |
| T9 | Ask before closing a tab, window or the app while a program or SSH session runs. | Works |
| T10 | New tabs open in the current tab's folder or home (Settings), or the profile's start… | Works |
| T11 | Session restore: tabs with folder, panes, explorer folder and name reopen at launch (on… | Works |
| T12 | On Linux Alt+1–Alt+9 pick tabs 1–9 (Alt+9 is tab 9, not the last tab). | N/A: Alt+9 / ⌘9 is the last tab on the Mac and Windows, as in Terminal |
| T13 | A new tab opens after the current one; on Linux at the end of the strip. | Works |
| T14 | Close Other Tabs (Shell menu, the tab's right-click menu) asks first while another tab… | Works |
| T15 | Duplicate Tab: a new tab beside it with the same folder and profile, connected to the… | Works |
| T16 | A tab is named after the title its shell sets (OSC 0/2), cut short with "…"; without one… | Works |
| T17 | Undo Close Tab (⇧⌘T; Ctrl+Shift+Alt+T on Linux and Windows) reopens the last closed tab… | Works |
| T18 | Pin Tab keeps a tab at the start of the strip with a pin in place of its close box;… | Works |
| T19 | Move Tab to New Window (Shell menu, the tab's right-click menu) moves the tab, with its… | Works |
| T20 | Session restore brings back each pane's scrollback (with its colors, under a “[Restored… | Works |
| T21 | Tab Overview (Window menu, ⇧⌘O; Ctrl+Shift+O on Linux and Windows) shows every tab of… | Works |

## P: Split panes

| Id | Feature | Result |
|---|---|---|
| P1 | Split Vertically (side by side) and Split Horizontally (stacked); panes split again and… | Works |
| P2 | A new pane uses the current pane's profile and folder. | Works |
| P3 | Close Pane shortcut; `exit` closes a pane. | Works |
| P4 | Select Next / Previous Pane. | Works |
| P5 | Focused pane outlined; Zoom, Clear, Reset and Find act on it. | Not checked: visual: shown in the window's picture, not reported by the bridge |
| P6 | The tab's SSH connection and explorer belong to its first pane; the next pane takes over… | Works |
| P7 | ⌘W closes the focused pane while the tab has several, and the tab otherwise. | Works |

## B: Terminal behavior

| Id | Feature | Result |
|---|---|---|
| B1 | Right-click menu: Copy, Paste, Paste Escaped Text, Select All, Find. | Works |
| B2 | Right-click menu: Clear to Start, Clear Scrollback, Reset. | Works |
| B3 | Right-click menu: Split Vertically, Split Horizontally, Close Pane, New Tab, Show File… | Works |
| B4 | Right-click menu: Connect via SSH / Disconnect; Bigger, Smaller, Settings. | Works |
| B5 | Dropping files types their paths, quoted for the shell. | Works |
| B6 | Bell: sound, flash, both or none; flash at most twice a second, gentle with Reduce Motion. | Works |
| B7 | Size badge (columns × rows) while resizing. | Works |
| B8 | Find in Terminal (scrollback search). | Works |
| B9 | Copy and paste; Paste Escaped Text. | Works |
| B10 | Clear to Start, Clear Scrollback. | Works |
| B11 | Reset and Hard Reset. | Works |
| B12 | Zoom: Bigger, Smaller, Default; zoom saved in the profile, Default clears it. | Works |
| B13 | Secure Keyboard Entry (Mac only; Linux and Windows are exempt). | N/A: a macOS feature |
| B14 | Full color, bold/italic/underline, wide characters, mouse reporting for full-screen… | Works (partly checked): visual: needs a person to look at the window |
| B15 | Typing with an input method (Chinese, Japanese, Korean): composition at the cursor, in… | Works |
| B16 | The bell sounds and flashes by default. | Works |
| B17 | Find: the first match is the one nearest the prompt, Return goes to the next match… | Works |
| B18 | Find Next ⌘G, Find Previous ⇧⌘G (Ctrl+Shift+G / Ctrl+Shift+H), Use Selection for Find… | Works |
| B19 | Jump to Selection (⌘J) scrolls the selected text back into view. | Works |
| B20 | Select None (Edit menu, the right-click menu, ⇧⌘A on the Mac) clears the selection. | Works |
| B21 | Copying shows a short "Copied to clipboard" notice at the bottom of the terminal. | Works |
| B22 | Ctrl+wheel (⌘+wheel on the Mac) zooms the text, one step per notch. | Works |
| B23 | Paste Selection (⇧⌘V; Shift+Insert on Linux and Windows) types the selected text without… | Works |
| B24 | A drop is typed as a paste: between bracketed-paste marks when the program asked for them. | Works |
| B25 | Pastes and drops lose their control characters (Esc, Ctrl+C, DEL, C1) except Tab and… | Works |
| B26 | A program setting the clipboard (OSC 52) asks first: Don't Allow (the default), Allow,… | Works |
| B27 | Double-click word characters are Ptyxis's: letters, digits and `- # % & + , . / = ? @ \… | Works |
| B28 | On Linux selecting text makes it the primary selection, and a middle-click pastes it… | N/A: the primary selection and middle-click paste are Linux's, as in Ptyxis and xterm |
| B29 | Secure Keyboard Entry stays on when the app is opened again (Mac only). | N/A: a macOS feature |
| B30 | On Linux the zoom is kept per tab (a new tab starts at the current tab's), and session… | N/A: Linux keeps the zoom per tab, as Ptyxis does; the Mac and Windows keep it in the profile |
| B31 | An Option-drag (Ctrl-drag on Linux and Windows) selects a rectangle. | Works |
| B32 | Copy as HTML (⌥⌘C) copies the selection with its colors beside plain text; Paste Escaped… | Works |
| B33 | A paste with line breaks shows the text first ("Paste N lines?"), to paste, change or… | Works |
| B34 | ⌘-click (Ctrl+click on Linux and Windows) opens a web address, an existing file path… | Works |
| B35 | Return marks its line (not in full-screen programs); Jump to Previous / Next Mark (⌘↑ /… | Works |
| B36 | Print… (⌘P; Ctrl+Shift+P on Linux and Windows) prints the focused terminal's whole… | Works |
| B37 | Shell ▸ Read-Only keeps typing, pastes, drops and clicks from the focused terminal's… | Works |
| B38 | The terminal inspector (⌘I; Ctrl+Alt+I) shows the focused terminal's size, cursor,… | Works |
| B39 | Ctrl+C and Ctrl+X reach the program on every system. | Works |
| B40 | Macros (Shell ▸ Macros): record what is typed and pasted with its pauses, name it, play… | Works |

## M: Menus

| Id | Feature | Result |
|---|---|---|
| M1 | Shell menu: New Tab, Export Session, Take Screenshot, New Tab with Profile, Use Profile. | Works |
| M2 | Shell menu: Split Vertically / Horizontally, Close Pane, Next / Previous Pane. | Works |
| M3 | Shell menu: MultiExec, Run Command on Hosts…. | Works |
| M4 | Shell menu: New Remote Connection, Disconnect. | Works |
| M5 | Shell menu: Previous / Next Tab, Rename Tab, Move Tab Left / Right. | Works |
| M6 | Shell menu: Reset, Hard Reset. | Works |
| M7 | Edit: Clear to Start, Clear Scrollback. | Works |
| M8 | View: Bigger, Smaller, Default. | Works |
| M9 | Window: Show Tab 1–8, Show Last Tab. | Works |
| M10 | Shell menu: Use Option as Meta Key (⌥⌘O) and Allow Mouse Reporting (⌘R), with check marks. | Works |

## R: Profiles, appearance and Settings

| Id | Feature | Result |
|---|---|---|
| R1 | Named profiles; each tab uses one; new tabs keep the current tab's profile. | Works |
| R2 | A profile holds font, size, zoom, cursor shape and blink, color preset, background… | Works |
| R3 | Default look: Basic profile, 13 pt, Terminal's light and dark colors and ANSI palette. | Works |
| R4 | Color presets: Basic, Solarized Dark/Light, Tango Dark/Light, Gruvbox Dark, Nord. | Works |
| R5 | iTerm2 `.itermcolors` import (all colors); damaged files rejected; imported presets… | Works |
| R6 | Restore Defaults asks first, then resets font, size, zoom, cursor, colors, transparency… | Works |
| R7 | Settings ▸ Profiles: add, duplicate, rename, delete, choose the default; startup command… | Works |
| R8 | Settings ▸ Text: any installed monospaced font, 6–72 pt, cursor shape and blink, opacity… | Works |
| R9 | Settings ▸ Terminal: Option as Meta, scrollback 100–1,000,000, bell, where new tabs… | Works |
| R10 | Settings ▸ Window: columns × rows for new windows (default 100 × 30; 80 × 24 on Linux),… | Works |
| R11 | Settings ▸ Colors: color scheme, presets, import and removal. | Works |
| R12 | Light and dark follow the system, for the whole app (dialogs and Settings included). | Not checked: visual: needs pictures in light and dark mode |
| R13 | On Linux Alt is Meta by default: Alt+b at a bash prompt moves back a word, and the… | N/A: Option types special characters on the Mac, as in Terminal; Command Prompt has no Meta |
| R14 | On Linux a blinking cursor blinks only while GNOME's cursor-blink setting is on. | N/A: GNOME's cursor-blink setting; on the Mac and Windows the profile alone decides |
| R15 | Settings ▸ Terminal: Copy text when it's selected (off by default). | Works |
| R16 | Settings ▸ Terminal: Right-click pastes (off by default); Shift+right-click still opens… | Works |
| R17 | Ask before closing skips the programs on its Except for list (Terminal's screen, tmux,… | Works |
| R18 | Settings ▸ Shortcuts: change, clear or restore a command's keys; taken keys and keys the… | Works |

## S: SSH

| Id | Feature | Result |
|---|---|---|
| S1 | Connect via SSH dialog: host, port (22), username, password or saved login; save or use… | Works |
| S2 | Once logged in, the explorer moves to the same host and account. | Works |
| S3 | Typing `ssh user@host` or `ssh alias` in a local shell is followed like Connect via SSH… | **Broken**: A typed ssh is followed, and exit returns the tab (zsh; Command Prompt on Windows): expected a login to the test host (saw: {'state':… |
| S4 | Exit or Disconnect returns the tab, title and explorer to this computer. | Works |
| S5 | Failed login or dropped link: a banner with the real state; title back to local. | Works |
| S6 | Shared connection (ControlMaster) so the explorer and transfers reuse the shell's login;… | Works (partly checked): needs the user's own ssh setup or a dropped link; not automated yet |
| S7 | No command line, password or token on screen or in history; saved password through… | Works |
| S8 | Host-key questions, one-time codes and retries asked in the terminal. | Not checked: needs the user's own ssh setup or a dropped link; not automated yet |
| S9 | Your own `~/.ssh/config`, agent, keys and jump hosts are used. | Not checked: needs the user's own ssh setup or a dropped link; not automated yet |
| S10 | Connection details popover (account, host, port, route, remote home, time) with… | Works |
| S11 | Switching to the explorer after a `cd` on the host opens it in that folder (Linux hosts,… | Works |

## E: File explorer

| Id | Feature | Result |
|---|---|---|
| E1 | Places: Home, the user folders, Computer, Trash, mounted devices; on a host Home and… | Works |
| E2 | Bookmarks (shortcut), kept per host; Remove Bookmark. | Works |
| E3 | Back, Forward, Up, Home, Reload, show hidden files; Delete/BackSpace goes back. | Works |
| E4 | Clickable path segments and an editable location (accepts `~` and relative paths). | Works |
| E5 | Double-click or Return opens; links to folders open as folders. | Works |
| E6 | File Actions menu: Upload, Download, Undo, Redo, Cut, Copy, Paste, Delete, Select All,… | Works |
| E7 | Local: copy, move, move to Trash with "name copy" names; never overwrites. | Works |
| E8 | Local: Undo and Redo, named after the action. | Works |
| E9 | System file clipboard works both ways (Finder / file managers / File Explorer). | Works |
| E10 | Host: move (undoable), copy on the host, delete after asking (whole folders). | Works |
| E11 | Pasting local files into a host uploads them; host items pasted locally download. | Works |
| E12 | A folder can't be moved or copied into itself. | Works |
| E13 | New Folder, New File (free "untitled" name), Rename; undoable locally, rename undoable… | Works |
| E14 | Search files (Find). | Works |
| E15 | Open in Text Editor, Open with Default App, Show in Finder / Show in File Manager. | Works |
| E16 | Open with Administrator Mode… on an item. | Works |

## X: Transfers

| Id | Feature | Result |
|---|---|---|
| X1 | Upload and download single files and folder trees. | Works |
| X2 | Progress strip with Cancel and Retry; Clear Finished. | Works (partly checked): the slow source is a named pipe, which Windows doesn't have |
| X3 | Up to 16 requests in flight. | N/A: the host's SFTP server is paused from the tab's own shell, which Windows' ssh can't share with the explorer |
| X4 | A server silent for 30 s ends the request with an error; Reload works again. | N/A: the host's SFTP servers are paused from the tab's own shell, which Windows' ssh can't share with the explorer |
| X5 | Local copy, move and Trash run in the background with a "Copying…" note. | Not checked: the slow source is a named pipe, which Windows doesn't have |
| X6 | Staged uploads (temporary name, exclusive, renamed into place). | Not checked: the slow source is a named pipe, which Windows doesn't have |
| X7 | Name clashes get new names; links to folders inside trees are skipped. | Works |

## D: Text editor

| Id | Feature | Result |
|---|---|---|
| D1 | Text files open as a tab in the window (double-click, Open in Text Editor); text… | Works |
| D2 | New File… opens straight in the editor (locally and on hosts). | Works |
| D3 | Monospaced font, undo, Find. | Works |
| D4 | Wrap Lines. | Works |
| D5 | Status line: line, column, line count, encoding, line endings. | Works |
| D6 | Save shortcut and button; • on the tab while unsaved. | Works |
| D7 | Closing the tab, window or app asks before discarding. | Works |
| D8 | Changed elsewhere since opened: asks before replacing. | Works |
| D9 | Keeps encoding (UTF-8, UTF-16, Latin-1), line endings and permissions; links edited at… | Works |
| D10 | Refuses files over 20 MB and binary files, with a message. | Works |

## G: Get Info

| Id | Feature | Result |
|---|---|---|
| G1 | Get Info… on one or more items: name, location, kind, size, modified, `ls -l`… | Works |
| G2 | Read / write / execute for owner, group, others; set-UID, set-GID, sticky; octal field… | Works |
| G3 | Owner and group by name or number (looked up on the host). | Works |
| G4 | Hidden and Locked (Mac only). | N/A: Mac only |
| G5 | Apply to enclosed items; Apply changes only what was edited; Revert. | Works |
| G6 | Works on this computer and on hosts. | N/A: on Windows, this PC's items open Windows' own Properties |

## A: Administrator mode

| Id | Feature | Result |
|---|---|---|
| A1 | Lock button starts Administrator mode for the tab, locally and on the connected host. | Works |
| A2 | Every explorer action runs as root (sftp-server under sudo). | Works |
| A3 | sudo password checked first, never stored; password-free sudo not asked. | Works |
| A4 | Safe root delete rules. | Works |
| A5 | Red bar until you leave; ends with the SSH session. | Works |

## L: Saved logins

| Id | Feature | Result |
|---|---|---|
| L1 | Login database (host, port, username, password), several logins per host, host names… | Works |
| L2 | Administrator Password: AES-GCM with PBKDF2 600,000 rounds; locked at start, unlock once… | Works |
| L3 | Change the Administrator Password re-encrypts everything; removing it asks. | **Broken**: Changing the Administrator Password re-encrypts everything; removing it asks: observer: stopped responding |
| L4 | Plain text needs an explicit choice and a second confirmation. | Works |
| L5 | First use: explanation with Create Administrator Password, Store as Plain Text, Not Now. | Works |
| L6 | Manage Logins window: list with host, port, username, hidden password, encrypted or plain. | Works |
| L7 | Opening asks for the Administrator Password; Skip shows plain-text logins with an unlock… | Works |
| L8 | New and Edit form with Show password. | Works |
| L9 | Import (CSV, all-or-nothing). | Works |
| L10 | Export ticked logins (checkbox column with select-all heading), file readable only by… | Works |
| L11 | Double-click edits; Delete key or right-click removes after a confirmation defaulting to… | Works |
| L12 | Snippets: a lock next to Connect via SSH lists snippets (commands, sudo passwords, any… | Works |
| L13 | Manage Snippets: Name, Snippets and Description; New, Edit and Delete; a vault of its… | Works |

## U: MultiExec and Run Command on Hosts

| Id | Feature | Result |
|---|---|---|
| U1 | MultiExec grid of every terminal in the window, each with number, title and include… | Works |
| U2 | Typing or pasting into an included terminal goes to all included ones. | Works |
| U3 | Pick terminal by number, close only the active one, Esc leaves. | Works |
| U4 | Bar: count of receivers, New Tab, Connect via SSH, Include All, Close All (asks), Exit… | Works |
| U5 | Only your own input is broadcast. | Works |
| U6 | Run Command on Hosts: targets are selected saved logins and the live connection, own ssh… | Works |
| U7 | Results per host: outcome, exit code, duration, output (64 KB cap, marked truncated). | Works |

## Y: Accessibility

| Id | Feature | Result |
|---|---|---|
| Y1 | Every control has a screen-reader name and hover hint (hint without repeating the name). | **Broken**: Screen readers read the terminal's text, and hear new output: new output isn't announced (saw: 1 window(s), tabs ['Terminal 1'], 1… |
| Y2 | Selected tab announced (and bold); toggles announce on/off; MultiExec checkboxes named. | Works |
| Y3 | Password fields have visible labels. | Works |
| Y4 | Resizing follows Reduce Motion; visual bell limited to twice a second. | Works |
| Y5 | Accessibility identifiers on the toolbar buttons, for the tests. | Works |

## Z: Safety and storage

| Id | Feature | Result |
|---|---|---|
| Z1 | Settings or profiles that can't be read are set aside, not overwritten. | Works |
| Z2 | Login database that can't be opened: in-memory store, Manage Logins off. | Works |
| Z3 | Export files readable only by you. | Works |
| Z4 | A dropped connection is an error, never a crash. | Works |
| Z5 | Self-contained: nothing extra to install. | Not checked: checked by each platform's packaging script |
