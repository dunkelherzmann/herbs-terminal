//! What the window tests share: a private folder per test, a Shared that lives in it, a harness drawing in the
//! app's dark look, and pictures saved to `target/pictures/`.

#![allow(dead_code, reason = "each test file uses some of these helpers, never all")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use herbs_terminal::clipboard::Clipboard;

use egui_kittest::Harness;
use herbs_terminal::theme::{self, Chrome};
use herbs_terminal::window::Shared;

pub const PREFIX: &str = "herbs-ui-tests-";

/// This test run's own folder in the temp folder, removed when the run ends. The first call also clears away
/// folders that earlier runs left behind (a run stopped halfway doesn't get to remove its own).
pub fn root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        sweep();
        let root = std::env::temp_dir().join(format!("{PREFIX}{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        extern "C" fn remove_root() {
            let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("{PREFIX}{}", std::process::id())));
        }
        // SAFETY: registers a plain function without arguments, run once when the test binary exits.
        unsafe { libc::atexit(remove_root) };
        root
    })
    .clone()
}

/// Removes the folders of test runs that are no longer running.
pub fn sweep() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix(PREFIX).and_then(|pid| pid.parse::<i32>().ok()) else { continue };
        if !running(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(unix)]
fn running(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// Asks Windows whether the process is still running. Treating every other process as gone made one test run's sweep
/// delete the folders of another run going at the same time, and its explorer tests failed (WF1).
#[cfg(windows)]
fn running(pid: i32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let Ok(pid) = u32::try_from(pid) else { return false };
    // SAFETY: opens the process only to read its exit code; the handle is checked and closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            // A process we may not open is still running; one that is gone can't be opened at all.
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok == 0 || code == STILL_ACTIVE as u32
    }
}

#[cfg(not(any(unix, windows)))]
fn running(_pid: i32) -> bool {
    true
}

/// A fresh, empty folder for one test (never the user's files).
pub fn folder(name: &str) -> PathBuf {
    let dir = root().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn shared(name: &str) -> (Shared, PathBuf) {
    let dir = folder(name);
    (Shared::for_tests(&dir), dir)
}

pub fn chrome() -> Chrome {
    Chrome::of(true)
}

/// A harness `size` points big at double sharpness, in the app's fonts and dark colors.
pub fn harness<'a, S>(size: [f32; 2], state: S, draw: impl FnMut(&mut egui::Ui, &mut S) + 'a) -> Harness<'a, S> {
    harness_in(size, true, state, draw)
}

/// `harness` in the dark or the light colors.
pub fn harness_in<'a, S>(size: [f32; 2], dark: bool, state: S, mut draw: impl FnMut(&mut egui::Ui, &mut S) + 'a) -> Harness<'a, S> {
    Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .with_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light })
        .renderer(gpu())
        .with_context_setup(move |ctx| {
            herbs_terminal::fonts::install(ctx);
            theme::apply(ctx, &Chrome::of(dark));
        })
        .build_ui_state(move |ui, state| {
            egui::CentralPanel::no_frame().show(ui, |ui| draw(ui, state));
        }, state)
}

/// A renderer for a harness. On Windows it draws on the test binary's one GPU device: each harness making its own
/// instance and device, with the tests running side by side, now and then hung or crashed the binary on the PC.
/// Elsewhere each harness keeps its own (Linux's GL backend can't share one context between threads).
///
/// On Windows the renderers are made one at a time. Making one builds egui's pipeline, and wgpu-hal 30's DX12 shader
/// cache hands every pipeline a copy of one shared FXC shader blob, whose reference count isn't thread-safe: two
/// harnesses built at once could free the blob under each other, and the binary aborted in windows-core's
/// `IUnknown::clone` (wgpu issue 10547, fixed by wgpu PR 10805, not in a release yet). Drawing needs no lock.
pub fn gpu() -> egui_kittest::wgpu::WgpuTestRenderer {
    use eframe::egui_wgpu::{RendererOptions, WgpuSetup, WgpuSetupExisting};
    if !cfg!(windows) {
        return egui_kittest::wgpu::WgpuTestRenderer::with_render_options(RendererOptions::PREDICTABLE);
    }
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _building = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    static DEVICE: std::sync::OnceLock<WgpuSetupExisting> = std::sync::OnceLock::new();
    let device = DEVICE.get_or_init(|| {
        let state = egui_kittest::wgpu::create_render_state(egui_kittest::wgpu::default_wgpu_setup(), RendererOptions::PREDICTABLE);
        WgpuSetupExisting { instance: state.instance, adapter: state.adapter, device: state.device, queue: state.queue }
    });
    egui_kittest::wgpu::WgpuTestRenderer::from_setup(WgpuSetup::Existing(device.clone()))
}

