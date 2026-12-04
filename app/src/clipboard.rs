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

    /// Puts a picture on the clipboard as PNG: lossless, and smaller than JPEG for text on flat colors. Linux and
    /// Windows get PNG through arboard; on the Mac arboard would hand over TIFF, so the app writes the PNG itself.
    pub fn set_image(&mut self, width: usize, height: usize, rgba: Vec<u8>) {
        match self {
            #[cfg(target_os = "macos")]
            Clipboard::System(Some(_)) => {
                if let Some(png) = png(width, height, &rgba) {
                    mac::put_png(&mac::general(), &png);
                }
            }
            #[cfg(not(target_os = "macos"))]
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
            #[cfg(target_os = "macos")]
            Clipboard::System(Some(c)) => mac::png_size(&mac::general()).or_else(|| c.get_image().ok().map(|i| (i.width, i.height))),
            #[cfg(not(target_os = "macos"))]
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

/// A picture as PNG bytes; None when the pixels don't make `width` × `height`.
pub fn png(width: usize, height: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba.to_vec())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// The width and height a PNG file's header gives.
pub fn png_size(data: &[u8]) -> Option<(usize, usize)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let read = |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
    Some((read(16), read(20)))
}

/// The Mac's pasteboard, written and read as PNG.
#[cfg(target_os = "macos")]
pub mod mac {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG};
    use objc2_foundation::NSData;

    /// The pasteboard Copy and Paste use.
    pub fn general() -> Retained<NSPasteboard> {
        NSPasteboard::generalPasteboard()
    }

    /// Replaces what's on `board` with one picture, as PNG only.
    pub fn put_png(board: &NSPasteboard, png: &[u8]) -> bool {
        let data = NSData::with_bytes(png);
        board.clearContents();
        // SAFETY: NSPasteboardTypePNG is AppKit's own constant.
        board.setData_forType(Some(&data), unsafe { NSPasteboardTypePNG })
    }

    /// The size of the PNG picture on `board`.
    pub fn png_size(board: &NSPasteboard) -> Option<(usize, usize)> {
        // SAFETY: as above.
        let data = board.dataForType(unsafe { NSPasteboardTypePNG })?;
        super::png_size(&data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_becomes_a_png_of_its_size() {
        let rgba: Vec<u8> = (0..30 * 20).flat_map(|i| [(i % 256) as u8, 40, 200, 255]).collect();
        let bytes = png(30, 20, &rgba).expect("encodes");
        assert_eq!(png_size(&bytes), Some((30, 20)));
        let back = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap().to_rgba8();
        assert_eq!(back.into_raw(), rgba, "PNG isn't lossless here");
        assert!(png(30, 21, &rgba).is_none(), "the wrong size made a picture");
    }

    /// On a pasteboard of its own, never the one Copy and Paste use.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_pasteboard_gets_png_and_no_tiff() {
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF};
        let board = NSPasteboard::pasteboardWithUniqueName();
        let rgba = vec![200u8; 8 * 6 * 4];
        let bytes = png(8, 6, &rgba).unwrap();
        assert!(mac::put_png(&board, &bytes));
        // PNG comes first, so apps paste it; the TIFF macOS lists after it is its own translation, made only when
        // an app asks for TIFF.
        let types: Vec<String> = board.types().unwrap().iter().map(|t| t.to_string()).collect();
        assert_eq!(types.first(), Some(&unsafe { NSPasteboardTypePNG }.to_string()), "PNG isn't first in {types:?}");
        let tiff = unsafe { NSPasteboardTypeTIFF }.to_string();
        assert!(types.iter().position(|t| *t == tiff).is_none_or(|i| i > 0), "TIFF first in {types:?}");
        assert_eq!(board.dataForType(unsafe { NSPasteboardTypePNG }).unwrap().to_vec(), bytes, "the PNG isn't the one written");
        assert_eq!(mac::png_size(&board), Some((8, 6)));
        // SAFETY: releaseGlobally takes nothing and returns nothing; the board is ours alone.
        let _: () = unsafe { objc2::msg_send![&*board, releaseGlobally] };
    }
}
