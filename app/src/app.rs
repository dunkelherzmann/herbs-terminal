//! The application: its windows, shared state, settings and the session saved at quit.

use std::sync::Arc;

use egui::{ViewportBuilder, ViewportId};
use ht_core::settings::{ColorScheme, Settings};

use crate::clipboard::Clipboard;
use crate::scene::Scene;
use crate::theme::{self, Chrome};
use crate::window::{AppRequest, Shared, Window};

pub struct HerbsApp {
    pub windows: Vec<Window>,
    pub shared: Shared,
    pub bridge: Option<crate::bridge::Bridge>,
    pub settings_open: bool,
    pub settings_ui: crate::settings_ui::SettingsUi,
    /// Manage Logins and Manage Snippets, each one window for the whole app.
    pub logins: Option<crate::logins_ui::LoginsWindow>,
    pub snippets: Option<crate::logins_ui::SnippetsWindow>,
    pub macros: Option<crate::macros_ui::MacrosWindow>,
    pending_new_windows: usize,
    quitting: bool,
    /// Frames `logic` has run since `ui` last drew one.
    undrawn: u8,
    applied_dark: Option<bool>,
    /// Files dropped under Wayland, which the window toolkit doesn't take (`wayland_drop`); started on the first frame.
    #[cfg(target_os = "linux")]
    wayland_drops: Option<std::sync::mpsc::Receiver<crate::wayland_drop::Dropped>>,
    #[cfg(target_os = "linux")]
    wayland_drops_tried: bool,
    /// Whether egui's animations were last set for Reduce Motion.
    applied_reduce_motion: Option<bool>,
    applied_on_top: Option<bool>,
    applied_secure: bool,
    applied_blur: Option<bool>,
    /// How many windows Keep on Top was last applied to.
    windows_on_top: usize,
    restored: bool,
    /// The first window's size for its grid, and the frames it has been asked for: a size asked for while the window
    /// is still being made can be lost (Wayland), so it is asked again until the window has it.
    first_size: Option<(egui::Vec2, u32)>,
    /// Saved windows waiting to open (session restore, or the test bridge's session-open).
    saved_windows: Vec<ht_core::session::SavedWindow>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "only the Mac moves test windows to their desktop"))]
    placed_windows: std::collections::HashSet<isize>,
}

impl HerbsApp {
    pub fn new(cc: &eframe::CreationContext<'_>, scene: Option<Scene>) -> HerbsApp {
        crate::fonts::install(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
        let settings_path = ht_core::paths::settings_file();
        let loaded = Settings::load(&settings_path);
        crate::shortcuts::apply(&loaded.settings.shortcuts);
        let home = ht_core::paths::home();
        let (user, host) = if scene.is_some() {
            ("parity".to_string(), "scene".to_string())
        } else {
            (whoami(), short_host_name())
        };
        let shared = Shared {
            settings: loaded.settings,
            settings_path,
            clipboard: Clipboard::new(scene.is_some()),
            wake,
            next_id: 1,
            requests: Vec::new(),
            dark: true,
            home,
            user,
            host,
            keep_on_top: false,
            chosen_file: None,
            last_export: None,
            vault: ht_core::vault::Vault::open_default(),
            opened: Vec::new(),
            scene: scene.clone(),
        };
        let bridge = scene.as_ref().filter(|s| s.test_bridge).map(|s| crate::bridge::Bridge::new(s.bridge_folder()));
        let mut app = HerbsApp {
            windows: Vec::new(),
            shared,
            bridge,
            settings_open: false,
            settings_ui: Default::default(),
            logins: None,
            snippets: None,
            macros: None,
            pending_new_windows: 0,
            quitting: false,
            undrawn: 0,
            applied_dark: None,
            applied_reduce_motion: None,
            #[cfg(target_os = "linux")]
            wayland_drops: None,
            #[cfg(target_os = "linux")]
            wayland_drops_tried: false,
            applied_on_top: None,
            applied_secure: false,
            applied_blur: None,
            windows_on_top: 0,
            restored: false,
            first_size: None,
            saved_windows: Vec::new(),
            placed_windows: Default::default(),
        };
        app.shared.keep_on_top = app.load_keep_on_top();
        crate::motion::watch(app.shared.wake.clone());
        app.windows.push(Window::new(app.shared.id(), ViewportId::ROOT));
        app
    }

    fn keep_on_top_file(&self) -> std::path::PathBuf {
        ht_core::paths::data_dir().join("keep-on-top")
    }

    fn load_keep_on_top(&self) -> bool {
        std::fs::read_to_string(self.keep_on_top_file()).is_ok_and(|s| s.trim() == "1")
    }

    fn resolve_dark(&self, ctx: &egui::Context) -> bool {
        match self.shared.settings.color_scheme {
            ColorScheme::Light => false,
            ColorScheme::Dark => true,
            ColorScheme::System => ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark),
        }
    }

