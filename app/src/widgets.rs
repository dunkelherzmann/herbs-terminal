//! Small drawn controls: the toolbar's icon buttons, with hover hints and names for screen readers.

use egui::{Color32, FontFamily, FontId, Rect, Sense, Vec2};

use crate::theme::Chrome;

pub const BUTTON: Vec2 = Vec2::new(30.0, 28.0);

/// Marks the New Tab button: two stacked tiles with a plus, drawn by `paint_icon`.
pub const NEW_TAB_GLYPH: &str = "new-tab";
/// A narrow padlock, drawn by `paint_icon` (the icon font's lock is wide and squat).
pub const LOCK_GLYPH: &str = "lock";
/// An "A" beside a text cursor (Edit location), drawn by `paint_icon`.
pub const TEXT_CURSOR_GLYPH: &str = "text-cursor";

/// Draws an icon centred on `c`: one of the drawn glyphs above, or a character of the icon font at `size`.
/// `under` is the colour behind it, so a front tile can hide the lines of the one behind.
pub fn paint_icon(painter: &egui::Painter, c: egui::Pos2, icon: &str, size: f32, color: Color32, under: Color32) {
    let k = size / 17.0;
    let stroke = egui::Stroke::new(1.3, color);
    match icon {
        NEW_TAB_GLYPH => {
            // plus.square.on.square: a back tile up and to the left, a front tile with a plus.
            let back = Rect::from_min_size(c + Vec2::new(-9.0, -7.0) * k, Vec2::new(14.0, 11.0) * k);
            let front = Rect::from_min_size(c + Vec2::new(-5.0, -3.5) * k, Vec2::new(14.0, 11.0) * k);
            painter.rect_stroke(back, 2.0 * k, stroke, egui::StrokeKind::Middle);
            painter.rect_filled(front, 2.0 * k, under);
            painter.rect_stroke(front, 2.0 * k, stroke, egui::StrokeKind::Middle);
            let p = front.center();
            painter.line_segment([p - Vec2::new(3.0, 0.0) * k, p + Vec2::new(3.0, 0.0) * k], stroke);
            painter.line_segment([p - Vec2::new(0.0, 3.0) * k, p + Vec2::new(0.0, 3.0) * k], stroke);
        }
        LOCK_GLYPH => {
            // lock: a body 11 wide and 8.5 high, under a shackle a little narrower than the body.
            let body = Rect::from_min_size(c + Vec2::new(-5.5, -1.0) * k, Vec2::new(11.0, 8.5) * k);
            painter.rect_stroke(body, 1.8 * k, stroke, egui::StrokeKind::Middle);
            let r = 3.4 * k;
            let top = c.y - 1.0 * k - 2.0 * k;
            let mut points = vec![egui::pos2(c.x - r, c.y - 1.0 * k)];
            for i in 0..=16 {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 16.0);
                points.push(egui::pos2(c.x + r * a.cos(), top + r * a.sin()));
            }
            points.push(egui::pos2(c.x + r, c.y - 1.0 * k));
            painter.add(egui::Shape::line(points, stroke));
        }
        TEXT_CURSOR_GLYPH => {
            // character.cursor.ibeam: an "A", then an I-beam with short serifs.
            painter.text(c + Vec2::new(-3.0, 0.5) * k, egui::Align2::CENTER_CENTER, "A", FontId::proportional(14.0 * k), color);
            let x = c.x + 5.0 * k;
            let (top, bottom) = (c.y - 7.0 * k, c.y + 7.0 * k);
            let thin = egui::Stroke::new(1.1, color);
            painter.line_segment([egui::pos2(x, top), egui::pos2(x, bottom)], thin);
            for y in [top, bottom] {
                painter.line_segment([egui::pos2(x - 2.0 * k, y), egui::pos2(x + 2.0 * k, y)], thin);
            }
        }
        _ => {
            painter.text(c, egui::Align2::CENTER_CENTER, icon, FontId::new(size, FontFamily::Name(crate::fonts::ICONS.into())), color);
        }
    }
}

