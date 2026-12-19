//! Print: the focused terminal's whole session, scrollback included, as pages in black on white, through the system's
//! own print panel. The pages are drawn here, with the app's own fonts, on a background thread: the Mac and Linux
//! print them as a PDF (NSPrintOperation, the desktop's print portal), Windows draws them on the printer (GDI).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use egui::{Color32, ColorImage, FontId, Pos2, Vec2};

use crate::picture::{Picture, Prepared};
use crate::term::Session;
use crate::termview::{self, Canvas, Cell, Look, Palette};

/// The text's size in points, unless the terminal is too wide for the paper: then it's as large as fits.
const TEXT: f32 = 9.0;
/// The paper's margins in points (half an inch).
const MARGIN: f32 = 36.0;
/// The room under the text for the page number.
const FOOTER: f32 = 18.0;
/// How finely pages are drawn, in dots per inch.
#[cfg(not(windows))]
const DPI: f32 = 300.0;

/// A paper size in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paper {
    pub width: f32,
    pub height: f32,
}

pub const LETTER: Paper = Paper { width: 612.0, height: 792.0 };
pub const A4: Paper = Paper { width: 595.28, height: 841.89 };

impl Paper {
    /// The paper a locale's name implies (`es_MX.UTF-8`): Letter in the Americas that use it, A4 elsewhere.
    pub fn for_locale(locale: &str) -> Paper {
        let country = locale.split(['.', '@']).next().unwrap_or("").rsplit(['_', '-']).next().unwrap_or("");
        match country {
            "US" | "CA" | "MX" | "CL" | "CO" | "CR" | "GT" | "NI" | "PA" | "PH" | "PR" | "SV" | "VE" => LETTER,
            _ => A4,
        }
    }
}

/// What to print: the terminal's rows as printed, and the fonts they're drawn in.
pub struct Job {
    rows: Vec<Vec<Cell>>,
    columns: usize,
    title: String,
    look: Look,
    fonts: egui::FontDefinitions,
}

/// How a print job went, sent once it ends.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Ready for the system's print panel (the Mac's has to open on the window's thread).
    Pdf { data: Vec<u8>, pages: usize },
    Done { pages: usize },
    Canceled,
    Failed(String),
}

/// Where a job goes: the system's print panel, or (a test copy) a PDF file.
#[derive(Clone, Debug)]
pub enum To {
    Panel,
    File(PathBuf),
}

