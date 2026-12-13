//! The tab overview, as in Ptyxis: every tab of the window in a grid of small live pictures, in place of the
//! terminal. A click or Return goes to a tab, the arrow keys move between them, Esc goes back.

use alacritty_terminal::term::cell::Flags;
use egui::{FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use crate::icons;
use crate::tab::{Connection, Tab, View};
use crate::termview::{self, Cell};
use crate::theme::Chrome;
use crate::widgets;
use crate::window::Shared;

/// A card's picture is at least this wide.
const CARD: f32 = 220.0;
const GAP: f32 = 20.0;
const LABEL: f32 = 26.0;

pub struct Overview {
    /// The card the keyboard is on.
    pub selected: usize,
    /// The cards' pictures on screen, as last drawn (the test bridge clicks them).
    pub cards: Vec<Rect>,
    /// Scrolls the selected card into view (after a key moved to it).
    reveal: bool,
}

/// What was done in the overview.
#[derive(Debug, PartialEq)]
pub enum Choice {
    Tab(usize),
    Close(usize),
    Dismiss,
}

impl Overview {
    pub fn new(active: usize) -> Overview {
        Overview { selected: active, cards: Vec::new(), reveal: true }
    }

    /// Draws the grid over `ui`; `keys` is whether the keyboard is its.
    pub fn show(&mut self, ui: &mut egui::Ui, tabs: &[Tab], active: usize, shared: &Shared, chrome: &Chrome, keys: bool) -> Option<Choice> {
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0.0, chrome.panel);
        let count = tabs.len();
        self.selected = self.selected.min(count.saturating_sub(1));
        let room = area.width() - 2.0 * GAP;
        // As many cards beside each other as fit, up to as many as make the grid about as tall as it's wide.
        let fit = (((room + GAP) / (CARD + GAP)).floor() as usize).max(1);
        let columns = fit.min((count as f32).sqrt().ceil() as usize).max(1);
        let shape = area.height() / area.width();
        // Small enough that every row shows, as long as the pictures stay readable; then the grid scrolls.
        let rows = count.div_ceil(columns) as f32;
        let all_rows = ((area.height() - GAP) / rows - LABEL - GAP) / shape;
        let width = ((room - GAP * (columns - 1) as f32) / columns as f32).min(420.0).min(all_rows.max(CARD));
        let height = (width * shape).clamp(90.0, 320.0);
        let mut choice = None;
        if keys {
            choice = self.keys(ui.ctx(), count, columns);
        }
        self.cards.clear();
        let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(area));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut scroll, |ui| {
            let rows = count.div_ceil(columns);
            let total = rows as f32 * (height + LABEL + GAP) + GAP;
            let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), total.max(area.height() - 1.0)), Sense::hover());
            let grid = columns as f32 * (width + GAP) - GAP;
            let left = space.left() + (space.width() - grid) / 2.0;
            let top = space.top() + ((space.height() - total) / 2.0).max(0.0) + GAP;
            for (i, tab) in tabs.iter().enumerate() {
                let at = pos2(left + (i % columns) as f32 * (width + GAP), top + (i / columns) as f32 * (height + LABEL + GAP));
                let card = Rect::from_min_size(at, vec2(width, height));
                self.cards.push(card);
                let whole = Rect::from_min_size(at, vec2(width, height + LABEL));
                let response = ui.interact(whole, ui.scope_id().with(("overview", tab.id)), Sense::click());
                let name = tab.name();
                let hint = format!("{name}\nClick to go to this tab.");
                widgets::describe(ui, &response, &hint);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                widgets::identify(ui, &response, &format!("overview.tab.{}", i + 1));
                widgets::mark_selected(ui, &response, i == self.selected);
                if i == self.selected && std::mem::take(&mut self.reveal) {
                    ui.scroll_to_rect(whole.expand(GAP / 2.0), None);
                }
                picture(ui, card, tab, shared, chrome);
                let (line, color) = if i == self.selected {
                    (2.0, chrome.accent)
                } else if response.hovered() {
                    (1.5, chrome.secondary)
                } else {
                    (1.0, chrome.separator)
                };
                ui.painter().rect_stroke(card, 6.0, Stroke::new(line, color), StrokeKind::Outside);
                let close = Rect::from_center_size(pos2(card.right() - 14.0, card.top() + 14.0), Vec2::splat(20.0));
                let over_close = !tab.pinned && ui.ctx().pointer_hover_pos().is_some_and(|p| close.contains(p) && response.hovered());
                if response.hovered() && !tab.pinned {
                    ui.painter().circle_filled(close.center(), 10.0, if over_close { chrome.button_hover } else { chrome.panel });
                    ui.painter().circle_stroke(close.center(), 10.0, Stroke::new(1.0, chrome.separator));
                    cross(ui, close.center(), chrome);
                }
                label(ui, Rect::from_min_size(card.left_bottom(), vec2(width, LABEL)), tab, &name, i == active, chrome);
                if response.clicked() {
                    choice = Some(if over_close { Choice::Close(i) } else { Choice::Tab(i) });
                } else if response.middle_clicked() && !tab.pinned {
                    choice = Some(Choice::Close(i));
                }
                response.on_hover_text(if over_close { format!("Close {name}\nEnd this tab.") } else { hint });
            }
        });
        // The pictures are live.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        choice
    }

    fn keys(&mut self, ctx: &egui::Context, count: usize, columns: usize) -> Option<Choice> {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let mut to = self.selected;
        if pressed(Key::ArrowRight) {
            to = (to + 1).min(count - 1);
        }
        if pressed(Key::ArrowLeft) {
            to = to.saturating_sub(1);
        }
        if pressed(Key::ArrowDown) && to + columns < count {
            to += columns;
        }
        if pressed(Key::ArrowUp) && to >= columns {
            to -= columns;
        }
        if pressed(Key::Enter) {
            return Some(Choice::Tab(to));
        }
        if pressed(Key::Escape) {
            return Some(Choice::Dismiss);
        }
        if to != self.selected {
            self.selected = to;
            self.reveal = true;
        }
        None
    }
}

