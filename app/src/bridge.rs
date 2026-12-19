//! The test bridge: a test copy reads requests from `request.json` and answers in `response.json`, in the protocol
//! of `parity/tests/bridge.py`. It reports the app's state and runs the same commands the menus and buttons run.
//! Only a test copy (`--parity-scene … --test-bridge`) listens; the user's own app never does.

use std::path::PathBuf;
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::app::HerbsApp;
use crate::commands::{self, Command};
use crate::tab::{Connection, View};
use crate::termview;
use crate::window::{AppRequest, CloseTarget, Dialog, Window};

pub struct Bridge {
    pub folder: PathBuf,
    last_id: Option<u64>,
    last_modified: Option<SystemTime>,
    pub quitting: bool,
    /// Mouse and input-method events waiting to go into the main window's input, one batch a frame, with the
    /// modifier keys held for it (`mouse` and `ime`; `HerbsApp::raw_input_hook` hands them over).
    pub injected: std::collections::VecDeque<(egui::Modifiers, Vec<egui::Event>)>,
    /// Files to drop on the main window in the next frame, as the window toolkit drops them (`drop`).
    pub dropped: Vec<PathBuf>,
    /// Modifier keys `mouse` keeps held between calls (`hold`), as a hand holds ⌘ while moving the mouse.
    held: egui::Modifiers,
    /// `window-focus`: the main window reports the keyboard's focus as the system would when it's the front window
    /// (a test copy on its own desktop often isn't), so keys typed through the bridge reach its terminal.
    focus: bool,
    /// Frames a request still needs drawn, though the window may be hidden.
    frames: u8,
}

/// A file the bridge drops, standing in for the window toolkit's.
#[derive(Debug)]
struct BridgeFile(PathBuf);

impl egui::DroppedFile for BridgeFile {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

type Answer = Result<Value, String>;

impl Bridge {
    pub fn new(folder: PathBuf) -> Bridge {
        let _ = std::fs::create_dir_all(&folder);
        Bridge { folder, last_id: None, last_modified: None, quitting: false, injected: Default::default(), dropped: Vec::new(), held: egui::Modifiers::NONE, focus: false, frames: 0 }
    }

    /// Puts the next batch of waiting events into the main window's input for this frame, as if they came from the
    /// system: the terminal's own mouse and input-method handling sees them.
    pub fn inject(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if raw.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        if self.focus {
            // egui reads both: `RawInput::focused` decides `Response::has_focus`.
            raw.focused = true;
            if let Some(viewport) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
                viewport.focused = Some(true);
            }
        }
        if !self.dropped.is_empty() {
            // A drag from another app: the window has no pointer while it drags.
            raw.events.push(egui::Event::PointerGone);
            raw.dropped_files.extend(self.dropped.drain(..).map(|p| std::sync::Arc::new(BridgeFile(p)) as egui::DroppedFileHandle));
            ctx.request_repaint();
        }
        if let Some((modifiers, events)) = self.injected.pop_front() {
            raw.events.push(egui::Event::ModifiersChanged(modifiers));
            raw.events.extend(events);
            // Keys held for this batch are let go in the next frame, unless `mouse` was told to hold them.
            if self.injected.is_empty() && !modifiers.is_none() && self.held.is_none() {
                self.injected.push_back((egui::Modifiers::NONE, Vec::new()));
            }
            ctx.request_repaint();
        } else if !self.held.is_none() {
            raw.events.push(egui::Event::ModifiersChanged(self.held));
        }
    }

    /// Whether a hidden window has to draw a frame for what was asked.
    pub fn wants_frame(&mut self) -> bool {
        let wants = self.frames > 0 || !self.injected.is_empty() || !self.dropped.is_empty();
        self.frames = self.frames.saturating_sub(1);
        wants
    }

