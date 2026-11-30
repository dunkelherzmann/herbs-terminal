//! The title row: the main window's toolbar is its title bar on every system, as on the Mac. On Windows the window
//! keeps Windows' own frame (its shadow, rounded corners, resize edges and snapping) without the separate caption,
//! and the toolbar draws Windows' minimize, maximize and close buttons at its right end. On Linux every window is
//! drawn without the system's frame: the toolbar (or, in the smaller windows, a title band) draws GNOME's round
//! window buttons where GNOME's button layout puts them, moves the window and resizes it from its edges.

use egui::{Color32, FontFamily, FontId, Rect, Sense, Stroke, Vec2, pos2, vec2};

use crate::theme::Chrome;

/// The width of one caption button, as Windows 11 draws them.
pub const BUTTON_WIDTH: f32 = 46.0;

/// The room one GNOME window button takes: a 24-point circle and the 6 points between buttons.
pub const GNOME_BUTTON: f32 = 30.0;

/// A window button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

/// The window buttons at each end of a title row, in order from left to right.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub left: Vec<WindowButton>,
    pub right: Vec<WindowButton>,
}

/// GNOME's button layout (`org.gnome.desktop.wm.preferences button-layout`, such as "appmenu:minimize,maximize,close"):
/// the buttons before the colon go at the left end, the rest at the right. Names other than the three buttons
/// (appmenu, icon, spacer) take no room here.
pub fn parse_layout(text: &str) -> Layout {
    let side = |part: &str| {
        part.split(',')
            .filter_map(|name| match name.trim() {
                "minimize" => Some(WindowButton::Minimize),
                "maximize" => Some(WindowButton::Maximize),
                "close" => Some(WindowButton::Close),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let text = text.trim().trim_matches('\'');
    let (left, right) = text.split_once(':').unwrap_or(("", text));
    Layout { left: side(left), right: side(right) }
}

/// The buttons this system shows: GNOME's own layout on Linux (asked once, through the desktop's settings portal,
/// which also answers inside the Flatpak), Windows' three at the right, none on the Mac (macOS draws its own).
pub fn layout() -> &'static Layout {
    static LAYOUT: std::sync::OnceLock<Layout> = std::sync::OnceLock::new();
    LAYOUT.get_or_init(|| {
        if cfg!(windows) {
            Layout { left: vec![], right: vec![WindowButton::Minimize, WindowButton::Maximize, WindowButton::Close] }
        } else if cfg!(target_os = "macos") {
            Layout::default()
        } else {
            // GNOME's default when the setting can't be read.
            parse_layout(&gnome_button_layout().unwrap_or_else(|| "appmenu:close".into()))
        }
    })
}

#[cfg(target_os = "linux")]
fn gnome_button_layout() -> Option<String> {
    let connection = zbus::blocking::Connection::session().ok()?;
    let reply = connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.gnome.desktop.wm.preferences", "button-layout"),
        )
        .ok()?;
    let value: zbus::zvariant::OwnedValue = reply.body().deserialize().ok()?;
    String::try_from(value).ok()
}

#[cfg(not(target_os = "linux"))]
fn gnome_button_layout() -> Option<String> {
    None
}

/// Whether this system's windows are drawn without the system's frame, their title rows drawn by the app.
pub const OWN_FRAME: bool = cfg!(all(unix, not(target_os = "macos")));

/// The room the window buttons take at the right end of the toolbar (none on the Mac, whose controls are at the
/// left and drawn by macOS).
pub fn reserved_width() -> f32 {
    if cfg!(windows) {
        3.0 * BUTTON_WIDTH
    } else if OWN_FRAME {
        side_width(&layout().right)
    } else {
        0.0
    }
}

/// The room GNOME's window buttons take at the left end of the toolbar, when the layout puts any there.
pub fn reserved_left() -> f32 {
    if OWN_FRAME { side_width(&layout().left) } else { 0.0 }
}

fn side_width(buttons: &[WindowButton]) -> f32 {
    if buttons.is_empty() { 0.0 } else { buttons.len() as f32 * GNOME_BUTTON + 4.0 }
}

/// Where the toolbar's left group starts: after the Mac's traffic lights, or GNOME's buttons when they're on the left.
pub fn toolbar_left() -> f32 {
    if cfg!(target_os = "macos") { 82.0 } else { 10.0 + reserved_left() }
}

/// The narrowest a main window may be: both toolbar groups, ☰, the window buttons, and a little room for the title
/// between them, so the groups never overlap. Matches the layout in `window.rs` `toolbar`.
pub fn min_window_width() -> f32 {
    let left_group = 3.0 * 34.0;
    let right_group = 6.0 * 34.0 + 22.0 + 10.0;
    toolbar_left() + left_group + 10.0 + 40.0 + 10.0 + right_group + reserved_width()
}

/// How much taller the window's inside is than the size asked for, in points: Windows sizes a window as if it had
/// its caption and top border, which the toolbar's row takes over. Sizes asked for a main window subtract it.
pub fn caption_allowance() -> f32 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYFRAME};
        // At 96 DPI one pixel is one point.
        // SAFETY: plain system metrics.
        unsafe { (GetSystemMetricsForDpi(SM_CYCAPTION, 96) + GetSystemMetricsForDpi(SM_CYFRAME, 96) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, 96)) as f32 }
    }
    #[cfg(not(windows))]
    {
        0.0
    }
}

