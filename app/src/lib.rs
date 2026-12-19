//! Herb's Terminal: a terminal for administrators. The window code, as a library so tests can drive it.

// The test bridge's state is one big JSON object.
#![recursion_limit = "256"]

pub mod app;
#[cfg(target_os = "linux")]
pub mod bell;
pub mod bridge;
pub mod clipboard;
pub mod commands;
pub mod connection;
pub mod editor;
pub mod explorer;
pub mod fonts;
pub mod icons;
pub mod menu;
pub mod motion;
pub mod overview;
pub mod picture;
#[cfg(target_os = "macos")]
pub mod platform;
pub mod print;
pub mod restore;
pub mod scene;
pub mod settings_ui;
pub mod tab;
pub mod term;
pub mod termview;
pub mod theme;
pub mod version;
pub mod titlebar;
pub mod widgets;
pub mod window;
#[cfg(target_os = "linux")]
pub mod wayland_drop;
pub mod logins_ui;
pub mod ssh_ui;
pub mod hosts_ui;
pub mod info_ui;
pub mod inspector_ui;
pub mod macros_ui;
pub mod shortcuts;

/// Starts the app (the binary's `main`).
pub fn run() -> eframe::Result {
    // In the Flatpak, a tab's terminal starts this same program to hand the terminal to the shell on the host.
    if let Some(code) = ht_core::host::pty_helper_main() {
        std::process::exit(code);
    }
    // A tab following a typed ssh on Windows starts this same program to read the tab's console mode.
    if let Some(code) = ht_core::shellint::console_mode_helper_main() {
        std::process::exit(code);
    }
    // ssh starts this same program as its password helper; answer and exit before any window opens.
    if let Some(code) = ht_core::askpass::helper_main() {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args().collect();
    let scene = if std::env::var_os("HERBS_PARITY").is_some() || args.iter().any(|a| a == "--test-bridge") {
        scene::Scene::from_args(&args)
    } else {
        None
    };
    if let Some(scene) = &scene {
        // A test copy keeps every file in its own folder and never touches the user's settings or session.
        // SAFETY: set before any other thread starts.
        unsafe {
            std::env::set_var("HERBS_DATA_DIR", scene.app_folder.join("data"));
            std::env::set_var("HERBS_HOME", &scene.home);
        }
    }
    let shared_builder = {
        let s = ht_core::settings::Settings::default();
        let _ = s;
        let mut b = egui::ViewportBuilder::default()
            .with_title("Herb's Terminal")
            .with_app_id("org.herbsterminal.app")
            .with_inner_size([826.0, 519.0])
            .with_min_inner_size([crate::titlebar::min_window_width(), 200.0])
            .with_transparent(cfg!(target_os = "macos"));
        if cfg!(target_os = "macos") {
            // An empty icon keeps the bundle's own Dock icon: without one, eframe puts egui's logo in the Dock.
            b = b.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false).with_icon(egui::IconData::default());
        } else {
            b = b.with_icon(app::app_icon()).with_decorations(!crate::titlebar::OWN_FRAME);
        }
        if scene.as_ref().is_some_and(|s| s.test_bridge) {
            b = b.with_active(false);
        }
        b
    };
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_mut, reason = "only the Mac and Windows adjust it"))]
    let mut options = eframe::NativeOptions { viewport: shared_builder, ..Default::default() };
    // Windows draws through Direct3D 12, its own graphics system. Through Vulkan (the default on some graphics cards)
    // a window covered by another, such as a full-screen video, waits for a frame that never comes and stops
    // responding.
    #[cfg(windows)]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
    }
    #[cfg(target_os = "macos")]
    if scene.as_ref().is_some_and(|s| s.test_bridge) {
        // A test copy never becomes the active app: no Dock icon, no menu bar, nothing pulled to the front.
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory).with_activate_ignoring_other_apps(false);
        }));
    }
    eframe::run_native("Herb's Terminal", options, Box::new(move |cc| Ok(Box::new(app::HerbsApp::new(cc, scene)))))
}