    /// Answers a waiting request, if there is a new one.
    pub fn poll(&mut self, app: &mut HerbsApp, ctx: &egui::Context) {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        let path = self.folder.join("request.json");
        let Ok(meta) = std::fs::metadata(&path) else { return };
        let modified = meta.modified().ok();
        if modified.is_some() && modified == self.last_modified {
            return;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let Ok(request) = serde_json::from_str::<Value>(&text) else { return };
        let id = request["id"].as_u64();
        if id.is_none() || id == self.last_id {
            self.last_modified = modified;
            return;
        }
        self.last_id = id;
        if request["op"] != "state" {
            self.frames = 3;
        }
        self.last_modified = modified;
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.handle(app, ctx, &request)))
            .unwrap_or_else(|_| Err("the bridge panicked".into()));
        let response = match answer {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err(error) => json!({"id": id, "ok": false, "error": error}),
        };
        let temporary = self.folder.join("response.tmp");
        if std::fs::write(&temporary, response.to_string()).is_ok() {
            // On Windows the swap fails while the runner has the previous answer open to read it; it lets go within
            // moments, so try again for up to a quarter of a second.
            for _ in 0..50 {
                if std::fs::rename(&temporary, self.folder.join("response.json")).is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        if self.quitting {
            app.quit(ctx);
        }
    }

    fn handle(&mut self, app: &mut HerbsApp, ctx: &egui::Context, request: &Value) -> Answer {
        let op = request["op"].as_str().unwrap_or("");
        let text = |key: &str| request[key].as_str().unwrap_or("").to_string();
        match op {
            "state" => {
                let mut state = state(app);
                state["animationTime"] = json!(ctx.global_style().animation_time);
                Ok(state)
            }
            "logins" => {
                let shared = &mut app.shared;
                let Some(w) = app.logins.as_mut() else { return Ok(json!({"open": false})) };
                if let Some(action) = request["action"].as_str() {
                    w.run(shared, action, &request["value"]);
                }
                Ok(with_open(w.bridge_state(shared)))
            }
            "login-form" => {
                let shared = &mut app.shared;
                let Some(w) = app.logins.as_mut() else { return Ok(json!({"open": false})) };
                Ok(w.form_run(shared, request["action"].as_str().unwrap_or(""), request))
            }
            "passwords" => {
                let shared = &mut app.shared;
                let Some(w) = app.snippets.as_mut() else { return Ok(json!({"open": false})) };
                if let Some(action) = request["action"].as_str() {
                    w.run(shared, action, &request["value"]);
                }
                Ok(with_open(w.bridge_state(shared)))
            }
            "password-form" => {
                let shared = &mut app.shared;
                let Some(w) = app.snippets.as_mut() else { return Ok(json!({"open": false})) };
                Ok(w.form_run(shared, request["action"].as_str().unwrap_or(""), request))
            }
            "macros" => {
                // What's recording and playing, and the Manage Macros window (`action` and `value` drive it).
                let shared = &mut app.shared;
                if let (Some(w), Some(action)) = (app.macros.as_mut(), request["action"].as_str()) {
                    w.run(shared, action, &request["value"]);
                }
                let manage = app.macros.as_ref().map(|w| w.bridge_state());
                let w = app.windows.last().ok_or("no window")?;
                Ok(json!({"recording": w.recording.is_some(), "playing": w.playing.as_ref().map(|p| p.name.clone()), "manage": manage}))
            }
            "menu" => {
                // Chooses an item of the Main Menu by its path ("Shell ▸ Macros ▸ Deploy"), as a click on it does.
                let w = app.windows.last().ok_or("no window")?;
                let items = commands::main_menu(&w.menu_context(&app.shared));
                let Some(command) = crate::menu::find(&items, &text("path")) else { return Err(format!("no menu item {}", text("path"))) };
                let shared = &mut app.shared;
                let w = app.windows.last_mut().ok_or("no window")?;
                w.run(ctx, shared, command);
                Ok(json!(true))
            }
            "saved-passwords" => {
                if let Some(choice) = request["choose"].as_str() {
                    let shared = &mut app.shared;
                    let w = app.windows.last_mut().ok_or("no window")?;
                    w.choose_snippet(shared, choice);
                    return Ok(json!(true));
                }
                Ok(Value::Array(
                    crate::logins_ui::snippet_entries(&app.shared)
                        .into_iter()
                        .map(|e| json!({"title": e.title, "help": e.help, "action": e.action}))
                        .collect(),
                ))
            }
            "hosts-state" => {
                let hosts = window(app)?.hosts.as_ref().ok_or("the Run Command on Hosts window isn't open")?;
                Ok(hosts.bridge_state())
            }
            "hosts-run" => {
                let shared = &app.shared;
                let w = app.windows.last_mut().ok_or("no window")?;
                let hosts = w.hosts.as_mut().ok_or("the Run Command on Hosts window isn't open")?;
                let chosen: Vec<String> = request["hosts"].as_array().into_iter().flatten().filter_map(|h| h.as_str().map(String::from)).collect();
                hosts.bridge_run(shared, &chosen, &text("command"));
                Ok(json!(true))
            }
            "explorer-go" | "explorer-select" | "explorer-filter" | "explorer-upload" | "explorer-download" => {
                let Some(explorer) = shown_explorer(window(app)?) else { return Ok(json!("unsupported")) };
                let strings = |key: &str| -> Vec<String> { request[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect() };
                Ok(match op {
                    "explorer-go" => {
                        explorer.go(&text("path"));
                        json!(true)
                    }
                    "explorer-select" => {
                        explorer.bridge_select(&strings("names"));
                        json!(explorer.selection())
                    }
                    "explorer-filter" => {
                        explorer.set_filter(&text("text"));
                        explorer.bridge_state()["items"].clone()
                    }
                    "explorer-upload" => {
                        if explorer.bridge_upload(&strings("paths")) { json!(true) } else { json!("unsupported") }
                    }
                    _ => {
                        if explorer.bridge_download(&text("into")) { json!(true) } else { json!("unsupported") }
                    }
                })
            }
            "editor" => {
                let editor = window(app)?.active_tab_mut().and_then(|t| t.editor.as_mut()).ok_or("no editor")?;
                editor.bridge(&text("action"), &text("text"));
                Ok(editor.bridge_state())
            }
            "info" => {
                let Some(w) = app.windows.iter_mut().rev().find(|w| !w.infos.is_empty()) else { return Ok(json!({"open": false})) };
                if request["action"].as_str() == Some("close") {
                    w.infos.pop();
                    return Ok(json!({"open": false}));
                }
                let info = w.infos.last_mut().ok_or("no Get Info window")?;
                let edits = request.as_object().is_some_and(|o| o.keys().any(|k| k != "op" && k != "id"));
                if edits {
                    info.bridge(request);
                }
                Ok(info.bridge_state())
            }
            "profile-add" => {
                let shared = &mut app.shared;
                let id = shared.settings.add_profile(request["name"].as_str().unwrap_or("Profile"), None);
                if let Some(command) = request["startupCommand"].as_str() {
                    shared.settings.update(Some(&id), |p| p.startup_command = command.to_string());
                }
                shared.save_settings();
                Ok(json!(id))
            }
            "profile-new-tab" => {
                let id = request["profile"].as_str().ok_or("no profile id")?.to_string();
                let shared = &mut app.shared;
                if !shared.settings.profiles.iter().any(|p| p.id == id) {
                    return Err("no profile id".into());
                }
                let w = app.windows.last_mut().ok_or("no window")?;
                w.new_tab(ctx, shared, Some(id), None);
                Ok(json!(true))
            }
            "profile-set" => {
                let value = text("value");
                let shared = &mut app.shared;
                let w = app.windows.last().ok_or("no window")?;
                let profile = w.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
                match text("key").as_str() {
                    "startupCommand" => shared.settings.update(profile.as_deref(), |p| p.startup_command = value),
                    "startDirectory" => shared.settings.update(profile.as_deref(), |p| p.start_folder = value),
                    "bell" => shared.settings.update(profile.as_deref(), |p| {
                        p.bell = match value.as_str() {
                            "visual" => ht_core::profile::Bell::Visual,
                            "both" => ht_core::profile::Bell::Both,
                            "none" => ht_core::profile::Bell::None,
                            _ => ht_core::profile::Bell::Audible,
                        }
                    }),
                    _ => return Err("unknown profile key".into()),
                };
                shared.save_settings();
                Ok(json!(true))
            }
            "command" => command(app, ctx, &text("name"), true),
            "probe" => command(app, ctx, &text("name"), false),
            "type" => {
                let w = window(app)?;
                w.type_text(text("text").as_bytes());
                Ok(json!(true))
            }
            "mouse" => self.mouse(app, ctx, request),
            "ime" => self.ime(app, ctx, &text("text")),
            "scene-shell" => {
                // New tabs run this zsh or bash with the shell integration (empty for the scene's own shell).
                let scene = app.shared.scene.as_mut().ok_or("not a test scene")?;
                scene.shell = Some(text("path")).filter(|p| !p.is_empty());
                // Windows has no zsh or bash to integrate with; there it's PowerShell.
                Ok(json!(cfg!(unix) || scene.shell.as_ref().is_none_or(|s| s.ends_with("powershell.exe"))))
            }
            "keep-session" => {
                // This copy keeps its session between launches from now on, as the app does (its folder is its own).
                std::fs::write(ht_core::paths::data_dir().join(crate::restore::TEST_MARK), "").map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "reduce-motion" => {
                // This copy's Reduce Motion: true or false, or null to follow the system's setting again.
                crate::motion::set_override(request["on"].as_bool());
                ctx.request_repaint();
                Ok(json!(true))
            }
            "pointer" => {
                // A click (or a press, release or move) at a point of the main window, in points.
                if window(app)?.viewport != egui::ViewportId::ROOT {
                    return Ok(json!("unsupported"));
                }
                let pos = egui::pos2(request["x"].as_f64().unwrap_or(0.0) as f32, request["y"].as_f64().unwrap_or(0.0) as f32);
                let modifiers = egui::Modifiers { shift: request["shift"].as_bool().unwrap_or(false), ..Default::default() };
                // `button: "secondary"` for a right-click.
                let which = if request["button"].as_str() == Some("secondary") { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
                let button = |pressed| egui::Event::PointerButton { pos, button: which, pressed, modifiers };
                match request["kind"].as_str().unwrap_or("click") {
                    "click" => {
                        self.injected.push_back((modifiers, vec![egui::Event::PointerMoved(pos), button(true)]));
                        self.injected.push_back((modifiers, vec![button(false)]));
                    }
                    "down" => self.injected.push_back((modifiers, vec![egui::Event::PointerMoved(pos), button(true)])),
                    "up" => self.injected.push_back((modifiers, vec![egui::Event::PointerMoved(pos), button(false)])),
                    "move" => self.injected.push_back((modifiers, vec![egui::Event::PointerMoved(pos)])),
                    other => return Err(format!("no pointer event called {other}")),
                }
                ctx.request_repaint();
                Ok(json!(true))
            }
            "keys" => {
                // Typing into whatever has the keyboard in the main window: `text`, then the keys named in `keys`
                // (egui's names: Enter, Escape, Tab, ArrowLeft…), as the keyboard would send them. With `root`, the
                // keys go to the first window even while another one is the newest.
                let to_settings = text("window") == "settings";
                if !to_settings && window(app)?.viewport != egui::ViewportId::ROOT && !request["root"].as_bool().unwrap_or(false) {
                    return Ok(json!("unsupported"));
                }
                let mut events = Vec::new();
                if !text("text").is_empty() {
                    events.push(egui::Event::Text(text("text")));
                }
                // Held while the keys are pressed: "shift", "alt", "ctrl" and "command" (⌘ on the Mac, Ctrl elsewhere).
                let mut held = egui::Modifiers::NONE;
                for m in request["modifiers"].as_array().into_iter().flatten().filter_map(|m| m.as_str()) {
                    match m {
                        "shift" => held.shift = true,
                        "alt" | "option" => held.alt = true,
                        "ctrl" | "control" => {
                            held.ctrl = true;
                            if !cfg!(target_os = "macos") {
                                held.command = true;
                            }
                        }
                        "command" => {
                            held.command = true;
                            if cfg!(target_os = "macos") {
                                held.mac_cmd = true;
                            } else {
                                held.ctrl = true;
                            }
                        }
                        other => return Err(format!("no modifier called {other}")),
                    }
                }
                for name in request["keys"].as_array().into_iter().flatten().filter_map(|k| k.as_str()) {
                    let key = egui::Key::from_name(name).ok_or(format!("no key called {name}"))?;
                    // ⌘C, ⌘X and ⌘V (Ctrl+C… elsewhere, and Shift+Insert on Windows) come as copy, cut and paste
                    // events with no key, as egui-winit sends them.
                    let windows_paste = cfg!(windows) && held.shift && !held.ctrl && key == egui::Key::Insert;
                    if held.command_only() && matches!(key, egui::Key::C | egui::Key::X | egui::Key::V) || windows_paste {
                        events.push(match key {
                            egui::Key::C => egui::Event::Copy,
                            egui::Key::X => egui::Event::Cut,
                            _ => egui::Event::Paste(app.shared.clipboard.text()),
                        });
                        continue;
                    }
                    events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: held });
                    // A letter or symbol also comes as text, as the window toolkit sends it, unless Ctrl or ⌘ is held.
                    let symbol = key.symbol_or_name();
                    if symbol.chars().count() == 1 && !held.ctrl && !held.command && !held.mac_cmd {
                        let t = if held.shift { symbol.to_uppercase() } else { symbol.to_lowercase() };
                        events.push(egui::Event::Text(t));
                    }
                    events.push(egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: held });
                }
                if to_settings {
                    // The hook that hands the main window its input doesn't see the other windows': Settings adds
                    // these to its own.
                    app.settings_ui.injected.extend(events);
                    ctx.request_repaint_of(egui::ViewportId::from_hash_of("settings"));
                    return Ok(json!(true));
                }
                self.injected.push_back((held, events));
                ctx.request_repaint();
                Ok(json!(true))
            }
            "window-focus" => {
                self.focus = request["on"].as_bool().unwrap_or(true);
                ctx.request_repaint();
                Ok(json!(true))
            }
            "quit" => {
                self.quitting = true;
                Ok(json!(true))
            }
            "choose-file" => {
                app.shared.chosen_file = request["path"].as_str().map(PathBuf::from);
                Ok(json!(true))
            }
            "clipboard" => {
                let files: Vec<String> = app.shared.clipboard.files().iter().map(|f| f.display().to_string()).collect();
                let size = app.shared.clipboard.image_size();
                let primary = app.shared.clipboard.primary();
                Ok(json!({"text": app.shared.clipboard.text(), "files": files, "image": size.is_some(), "imageSize": size.map(|(w, h)| [w, h]), "primary": primary, "html": app.shared.clipboard.html()}))
            }
            "clipboard-set" => {
                if let Some(files) = request["files"].as_array() {
                    let files: Vec<PathBuf> = files.iter().filter_map(|f| f.as_str()).map(PathBuf::from).collect();
                    app.shared.clipboard.set_files(&files);
                } else {
                    app.shared.clipboard.set_text(&text("text"));
                }
                Ok(json!(true))
            }
            "menus" => {
                let w = app.windows.last().ok_or("no window")?;
                let items = commands::main_menu(&w.menu_context(&app.shared));
                Ok(json!({"main": menu_json(&items), "bar": ["Herb's Terminal"], "full": ["Herb's Terminal"]}))
            }
            "shortcut" => {
                let key = text("key");
                let mut modifiers = egui::Modifiers::COMMAND;
                for m in request["modifiers"].as_array().into_iter().flatten().filter_map(|m| m.as_str()) {
                    match m {
                        "shift" => modifiers.shift = true,
                        "option" => modifiers.alt = true,
                        "control" => modifiers.ctrl = true,
                        _ => {}
                    }
                }
                let Some(egui_key) = egui::Key::from_name(&key.to_uppercase()).or_else(|| egui::Key::from_name(&key)) else {
                    return Err("unknown key".into());
                };
                let wanted = egui::KeyboardShortcut::new(modifiers, egui_key);
                let found = commands::shortcut_commands().into_iter().find(|c| commands::shortcut(c) == Some(wanted));
                match found {
                    Some(c) => {
                        let shared = &mut app.shared;
                        let w = app.windows.last_mut().ok_or("no window")?;
                        w.run(ctx, shared, c);
                        Ok(json!(true))
                    }
                    None => Ok(json!(false)),
                }
            }
            "context-menu" => {
                let w = app.windows.last().ok_or("no window")?;
                let connected = w.active_tab().and_then(|t| crate::window::tab_connection(&t.connection));
                Ok(Value::Array(
                    crate::window::terminal_context_items(connected.as_deref(), w.active_tab().map_or(1, |t| t.panes.len()))
                        .into_iter()
                        .filter(|(t, _)| *t != "-")
                        .map(|(t, c)| json!({"title": t, "enabled": context_enabled(w, &c)}))
                        .collect(),
                ))
            }
            "context-choose" => {
                let title = text("title");
                let shared = &mut app.shared;
                let w = app.windows.last_mut().ok_or("no window")?;
                let connected = w.active_tab().and_then(|t| crate::window::tab_connection(&t.connection));
                let Some((_, c)) = crate::window::terminal_context_items(connected.as_deref(), w.active_tab().map_or(1, |t| t.panes.len())).into_iter().find(|(t, _)| *t == title) else {
                    return Ok(json!("missing"));
                };
                if !context_enabled(w, &c) {
                    return Ok(json!("disabled"));
                }
                w.run(ctx, shared, c);
                Ok(json!("ran"))
            }
            "drop" => {
                let paths: Vec<String> = request["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect();
                let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
                match request["pane"].as_u64() {
                    // On a given pane (numbered as `include` numbers them), at its middle.
                    Some(number) => {
                        let w = window(app)?;
                        let all = w.all_panes();
                        let (tab, pane) = *all.get((number as usize).wrapping_sub(1)).ok_or(format!("no pane {number}"))?;
                        let at = w.tabs.get(tab).and_then(|t| t.pane(pane)).map(|p| p.last_rect.center());
                        w.pending_drop = Some(crate::window::FileDrop { at, paths });
                    }
                    // Otherwise as the window toolkit hands over a drop from another app: no pointer position.
                    None => self.dropped = paths,
                }
                Ok(json!(true))
            }
            "include" => {
                let number = request["pane"].as_u64().unwrap_or(0) as usize;
                let on = request["on"].as_bool().unwrap_or(true);
                let w = window(app)?;
                let all = w.all_panes();
                let (_, pane) = *all.get(number.wrapping_sub(1)).ok_or(format!("no pane {number}"))?;
                if on {
                    w.excluded.remove(&pane);
                } else {
                    w.excluded.insert(pane);
                }
                Ok(json!(true))
            }
            "resize-grid" => {
                let columns = request["columns"].as_u64().unwrap_or(80) as u16;
                let rows = request["rows"].as_u64().unwrap_or(24) as u16;
                let shared = &app.shared;
                let w = app.windows.last().ok_or("no window")?;
                let profile = w.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
                let size = w.size_for_grid(ctx, shared, columns, rows, profile.as_deref());
                ctx.send_viewport_cmd_to(w.viewport, egui::ViewportCommand::InnerSize(size));
                Ok(json!(true))
            }
            "close-window" => {
                let w = app.windows.last().ok_or("no window")?;
                ctx.send_viewport_cmd_to(w.viewport, egui::ViewportCommand::Close);
                Ok(json!(true))
            }
            "answer" => answer(app, request),
            "picture" => {
                // A picture of one of the app's windows, as it draws it, saved as a PNG at `path` a frame or two
                // later (the runner waits for the file). Where the app draws the window's frame (Linux) the picture
                // is the whole window, title row and buttons included.
                let path = text("path");
                if path.is_empty() {
                    return Err("picture needs a path".into());
                }
                let viewport = match text("window").as_str() {
                    "" | "main" => window(app)?.viewport,
                    "settings" => egui::ViewportId::from_hash_of("settings"),
                    "logins" => egui::ViewportId::from_hash_of("manage-logins"),
                    "snippets" => egui::ViewportId::from_hash_of("manage-snippets"),
                    "macros" => egui::ViewportId::from_hash_of("manage-macros"),
                    "inspector" => window(app)?.inspector.as_ref().ok_or("the inspector isn't open")?.viewport,
                    "info" => window(app)?.infos.last().ok_or("no Get Info window is open")?.viewport,
                    other => return Err(format!("no window called {other}")),
                };
                let path = PathBuf::from(path);
                let _ = std::fs::remove_file(&path);
                let callback = egui::ScreenshotCallback::new(move |image| save_picture(&image, &path));
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Screenshot(callback));
                ctx.request_repaint_of(viewport);
                Ok(json!(true))
            }
            "settings-page" => {
                // Opens Settings on that page, as a person would, and reads its controls.
                let page = text("page");
                app.settings_open = true;
                if let Some(i) = crate::settings_ui::PAGES.iter().position(|p| *p == page) {
                    app.settings_ui.page = i;
                }
                let controls = app.settings_ui.page_controls(&app.shared, &page);
                Ok(json!({"page": page, "controls": serde_json::to_value(controls).map_err(|e| e.to_string())?}))
            }
            "settings-set" => {
                let page = request["page"].as_str().map(String::from).unwrap_or_else(|| {
                    crate::settings_ui::PAGES.get(app.settings_ui.page).copied().unwrap_or("Profiles").to_string()
                });
                app.settings_ui.set_control(&mut app.shared, &page, &text("label"), &request["value"])?;
                Ok(json!(true))
            }
            "close-settings" => {
                app.settings_open = false;
                Ok(json!(true))
            }
            "find" | "find-step" => {
                let w = window(app)?;
                let pane = w.active_tab_mut().and_then(|t| t.focused_pane_mut()).ok_or("no terminal")?;
                let mut state = pane.ui.find.take().unwrap_or_else(termview::FindState::open);
                if op == "find" {
                    state.query = text("text");
                    state.current = None;
                    termview::find(&pane.session, &mut state, true);
                } else {
                    let up = request["up"].as_bool().unwrap_or(false);
                    termview::find(&pane.session, &mut state, up);
                }
                pane.ui.find = Some(state);
                Ok(json!(true))
            }
            "session-snapshot" => {
                let session = crate::restore::snapshot(&app.windows, &app.shared);
                Ok(serde_json::to_value(&session.windows).map_err(|e| e.to_string())?)
            }
            "session-open" => {
                let windows: Vec<ht_core::session::SavedWindow> =
                    serde_json::from_value(request["windows"].clone()).map_err(|e| e.to_string())?;
                app.open_saved_windows(windows);
                Ok(json!(true))
            }
            "connect" => {
                let endpoint = ht_core::ssh::Endpoint::new(text("host"), request["port"].as_u64().unwrap_or(22) as u16, text("user"));
                let password = Some(text("password")).filter(|p| !p.is_empty());
                let shared = &mut app.shared;
                let w = app.windows.last_mut().ok_or("no window")?;
                w.connect(ctx, shared, endpoint, password);
                Ok(json!(true))
            }
            _ => Err("unknown op".into()),
        }
    }
}

impl Bridge {
    /// `mouse`: a press, release, move or wheel turn at a cell of the focused pane (column and row from 0), with
    /// Shift held when `shift` is true. `read` sends nothing. Answers what held before the event: whether the
    /// program asked for the mouse, and the selected text.
    fn mouse(&mut self, app: &mut HerbsApp, ctx: &egui::Context, request: &Value) -> Answer {
        let kind = request["kind"].as_str().unwrap_or("");
        let w = window(app)?;
        let root = w.viewport == egui::ViewportId::ROOT;
        let pane = w.active_tab_mut().and_then(|t| t.focused_pane_mut()).ok_or("no terminal")?;
        let (reports, selection) = {
            let term = pane.session.term.lock();
            (term.mode().intersects(alacritty_terminal::term::TermMode::MOUSE_MODE), term.selection_to_string().unwrap_or_default())
        };
        let answer = json!({"reports": reports, "selection": selection});
        if kind == "read" {
            return Ok(answer);
        }
        if !root {
            return Ok(json!("unsupported"));
        }
        let cell = pane.ui.cell();
        let column = request["column"].as_f64().unwrap_or(0.0) as f32;
        let row = request["row"].as_f64().unwrap_or(0.0) as f32;
        let pos = pane.ui.origin + egui::vec2((column + 0.5) * cell.x, (row + 0.5) * cell.y);
        // `command`: ⌘ on the Mac, Ctrl elsewhere, held as egui-winit reports it; `button`: "secondary" for a
        // right-click, "middle" for the middle button.
        let command = request["command"].as_bool().unwrap_or(false);
        // `alt` and `ctrl` hold those keys themselves (Option and Control on the Mac).
        let modifiers = egui::Modifiers {
            shift: request["shift"].as_bool().unwrap_or(false),
            alt: request["alt"].as_bool().unwrap_or(false),
            command: command || (request["ctrl"].as_bool().unwrap_or(false) && !cfg!(target_os = "macos")),
            mac_cmd: command && cfg!(target_os = "macos"),
            ctrl: (command && !cfg!(target_os = "macos")) || request["ctrl"].as_bool().unwrap_or(false),
        };
        let which = match request["button"].as_str() {
            Some("secondary") => egui::PointerButton::Secondary,
            Some("middle") => egui::PointerButton::Middle,
            _ => egui::PointerButton::Primary,
        };
        let button = |pressed| egui::Event::PointerButton { pos, button: which, pressed, modifiers };
        let events = match kind {
            "down" => vec![egui::Event::PointerMoved(pos), button(true)],
            "up" => vec![egui::Event::PointerMoved(pos), button(false)],
            "move" => vec![egui::Event::PointerMoved(pos)],
            "wheel" => {
                // One line up (delta > 0) or down: a line and a half, counted from zero, is one whole line.
                pane.ui.reset_scroll();
                let sign = if request["delta"].as_f64().unwrap_or(1.0) >= 0.0 { 1.0 } else { -1.0 };
                vec![
                    egui::Event::PointerMoved(pos),
                    // One notch of a mouse wheel while ⌘ or Ctrl is held, as the window toolkit sends it.
                    egui::Event::MouseWheel {
                        unit: if command { egui::MouseWheelUnit::Line } else { egui::MouseWheelUnit::Point },
                        delta: egui::vec2(0.0, if command { sign } else { sign * 1.5 * cell.y }),
                        modifiers,
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                    },
                ]
            }
            other => return Err(format!("no mouse event called {other}")),
        };
        // `hold`: the keys stay down after this event, until a `mouse` call without it.
        self.held = if request["hold"].as_bool().unwrap_or(false) { modifiers } else { egui::Modifiers::NONE };
        self.injected.push_back((modifiers, events));
        ctx.request_repaint();
        Ok(answer)
    }