/// The session's rows as they'll print: the window's font and colors on white paper. A color too pale to read on
/// white (most programs assume a dark window) prints black. Blank rows at either end are left out.
pub fn prepare(ctx: &egui::Context, session: &Session, look: &Look, title: &str) -> Job {
    let look = Look { palette: Palette::basic(false), font_size: TEXT, ..look.clone() };
    let palette = &look.palette;
    let term = session.term.lock();
    let (colors, grid, columns) = (term.colors(), term.grid(), term.columns());
    let mut rows: Vec<Vec<Cell>> = (term.topmost_line().0..=term.bottommost_line().0)
        .map(|line| {
            let row = &grid[Line(line)];
            (0..columns)
                .filter(|&column| !row[Column(column)].flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(|column| {
                    let cell = &row[Column(column)];
                    let (ch, fg, bg) = termview::styled(cell, palette, colors);
                    let fg = if bg == palette.background && pale(fg) { palette.foreground } else { fg };
                    (column, ch, fg, bg, cell.flags, false)
                })
                .collect()
        })
        .collect();
    drop(term);
    let blank = |cells: &Vec<Cell>| cells.iter().all(|&(_, ch, _, bg, _, _)| matches!(ch, ' ' | '\0') && bg == palette.background);
    while rows.last().is_some_and(blank) {
        rows.pop();
    }
    let first = rows.iter().position(|r| !blank(r)).unwrap_or(0);
    rows.drain(..first);
    Job { rows, columns, title: title.to_string(), fonts: ctx.fonts(|f| f.definitions().clone()), look }
}

/// Too pale to read on white paper.
fn pale(color: Color32) -> bool {
    0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32 > 170.0
}

impl Job {
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Draws each page at `dpi` and hands it to `each` with its place and the number of pages.
    pub fn pages(&self, paper: Paper, dpi: f32, mut each: impl FnMut(usize, usize, ColorImage) -> Result<(), String>) -> Result<usize, String> {
        let ppp = dpi / 72.0;
        let options = egui::epaint::text::TextOptions { max_texture_side: 4096, ..Default::default() };
        let mut fonts = egui::epaint::text::Fonts::new(options, self.fonts.clone());
        let mut look = self.look.clone();
        let cell = |look: &Look, fonts: &mut egui::epaint::text::Fonts| {
            let mut view = fonts.with_pixels_per_point(ppp);
            Vec2::new(view.glyph_width(&look.font(), 'M'), view.row_height(&look.font()).ceil())
        };
        let room = Vec2::new(paper.width - 2.0 * MARGIN, paper.height - 2.0 * MARGIN - FOOTER);
        let mut size = cell(&look, &mut fonts);
        let wide = self.columns as f32 * size.x;
        if wide > room.x {
            look.font_size = TEXT * room.x / wide * 0.995;
            size = cell(&look, &mut fonts);
        }
        let per_page = ((room.y / size.y).floor() as usize).max(1);
        let total = self.rows.len().div_ceil(per_page).max(1);
        for page in 0..total {
            let rows = &self.rows[(page * per_page).min(self.rows.len())..((page + 1) * per_page).min(self.rows.len())];
            fonts.begin_pass(options, Default::default());
            let footer = format!("{}   {} / {total}", self.title, page + 1);
            let ops = {
                let mut layout = |job: egui::text::LayoutJob| fonts.with_pixels_per_point(ppp).layout_job(job);
                let mut picture = Picture { layout: &mut layout, ops: Vec::new() };
                termview::draw_rows(&mut picture, Pos2::new(MARGIN, MARGIN), size, rows, &look);
                let color = Color32::from_gray(90);
                let galley = picture.layout(&footer, &FontId::proportional(8.0), color, false);
                let at = Pos2::new((paper.width - galley.size().x) / 2.0, paper.height - MARGIN + 2.0 - galley.size().y);
                picture.place(at, galley, color);
                picture.ops
            };
            let prepared = Prepared {
                ops,
                atlas: fonts.image(),
                ppp,
                size: [(paper.width * ppp).round() as usize, (paper.height * ppp).round() as usize],
                background: Color32::WHITE,
            };
            each(page, total, prepared.render())?;
        }
        Ok(total)
    }

    /// The pages as a PDF, and how many there are.
    pub fn pdf(&self, paper: Paper, dpi: f32) -> Result<(Vec<u8>, usize), String> {
        let mut pdf = Pdf::new(paper);
        let pages = self.pages(paper, dpi, |_, _, image| pdf.page(&image).map_err(|e| e.to_string()))?;
        Ok((pdf.finish(&self.title), pages))
    }
}

/// A PDF whose pages are pictures.
struct Pdf {
    paper: Paper,
    out: Vec<u8>,
    /// Where each object starts; objects 1 and 2 (the catalog and the page list) are written last.
    offsets: Vec<usize>,
    pages: Vec<usize>,
}

impl Pdf {
    fn new(paper: Paper) -> Pdf {
        Pdf { paper, out: b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec(), offsets: vec![0, 0], pages: Vec::new() }
    }

    fn object(&mut self, dictionary: &str, stream: Option<&[u8]>) -> usize {
        self.offsets.push(self.out.len());
        let number = self.offsets.len();
        self.out.extend_from_slice(format!("{number} 0 obj\n{dictionary}\n").as_bytes());
        if let Some(bytes) = stream {
            self.out.extend_from_slice(b"stream\n");
            self.out.extend_from_slice(bytes);
            self.out.extend_from_slice(b"\nendstream\n");
        }
        self.out.extend_from_slice(b"endobj\n");
        number
    }

    fn page(&mut self, image: &ColorImage) -> std::io::Result<()> {
        use std::io::Write;
        let [width, height] = image.resolution();
        // A page without colors takes a third of the room in grey.
        let grey = image.pixels().iter().all(|p| p.r() == p.g() && p.g() == p.b());
        let bytes: Vec<u8> = if grey {
            image.pixels().iter().map(|p| p.r()).collect()
        } else {
            image.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect()
        };
        let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        packer.write_all(&bytes)?;
        let packed = packer.finish()?;
        let space = if grey { "DeviceGray" } else { "DeviceRGB" };
        let picture = self.object(
            &format!("<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /{space} /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>", packed.len()),
            Some(&packed),
        );
        let Paper { width: w, height: h } = self.paper;
        let draw = format!("q {w} 0 0 {h} 0 0 cm /P Do Q");
        let content = self.object(&format!("<< /Length {} >>", draw.len()), Some(draw.as_bytes()));
        let page = self.object(
            &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {content} 0 R /Resources << /XObject << /P {picture} 0 R >> >> >>"),
            None,
        );
        self.pages.push(page);
        Ok(())
    }

    fn finish(mut self, title: &str) -> Vec<u8> {
        let hex: String = std::iter::once(0xfeff).chain(title.encode_utf16()).map(|u| format!("{u:04X}")).collect();
        let info = self.object(&format!("<< /Title <{hex}> /Producer (Herb's Terminal) >>"), None);
        self.offsets[0] = self.out.len();
        self.out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        self.offsets[1] = self.out.len();
        let kids = self.pages.iter().map(|p| format!("{p} 0 R")).collect::<Vec<_>>().join(" ");
        self.out.extend_from_slice(format!("2 0 obj\n<< /Type /Pages /Count {} /Kids [{kids}] >>\nendobj\n", self.pages.len()).as_bytes());
        let table = self.out.len();
        let count = self.offsets.len() + 1;
        self.out.extend_from_slice(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
        for offset in &self.offsets {
            self.out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        self.out.extend_from_slice(format!("trailer\n<< /Size {count} /Root 1 0 R /Info {info} 0 R >>\nstartxref\n{table}\n%%EOF\n").as_bytes());
        self.out
    }
}

/// Starts a job on a thread of its own; the answer comes through the channel, and `wake` is called when it's there.
pub fn start(job: Job, to: To, wake: Arc<dyn Fn() + Send + Sync>) -> Receiver<Outcome> {
    let (send, receive): (Sender<Outcome>, Receiver<Outcome>) = channel();
    let here = system::before();
    let _ = std::thread::Builder::new().name("print".into()).spawn(move || {
        let _ = send.send(system::run(&job, &to, here).unwrap_or_else(Outcome::Failed));
        wake();
    });
    receive
}

#[cfg(target_os = "macos")]
pub use system::show_panel;

#[cfg(target_os = "macos")]
mod system {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send};
    use objc2_app_kit::NSView;
    use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};

    #[repr(C)]
    pub struct CgContext {
        _private: [u8; 0],
    }
    // SAFETY: the Objective-C name of CGContextRef's type.
    unsafe impl objc2::encode::RefEncode for CgContext {
        const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGContext", &[]));
    }

    #[link(name = "PDFKit", kind = "framework")]
    unsafe extern "C" {}

    /// The pages to print, one under the other, each the size of the paper chosen in the panel. A page goes in the
    /// middle of its paper, smaller only when the paper is.
    struct Pages {
        document: Retained<AnyObject>,
        count: usize,
    }

    define_class!(
        // SAFETY: NSView has no subclassing requirements beyond its thread, and Pages needs no Drop.
        #[unsafe(super(NSView))]
        #[thread_kind = MainThreadOnly]
        #[name = "HerbsTerminalPrintedPages"]
        #[ivars = Pages]
        struct PagesView;

        impl PagesView {
            #[unsafe(method(knowsPageRange:))]
            fn knows_page_range(&self, range: *mut NSRange) -> bool {
                let (paper, count) = (self.paper(), self.ivars().count);
                let size = NSSize::new(paper.width, paper.height * count as f64);
                // SAFETY: AppKit passes a range to fill in; setFrameSize: is NSView's own.
                unsafe {
                    let _: () = msg_send![self, setFrameSize: size];
                    *range = NSRange { location: 1, length: count };
                }
                true
            }

            #[unsafe(method(rectForPage:))]
            fn rect_for_page(&self, page: isize) -> NSRect {
                self.page(page)
            }

            #[unsafe(method(locationOfPrintRect:))]
            fn location_of_print_rect(&self, _rect: NSRect) -> NSPoint {
                NSPoint::new(0.0, 0.0)
            }

            #[unsafe(method(drawRect:))]
            fn draw_rect(&self, dirty: NSRect) {
                let paper = self.paper();
                // SAFETY: PDFKit and AppKit calls with their documented signatures, inside drawRect:.
                unsafe {
                    let graphics: *mut AnyObject = msg_send![class!(NSGraphicsContext), currentContext];
                    if graphics.is_null() {
                        return;
                    }
                    let context: *mut CgContext = msg_send![graphics, CGContext];
                    for number in 1..=self.ivars().count {
                        let place = self.page(number as isize);
                        if place.origin.y >= dirty.origin.y + dirty.size.height || place.origin.y + paper.height <= dirty.origin.y {
                            continue;
                        }
                        let page: *mut AnyObject = msg_send![&*self.ivars().document, pageAtIndex: number - 1];
                        if page.is_null() {
                            continue;
                        }
                        let bounds: NSRect = msg_send![page, boundsForBox: 0_isize];
                        let scale = (paper.width / bounds.size.width).min(paper.height / bounds.size.height).min(1.0);
                        let transform: *mut AnyObject = msg_send![class!(NSAffineTransform), transform];
                        let x = (paper.width - bounds.size.width * scale) / 2.0;
                        let y = place.origin.y + (paper.height - bounds.size.height * scale) / 2.0;
                        let _: () = msg_send![graphics, saveGraphicsState];
                        let _: () = msg_send![transform, translateXBy: x, yBy: y];
                        let _: () = msg_send![transform, scaleBy: scale];
                        let _: () = msg_send![transform, concat];
                        let _: () = msg_send![page, drawWithBox: 0_isize, toContext: context];
                        let _: () = msg_send![graphics, restoreGraphicsState];
                    }
                }
            }
        }
    );

    impl PagesView {
        fn new(marker: MainThreadMarker, document: Retained<AnyObject>) -> Retained<Self> {
            // SAFETY: pageCount is a plain getter; initWithFrame: is NSView's initializer.
            unsafe {
                let count: usize = msg_send![&*document, pageCount];
                let this = Self::alloc(marker).set_ivars(Pages { document, count });
                msg_send![super(this), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(595.0, 842.0))]
            }
        }

        /// Where a page is in the view: the first at the top.
        fn page(&self, number: isize) -> NSRect {
            let paper = self.paper();
            NSRect::new(NSPoint::new(0.0, (self.ivars().count as isize - number) as f64 * paper.height), paper)
        }

        fn paper(&self) -> NSSize {
            // SAFETY: plain getters; without a print operation the view's own size stands in.
            unsafe {
                let operation: *mut AnyObject = msg_send![class!(NSPrintOperation), currentOperation];
                if operation.is_null() {
                    let frame: NSRect = msg_send![self, frame];
                    return frame.size;
                }
                let info: *mut AnyObject = msg_send![operation, printInfo];
                msg_send![info, paperSize]
            }
        }
    }

    /// The paper the person prints on, read on the window's thread.
    pub fn before() -> Paper {
        // SAFETY: the shared print info always exists; paperSize is a plain getter.
        let size: NSSize = unsafe {
            let info: *mut AnyObject = msg_send![class!(NSPrintInfo), sharedPrintInfo];
            msg_send![info, paperSize]
        };
        if size.width > 100.0 && size.height > 100.0 { Paper { width: size.width as f32, height: size.height as f32 } } else { LETTER }
    }

    pub fn run(job: &Job, _to: &To, paper: Paper) -> Result<Outcome, String> {
        let (data, pages) = job.pdf(paper, DPI)?;
        Ok(Outcome::Pdf { data, pages })
    }

    /// The Mac's print panel, as a sheet on the front window (on the window's thread), or the same print operation
    /// saving to a file without the panel.
    pub fn show_panel(data: &[u8], title: &str, to: &To) -> Result<(), String> {
        let marker = MainThreadMarker::new().ok_or("not on the main thread")?;
        let nsdata = objc2_foundation::NSData::with_bytes(data);
        // SAFETY: AppKit and PDFKit calls with their documented signatures on the main thread; every object is
        // checked for null before use, and the print operation keeps what it prints.
        unsafe {
            let document: *mut AnyObject = msg_send![class!(PDFDocument), alloc];
            let document: *mut AnyObject = msg_send![document, initWithData: &*nsdata];
            let document = Retained::from_raw(document).ok_or("the pages couldn't be read")?;
            let shared: *mut AnyObject = msg_send![class!(NSPrintInfo), sharedPrintInfo];
            let info: *mut AnyObject = msg_send![shared, copy];
            let info = Retained::from_raw(info).ok_or("no print settings")?;
            for margin in [objc2::sel!(setLeftMargin:), objc2::sel!(setRightMargin:), objc2::sel!(setTopMargin:), objc2::sel!(setBottomMargin:)] {
                let send: unsafe extern "C-unwind" fn(*const AnyObject, objc2::runtime::Sel, f64) = std::mem::transmute(objc2::ffi::objc_msgSend as *const ());
                send(&*info, margin, 0.0);
            }
            if let To::File(path) = to {
                let path = NSString::from_str(&path.to_string_lossy());
                let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: &*path];
                let save = NSString::from_str("NSPrintSaveJob");
                let _: () = msg_send![&*info, setJobDisposition: &*save];
                let dictionary: *mut AnyObject = msg_send![&*info, dictionary];
                let key = NSString::from_str("NSJobSavingURL");
                let _: () = msg_send![dictionary, setObject: url, forKey: &*key];
            }
            for center in [objc2::sel!(setHorizontallyCentered:), objc2::sel!(setVerticallyCentered:)] {
                let send: unsafe extern "C-unwind" fn(*const AnyObject, objc2::runtime::Sel, bool) = std::mem::transmute(objc2::ffi::objc_msgSend as *const ());
                send(&*info, center, false);
            }
            // Drawn by a view of the app's own: PDFKit's operation centers the page in the printer's printable area,
            // which is lower at the top than at the bottom on many printers, so the page came out too high.
            let pages = PagesView::new(marker, document);
            let operation: *mut AnyObject = msg_send![class!(NSPrintOperation), printOperationWithView: &*pages, printInfo: &*info];
            if operation.is_null() {
                return Err("macOS couldn't prepare the pages".into());
            }
            let name = NSString::from_str(title);
            let _: () = msg_send![operation, setJobTitle: &*name];
            if matches!(to, To::File(_)) {
                let _: () = msg_send![operation, setShowsPrintPanel: false];
                let _: () = msg_send![operation, setShowsProgressPanel: false];
                let ok: bool = msg_send![operation, runOperation];
                return if ok { Ok(()) } else { Err("macOS couldn't print the pages".into()) };
            }
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let window: *mut AnyObject = msg_send![app, mainWindow];
            if window.is_null() {
                let _: bool = msg_send![operation, runOperation];
            } else {
                let none: *mut AnyObject = std::ptr::null_mut();
                let nothing: *mut std::ffi::c_void = std::ptr::null_mut();
                let _: () = msg_send![operation, runOperationModalForWindow: window, delegate: none, didRunSelector: Option::<objc2::runtime::Sel>::None, contextInfo: nothing];
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    pub fn before() {}

    fn paper() -> Paper {
        let locale = ["LC_ALL", "LC_PAPER", "LANG"].into_iter().find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
        Paper::for_locale(&locale.unwrap_or_default())
    }

    pub fn run(job: &Job, to: &To, _here: ()) -> Result<Outcome, String> {
        let (data, pages) = job.pdf(paper(), DPI)?;
        match to {
            To::File(path) => {
                std::fs::write(path, &data).map_err(|e| e.to_string())?;
                Ok(Outcome::Done { pages })
            }
            To::Panel => Ok(if portal(&data, job.title()).map_err(|e| format!("The desktop's print service said: {e}"))? { Outcome::Done { pages } } else { Outcome::Canceled }),
        }
    }

    /// Hands the PDF to the desktop's print panel (the xdg print portal); false when the person canceled.
    fn portal(data: &[u8], title: &str) -> Result<bool, Box<dyn std::error::Error>> {
        use std::io::Write;
        use std::os::fd::AsFd;
        // In the private data folder and unlinked at once: what a terminal showed can hold secrets.
        let path = ht_core::paths::data_dir().join(format!("print-{}.pdf", ht_core::ssh::random_hex(8)));
        let mut file = ht_core::paths::create_private_file(&path)?;
        file.write_all(data)?;
        drop(file);
        let file = std::fs::File::open(&path)?;
        std::fs::remove_file(&path)?;
        let connection = zbus::blocking::Connection::session()?;
        let token = format!("herbs{}", ht_core::ssh::random_hex(8));
        let sender = connection.unique_name().ok_or("no session bus name")?.trim_start_matches(':').replace('.', "_");
        let handle = OwnedObjectPath::try_from(format!("/org/freedesktop/portal/desktop/request/{sender}/{token}"))?;
        let request = zbus::blocking::Proxy::new(&connection, "org.freedesktop.portal.Desktop", handle, "org.freedesktop.portal.Request")?;
        let mut answers = request.receive_signal("Response")?;
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("handle_token", Value::from(token.as_str()));
        options.insert("modal", Value::from(true));
        connection.call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Print"),
            "Print",
            &("", title, zbus::zvariant::Fd::from(file.as_fd()), options),
        )?;
        let answer = answers.next().ok_or("no answer")?;
        let (code, _): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
        match code {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err("the pages couldn't be printed".into()),
        }
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HDC, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX,
        PHYSICALOFFSETY, PHYSICALWIDTH, SRCCOPY, StretchDIBits,
    };
    use windows_sys::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
    use windows_sys::Win32::UI::Controls::Dialogs::{CommDlgExtendedError, PD_NOPAGENUMS, PD_NOSELECTION, PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    /// The window the print panel belongs to, read on the window's thread.
    pub fn before() -> isize {
        // SAFETY: takes nothing and only answers this thread's active window, or null.
        unsafe { GetActiveWindow() as isize }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn run(job: &Job, to: &To, owner: isize) -> Result<Outcome, String> {
        let (printer, output) = match to {
            To::File(path) => {
                let name = wide("Microsoft Print to PDF");
                // SAFETY: a printer opened by name; the handle is checked below and deleted after printing.
                let printer = unsafe { CreateDCW(std::ptr::null(), name.as_ptr(), std::ptr::null(), std::ptr::null()) };
                (printer, Some(wide(&path.to_string_lossy())))
            }
            To::Panel => {
                // SAFETY: a zeroed PRINTDLGW with its size set is what PrintDlgW documents; the owner is this app's
                // own window or null.
                let mut panel: PRINTDLGW = unsafe { std::mem::zeroed() };
                panel.lStructSize = std::mem::size_of::<PRINTDLGW>() as u32;
                panel.hwndOwner = owner as _;
                panel.Flags = PD_RETURNDC | PD_NOSELECTION | PD_NOPAGENUMS | PD_USEDEVMODECOPIESANDCOLLATE;
                panel.nCopies = 1;
                // SAFETY: as above.
                if unsafe { PrintDlgW(&mut panel) } == 0 {
                    // SAFETY: only reads the last common dialog's error.
                    let code = unsafe { CommDlgExtendedError() };
                    return if code == 0 { Ok(Outcome::Canceled) } else { Err(format!("Windows' print panel couldn't open (error {code}).")) };
                }
                (panel.hDC, None)
            }
        };
        if printer.is_null() {
            return Err("The printer couldn't be opened.".into());
        }
        let result = print(job, printer, output.as_deref());
        // SAFETY: the device opened above, used no more.
        unsafe { DeleteDC(printer) };
        result.map(|pages| Outcome::Done { pages })
    }

    /// Draws the pages on the printer, each stretched over the whole sheet.
    fn print(job: &Job, printer: HDC, output: Option<&[u16]>) -> Result<usize, String> {
        // SAFETY: only reads the printer's measures.
        let caps = |index: u32| unsafe { GetDeviceCaps(printer, index as i32) };
        let (dpi_x, dpi_y) = (caps(LOGPIXELSX).max(1) as f32, caps(LOGPIXELSY).max(1) as f32);
        let (sheet_w, sheet_h) = (caps(PHYSICALWIDTH), caps(PHYSICALHEIGHT));
        let paper = Paper { width: sheet_w as f32 / dpi_x * 72.0, height: sheet_h as f32 / dpi_y * 72.0 };
        let name = wide(job.title());
        let document = DOCINFOW {
            cbSize: std::mem::size_of::<DOCINFOW>() as i32,
            lpszDocName: name.as_ptr(),
            lpszOutput: output.map_or(std::ptr::null(), |o| o.as_ptr()),
            lpszDatatype: std::ptr::null(),
            fwType: 0,
        };
        // SAFETY: the document's strings outlive the call.
        if unsafe { StartDocW(printer, &document) } <= 0 {
            return Err("The printer didn't accept the document.".into());
        }
        let result = job.pages(paper, dpi_x.min(300.0), |_, _, image| {
            let [width, height] = image.resolution();
            let stride = (width * 3).div_ceil(4) * 4;
            let mut bits = vec![0u8; stride * height];
            for (y, row) in image.pixels().chunks_exact(width).enumerate() {
                for (x, p) in row.iter().enumerate() {
                    bits[y * stride + x * 3..y * stride + x * 3 + 3].copy_from_slice(&[p.b(), p.g(), p.r()]);
                }
            }
            // SAFETY: BITMAPINFO is plain data.
            let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative: the rows go from the top down.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB,
                ..info.bmiHeader
            };
            // SAFETY: the bits match the header, and the page is started and ended around the one drawing call.
            let ok = unsafe {
                StartPage(printer) > 0
                    && StretchDIBits(
                        printer,
                        -caps(PHYSICALOFFSETX),
                        -caps(PHYSICALOFFSETY),
                        sheet_w,
                        sheet_h,
                        0,
                        0,
                        width as i32,
                        height as i32,
                        bits.as_ptr().cast(),
                        &info,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    ) != 0
                    && EndPage(printer) > 0
            };
            if ok { Ok(()) } else { Err("The printer stopped taking pages.".into()) }
        });
        // SAFETY: ends the document started above, or drops it.
        unsafe {
            if result.is_ok() {
                EndDoc(printer);
            } else {
                AbortDoc(printer);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(rows: usize, columns: usize) -> Job {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let look = Look {
            palette: Palette::basic(false),
            font_size: TEXT,
            font_family: egui::FontFamily::Monospace,
            cursor_shape: alacritty_terminal::vte::ansi::CursorShape::Block,
            cursor_blink: false,
            background_opacity: 1.0,
            option_as_meta: false,
        };
        let cell = |column: usize| (column, 'M', Color32::BLACK, Color32::WHITE, Flags::empty(), false);
        Job { rows: (0..rows).map(|_| (0..columns).map(cell).collect()).collect(), columns, title: "Terminal 1".into(), look, fonts: ctx.fonts(|f| f.definitions().clone()) }
    }

    /// The dark pixels' bounds: left, top, right, bottom.
    fn ink(image: &ColorImage) -> [usize; 4] {
        let mut b = [usize::MAX, usize::MAX, 0, 0];
        for (i, _) in image.pixels().iter().enumerate().filter(|(_, p)| p.r() < 128) {
            let (x, y) = (i % image.resolution()[0], i / image.resolution()[0]);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
        b
    }

    /// One printed row, 4 times 72 dpi, with its height in pixels.
    fn printed(cells: Vec<Cell>) -> (ColorImage, f32) {
        let mut one = job(1, 10);
        one.rows = vec![cells];
        let mut out = None;
        one.pages(LETTER, 288.0, |_, _, image| {
            // Without the footer.
            let rows = image.resolution()[1] / 2;
            out = Some(ColorImage::new([image.resolution()[0], rows], image.pixels()[..image.resolution()[0] * rows].to_vec()));
            Ok(())
        })
        .unwrap();
        (out.unwrap(), TEXT * 4.0)
    }

    #[test]
    fn italic_text_leans_and_upright_text_doesnt() {
        for (flags, leans) in [(Flags::empty(), false), (Flags::ITALIC, true), (Flags::BOLD_ITALIC, true)] {
            let (image, _) = printed(vec![(0, 'H', Color32::BLACK, Color32::WHITE, flags, false)]);
            let [_, top, _, bottom] = ink(&image);
            let left = |y: usize| (0..image.resolution()[0]).find(|x| image.pixels()[y * image.resolution()[0] + x].r() < 128).unwrap();
            let lean = left(top + 1) as i64 - left(bottom - 1) as i64;
            assert_eq!(lean >= 4, leans, "{flags:?} leans by {lean} pixels");
        }
    }

    #[test]
    fn wide_characters_stand_on_the_line_of_the_letters_beside_them() {
        let at = |ch: char, flags: Flags| {
            let (image, size) = printed(vec![(0, ch, Color32::BLACK, Color32::WHITE, flags, false)]);
            (ink(&image), size)
        };
        let ([_, _, _, foot], size) = at('H', Flags::empty());
        let ([_, top, _, bottom], _) = at('\u{5b57}', Flags::WIDE_CHAR);
        // The character 字 reaches a little under the letters' line, and no higher than the row (its margin is 36 points).
        let under = bottom as f32 - foot as f32;
        assert!((0.0..0.3 * size).contains(&under), "字 ends {under} pixels under the letters' line");
        assert!(top >= (MARGIN * 4.0) as usize, "字 starts at {top}, over its row");
    }

    #[test]
    fn every_row_is_printed_inside_the_margins_however_wide() {
        // 200 columns don't fit at 9 points: the text shrinks instead of running off the paper.
        let mut seen = 0;
        let pages = job(200, 200)
            .pages(LETTER, 72.0, |page, total, image| {
                assert_eq!(image.resolution(), [612, 792]);
                let [left, top, right, _] = ink(&image);
                assert!(left >= 34 && right <= 612 - 34 && top >= 34, "page {page}: ink at {left}–{right} from {top}");
                seen += 1;
                assert!(page < total);
                Ok(())
            })
            .unwrap();
        assert_eq!(seen, pages);
        assert!(pages > 1, "200 rows take more than one page");
    }

    #[test]
    fn a_pdf_names_every_page_and_where_its_objects_start() {
        let (pdf, pages) = job(150, 40).pdf(A4, 72.0).unwrap();
        let text = String::from_utf8_lossy(&pdf).into_owned();
        assert!(text.starts_with("%PDF-1.5"));
        assert!(text.contains(&format!("/Count {pages} ")) && pages > 1);
        let table = String::from_utf8_lossy(&pdf[..]).rfind("startxref").map(|i| text[i + 10..].lines().next().unwrap().parse::<usize>().unwrap()).unwrap();
        assert!(pdf[table..].starts_with(b"xref\n"));
        let entries: Vec<usize> = String::from_utf8_lossy(&pdf[table..]).lines().skip(3).take_while(|l| l.ends_with("n ") || l.ends_with('n')).map(|l| l[..10].parse().unwrap()).collect();
        for (i, offset) in entries.iter().enumerate() {
            assert!(pdf[*offset..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "object {} isn't where the table says", i + 1);
        }
    }

    #[test]
    fn paper_and_pale_colors_follow_the_place_and_the_paper() {
        assert_eq!(Paper::for_locale("es_MX.UTF-8"), LETTER);
        assert_eq!(Paper::for_locale("en_US"), LETTER);
        assert_eq!(Paper::for_locale("es_ES.UTF-8"), A4);
        assert_eq!(Paper::for_locale(""), A4);
        assert!(pale(Color32::WHITE) && pale(Color32::from_rgb(229, 229, 0)) && !pale(Color32::from_rgb(153, 0, 0)));
    }
}