/// The window buttons in `row`: Windows' minimize, maximize (or restore) and close at its right end, the full height
/// of the row; GNOME's round buttons at the ends its layout names. Nothing on the Mac.
pub fn caption_buttons(ui: &mut egui::Ui, ctx: &egui::Context, viewport: egui::ViewportId, row: Rect, chrome: &Chrome) {
    if OWN_FRAME {
        gnome_buttons(ui, ctx, viewport, row, chrome, true);
        return;
    }
    if !cfg!(windows) {
        return;
    }
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let buttons: [(&str, &str, egui::ViewportCommand); 3] = [
        ("\u{E921}", "Minimize", egui::ViewportCommand::Minimized(true)),
        if maximized {
            ("\u{E923}", "Restore Down", egui::ViewportCommand::Maximized(false))
        } else {
            ("\u{E922}", "Maximize", egui::ViewportCommand::Maximized(true))
        },
        ("\u{E8BB}", "Close", egui::ViewportCommand::Close),
    ];
    for (i, (glyph, name, command)) in buttons.into_iter().enumerate() {
        let left = row.right() - (3 - i) as f32 * BUTTON_WIDTH;
        let rect = Rect::from_min_size(pos2(left, row.top()), Vec2::new(BUTTON_WIDTH, row.height()));
        let response = ui.interact(rect, egui::Id::unique(("caption", viewport, i)), Sense::click());
        crate::widgets::describe(ui, &response, name);
        let response = response.on_hover_text(name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        crate::widgets::identify(ui, &response, ["window.minimize", "window.maximize", "window.close"][i]);
        let close = i == 2;
        let pressed = response.is_pointer_button_down_on();
        let (fill, color) = match (response.hovered(), close) {
            (true, true) => (if pressed { Color32::from_rgb(0xC8, 0x40, 0x31) } else { Color32::from_rgb(0xC4, 0x2B, 0x1C) }, Color32::WHITE),
            (true, false) => (if pressed { chrome.button_hover.gamma_multiply(0.7) } else { chrome.button_hover }, chrome.text),
            _ => (Color32::TRANSPARENT, chrome.text),
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, FontId::new(10.0, FontFamily::Name(GLYPHS.into())), color);
        if response.clicked() {
            ctx.send_viewport_cmd_to(viewport, command);
        }
    }
}

/// GNOME's window buttons in `row`, as libadwaita draws them: a faint 24-point circle that darkens under the pointer,
/// with a thin symbolic glyph. A window that can't be resized (`resizable` false) shows only Close.
fn gnome_buttons(ui: &mut egui::Ui, ctx: &egui::Context, viewport: egui::ViewportId, row: Rect, chrome: &Chrome, resizable: bool) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let keep = |b: &&WindowButton| resizable || **b == WindowButton::Close;
    let layout = layout();
    let left: Vec<WindowButton> = layout.left.iter().filter(keep).copied().collect();
    let right: Vec<WindowButton> = layout.right.iter().filter(keep).copied().collect();
    let centre_y = row.center().y;
    let place = |button: WindowButton, x: f32, i: usize| {
        let circle = Rect::from_center_size(pos2(x, centre_y), Vec2::splat(24.0));
        let name = match button {
            WindowButton::Minimize => "Minimize",
            WindowButton::Maximize if maximized => "Restore",
            WindowButton::Maximize => "Maximize",
            WindowButton::Close => "Close",
        };
        let response = ui.interact(circle.expand(3.0), egui::Id::unique(("window-button", viewport, i)), Sense::click());
        crate::widgets::describe(ui, &response, name);
        let response = response.on_hover_text(name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let id = match button {
            WindowButton::Minimize => "window.minimize",
            WindowButton::Maximize => "window.maximize",
            WindowButton::Close => "window.close",
        };
        crate::widgets::identify(ui, &response, id);
        let ink = if chrome.dark { Color32::WHITE } else { Color32::from_black_alpha(204) };
        let alpha = if response.is_pointer_button_down_on() { 0.30 } else if response.hovered() { 0.15 } else { 0.10 };
        let base = if chrome.dark { Color32::WHITE } else { Color32::BLACK };
        ui.painter().circle_filled(circle.center(), 12.0, base.gamma_multiply(alpha));
        let stroke = Stroke::new(1.5, ink);
        let c = circle.center();
        match button {
            WindowButton::Close => {
                ui.painter().line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], stroke);
                ui.painter().line_segment([c + vec2(4.0, -4.0), c + vec2(-4.0, 4.0)], stroke);
            }
            WindowButton::Minimize => {
                ui.painter().line_segment([c + vec2(-4.0, 3.5), c + vec2(4.0, 3.5)], stroke);
            }
            WindowButton::Maximize if maximized => {
                ui.painter().rect_stroke(Rect::from_min_size(c + vec2(-4.0, -2.0), Vec2::splat(6.0)), 1.0, stroke, egui::StrokeKind::Middle);
                ui.painter().line_segment([c + vec2(-2.0, -4.0), c + vec2(4.0, -4.0)], stroke);
                ui.painter().line_segment([c + vec2(4.0, -4.0), c + vec2(4.0, 2.0)], stroke);
            }
            WindowButton::Maximize => {
                ui.painter().rect_stroke(Rect::from_center_size(c, Vec2::splat(8.0)), 1.0, stroke, egui::StrokeKind::Middle);
            }
        }
        if response.clicked() {
            let command = match button {
                WindowButton::Minimize => egui::ViewportCommand::Minimized(true),
                WindowButton::Maximize => egui::ViewportCommand::Maximized(!maximized),
                WindowButton::Close => egui::ViewportCommand::Close,
            };
            ctx.send_viewport_cmd_to(viewport, command);
        }
    };
    for (i, button) in left.iter().enumerate() {
        place(*button, row.left() + 4.0 + 15.0 + i as f32 * GNOME_BUTTON, i);
    }
    for (i, button) in right.iter().enumerate() {
        let from_right = right.len() - i;
        place(*button, row.right() - 4.0 - 15.0 - (from_right - 1) as f32 * GNOME_BUTTON, 10 + i);
    }
}