/// `harness_in` for a whole window: `draw` gets the viewport's full area, without the harness's margin, as the
/// window's own viewport gives it.
pub fn window_harness_in<'a, S>(size: [f32; 2], dark: bool, state: S, mut draw: impl FnMut(&mut egui::Ui, &mut S) + 'a) -> Harness<'a, S> {
    harness_in(size, dark, state, move |ui, state| {
        let full = ui.ctx().content_rect();
        let mut window = ui.new_child(egui::UiBuilder::new().max_rect(full));
        window.set_clip_rect(full);
        draw(&mut window, state);
    })
}

/// A new empty folder of this test's own (symlinks resolved, as the explorer shows paths).
pub fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = root().join(format!("{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    // Windows' canonical form is a `\\?\` path; the explorer shows the plain one.
    #[cfg(windows)]
    let dir = PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\"));
    // Bookmarks and choices go here, never into the user's own files.
    herbs_terminal::explorer::use_data_dir(dir.join(".data"));
    dir
}

/// Everything the window shares, kept in `dir` with a private clipboard.
pub fn shared_in(dir: &Path) -> Shared {
    Shared {
        settings: ht_core::settings::Settings::default(),
        settings_path: dir.join(".data/settings.json"),
        clipboard: Clipboard::new(true),
        wake: Arc::new(|| {}),
        next_id: 1,
        scene: None,
        requests: Vec::new(),
        dark: true,
        home: dir.to_path_buf(),
        user: "test".into(),
        host: "test".into(),
        keep_on_top: false,
        chosen_file: None,
        last_export: None,
        vault: ht_core::vault::Vault::open(&dir.join(".data/logins.sqlite3")),
        opened: Vec::new(),
    }
}

/// Fonts and colors of the app, once per harness.
pub fn style(ctx: &egui::Context, dark: bool) {
    if ctx.data(|d| d.get_temp::<bool>(egui::Id::NULL)).is_none() {
        herbs_terminal::fonts::install(ctx);
        herbs_terminal::theme::apply(ctx, &herbs_terminal::theme::Chrome::of(dark));
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, true));
    }
}

pub fn picture<S>(harness: &mut Harness<'_, S>, name: &str) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    std::fs::create_dir_all(&dir).unwrap();
    harness.render().expect("drawing off screen").save(dir.join(name)).unwrap();
}

/// Types `text` into the field named `label`, as a person would: focus it, then type.
pub fn type_into<S>(harness: &mut Harness<'_, S>, label: &str, text: &str) {
    use egui_kittest::kittest::Queryable;
    harness.get_by_label(label).focus();
    harness.run();
    harness.get_by_label(label).type_text(text);
    harness.run();
}

/// The system SFTP server over standard input and output, as the core's tests use it.
/// How the test SFTP server names a local path: as it is on the Mac and Linux; `/C:/Users/…` from Windows'
/// sftp-server.
pub fn remote_path(path: &Path) -> String {
    if cfg!(windows) { format!("/{}", path.display().to_string().replace('\\', "/")) } else { path.display().to_string() }
}

pub fn sftp_server() -> herbs_terminal::explorer::Connect {
    Arc::new(|| {
        let server = [
            "/usr/libexec/sftp-server",
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            r"C:\Windows\System32\OpenSSH\sftp-server.exe",
        ]
            .into_iter()
            .find(|p| Path::new(p).exists())
            .unwrap_or("/usr/libexec/sftp-server");
        ht_core::sftp::SftpClient::spawn(std::process::Command::new(server), None)
    })
}