    /// `ime`: an input method composes `text` at the focused pane's cursor, then commits it. Answers the cell the
    /// app last told the input method its window belongs at, and the cursor's cell.
    fn ime(&mut self, app: &mut HerbsApp, ctx: &egui::Context, text: &str) -> Answer {
        let w = window(app)?;
        if w.viewport != egui::ViewportId::ROOT {
            return Ok(json!("unsupported"));
        }
        let pane = w.active_tab_mut().and_then(|t| t.focused_pane_mut()).ok_or("no terminal")?;
        let cell = pane.ui.cell();
        let at = pane.ui.ime_rect.map(|r| {
            let offset = r.min - pane.ui.origin;
            [(offset.x / cell.x).round() as i64, (offset.y / cell.y).round() as i64]
        });
        let cursor = {
            let term = pane.session.term.lock();
            let point = term.grid().cursor.point;
            [point.column.0 as i64, point.line.0 as i64 + term.grid().display_offset() as i64]
        };
        let none = egui::Modifiers::default();
        let preedit = egui::ImeEvent::Preedit { text: text.into(), active_range_chars: None };
        self.injected.push_back((none, vec![egui::Event::Ime(preedit)]));
        self.injected.push_back((none, vec![egui::Event::Ime(egui::ImeEvent::Commit(text.into()))]));
        ctx.request_repaint();
        Ok(json!({"window": at, "cursor": cursor}))
    }
}

fn with_open(mut state: Value) -> Value {
    state["open"] = json!(true);
    state
}

/// The selected tab's explorer while it shows.
fn shown_explorer(w: &mut Window) -> Option<&mut crate::explorer::Explorer> {
    w.active_tab_mut().filter(|t| t.view == View::Explorer).and_then(|t| t.explorer.as_mut())
}

/// Writes a window's picture as a PNG, beside the target first and then renamed, so the runner never reads half a file.
fn save_picture(image: &egui::ColorImage, path: &std::path::Path) {
    let [w, h] = image.resolution();
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
    if let Some(buffer) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
        let partial = path.with_extension("part");
        if buffer.save_with_format(&partial, image::ImageFormat::Png).is_ok() {
            let _ = std::fs::rename(&partial, path);
        }
    }
}