/// How far in from a window's edge the pointer resizes it, where the app draws the window's frame.
const RESIZE_EDGE: f32 = 5.0;

/// Where the app draws the window's frame (Linux): resizes a resizable window from its edges and corners, and
/// draws a hairline round it so it stands apart from the windows behind. Call it at the end of the window's
/// drawing, so the edges sit above its contents. Nothing on the Mac and Windows, whose frames do this.
pub fn frame_edges(ctx: &egui::Context, viewport: egui::ViewportId, resizable: bool, chrome: &Chrome) {
    if !OWN_FRAME {
        return;
    }
    let (maximized, fullscreen) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
    let screen = ctx.content_rect();
    if !maximized && !fullscreen {
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique(("window-outline", viewport))));
        painter.rect_stroke(screen, 0.0, Stroke::new(1.0, chrome.separator), egui::StrokeKind::Inside);
    }
    if !resizable || maximized || fullscreen {
        return;
    }
    use egui::ResizeDirection as D;
    let e = RESIZE_EDGE;
    let (l, r, t, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    let corner = 12.0;
    let edges = [
        (D::NorthWest, Rect::from_min_max(pos2(l, t), pos2(l + corner, t + e)), egui::CursorIcon::ResizeNorthWest),
        (D::NorthWest, Rect::from_min_max(pos2(l, t), pos2(l + e, t + corner)), egui::CursorIcon::ResizeNorthWest),
        (D::NorthEast, Rect::from_min_max(pos2(r - corner, t), pos2(r, t + e)), egui::CursorIcon::ResizeNorthEast),
        (D::NorthEast, Rect::from_min_max(pos2(r - e, t), pos2(r, t + corner)), egui::CursorIcon::ResizeNorthEast),
        (D::SouthWest, Rect::from_min_max(pos2(l, b - e), pos2(l + corner, b)), egui::CursorIcon::ResizeSouthWest),
        (D::SouthWest, Rect::from_min_max(pos2(l, b - corner), pos2(l + e, b)), egui::CursorIcon::ResizeSouthWest),
        (D::SouthEast, Rect::from_min_max(pos2(r - corner, b - e), pos2(r, b)), egui::CursorIcon::ResizeSouthEast),
        (D::SouthEast, Rect::from_min_max(pos2(r - e, b - corner), pos2(r, b)), egui::CursorIcon::ResizeSouthEast),
        (D::North, Rect::from_min_max(pos2(l + corner, t), pos2(r - corner, t + e)), egui::CursorIcon::ResizeNorth),
        (D::South, Rect::from_min_max(pos2(l + corner, b - e), pos2(r - corner, b)), egui::CursorIcon::ResizeSouth),
        (D::West, Rect::from_min_max(pos2(l, t + corner), pos2(l + e, b - corner)), egui::CursorIcon::ResizeWest),
        (D::East, Rect::from_min_max(pos2(r - e, t + corner), pos2(r, b - corner)), egui::CursorIcon::ResizeEast),
    ];
    for (i, (direction, rect, cursor)) in edges.into_iter().enumerate() {
        let area = egui::Area::new(egui::Id::unique(("resize-edge", viewport, i)))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .interactable(true)
            .show(ctx, |ui| ui.allocate_exact_size(rect.size(), Sense::DRAG).1);
        let response = area.inner.on_hover_cursor(cursor);
        if response.drag_started() {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::BeginResize(direction));
        }
    }
}

