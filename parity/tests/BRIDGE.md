# Test bridge notes

Read this before writing a feature test; each point cost a rerun once.

- **How a test copy runs:** `bridge.py` starts the binary with `--parity-scene main --test-bridge
  --test-desktop`. It keeps everything in a private folder, never reads your settings, logins or clipboard, and
  puts its windows on the run's own desktop: the one `run.py` adds in Mission Control for the run (passed as
  `HERBS_TEST_SPACE`, removed when the run ends), or else a private one it makes for itself and removes when it quits. The bridge reads `request.json` and answers in `response.json`.
- **Dialogs:** `state` lists every open question, oldest first, with its heading, details, buttons and number of
  fields. The default button comes first; a question that deletes something has Cancel first. `answer` goes to the
  newest question whose heading matches (or the newest one if no heading is given), types the fields in order and
  presses the button by title, ignoring case.
- **Sheets and windows:** Connect via SSH, Connection, Run Command on Hosts, Manage Logins, Manage Snippets and each
  Get Info window show up in `toplevels` by title.
- **Paths:** the explorer reports this computer's folders with symlinks resolved (`/private/var/…`). Folders in
  `items` end with `/`; `explorer-select` takes names with or without it.
- **Files written by tests:** open text files with `newline="\n"`.
- **Open and save dialogs:** call `choose-file` first; the next dialog answers with that path without showing.
- **The Mac's accessibility tree and pixels:** `mac_ax.py` reads the test copy as VoiceOver does, through Master
  Control. macOS leaves windows on another desktop out of an app's tree, so `mac_ax.swift` asks for them by number.
  `Context.picture` gives a window's picture; on the Mac the other windows (Settings, Manage Logins) come from the
  screen, by window number, since they draw no picture while another desktop is in use.
- **Reruns:** freeze the binary you test (`--exe`) if you rebuild while a run is going.
- **Fault injection on the test host:** other machines may use the same test account at the same time, so anything
  done to the host must be scoped to this client's own connections (`silence_test_host` matches the session's
  `SSH_CLIENT` address and uses a chain of its own) and must undo itself on a timer on the host.
- **Pictures:** `command main-menu` opens the ☰ Main Menu, so a picture can show it; take that picture last, as
  the menu stays open until something is clicked.