fn window(app: &mut HerbsApp) -> Result<&mut Window, String> {
    app.windows.last_mut().ok_or_else(|| "no window".to_string())
}

fn context_enabled(w: &Window, c: &Command) -> bool {
    match c {
        Command::Copy => w.active_tab().and_then(|t| t.focused_pane()).is_some_and(|p| p.session.term.lock().selection.is_some()),
        Command::Disconnect => w.active_tab().is_some_and(|t| matches!(t.connection, Connection::Connected { .. })),
        Command::ClosePane => w.active_tab().is_some_and(|t| t.panes.len() > 1),
        _ => true,
    }
}

fn menu_json(items: &[commands::MenuItem]) -> Value {
    Value::Array(
        items
            .iter()
            .filter_map(|item| match item {
                commands::MenuItem::Separator => None,
                commands::MenuItem::Submenu { title, items } => Some(json!({"title": title, "items": menu_json(items)})),
                commands::MenuItem::Item { title, command, enabled, checked, .. } => Some(json!({
                    "title": title, "shortcut": commands::shortcut_text(command), "enabled": enabled, "checked": checked,
                })),
            })
            .collect(),
    )
}

/// The bridge's command names (see `parity/tests/BRIDGE.md`).
fn named_command(name: &str) -> Option<Command> {
    use Command::*;
    Some(match name {
        "new-tab" => NewTab,
        "new-window" => NewWindow,
        "connect" => ConnectSsh,
        "disconnect" => Disconnect,
        "export-session" => ExportSession,
        "export-selected-text" => ExportSelectedText,
        "find-next" => FindNext,
        "select-none" => SelectNone,
        "paste-selection" => PasteSelection,
        "close-other-tabs" => CloseOtherTabs,
        "duplicate-tab" => DuplicateTab,
        "option-as-meta" => OptionAsMeta,
        "mouse-reporting" => MouseReporting,
        "find-previous" => FindPrevious,
        "use-selection-for-find" => UseSelectionForFind,
        "jump-to-selection" => JumpToSelection,
        "previous-mark" => PreviousMark,
        "next-mark" => NextMark,
        "select-last-command" => SelectLastCommand,
        "clear-to-previous-mark" => ClearToPreviousMark,
        "close-window-command" => CloseWindow,
        "take-screenshot" => TakeScreenshot,
        "take-screenshot-screen" => TakeScreenshotOfScreen,
        "split-vertical" => SplitVertically,
        "split-horizontal" => SplitHorizontally,
        "close-pane" => ClosePane,
        "next-pane" => NextPane,
        "previous-pane" => PreviousPane,
        "multiexec" => MultiExec,
        "run-on-hosts" => RunCommandOnHosts,
        "previous-tab" => PreviousTab,
        "next-tab" => NextTab,
        "rename-tab" => RenameTab,
        "move-tab-left" => MoveTabLeft,
        "move-tab-right" => MoveTabRight,
        "close-tab" => CloseTab,
        "zoom-in" => ZoomBigger,
        "zoom-out" => ZoomSmaller,
        "zoom-reset" => ZoomDefault,
        "restore-size" => RestoreDefaultSize,
        "default-size" => MakeSizeDefault,
        "fullscreen" => ToggleFullScreen,
        "settings" => Settings,
        "about" => About,
        "toggle-explorer" => SwitchView,
        "find" => Search,
        "find-in-terminal" => FindInTerminal,
        "restore-theming" => RestoreDefaults,
        "import-preset" => ImportPreset,
        "secure-keyboard-entry" => SecureKeyboardEntry,
        "undo-close-tab" => UndoCloseTab,
        "copy-as-html" => CopyAsHtml,
        "advanced-paste" => AdvancedPaste,
        "paste-escaped-selection" => PasteEscapedSelection,
        "pin-tab" => PinTab,
        "move-tab-to-new-window" => MoveTabToNewWindow,
        "print" => Print,
        "read-only" => ReadOnly,
        "inspector" => Inspector,
        "tab-overview" => TabOverview,
        "clear-to-start" => ClearToStart,
        "clear-scrollback" => ClearScrollback,
        "reset" => Reset,
        "hard-reset" => HardReset,
        "paste-escaped" => PasteEscaped,
        "copy" => Copy,
        "paste" => Paste,
        "select-all" => SelectAll,
        "keep-on-top" => KeepOnTop,
        _ => {
            if let Some(n) = name.strip_prefix("tab-").and_then(|n| n.parse::<usize>().ok()) {
                return Some(if n == 9 { SelectLastTab } else { SelectTab(n.checked_sub(1)?) });
            }
            return None;
        }
    })
}