/// The height of the title band the app draws at the top of its smaller windows where it draws their frame.
pub const BAND_HEIGHT: f32 = 32.0;

/// The title band of a smaller window (Settings, Get Info, Manage Logins, Manage Snippets) where the app draws the
/// window's frame (Linux): the title centred, GNOME's window buttons, and a band that moves the window. Answers the
/// room below it; elsewhere it draws nothing and answers the whole window.
pub fn title_band(ui: &mut egui::Ui, title: Option<&str>, resizable: bool, chrome: &Chrome) -> Rect {
    let full = ui.max_rect();
    if !OWN_FRAME {
        return full;
    }
    let band = Rect::from_min_size(full.min, vec2(full.width(), BAND_HEIGHT));
    let ctx = ui.ctx().clone();
    let viewport = ctx.viewport_id();
    let drag = ui.interact(band, egui::Id::unique(("title-band", viewport)), Sense::CLICK | Sense::DRAG);
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if resizable && drag.double_clicked() {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    // Without a title, the window draws its own band and title (Settings).
    if let Some(title) = title {
        ui.painter().rect_filled(band, 0.0, chrome.header);
        ui.painter().hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, chrome.bar_border));
        ui.painter().text(band.center(), egui::Align2::CENTER_CENTER, title, FontId::new(13.0, FontFamily::Name(crate::fonts::UI_TITLE.into())), chrome.text);
    }
    gnome_buttons(ui, &ctx, viewport, band, chrome, resizable);
    Rect::from_min_max(pos2(full.left(), band.bottom()), full.max)
}

/// `title_band` as a panel across the top of a window whose contents fill the rest with panels (Manage Logins,
/// Manage Snippets). Nothing where the system draws the frame.
pub fn band_panel(ui: &mut egui::Ui, title: &str, resizable: bool, chrome: &Chrome) {
    if !OWN_FRAME {
        return;
    }
    egui::Panel::top(egui::Id::unique(("title-band-panel", ui.ctx().viewport_id())))
        .exact_size(BAND_HEIGHT)
        .show_separator_line(false)
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            title_band(ui, Some(title), resizable, chrome);
        });
}