    /// Opens the first window's tabs: the saved session, or one new tab.
    fn first_window(&mut self, ctx: &egui::Context) {
        self.restored = true;
        let mut saved = crate::restore::load(&self.shared).windows;
        let win = &mut self.windows[0];
        // The first terminal starts at the size its window is about to get.
        let cell = crate::termview::cell_size(ctx, &self.shared.look_in(None, 0.0).font());
        let (columns, rows) = (self.shared.settings.window_columns as f32, self.shared.settings.window_rows as f32);
        win.terminal_area = egui::vec2(columns * cell.x + crate::termview::PAD_X + crate::termview::PAD_RIGHT + 1.0, rows * cell.y + 2.0 * crate::termview::PAD_Y + 1.0);
        win.settling = true;
        if saved.is_empty() {
            win.new_tab(ctx, &mut self.shared, None, None);
        } else {
            let first = saved.remove(0);
            crate::restore::open(win, ctx, &mut self.shared, &first);
            self.saved_windows.extend(saved);
        }
        let win = &mut self.windows[0];
        let size = win.size_for_grid(ctx, &self.shared, self.shared.settings.window_columns as u16, self.shared.settings.window_rows as u16, None);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        self.first_size = Some((size, 1));
    }

    /// Asks for the first window's size again over its first frames, until it has it.
    fn keep_first_size(&mut self, ctx: &egui::Context) {
        let Some((size, frames)) = self.first_size else { return };
        // Wayland keeps a window's position from it, so it has no inner rect: then the size the window draws at.
        let inner = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())).or_else(|| Some(ctx.content_rect().size()));
        if frames >= 60 || inner.is_some_and(|inner| (inner - size).abs().max_elem() < 1.0) {
            self.first_size = None;
            self.windows.iter_mut().for_each(|w| w.settling = false);
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        self.first_size = Some((size, frames + 1));
        ctx.request_repaint();
    }

    /// Settings ▸ Window's Apply to Open Windows and Use Front Window's Size.
    fn settings_actions(&mut self, ctx: &egui::Context) {
        use crate::settings_ui::SettingsAction;
        for action in std::mem::take(&mut self.settings_ui.actions) {
            let (columns, rows) = (self.shared.settings.window_columns as u16, self.shared.settings.window_rows as u16);
            match action {
                SettingsAction::ApplyToOpenWindows => {
                    for w in &self.windows {
                        let profile = w.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
                        let size = w.size_for_grid(ctx, &self.shared, columns, rows, profile.as_deref());
                        ctx.send_viewport_cmd_to(w.viewport, egui::ViewportCommand::InnerSize(size));
                    }
                }
                SettingsAction::UseFrontWindowSize => {
                    let front = self.windows.iter().find(|w| w.focused).or(self.windows.first());
                    if let Some(pane) = front.and_then(|w| w.active_tab()).and_then(|t| t.focused_pane())
                        && pane.session.columns > 0
                        && pane.session.rows > 0
                    {
                        self.shared.settings.window_columns = pane.session.columns as u32;
                        self.shared.settings.window_rows = pane.session.rows as u32;
                        self.shared.save_settings();
                    }
                }
            }
        }
    }

    /// What goes on without drawing: what shells and background jobs reported, closing, and the test bridge.
    fn work(&mut self, ctx: &egui::Context) {
        if !self.restored {
            return;
        }
        // Wayland doesn't say a window is hidden; that the last frame wasn't drawn does.
        let hidden = ctx.input(|i| i.viewport().visible()) == Some(false) || self.undrawn > 0;
        self.undrawn = self.undrawn.saturating_add(1);
        // A frame that's drawn reads the bridge itself (`ui`).
        if hidden && let Some(mut bridge) = self.bridge.take() {
            bridge.poll(self, ctx);
            // What a test asked for may need a frame: a press is taken in there, a question answered.
            if bridge.wants_frame() {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                ctx.request_repaint();
            }
            self.bridge = Some(bridge);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            let ok = self.windows.first_mut().is_some_and(|w| w.request_close_window(&mut self.shared));
            if ok {
                let id = self.windows[0].id;
                self.shared.requests.push(AppRequest::CloseWindow(id));
                if self.windows.len() > 1 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                // It asks first: the question has to be seen.
                if hidden {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
        }
        for w in &mut self.windows {
            w.work(ctx, &mut self.shared);
        }
        self.handle_requests(ctx);
    }

    fn handle_requests(&mut self, ctx: &egui::Context) {
        let requests = std::mem::take(&mut self.shared.requests);
        for request in requests {
            match request {
                AppRequest::NewWindow => self.pending_new_windows += 1,
                AppRequest::CloseWindow(id) => {
                    if let Some(i) = self.windows.iter().position(|w| w.id == id) {
                        let mut w = self.windows.remove(i);
                        w.shutdown();
                        if w.viewport == ViewportId::ROOT {
                            // The root window can't be closed on its own: another window takes its place, or the app quits.
                            if self.windows.is_empty() {
                                self.quitting = true;
                                ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Close);
                            } else {
                                let mut next = self.windows.remove(0);
                                ctx.send_viewport_cmd_to(next.viewport, egui::ViewportCommand::Close);
                                next.viewport = ViewportId::ROOT;
                                self.windows.insert(0, next);
                            }
                        } else {
                            ctx.send_viewport_cmd_to(w.viewport, egui::ViewportCommand::Close);
                        }
                    }
                    if self.windows.is_empty() {
                        self.quitting = true;
                        ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Close);
                    }
                }
                AppRequest::Quit => {
                    if let Some(question) = self.windows.iter().find_map(|w| w.unsaved_question(crate::window::CloseTarget::App, "Herb's Terminal")) {
                        let index = self.windows.iter().position(|w| w.unsaved_question(crate::window::CloseTarget::App, "").is_some()).unwrap_or(0);
                        self.windows[index].dialog = Some(question);
                        continue;
                    }
                    let busy = if self.shared.settings.ask_before_closing { self.windows.iter().find_map(|w| w.any_busy(&self.shared.settings)) } else { None };
                    match busy {
                        Some(what) => {
                            if let Some(w) = self.windows.first_mut() {
                                w.dialog = Some(crate::window::Dialog::ConfirmClose {
                                    target: crate::window::CloseTarget::App,
                                    message: "Do you want to terminate running processes and quit?".into(),
                                    detail: format!("Quitting will end {what}."),
                                });
                            }
                        }
                        None => self.quit(ctx),
                    }
                }
                AppRequest::QuitConfirmed => self.quit(ctx),
                AppRequest::Settings => self.settings_open = true,
                AppRequest::About => {
                    if let Some(w) = self.windows.first_mut() {
                        w.dialog = Some(crate::window::Dialog::About);
                    }
                }
                AppRequest::ManageLogins => {
                    if self.logins.is_none() {
                        self.logins = Some(crate::logins_ui::LoginsWindow::open(&self.shared));
                    }
                }
                AppRequest::ManageSnippets => {
                    if self.snippets.is_none() {
                        self.snippets = Some(crate::logins_ui::SnippetsWindow::open(&self.shared));
                    }
                }
                AppRequest::ManageMacros => {
                    if self.macros.is_none() {
                        self.macros = Some(crate::macros_ui::MacrosWindow::open(&self.shared));
                    }
                }
                AppRequest::MovedTab { from } => {
                    let Some(source) = self.windows.iter_mut().find(|w| w.id == from) else { continue };
                    let Some(tab) = source.moving_tab.take() else { continue };
                    let size = source.last_inner;
                    let id = self.shared.id();
                    let mut w = Window::new(id, ViewportId::from_hash_of(("window", id)));
                    w.opening_size = size;
                    w.terminal_area = self.windows.iter().find(|w| w.id == from).map_or(w.terminal_area, |w| w.terminal_area);
                    w.tabs.push(tab);
                    w.renumber_last();
                    self.windows.push(w);
                    ctx.request_repaint();
                }
                AppRequest::Hide => {
                    #[cfg(target_os = "macos")]
                    crate::platform::hide_app();
                }
            }
        }
    }

    pub fn open_saved_windows(&mut self, windows: Vec<ht_core::session::SavedWindow>) {
        self.saved_windows.extend(windows);
    }

    pub fn quit(&mut self, ctx: &egui::Context) {
        if !self.quitting {
            crate::restore::save(&self.windows, &self.shared);
        }
        self.quitting = true;
        for w in &mut self.windows {
            w.shutdown();
        }
        ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Close);
    }
}