/// A toolbar button: a glyph on a rounded tile.
pub fn tool_button(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, label: &str, hint: &str, active: bool, id: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(BUTTON, Sense::click());
    describe(ui, &response, hint);
    let response = response.on_hover_text(hint);
    let fill = if active {
        chrome.accent_fill
    } else if response.is_pointer_button_down_on() {
        chrome.button_hover.gamma_multiply(1.6)
    } else if response.hovered() {
        chrome.button_hover
    } else {
        chrome.button_fill
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    let color = if active { chrome.accent } else { chrome.text };
    paint_icon(ui.painter(), rect.center(), icon, 17.0, color, fill_under(chrome));
    let selected = active;
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, true, label);
        if active || id == "toolbar.multiExec" {
            info.selected = Some(selected);
        }
        info
    });
    identify(ui, &response, id);
    response
}

/// What screen readers get from a hint: everything after its first line, and the shortcut named in that line
/// ("New Tab (Ctrl+Shift+T)"). UI Automation has no place AccessKit fills with a shortcut, so on Windows the
/// description ends with it.
fn description_and_keys(hint: &str) -> (String, Option<&str>) {
    let (first, rest) = hint.split_once('\n').unwrap_or((hint, ""));
    let keys = first.rsplit_once(" (").and_then(|(_, keys)| keys.strip_suffix(')'));
    let description = match keys {
        Some(keys) if cfg!(windows) => format!("{} Shortcut: {keys}.", rest.trim()).trim_start().to_string(),
        _ => rest.trim().to_string(),
    };
    (description, keys)
}

/// What a screen reader reads after a control's name: its hint without the first line, which repeats the name; a
/// shortcut in that line ("New Tab (Ctrl+Shift+T)") becomes the control's keyboard shortcut. Called before
/// `on_hover_text`, which would otherwise read the whole hint.
pub fn describe(ui: &egui::Ui, response: &egui::Response, hint: &str) {
    let (description, keys) = description_and_keys(hint);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(description);
        if let Some(keys) = keys {
            node.set_keyboard_shortcut(keys);
        }
    });
}

/// Reports a tab or a list row as selected (or not) the way screen readers expect it, rather than as a pressed
/// toggle, which is what egui makes of `WidgetInfo::selected`.
pub fn mark_selected(ui: &egui::Ui, response: &egui::Response, selected: bool) {
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.clear_toggled();
        node.set_selected(selected);
    });
}

/// Gives a control the accessibility identifier tests and assistive technology find it by (`toolbar.newTab`).
pub fn identify(ui: &egui::Ui, response: &egui::Response, id: &str) {
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_author_id(id));
}

/// A toolbar button for something this system doesn't let the app do: dimmed, with a hint that says how to do it
/// instead, and nothing on a click.
pub fn tool_button_unavailable(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, label: &str, hint: &str, id: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(BUTTON, Sense::hover());
    // A dimmed control gets no hover text in egui's own tree: screen readers read how to do it instead here.
    describe(ui, &response, hint);
    let response = response.on_hover_text(hint);
    ui.painter().rect_filled(rect, 5.0, chrome.button_fill);
    paint_icon(ui.painter(), rect.center(), icon, 17.0, chrome.text.gamma_multiply(0.35), fill_under(chrome));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, label));
    identify(ui, &response, id);
    response
}

/// The Main Menu glyph: plain, with a background only while hovered or pressed.
pub fn menu_glyph(ui: &mut egui::Ui, chrome: &Chrome, hint: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(22.0, 28.0), Sense::click());
    describe(ui, &response, hint);
    let response = response.on_hover_text(hint);
    // On a tile like the toolbar's other buttons.
    let fill = if response.hovered() || response.is_pointer_button_down_on() { chrome.button_hover } else { chrome.button_fill };
    ui.painter().rect_filled(rect, 5.0, fill);
    // In the text colour, like the toolbar's other icons; a little tighter in light.
    let (width, stroke, gap) = if chrome.dark { (13.0, egui::Stroke::new(1.4, chrome.text), 3.5) } else { (13.0, egui::Stroke::new(1.2, chrome.text), 3.0) };
    let x0 = rect.center().x - width / 2.0;
    for dy in [-gap, 0.0, gap] {
        let y = rect.center().y + dy;
        ui.painter().line_segment([egui::pos2(x0, y), egui::pos2(x0 + width, y)], stroke);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Main Menu"));
    identify(ui, &response, "toolbar.mainMenu");
    response
}