fn command(app: &mut HerbsApp, ctx: &egui::Context, name: &str, run: bool) -> Answer {
    if matches!(name, "new-tab-profile" | "use-profile" | "color-scheme" | "color-preset") {
        return Ok(json!(if run { "ran" } else { "enabled" }));
    }
    if name == "show-explorer" {
        if app.windows.last().ok_or("no window")?.active_tab().is_some_and(|t| t.view == View::Explorer) {
            return Ok(json!(if run { "ran" } else { "enabled" }));
        }
        if !run {
            return Ok(json!("enabled"));
        }
        let shared = &mut app.shared;
        let w = app.windows.last_mut().ok_or("no window")?;
        w.run(ctx, shared, Command::SwitchView);
        return Ok(json!("ran"));
    }
    if name == "main-menu" {
        if run {
            window(app)?.open_main_menu = true;
        }
        return Ok(json!(if run { "ran" } else { "enabled" }));
    }
    if name == "close-all" {
        let w = window(app)?;
        if run {
            w.dialog = Some(Dialog::ConfirmClose {
                target: CloseTarget::CloseAllMultiExec,
                message: "Close every terminal?".into(),
                detail: "Every terminal in the grid ends, and MultiExec leaves you with one new terminal.".into(),
            });
        }
        return Ok(json!(if run { "ran" } else { "enabled" }));
    }
    if let Some(action) = name.strip_prefix("explorer.") {
        let action = if action == "administrator" { "admin" } else { action };
        let shared = &mut app.shared;
        let w = app.windows.last_mut().ok_or("no window")?;
        let Some(explorer) = shown_explorer(w) else { return Ok(json!("unsupported")) };
        return Ok(json!(explorer.bridge_command(action, run, shared)));
    }
    match name {
        "connect-button" | "manage-logins" | "manage-passwords" => {
            // Manage Logins… is off while the saved-logins database can't be opened.
            if name == "manage-logins" && !app.shared.vault.is_available() {
                return Ok(json!("disabled"));
            }
            if run {
                match name {
                    "connect-button" => window(app)?.connect_button(),
                    "manage-logins" => app.shared.requests.push(AppRequest::ManageLogins),
                    _ => app.shared.requests.push(AppRequest::ManageSnippets),
                }
            }
            return Ok(json!(if run { "ran" } else { "enabled" }));
        }
        _ => {}
    }
    let Some(command) = named_command(name) else { return Ok(json!("missing")) };
    let w = app.windows.last().ok_or("no window")?;
    if command == Command::Disconnect && !w.active_tab().is_some_and(|t| matches!(t.connection, Connection::Connected { .. })) {
        return Ok(json!("disabled"));
    }
    if command == Command::MoveTabToNewWindow && w.tabs.len() < 2 {
        return Ok(json!("disabled"));
    }
    if command == Command::ExportSelectedText && w.selected_text().is_none() {
        return Ok(json!("disabled"));
    }
    let terminal_only = matches!(
        command,
        Command::ClearToStart | Command::ClearScrollback | Command::PreviousMark | Command::NextMark | Command::SelectLastCommand | Command::ClearToPreviousMark | Command::Reset | Command::HardReset | Command::PasteEscaped | Command::Copy | Command::Paste | Command::SelectAll
    );
    if terminal_only && w.active_tab().is_some_and(|t| !t.is_terminal()) {
        return Ok(json!("missing"));
    }
    if !run {
        return Ok(json!("enabled"));
    }
    if command == Command::About || command == Command::Settings {
        app.shared.requests.push(if command == Command::About { AppRequest::About } else { AppRequest::Settings });
        return Ok(json!("ran"));
    }
    let shared = &mut app.shared;
    let w = app.windows.last_mut().ok_or("no window")?;
    w.run(ctx, shared, command);
    Ok(json!("ran"))
}