#[cfg(target_os = "linux")]
impl HerbsApp {
    /// Starts the Wayland drop listener on the first frame, then gives each drop to its window: the first window at
    /// the point it landed, any other the one most recently in front.
    fn take_wayland_drops(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
        if !self.wayland_drops_tried {
            self.wayland_drops_tried = true;
            let display = frame.display_handle().ok().map(|h| h.as_raw());
            let window = frame.window_handle().ok().map(|h| h.as_raw());
            if let Some(RawDisplayHandle::Wayland(d)) = display {
                // SAFETY: the toolkit's display, alive while the app runs.
                unsafe { crate::clipboard::use_wayland_display(d.display.as_ptr()) };
            }
            if let (Some(RawDisplayHandle::Wayland(d)), Some(RawWindowHandle::Wayland(w))) = (display, window) {
                let (send, receive) = std::sync::mpsc::channel();
                // Safety: the toolkit's display and the first window's surface, both alive while the app runs.
                match unsafe { crate::wayland_drop::start(d.display.as_ptr(), w.surface.as_ptr(), send, self.shared.wake.clone()) } {
                    Ok(()) => self.wayland_drops = Some(receive),
                    Err(e) => eprintln!("Dropping files won't work: {e}"),
                }
            }
        }
        let Some(drops) = &self.wayland_drops else { return };
        let zoom = ctx.zoom_factor();
        for d in drops.try_iter() {
            let index = if d.on_first {
                0
            } else {
                (1..self.windows.len()).max_by_key(|&i| self.windows[i].focused_at).unwrap_or(0)
            };
            if let Some(w) = self.windows.get_mut(index) {
                let at = d.at.map(|(x, y)| egui::pos2(x as f32 / zoom, y as f32 / zoom));
                w.pending_drop = Some(crate::window::FileDrop { at, paths: d.paths });
                ctx.request_repaint_of(w.viewport);
                ctx.request_repaint();
            }
        }
    }
}