pub fn icon_text(icon: &str, size: f32) -> egui::RichText {
    egui::RichText::new(icon).family(FontFamily::Name(crate::fonts::ICONS.into())).size(size)
}

/// A small flat icon button (explorer bars, close boxes).
pub fn small_icon(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, hint: &str, enabled: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(24.0, 22.0), if enabled { Sense::click() } else { Sense::hover() });
    let hint = &crate::commands::keys(hint);
    describe(ui, &response, hint);
    let response = response.on_hover_text(hint);
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 4.0, chrome.button_hover);
    }
    let color = if enabled { chrome.text } else { chrome.secondary.gamma_multiply(0.6) };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, FontId::new(15.0, FontFamily::Name(crate::fonts::ICONS.into())), color);
    let name = hint.split(['\n', '—', '(']).next().unwrap_or(hint).trim().to_string();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name));
    response
}


/// The toolbar's background under a tile, so a front tile hides the back one's lines.
fn fill_under(chrome: &Chrome) -> Color32 {
    let tile = chrome.button_fill;
    let a = tile.a() as f32 / 255.0;
    let mix = |b: u8, t: u8| (b as f32 * (1.0 - a) + t as f32 * a / a.max(1e-3) * a) as u8;
    Color32::from_rgb(mix(chrome.header.r(), tile.r()), mix(chrome.header.g(), tile.g()), mix(chrome.header.b(), tile.b()))
}

/// A checkbox's box: rounded, grey while off, accent-filled with a bold white tick while on.
pub fn paint_checkbox(painter: &egui::Painter, rect: Rect, on: bool, hovered: bool, chrome: &Chrome) {
    let radius = rect.width() * 0.25;
    if on {
        painter.rect_filled(rect, radius, chrome.accent);
        let s = rect.width() / 16.0;
        let c = rect.center();
        let tick = vec![c + Vec2::new(-4.2, 0.2) * s, c + Vec2::new(-1.3, 3.2) * s, c + Vec2::new(4.3, -3.6) * s];
        painter.add(egui::Shape::line(tick, egui::Stroke::new(2.0 * s, Color32::WHITE)));
    } else {
        let fill = if chrome.dark { Color32::from_gray(if hovered { 0x4a } else { 0x3f }) } else { Color32::WHITE };
        painter.rect_filled(rect, radius, fill);
        if !chrome.dark {
            painter.rect_stroke(rect, radius, egui::Stroke::new(1.0, Color32::from_gray(if hovered { 0xa0 } else { 0xb8 })), egui::StrokeKind::Inside);
        }
    }
}

/// A checkbox in the Mac's look (16 pt box, bold tick), used in place of egui's own.
pub struct Check<'a> {
    on: &'a mut bool,
    text: egui::WidgetText,
    small: bool,
}

impl<'a> Check<'a> {
    pub fn new(on: &'a mut bool, text: impl Into<egui::WidgetText>) -> Self {
        Check { on, text: text.into(), small: false }
    }

    /// AppKit's small control size: a 13-point box and an 11-point label (status bars).
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn without_text(on: &'a mut bool) -> Self {
        Check { on, text: egui::WidgetText::default(), small: false }
    }
}

impl egui::Widget for Check<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let Check { on, text, small } = self;
        let box_size = if small { 13.0 } else { 16.0 };
        let text = if small { egui::WidgetText::from(egui::RichText::new(text.text()).size(11.0)) } else { text };
        let gap = 6.0;
        let galley = (!text.is_empty()).then(|| text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button));
        let width = box_size + galley.as_ref().map_or(0.0, |g| gap + g.size().x);
        let height = galley.as_ref().map_or(box_size, |g| g.size().y.max(box_size));
        let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        let label = galley.as_ref().map(|g| g.text().to_string()).unwrap_or_default();
        let checked = *on;
        let enabled = ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, checked, &label));
        if ui.is_rect_visible(rect) {
            let chrome = crate::theme::Chrome::of(ui.visuals().dark_mode);
            let b = Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - box_size / 2.0), Vec2::splat(box_size));
            let painter = ui.painter();
            paint_checkbox(painter, b, checked, response.hovered(), &chrome);
            if let Some(g) = galley {
                let color = if enabled { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
                painter.galley(egui::pos2(b.right() + gap, rect.center().y - g.size().y / 2.0), g, color);
            }
        }
        response
    }
}
