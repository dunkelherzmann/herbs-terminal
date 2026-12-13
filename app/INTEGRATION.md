# How the window's parts fit together

`window.rs` owns the window (toolbar, tab strip, panes, dialogs, the command table in `commands.rs`) and wires the
parts below in. Each part lives in its own module, takes `&mut Shared` (settings, vault, clipboard, scene) and a
`Chrome` (the window's colors, `theme.rs`), and returns what the window must do instead of reaching into it.

| Module | What it draws | Entry points the window calls |
|---|---|---|
| `explorer.rs` | The Thunar-style explorer of a tab, local or on the tab's SSH host | `Explorer::new(folder)`, `Explorer::new_remote(endpoint, control_path, home)`, `folder()`, `open_find()`, `ui(ui, shared, chrome) -> Vec<ExplorerAction>` |
| `editor.rs` | The text editor shown as a tab | `Editor::open_local(path)`, `Editor::open_remote(..)`, `name`, `modified`, `tab_name()`, `location()`, `ui(ui, shared, chrome) -> Vec<EditorAction>`, `save()` |
| `info_ui.rs` | Get Info (permissions, owner, group) | `InfoWindow::open(..)`, `show(ctx, shared, chrome) -> bool` (false once closed) |
| `settings_ui.rs` | Settings (⌘,): Profiles, Text, Terminal, Window, Colors | `show(ctx, &mut SettingsUi, &mut Shared) -> bool` |
| `ssh_ui.rs` | Connect via SSH, and the connection details | `ConnectDialog`, `DetailsPanel`, each `show(..) -> Option<SshAction>` |
| `logins_ui.rs` | Manage Logins, Snippets (menu and Manage Snippets), Administrator Password questions | `LoginsWindow`, `snippets_menu(ui, shared) -> Option<SnippetAction>`, … |
| `hosts_ui.rs` | Run Command on Hosts | `HostsWindow::show(ctx, shared, chrome) -> bool` |

Rules for every part:

- Look: match the design pictures in `.investigation/design/` (`INDEX.md` lists them with measurements):
  sizes, spacing, wording, hover hints. Colors come from `Chrome`, never hard-coded.
- Every control has a hover hint (what it is, what it does, its shortcut) and a name for screen readers
  (`response.widget_info`).
- Nothing blocks the window: SFTP, ssh and file work run on threads (`std::thread`), with results polled each frame
  and `shared.wake` called when done.
- Open and save dialogs use `rfd`, except that `shared.chosen_file.take()` answers first (the test bridge sets it).
- Destructive confirmations default to Cancel.
- Tests: `app/tests/<part>.rs` with `egui_kittest` (draws off screen, clicks by accessibility label; see
  `~/Projects/herbs-contacts-optimizer/app/tests/window.rs` for the pattern). Behaviour first; save a picture to
  `target/pictures/` and look at it.