impl eframe::App for HerbsApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.inject(ctx, raw_input);
        }
    }

    /// Before every `ui`, and alone while the window is hidden (minimized, covered, on another desktop), when `ui`
    /// isn't called at all: everything that must go on there belongs here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.work(ctx);
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.undrawn = 0;
        #[cfg(target_os = "linux")]
        self.take_wayland_drops(&ctx, _frame);
        // On Windows a new main window gives up its caption: the toolbar is its title row.
        crate::titlebar::adopt_main_windows();
        let dark = self.resolve_dark(&ctx);
        if self.applied_dark != Some(dark) {
            self.applied_dark = Some(dark);
            self.shared.dark = dark;
            theme::apply(&ctx, &Chrome::of(dark));
            // The system draws the title bars of Settings, Get Info and the other small windows: give it the same
            // scheme, so they don't stay dark over light contents (on the Mac this sets the whole app's appearance).
            let system = match self.shared.settings.color_scheme {
                ColorScheme::Light => egui::SystemTheme::Light,
                ColorScheme::Dark => egui::SystemTheme::Dark,
                ColorScheme::System => egui::SystemTheme::SystemDefault,
            };
            theme::set_scheme(&ctx, system);
            let mut viewports: Vec<ViewportId> = vec![ViewportId::ROOT];
            viewports.extend(self.windows.iter().map(|w| w.viewport));
            for viewport in viewports {
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::SetTheme(system));
            }
        }
        let reduce_motion = crate::motion::reduce();
        if self.applied_reduce_motion != Some(reduce_motion) {
            // Reduce Motion: egui's own animations (tooltips, scrolling into view, opening sections) stop.
            self.applied_reduce_motion = Some(reduce_motion);
            let time = if reduce_motion { 0.0 } else { egui::Style::default().animation_time };
            ctx.all_styles_mut(|style| style.animation_time = time);
        }
        if self.windows.len() != self.windows_on_top {
            // New windows take Keep on Top (over full-screen apps included) and the blur too.
            self.windows_on_top = self.windows.len();
            self.applied_on_top = None;
            self.applied_blur = None;
        }
        // Blur behind the terminal, while a see-through profile with it is in front in any window.
        let blur = self.windows.iter().any(|w| {
            let profile = w.active_tab().and_then(|t| t.focused_pane()).and_then(|p| p.profile.clone());
            let p = self.shared.settings.settings_for(profile.as_deref());
            p.blur_background && p.background_opacity < 1.0
        });
        if self.applied_blur != Some(blur) {
            self.applied_blur = Some(blur);
            #[cfg(target_os = "macos")]
            crate::platform::blur_behind_windows(if blur { 20 } else { 0 });
        }
        if self.applied_secure != self.shared.settings.secure_keyboard_entry {
            self.applied_secure = self.shared.settings.secure_keyboard_entry;
            #[cfg(target_os = "macos")]
            crate::platform::secure_keyboard_entry(self.applied_secure);
        }
        if self.applied_on_top != Some(self.shared.keep_on_top) {
            self.applied_on_top = Some(self.shared.keep_on_top);
            let level = if self.shared.keep_on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            for w in &self.windows {
                ctx.send_viewport_cmd_to(w.viewport, egui::ViewportCommand::WindowLevel(level));
            }
            #[cfg(target_os = "macos")]
            crate::platform::float_over_full_screen(self.shared.keep_on_top);
            let _ = std::fs::write(self.keep_on_top_file(), if self.shared.keep_on_top { "1" } else { "0" });
        }
        crate::fonts::load_wanted(&ctx);
        if !self.restored {
            self.first_window(&ctx);
        } else {
            self.keep_first_size(&ctx);
        }
        if let Some(mut bridge) = self.bridge.take() {
            bridge.poll(self, &ctx);
            self.bridge = Some(bridge);
        }

        // The root window.
        if let Some(w) = self.windows.first_mut() {
            w.ui(root, &mut self.shared);
        }
        // Other windows.
        for i in 1..self.windows.len() {
            let viewport = self.windows[i].viewport;
            let mut builder = window_builder(&self.shared);
            if let Some(size) = self.windows[i].opening_size {
                builder = builder.with_inner_size(size);
            }
            let shared = &mut self.shared;
            let window = &mut self.windows[i];
            ctx.show_viewport_immediate(viewport, builder, |ui, _class| {
                crate::theme::follow_scheme(ui.ctx());
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    if window.request_close_window(shared) {
                        shared.requests.push(AppRequest::CloseWindow(window.id));
                    } else {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    }
                }
                window.ui(ui, shared);
            });
        }
        for saved in std::mem::take(&mut self.saved_windows) {
            let id = self.shared.id();
            let mut w = Window::new(id, ViewportId::from_hash_of(("window", id)));
            crate::restore::open(&mut w, &ctx, &mut self.shared, &saved);
            if !w.tabs.is_empty() {
                self.windows.push(w);
            }
        }
        while self.pending_new_windows > 0 {
            self.pending_new_windows -= 1;
            let id = self.shared.id();
            let mut w = Window::new(id, ViewportId::from_hash_of(("window", id)));
            w.new_tab(&ctx, &mut self.shared, None, None);
            self.windows.push(w);
        }
        if self.settings_open {
            let open = crate::settings_ui::show(&ctx, &mut self.settings_ui, &mut self.shared);
            self.settings_open = open;
            self.settings_actions(&ctx);
        }
        let chrome = Chrome::of(self.shared.dark);
        if let Some(mut w) = self.logins.take()
            && w.show(&ctx, &mut self.shared, &chrome)
        {
            self.logins = Some(w);
        }
        if let Some(mut w) = self.snippets.take()
            && w.show(&ctx, &mut self.shared, &chrome)
        {
            self.snippets = Some(w);
        }
        if let Some(mut w) = self.macros.take()
            && w.show(&ctx, &mut self.shared, &chrome)
        {
            self.macros = Some(w);
        }
        self.handle_requests(&ctx);
        #[cfg(target_os = "macos")]
        if self.shared.scene.as_ref().is_some_and(|s| s.test_desktop) {
            crate::platform::test_desktop::place(&mut self.placed_windows);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self) {
        #[cfg(target_os = "macos")]
        if self.shared.scene.as_ref().is_some_and(|s| s.test_desktop) {
            crate::platform::test_desktop::remove();
        }
        if !self.quitting {
            crate::restore::save(&self.windows, &self.shared);
        }
        for w in &mut self.windows {
            w.shutdown();
        }
    }
}