fn cross(ui: &egui::Ui, c: Pos2, chrome: &Chrome) {
    let stroke = Stroke::new(1.0, chrome.text);
    ui.painter().line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], stroke);
    ui.painter().line_segment([c + vec2(-3.5, 3.5), c + vec2(3.5, -3.5)], stroke);
}

/// The tab's name under its picture, bold for the current tab, with a pin for a pinned one.
fn label(ui: &egui::Ui, rect: Rect, tab: &Tab, name: &str, current: bool, chrome: &Chrome) {
    let font = if current { FontId::new(13.0, egui::FontFamily::Name("ui-bold".into())) } else { FontId::proportional(13.0) };
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font, chrome.text);
    let pin = if tab.pinned { 18.0 } else { 0.0 };
    job.wrap = egui::text::TextWrapping { max_width: rect.width() - pin, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let start = rect.center().x - (galley.size().x + pin) / 2.0;
    if tab.pinned {
        ui.painter().text(pos2(start + 7.0, rect.center().y + 2.0), egui::Align2::CENTER_CENTER, icons::PUSH_PIN, FontId::new(13.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), chrome.text);
    }
    ui.painter().galley(pos2(start + pin, rect.center().y + 2.0 - galley.size().y / 2.0), galley, chrome.text);
}

/// A tab's small picture: its panes as they are now, or an icon for an explorer or an editor.
fn picture(ui: &egui::Ui, card: Rect, tab: &Tab, shared: &Shared, chrome: &Chrome) {
    let clip = ui.clip_rect().intersect(card);
    let painter = ui.painter().with_clip_rect(clip);
    if let Some(editor) = &tab.editor {
        return symbol(&painter, card, icons::FILE_TEXT, &editor.name, chrome);
    }
    if tab.view == View::Explorer {
        let folder = tab.explorer.as_ref().map(|e| ht_core::paths::tilde(&e.folder(), &shared.home.display().to_string())).unwrap_or_default();
        return symbol(&painter, card, icons::FOLDER, &folder, chrome);
    }
    let mut panes = Vec::new();
    tab.layout.layout(card, &mut panes);
    if panes.len() > 1 {
        painter.rect_filled(card, 6.0, chrome.separator);
    }
    for (id, rect) in panes {
        let Some(pane) = tab.pane(id) else { continue };
        let mut look = shared.look_in(pane.profile.as_deref(), tab.zoom);
        let full = termview::cell_size(ui.ctx(), &look.font());
        let term = pane.session.term.lock();
        use alacritty_terminal::grid::Dimensions;
        let (columns, lines) = (term.columns(), term.screen_lines());
        let scale = (rect.width() / (columns as f32 * full.x + 2.0 * termview::PAD_X)).min(rect.height() / (lines as f32 * full.y + 2.0 * termview::PAD_Y));
        let cell = full * scale;
        look.font_size *= scale;
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let colors = content.colors;
        let mut rows: Vec<Vec<Cell>> = vec![Vec::new(); lines];
        for indexed in content.display_iter {
            let row = (indexed.point.line.0 + offset) as usize;
            if row < rows.len() && !indexed.cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                let (ch, fg, bg) = termview::styled(indexed.cell, &look.palette, colors);
                rows[row].push((indexed.point.column.0, ch, fg, bg, indexed.cell.flags, false));
            }
        }
        drop(term);
        painter.rect_filled(rect, if tab.panes.len() > 1 { 0.0 } else { 6.0 }, look.palette.background);
        let mut inside = painter.with_clip_rect(clip.intersect(rect));
        let origin = rect.min + vec2(termview::PAD_X, termview::PAD_Y) * scale;
        termview::draw_rows(&mut inside, origin, cell, &rows, &look);
    }
    if let Connection::Connected { user, host, .. } = &tab.connection {
        // Which host, as its own line: tabs on several hosts often look the same small.
        let galley = painter.layout_no_wrap(format!("{user}@{host}"), FontId::proportional(11.0), chrome.text);
        let pill = Rect::from_min_size(pos2(card.left() + 8.0, card.bottom() - galley.size().y - 14.0), galley.size() + vec2(14.0, 6.0));
        painter.rect_filled(pill, pill.height() / 2.0, chrome.panel);
        painter.rect_stroke(pill, pill.height() / 2.0, Stroke::new(1.0, chrome.separator), StrokeKind::Inside);
        painter.galley(pill.min + vec2(7.0, 3.0), galley, chrome.text);
    }
}

fn symbol(painter: &egui::Painter, card: Rect, icon: &str, text: &str, chrome: &Chrome) {
    painter.rect_filled(card, 6.0, chrome.field);
    painter.text(card.center() - vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, icon, FontId::new(34.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), chrome.secondary);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(12.0), chrome.secondary);
    job.wrap = egui::text::TextWrapping { max_width: card.width() - 24.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = painter.layout_job(job);
    painter.galley(pos2(card.center().x - galley.size().x / 2.0, card.center().y + 14.0), galley, chrome.secondary);
}