fn state(app: &mut HerbsApp) -> Value {
    let dialogs: Vec<Value> = open_dialogs(app).into_iter().map(|(_, d)| d).collect();
    let mut toplevels: Vec<String> = Vec::new();
    // The explorers' and editors' reports (reading them takes in finished background work).
    let mut explorers: std::collections::HashMap<u64, Value> = Default::default();
    let mut editors: std::collections::HashMap<u64, Value> = Default::default();
    for w in &mut app.windows {
        for tab in &mut w.tabs {
            if let Some(explorer) = tab.explorer.as_mut() {
                explorers.insert(tab.id, explorer.bridge_state());
            }
            if let Some(editor) = tab.editor.as_mut() {
                editors.insert(tab.id, editor.bridge_state());
            }
        }
    }
    let shared = &app.shared;
    let windows: Vec<Value> = app
        .windows
        .iter()
        .map(|w| {
            toplevels.push("Herb's Terminal".into());
            if w.connect_sheet.is_some() {
                toplevels.push("Connect via SSH".into());
            }
            if w.details.is_some() {
                toplevels.push("Connection".into());
            }
            if w.hosts.is_some() {
                toplevels.push("Run Command on Hosts".into());
            }
            if w.inspector.is_some() {
                toplevels.push(crate::inspector_ui::TITLE.into());
            }
            for info in &w.infos {
                toplevels.push(info.title());
            }
            let all = w.all_panes();
            let tab = w.active_tab();
            let (title, subtitle) = tab.map(window_title).unwrap_or_default();
            json!({
                "title": title,
                "subtitle": subtitle,
                "multiExec": w.multiexec,
                // The inside's size in points as the window last drew (AT-SPI keeps the first size on Wayland).
                "size": w.last_inner.map(|s| [s.x, s.y]),
                "visible": true,
                "onActiveSpace": true,
                "excluded": all.iter().enumerate().filter(|(_, (_, p))| w.excluded.contains(p)).map(|(i, _)| i + 1).collect::<Vec<_>>(),
                "keepOnTop": shared.keep_on_top,
                "overview": w.overview.as_ref().map(|o| json!({
                    "selected": o.selected + 1,
                    "cards": o.cards.iter().map(|r| [r.left(), r.top(), r.width(), r.height()]).collect::<Vec<_>>(),
                })),
                "printedPages": w.printed_pages,
                "inspector": w.inspector.as_ref().map(|i| i.groups.iter().flat_map(|g| g.1.iter()).map(|(l, v, _)| (l.to_string(), json!(v))).collect::<serde_json::Map<_, _>>()),
                "notice": w.notice.as_ref().map(|n| n.0.clone()),
                "tabs": w.tabs.iter().enumerate().map(|(i, t)| {
                    let panes: Vec<Value> = t.pane_order().iter().filter_map(|id| t.pane(*id)).map(|p| {
                        let look = shared.look_in(p.profile.as_deref(), t.zoom);
                        let (scrolled_back, history, selection_line, marks, top_row) = {
                            use alacritty_terminal::grid::Dimensions;
                            use alacritty_terminal::index::{Column, Line, Point};
                            let term = p.session.term.lock();
                            let selection = term.selection.as_ref().and_then(|s| s.to_range(&*term)).map(|r| r.start.line.0);
                            let offset = term.grid().display_offset();
                            // The row at the top of the view, as it reads.
                            let top = Line(-(offset as i32));
                            let top_row = term.bounds_to_string(Point::new(top, Column(0)), Point::new(top, term.last_column()));
                            let marks = crate::termview::marks(&term).len();
                            (offset, term.history_size(), selection, marks, top_row.trim_end().to_string())
                        };
                        json!({
                            "number": all.iter().position(|(_, id)| *id == p.id).map(|n| n + 1).unwrap_or(0),
                            "focused": p.id == t.focused,
                            "columns": p.session.columns,
                            "rows": p.session.rows,
                            "title": t.title.title(),
                            "subtitle": t.title.subtitle(),
                            "exited": p.exited,
                            "text": termview::all_text(&p.session),
                            "fontSize": look.font_size,
                            "profile": shared.settings.profile(p.profile.as_deref()).name,
                            "badge": p.ui.size_badge_until.filter(|u| *u > std::time::Instant::now()).map(|_| format!("{} × {}", p.session.columns, p.session.rows)),
                            "find": match &p.ui.find {
                                Some(f) => json!({"shown": true, "text": f.query, "matches": termview::count_matches(&p.session, &f.query),
                                    "matchLine": f.current.as_ref().map(|m| m.start().line.0)}),
                                None => json!({"shown": false}),
                            },
                            "selection": termview::current_match_text(&p.session, p.ui.find.as_ref()),
                            "bellFlashes": p.ui.flashes,
                            "bellRings": p.ui.rings,
                            "bellGentle": p.ui.flash_gentle,
                            "bell": format!("{:?}", shared.settings.settings_for(p.profile.as_deref()).bell).to_lowercase(),
                            "optionAsMeta": look.option_as_meta,
                            "cursorBlinks": look.cursor_blink,
                            "scrolledBack": scrolled_back,
                            "history": history,
                            "selectionLine": selection_line,
                            "readOnly": p.session.read_only,
                            "pid": p.session.shell_pid(),
                            "announcement": p.ui.heard.announcement,
                            "marks": marks,
                            "topRow": top_row,
                            // The link under the pointer: its target, whether it's underlined and opens, and its
                            // hover text.
                            "link": p.ui.link.as_ref().map(|l| json!({
                                "target": l.shown_target(),
                                "osc8": l.osc8,
                                "shown": p.ui.link_shown,
                                "usable": l.usable(),
                            })),
                        })
                    }).collect();
                    let mut explorer = json!({
                        "shown": t.view == View::Explorer,
                        "remote": matches!(t.connection, Connection::Connected { .. }),
                        "administrator": false,
                        "path": "",
                        "items": Vec::<String>::new(),
                        "selected": Vec::<String>::new(),
                    });
                    if let (Some(extra), Some(target)) = (explorers.get(&t.id).and_then(Value::as_object), explorer.as_object_mut()) {
                        for (k, v) in extra {
                            target.insert(k.clone(), v.clone());
                        }
                    }
                    let mut entry = json!({
                        "name": t.name(),
                        "pinned": t.pinned,
                        "selected": i == w.active,
                        "kind": if t.is_terminal() { "terminal" } else { "editor" },
                        "layout": if t.view == View::Explorer { "explorer" } else { "terminal" },
                        "panes": panes,
                        "connection": connection_json(&t.connection),
                        "explorer": explorer,
                    });
                    if let Some(editor) = editors.get(&t.id) {
                        entry["editor"] = editor.clone();
                    }
                    entry
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    if app.settings_open {
        toplevels.push("Settings".into());
    }
    if app.logins.is_some() {
        toplevels.push("Manage Logins".into());
    }
    if app.snippets.is_some() {
        toplevels.push("Manage Snippets".into());
    }
    json!({
        "platform": "rust",
        "version": crate::version::version(),
        "reduceMotion": crate::motion::reduce(),
        "windows": windows,
        "dialogs": dialogs,
        "toplevels": toplevels,
        "opened": shared.opened,
        "profiles": shared.settings.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        "presets": shared.settings.preset_names(),
        "settings": {
            "windowColumns": shared.settings.window_columns,
            "windowRows": shared.settings.window_rows,
            "askBeforeClosing": shared.settings.ask_before_closing,
            "copyOnSelect": shared.settings.copy_on_select,
            "rightClickPastes": shared.settings.right_click_pastes,
            "askBeforeMultilinePaste": shared.settings.ask_before_multiline_paste,
            "secureKeyboardEntry": shared.settings.secure_keyboard_entry,
            "systemSecureInput": cfg!(target_os = "macos") && secure_input_on(),
        },
        "loginsUnavailable": shared.vault.unavailable_reason(),
    })
}

fn window_title(tab: &crate::tab::Tab) -> (String, String) {
    if let Some(editor) = &tab.editor {
        return (editor.name.clone(), String::new());
    }
    (tab.title.title().to_string(), tab.title.subtitle().to_string())
}

fn connection_json(c: &Connection) -> Value {
    match c {
        Connection::Local => json!({"state": "local"}),
        Connection::Connecting { target } => json!({"state": "connecting", "account": target}),
        Connection::Connected { user, host, port, .. } => {
            json!({"state": "connected", "account": if *port == 22 { format!("{user}@{host}") } else { format!("{user}@{host}:{port}") }})
        }
        Connection::Failed { reason, .. } => json!({"state": "failed", "reason": reason}),
    }
}

/// Where an open question lives.
#[derive(Clone, Copy)]
enum Asker {
    Window(usize),
    Explorer(usize),
    Editor(usize),
    Connect(usize),
    Hosts(usize),
    Snippet(usize),
    Logins,
    Snippets,
    Macros,
    Settings,
}

fn dialog(heading: &str, text: &str, responses: Vec<String>, default: Option<String>, fields: usize) -> Value {
    json!({"heading": heading, "text": text, "responses": responses, "fields": fields, "default": default, "keys": Vec::<String>::new()})
}

fn vault_dialog(prompts: &crate::logins_ui::VaultPrompts) -> Option<Value> {
    let alert = prompts.alert()?;
    // A destructive confirmation's default is Cancel (the first button); others default to their first button.
    let default = alert.buttons.get(alert.default).cloned();
    Some(dialog(&alert.heading, &alert.message, alert.buttons.clone(), default, alert.fields.len()))
}

/// Every question on screen, oldest first: heading, buttons (default first) and
/// the number of fields.
fn open_dialogs(app: &HerbsApp) -> Vec<(Asker, Value)> {
    let mut out = Vec::new();
    for (i, w) in app.windows.iter().enumerate() {
        if let Some(d) = window_dialog(w) {
            out.push((Asker::Window(i), d));
        }
        if let Some(tab) = w.active_tab() {
            if let Some((heading, responses, fields)) = tab.explorer.as_ref().filter(|_| tab.view == View::Explorer).and_then(|e| e.bridge_dialog()) {
                let text = tab.explorer.as_ref().and_then(|e| e.alert_text()).unwrap_or_default();
                let default = responses.first().cloned();
                out.push((Asker::Explorer(i), dialog(&heading, &text, responses, default, fields)));
            }
            if let Some((heading, text, responses)) = tab.editor.as_ref().and_then(|e| e.bridge_dialog()) {
                let default = responses.first().cloned();
                out.push((Asker::Editor(i), dialog(&heading, &text, responses, default, 0)));
            }
        }
        if let Some(d) = w.connect_sheet.as_ref().and_then(|c| vault_dialog(&c.prompts)) {
            out.push((Asker::Connect(i), d));
        }
        if let Some(d) = w.hosts.as_ref().and_then(|h| vault_dialog(&h.prompts)) {
            out.push((Asker::Hosts(i), d));
        }
        if let Some(d) = vault_dialog(&w.snippet_prompts) {
            out.push((Asker::Snippet(i), d));
        }
    }
    if let Some(d) = app.logins.as_ref().and_then(|l| vault_dialog(&l.prompts)) {
        out.push((Asker::Logins, d));
    }
    if let Some(d) = app.snippets.as_ref().and_then(|l| vault_dialog(&l.prompts)) {
        out.push((Asker::Snippets, d));
    }
    if let Some(d) = app.macros.as_ref().and_then(|l| vault_dialog(&l.prompts)) {
        out.push((Asker::Macros, d));
    }
    if app.settings_open
        && let Some((heading, text, responses)) = app.settings_ui.bridge_dialog(&app.shared)
    {
        let default = responses.first().cloned();
        out.push((Asker::Settings, dialog(&heading, &text, responses, default, 0)));
    }
    out
}

/// The window's own question (rename, close, About, a message).
fn window_dialog(w: &Window) -> Option<Value> {
    if let Some(Dialog::ClipboardWrite { tab, text }) = w.dialog.as_ref() {
        let name = w.tabs.iter().find(|t| t.id == *tab).map(|t| t.name()).unwrap_or_default();
        let detail = format!("{}\n{}", crate::window::clipboard_detail(&name, text), Window::clipboard_preview(text));
        let responses = ["Don't Allow", "Allow", "Always Allow in This Tab"].map(String::from).to_vec();
        return Some(dialog(crate::window::CLIPBOARD_QUESTION, &detail, responses, Some("Don't Allow".into()), 0));
    }
    if let Some(Dialog::Paste { text, warning }) = w.dialog.as_ref() {
        let heading = if *warning { format!("Paste {} lines?", crate::window::paste_lines(text)) } else { crate::window::ADVANCED_PASTE.to_string() };
        let detail = format!("{}\n{text}", if *warning { crate::window::PASTE_WARNING } else { crate::window::ADVANCED_PASTE_DETAIL });
        return Some(dialog(&heading, &detail, vec!["Paste".into(), "Cancel".into()], Some("Paste".into()), 1));
    }
    if let Some(Dialog::OpenLink { target }) = w.dialog.as_ref() {
        let detail = format!("{}\n{target}", crate::window::LINK_DETAIL);
        return Some(dialog(crate::window::LINK_QUESTION, &detail, vec!["Cancel".into(), "Open".into()], Some("Cancel".into()), 0));
    }
    let (heading, responses, fields): (String, Vec<&str>, usize) = match w.dialog.as_ref()? {
        Dialog::ClipboardWrite { .. } | Dialog::Paste { .. } | Dialog::OpenLink { .. } => unreachable!("answered above"),
        Dialog::RenameTab { .. } => ("Rename Tab".into(), vec!["Rename", "Cancel"], 1),
        Dialog::SaveMacro { .. } => (crate::window::SAVE_MACRO.into(), vec!["Save", "Keep Recording", "Discard"], 1),
        Dialog::ConfirmClose { message, detail, .. } => {
            let confirm = if detail == "RESTORE_DEFAULTS" { "Restore Defaults" } else if message.contains("save") { "Don't Save" } else { "Close" };
            (message.clone(), vec!["Cancel", confirm], 0)
        }
        Dialog::About => ("Herb's Terminal".into(), vec!["OK"], 0),
        Dialog::Message { title, .. } => (title.clone(), vec!["OK"], 0),
    };
    let responses: Vec<String> = responses.into_iter().map(String::from).collect();
    let default = responses.first().cloned();
    Some(dialog(&heading, "", responses, default, fields))
}

fn answer(app: &mut HerbsApp, request: &Value) -> Answer {
    let response = request["response"].as_str().unwrap_or("").to_string();
    let heading = request["heading"].as_str();
    let fields: Vec<String> = request["fields"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
    let (asker, _) = open_dialogs(app)
        .into_iter()
        .rev()
        .find(|(_, d)| heading.is_none_or(|h| d["heading"].as_str() == Some(h)))
        .ok_or("no dialog")?;
    let shared = &mut app.shared;
    let vault = |prompts: &mut crate::logins_ui::VaultPrompts| prompts.answer(None, &fields, &response);
    match asker {
        Asker::Window(i) => window_answer(&mut app.windows[i], shared, &response.to_lowercase(), &fields)?,
        Asker::Explorer(i) => {
            let explorer = app.windows[i].active_tab_mut().and_then(|t| t.explorer.as_mut()).ok_or("no dialog")?;
            if !explorer.bridge_answer(&response, &fields) {
                return Err(format!("no button {response}"));
            }
        }
        Asker::Editor(i) => {
            let editor = app.windows[i].active_tab_mut().and_then(|t| t.editor.as_mut()).ok_or("no dialog")?;
            if !editor.bridge_answer(&response) {
                return Err(format!("no button {response}"));
            }
        }
        Asker::Connect(i) => vault(&mut app.windows[i].connect_sheet.as_mut().ok_or("no dialog")?.prompts)?,
        Asker::Hosts(i) => vault(&mut app.windows[i].hosts.as_mut().ok_or("no dialog")?.prompts)?,
        Asker::Snippet(i) => vault(&mut app.windows[i].snippet_prompts)?,
        Asker::Logins => vault(&mut app.logins.as_mut().ok_or("no dialog")?.prompts)?,
        Asker::Snippets => vault(&mut app.snippets.as_mut().ok_or("no dialog")?.prompts)?,
        Asker::Macros => vault(&mut app.macros.as_mut().ok_or("no dialog")?.prompts)?,
        Asker::Settings => {
            if !app.settings_ui.bridge_answer(&mut app.shared, &response) {
                return Err(format!("no button {response}"));
            }
        }
    }
    Ok(json!(true))
}

fn window_answer(w: &mut Window, shared: &mut crate::window::Shared, response: &str, fields: &[String]) -> Result<(), String> {
    let dialog = w.dialog.take().ok_or("no dialog")?;
    match dialog {
        Dialog::RenameTab { tab, text } => {
            if response == "rename" {
                let name = fields.first().cloned().unwrap_or(text);
                if let Some(t) = w.tabs.iter_mut().find(|t| t.id == tab) {
                    t.custom_name = Some(name.trim().to_string()).filter(|s| !s.is_empty());
                }
            } else if response != "cancel" {
                w.dialog = Some(Dialog::RenameTab { tab, text });
                return Err(format!("no button {response}"));
            }
        }
        Dialog::SaveMacro { text, error } => match response {
            "save" => w.save_recording(shared, fields.first().cloned().unwrap_or(text)),
            "keep recording" => {}
            "discard" => w.discard_recording(),
            _ => {
                w.dialog = Some(Dialog::SaveMacro { text, error });
                return Err(format!("no button {response}"));
            }
        },
        Dialog::ConfirmClose { target, message, detail } => {
            if response == "cancel" {
            } else if matches!(response, "close" | "don't save" | "restore defaults" | "terminate") {
                if detail == "RESTORE_DEFAULTS" {
                    let profile = w.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
                    shared.settings.restore_appearance(profile.as_deref());
                    shared.save_settings();
                } else {
                    w.confirm(shared, target);
                }
            } else {
                w.dialog = Some(Dialog::ConfirmClose { target, message, detail });
                return Err(format!("no button {response}"));
            }
        }
        Dialog::ClipboardWrite { tab, text } => {
            let answer = match response {
                "don't allow" => "deny",
                "allow" => "allow",
                "always allow in this tab" => "always",
                _ => {
                    w.dialog = Some(Dialog::ClipboardWrite { tab, text });
                    return Err(format!("no button {response}"));
                }
            };
            w.answer_clipboard(shared, tab, &text, answer);
        }
        Dialog::Paste { text, warning } => match response {
            // A field given is the text as changed in the box.
            "paste" => w.type_paste(&fields.first().cloned().unwrap_or(text)),
            "cancel" => {}
            _ => {
                w.dialog = Some(Dialog::Paste { text, warning });
                return Err(format!("no button {response}"));
            }
        },
        Dialog::OpenLink { target } => match response {
            "open" => w.open_link(shared, &target),
            "cancel" => {}
            _ => {
                w.dialog = Some(Dialog::OpenLink { target });
                return Err(format!("no button {response}"));
            }
        },
        Dialog::About | Dialog::Message { .. } => {}
    }
    Ok(())
}

/// Whether macOS reports secure keyboard entry on (false elsewhere).
fn secure_input_on() -> bool {
    #[cfg(target_os = "macos")]
    return crate::platform::secure_input_on();
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(test)]
mod tests {
    use super::{window_answer, window_dialog};
    use crate::termview::Link;
    use crate::window::{Shared, Window};
    use alacritty_terminal::index::Point;
    use ht_core::links::{Target, osc8_target};

    fn link(uri: &str) -> Link {
        Link { start: Point::default(), end: Point::default(), target: osc8_target(uri), osc8: true, path: None }
    }

    /// A window whose links are noted, as in a test copy, never opened.
    fn window(dir: &std::path::Path) -> (Window, Shared) {
        let mut shared = Shared::for_tests(dir);
        shared.scene = Some(crate::scene::Scene {
            name: "main".into(),
            home: dir.into(),
            app_folder: dir.into(),
            test_bridge: true,
            test_desktop: false,
            shell: None,
        });
        (Window::new(1, egui::ViewportId::ROOT), shared)
    }

    #[test]
    fn a_link_with_an_unusual_scheme_is_asked_about_first() {
        let dir = tempfile::tempdir().unwrap();
        let (mut w, mut shared) = window(dir.path());
        w.follow_link(&mut shared, &link("https://example.com"), true);
        assert!(w.dialog.is_none());
        assert_eq!(shared.opened, ["https://example.com"]);

        w.follow_link(&mut shared, &link("ms-msdt:/id"), true);
        let shown = window_dialog(&w).expect("a question");
        assert_eq!(shown["heading"], "Open this link?");
        assert_eq!(shown["default"], "Cancel");
        assert!(shown.to_string().contains("ms-msdt:/id"));
        assert_eq!(shared.opened.len(), 1);
        assert!(window_answer(&mut w, &mut shared, "nonsense", &[]).is_err());
        window_answer(&mut w, &mut shared, "cancel", &[]).unwrap();
        assert!(w.dialog.is_none());
        assert_eq!(shared.opened.len(), 1);

        w.follow_link(&mut shared, &link("ms-msdt:/id"), true);
        window_answer(&mut w, &mut shared, "open", &[]).unwrap();
        assert_eq!(shared.opened.last().map(String::as_str), Some("ms-msdt:/id"));
    }

    #[test]
    fn a_hosts_text_never_opens_what_is_on_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let (mut w, mut shared) = window(dir.path());
        let mut path = link("/etc/hosts");
        assert_eq!(path.target, Target::Path("/etc/hosts".into()));
        path.path = Some(Some("/etc/hosts".into()));
        for refused in [link("file:///etc/hosts"), link("-aCalculator"), path.clone()] {
            w.follow_link(&mut shared, &refused, true);
            assert!(w.dialog.is_none() && shared.opened.is_empty(), "{refused:?}");
        }
        // In a local tab the path opens at once, and file: is asked about.
        w.follow_link(&mut shared, &path, false);
        assert_eq!(shared.opened, ["/etc/hosts"]);
        w.follow_link(&mut shared, &link("file:///etc/hosts"), false);
        assert!(w.dialog.is_some());
        // Looked up and refused: not a link at all.
        let mut refused = link("file:///etc/hosts");
        assert!(refused.usable());
        refused.path = Some(None);
        assert!(!refused.usable());
    }
}
