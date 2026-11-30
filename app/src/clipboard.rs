//! The clipboard: the system's, or a private one in a test copy so tests never touch the user's.

use std::path::PathBuf;

#[derive(Default, Clone)]
pub struct Private {
    pub text: String,
    pub files: Vec<PathBuf>,
    pub image: Option<(usize, usize, Vec<u8>)>,
    /// The primary selection (Linux): the text last selected, pasted with a middle-click.
    pub primary: String,
    /// The styled copy Copy as HTML made, beside its text.
    pub html: Option<String>,
}

pub enum Clipboard {
    System(Option<arboard::Clipboard>),
    Private(Private),
}

/// Linux's primary selection under Wayland, on the window toolkit's own connection (set once the first window
/// exists); without it, X11's through arboard.
#[cfg(target_os = "linux")]
static WAYLAND_PRIMARY: std::sync::OnceLock<parking_lot::Mutex<smithay_clipboard::Clipboard>> = std::sync::OnceLock::new();

/// Gives the primary selection the Wayland display the windows use.
///
/// # Safety
/// `display` is the toolkit's live `wl_display`, which outlives the app's windows.
#[cfg(target_os = "linux")]
pub unsafe fn use_wayland_display(display: *mut std::ffi::c_void) {
    // SAFETY: the caller hands over the toolkit's own display, alive while the app runs.
    let _ = WAYLAND_PRIMARY.set(parking_lot::Mutex::new(unsafe { smithay_clipboard::Clipboard::new(display) }));
}

impl Clipboard {
    pub fn new(private: bool) -> Clipboard {
        if private { Clipboard::Private(Private::default()) } else { Clipboard::System(arboard::Clipboard::new().ok()) }
    }

    pub fn text(&mut self) -> String {
        match self {
            Clipboard::System(Some(c)) => c.get_text().unwrap_or_default(),
            Clipboard::System(None) => String::new(),
            Clipboard::Private(p) => p.text.clone(),
        }
    }

    pub fn set_text(&mut self, text: &str) {
        match self {
            Clipboard::System(Some(c)) => {
                let _ = c.set_text(text.to_string());
            }
            Clipboard::System(None) => {}
            Clipboard::Private(p) => {
                *p = Private { text: text.to_string(), primary: std::mem::take(&mut p.primary), ..Private::default() };
            }
        }
    }

    /// Copy as HTML: the text with its colors as HTML, and the plain text for apps that take only text.
    pub fn set_html(&mut self, html: &str, text: &str) {
        match self {
            Clipboard::System(Some(c)) => {
                let _ = c.set_html(html.to_string(), Some(text.to_string()));
            }
            Clipboard::System(None) => {}
            Clipboard::Private(p) => {
                *p = Private { text: text.to_string(), html: Some(html.to_string()), primary: std::mem::take(&mut p.primary), ..Private::default() };
            }
        }
    }

    /// The HTML a test copy's clipboard holds (the system's isn't read back).
    pub fn html(&self) -> Option<String> {
        match self {
            Clipboard::Private(p) => p.html.clone(),
            Clipboard::System(_) => None,
        }
    }

    /// Files on the clipboard (copied in the file manager or the explorer).
    pub fn files(&mut self) -> Vec<PathBuf> {
        match self {
            Clipboard::System(Some(c)) => c.get().file_list().unwrap_or_default(),
            Clipboard::System(None) => Vec::new(),
            Clipboard::Private(p) => p.files.clone(),
        }
    }

    pub fn set_files(&mut self, files: &[PathBuf]) {
        match self {
            Clipboard::System(Some(c)) => {
                #[cfg(target_os = "macos")]
                {
                    let _ = c.set().file_list(files);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let text: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                    let _ = c.set_text(text.join("\n"));
                }
            }
            Clipboard::System(None) => {}
            Clipboard::Private(p) => {
                let primary = std::mem::take(&mut p.primary);
                *p = Private { files: files.to_vec(), text: files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n"), primary, ..Private::default() };
            }
        }
    }

    pub fn set_image(&mut self, width: usize, height: usize, rgba: Vec<u8>) {
        match self {
            Clipboard::System(Some(c)) => {
                let _ = c.set_image(arboard::ImageData { width, height, bytes: rgba.into() });
            }
            Clipboard::System(None) => {}
            Clipboard::Private(p) => {
                *p = Private { image: Some((width, height, rgba)), primary: std::mem::take(&mut p.primary), ..Private::default() };
            }
        }
    }

    /// The size of the picture on the clipboard, in pixels.
    pub fn image_size(&mut self) -> Option<(usize, usize)> {
        match self {
            Clipboard::System(Some(c)) => c.get_image().ok().map(|i| (i.width, i.height)),
            Clipboard::System(None) => None,
            Clipboard::Private(p) => p.image.as_ref().map(|(w, h, _)| (*w, *h)),
        }
    }

    /// Makes `text` the primary selection, as selecting text does on Linux (nothing elsewhere).
    pub fn set_primary(&mut self, text: &str) {
        match self {
            Clipboard::Private(p) => p.primary = text.to_string(),
            #[cfg(target_os = "linux")]
            Clipboard::System(board) => {
                if let Some(wayland) = WAYLAND_PRIMARY.get() {
                    wayland.lock().store_primary(text);
                } else if let Some(c) = board {
                    use arboard::{LinuxClipboardKind, SetExtLinux};
                    let _ = c.set().clipboard(LinuxClipboardKind::Primary).text(text.to_string());
                }
            }
            #[cfg(not(target_os = "linux"))]
            Clipboard::System(_) => {}
        }
    }

    /// The primary selection's text (empty where there's none).
    pub fn primary(&mut self) -> String {
        match self {
            Clipboard::Private(p) => p.primary.clone(),
            #[cfg(target_os = "linux")]
            Clipboard::System(board) => {
                if let Some(wayland) = WAYLAND_PRIMARY.get() {
                    wayland.lock().load_primary().unwrap_or_default()
                } else if let Some(c) = board {
                    use arboard::{GetExtLinux, LinuxClipboardKind};
                    c.get().clipboard(LinuxClipboardKind::Primary).text().unwrap_or_default()
                } else {
                    String::new()
                }
            }
            #[cfg(not(target_os = "linux"))]
            Clipboard::System(_) => String::new(),
        }
    }

    pub fn has_image(&mut self) -> bool {
        match self {
            Clipboard::System(Some(c)) => c.get_image().is_ok(),
            Clipboard::System(None) => false,
            Clipboard::Private(p) => p.image.is_some(),
        }
    }
}