/// How much taller a smaller window is for its title band where the app draws the frame.
pub fn band_allowance() -> f32 {
    if OWN_FRAME { BAND_HEIGHT } else { 0.0 }
}

/// The font family holding Windows' caption glyphs (Segoe Fluent Icons, or Segoe MDL2 Assets on Windows 10).
pub const GLYPHS: &str = "caption";

/// Takes the caption off every main window of this thread that still has one (they're titled "Herb's Terminal";
/// Settings, Get Info and the other small windows keep theirs). Cheap enough to run every frame.
#[cfg(windows)]
pub fn adopt_main_windows() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GWLP_WNDPROC, GetWindowTextW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SetWindowLongPtrW, SetWindowPos,
    };
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> windows_sys::core::BOOL {
        if ADOPTED.lock().iter().any(|(h, _)| *h == hwnd as usize) {
            return 1;
        }
        let mut text = [0u16; 64];
        // SAFETY: a window of this thread, and a buffer of the length given.
        let len = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
        if String::from_utf16_lossy(&text[..len.max(0) as usize]) != "Herb's Terminal" {
            return 1;
        }
        // SAFETY: our procedure passes every message it doesn't handle on to the window's own, kept here first.
        unsafe {
            let mut adopted = ADOPTED.lock();
            let own = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, frame_proc as *const () as isize);
            adopted.push((hwnd as usize, own));
            drop(adopted);
            // Lays the window out again without its caption.
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        1
    }
    // SAFETY: walks this thread's own windows with the callback above.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), 0) };
}

/// The main windows already without a caption, each with the window procedure it had before.
#[cfg(windows)]
static ADOPTED: parking_lot::Mutex<Vec<(usize, isize)>> = parking_lot::Mutex::new(Vec::new());

#[cfg(not(windows))]
pub fn adopt_main_windows() {}

/// The frame without the caption: the client area reaches the top of the window, the top edge still resizes it,
/// and a maximized window keeps its row on screen.
#[cfg(windows)]
unsafe extern "system" fn frame_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, GetWindowRect, HTCLIENT, HTTOP, IsZoomed, NCCALCSIZE_PARAMS, SM_CXPADDEDBORDER, SM_CYFRAME, WM_NCCALCSIZE,
        WM_NCDESTROY, WM_NCHITTEST, WNDPROC,
    };
    let own = ADOPTED.lock().iter().find(|(h, _)| *h == hwnd as usize).map(|(_, p)| *p).unwrap_or(0);
    // SAFETY: `own` is the window procedure Windows gave back when ours replaced it.
    let own: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(own) };
    let next = |hwnd, message, wparam, lparam| unsafe { CallWindowProcW(own, hwnd, message, wparam, lparam) };
    // SAFETY: Windows calls this with a live window of ours and the message's own arguments.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let frame = || GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        match message {
            WM_NCCALCSIZE if wparam != 0 => {
                let params = lparam as *mut NCCALCSIZE_PARAMS;
                let top = (*params).rgrc[0].top;
                let result = next(hwnd, message, wparam, lparam);
                // Windows took the caption and the top border; give the client area the top back. Maximized, the
                // window reaches past the screen by the frame's width, so the client area starts that far down.
                (*params).rgrc[0].top = if IsZoomed(hwnd) != 0 { top + frame() } else { top };
                result
            }
            WM_NCHITTEST => {
                let hit = next(hwnd, message, wparam, lparam);
                if hit as u32 != HTCLIENT || IsZoomed(hwnd) != 0 {
                    return hit;
                }
                let y = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
                let mut window = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(hwnd, &mut window);
                // The resize edge: as thin as Windows' own, so the buttons under it stay easy to click.
                if y < window.top + GetSystemMetricsForDpi(SM_CYFRAME, dpi) { HTTOP as isize } else { hit }
            }
            WM_NCDESTROY => {
                let result = next(hwnd, message, wparam, lparam);
                ADOPTED.lock().retain(|(h, _)| *h != hwnd as usize);
                result
            }
            _ => next(hwnd, message, wparam, lparam),
        }
    }
}