/// The app's icon for a window's title bar and the taskbar (the Mac takes it from the app bundle).
pub fn app_icon() -> std::sync::Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<std::sync::Arc<egui::IconData>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| std::sync::Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")).unwrap_or_default()))
        .clone()
}

pub fn window_builder(shared: &Shared) -> ViewportBuilder {
    let mut builder = ViewportBuilder::default()
        .with_title("Herb's Terminal")
        .with_inner_size([826.0, 519.0])
        .with_min_inner_size([crate::titlebar::min_window_width(), 200.0])
        .with_transparent(cfg!(target_os = "macos"));
    if cfg!(target_os = "macos") {
        builder = builder.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    } else {
        builder = builder.with_icon(app_icon()).with_decorations(!crate::titlebar::OWN_FRAME);
    }
    if shared.keep_on_top {
        builder = builder.with_window_level(egui::WindowLevel::AlwaysOnTop);
    }
    builder
}

fn whoami() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "user".into())
}

fn short_host_name() -> String {
    #[cfg(unix)]
    {
        let mut buffer = [0u8; 256];
        // SAFETY: buffer is writable for its full length; gethostname NUL-terminates within it.
        let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
        if ok {
            let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
            let name = String::from_utf8_lossy(&buffer[..end]).into_owned();
            return name.split('.').next().unwrap_or(&name).to_string();
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".into())
}
