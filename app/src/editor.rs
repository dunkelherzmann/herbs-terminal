//! The built-in text editor, shown as a tab (spec §5, Text editor): the terminal's monospaced font, undo and redo,
//! Find (⌘F), Wrap Lines (remembered), a status line (line, column, line count, encoding, line endings) and Save
//! (⌘S). Files keep their encoding, line endings and permissions; a file changed elsewhere asks before it is
//! replaced; remote files are saved in full under a temporary name and renamed into place (`transfer::replace`).

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, UNIX_EPOCH};

use egui::text::{CCursor, CCursorRange};
use egui::{FontId, Key, Modifiers, Rect, Vec2, pos2, vec2};
use ht_core::sftp;
use ht_core::textfile::{self, Encoding, FileVersion, LineEnding, LocalTextFile, Status};
use ht_core::transfer::Transfer;

use crate::explorer::{Channel, Prefs};
use crate::theme::Chrome;
use crate::window::Shared;

const STATUS: f32 = 21.0;
const FIND: f32 = 34.0;

/// What the window does for the editor.
#[derive(Debug, Clone, PartialEq)]
pub enum EditorAction {
    Saved,
}

enum Source {
    Local(LocalTextFile),
    Remote { channel: Channel, path: String, location: String, version: Option<FileVersion> },
}

enum Alert {
    Message { title: String, text: String },
    ChangedElsewhere,
}

enum Saved {
    Done { text: String, version: Option<FileVersion> },
    ChangedElsewhere,
    Failed(String),
}

struct FindBar {
    query: String,
    current: usize,
    focus: bool,
}

pub struct Editor {
    pub name: String,
    pub modified: bool,
    source: Source,
    text: String,
    saved: String,
    encoding: Encoding,
    line_ending: LineEnding,
    wrap: bool,
    find: Option<FindBar>,
    caret: usize,
    select: Option<(usize, usize)>,
    /// The selection the text area showed last frame (start, end in characters), for the test bridge.
    shown: (usize, usize),
    alert: Option<Alert>,
    saving: bool,
    tx: mpsc::Sender<Saved>,
    rx: mpsc::Receiver<Saved>,
    ctx: Option<egui::Context>,
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    id: egui::Id,
    focus: bool,
}

fn version_of(attrs: &sftp::Attrs) -> FileVersion {
    FileVersion::from_attributes(attrs.size.unwrap_or(0), attrs.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(u64::from(t))))
}

impl Editor {
    fn with(name: String, source: Source, decoded: textfile::Decoded) -> Editor {
        let (tx, rx) = mpsc::channel();
        let id = egui::Id::unique(("editor", source_key(&source)));
        Editor {
            name,
            modified: false,
            source,
            saved: decoded.text.clone(),
            text: decoded.text,
            encoding: decoded.encoding,
            line_ending: decoded.line_ending,
            wrap: Prefs::load().wrap_lines.unwrap_or(true),
            find: None,
            caret: 0,
            // The caret starts at the top.
            select: Some((0, 0)),
            shown: (0, 0),
            alert: None,
            saving: false,
            tx,
            rx,
            ctx: None,
            wake: None,
            id,
            focus: true,
        }
    }

    /// Opens a file on this computer (links are edited at their target). Refuses folders, files over 20 MB and files
    /// that look binary, with a message that says why.
    pub fn open_local(path: &Path) -> Result<Editor, String> {
        let (file, decoded) = LocalTextFile::open(path).map_err(|e| e.0)?;
        Ok(Editor::with(file.name.clone(), Source::Local(file), decoded))
    }

    /// Opens a file on a host (or as root) through an explorer's SFTP channel. Blocks: call it on a thread.
    pub fn open_remote(channel: Channel, path: String, location: String) -> Result<Editor, String> {
        let name = sftp::file_name(&path).to_string();
        let (bytes, version) = channel
            .with(|c| {
                let bytes = Transfer::new(c).read_file(&path, textfile::SIZE_LIMIT as usize)?;
                let version = c.stat(&path, true).ok().map(|a| version_of(&a));
                Ok((bytes, version))
            })
            .map_err(|e| e.to_string())?;
        let decoded = textfile::open_bytes(&name, &bytes).map_err(|e| e.0)?;
        Ok(Editor::with(name, Source::Remote { channel, path, location, version }, decoded))
    }

    pub fn tab_name(&self) -> String {
        if self.modified { format!("{} •", self.name) } else { self.name.clone() }
    }

    /// Where the file is: its path here, or `user@host:/path` (with "(root)" in Administrator mode).
    pub fn location(&self) -> String {
        match &self.source {
            Source::Local(file) => file.location(),
            Source::Remote { location, .. } => location.clone(),
        }
    }

    // MARK: Test hooks and commands

    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// Types `text` at the caret, as the keyboard would.
    pub fn type_text(&mut self, text: &str) {
        let at = byte_index(&self.text, self.caret);
        self.text.insert_str(at, text);
        self.caret += text.chars().count();
        self.select = Some((self.caret, self.caret));
        self.focus = true;
        self.changed();
    }

    /// Opens Find on `query` and selects the first match after the caret; returns how many matches there are.
    pub fn find(&mut self, query: &str) -> usize {
        let bar = self.find.get_or_insert(FindBar { query: String::new(), current: 0, focus: true });
        bar.query = query.to_string();
        let matches = find_all(&self.text, query);
        if let Some(index) = matches.iter().position(|(start, _)| *start >= self.caret).or(if matches.is_empty() { None } else { Some(0) }) {
            self.show_match(index);
        }
        matches.len()
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        self.wrap = wrap;
        let mut prefs = Prefs::load();
        prefs.wrap_lines = Some(wrap);
        prefs.save();
    }

    pub fn wraps(&self) -> bool {
        self.wrap
    }

    /// "Line 1, Column 1 · 3 lines · UTF-8 · LF"
    pub fn status_line(&self) -> String {
        Status::new(&self.text, self.caret, self.encoding, self.line_ending).text()
    }

    /// The question or message shown over the editor, if any.
    pub fn alert_text(&self) -> Option<String> {
        match &self.alert {
            Some(Alert::Message { title, text }) => Some(format!("{title}\n{text}")),
            Some(Alert::ChangedElsewhere) => Some(textfile::changed_elsewhere_alert(&self.name).0),
            None => None,
        }
    }

    /// What the test bridge reads off the editor.
    pub fn bridge_state(&mut self) -> serde_json::Value {
        while let Ok(done) = self.rx.try_recv() {
            self.finish(done);
        }
        // While Find is open its current match is the one marked on screen; otherwise a selection waiting to reach
        // the text area, or what it showed last.
        let marked = self.find.as_ref().and_then(|f| find_all(&self.text, &f.query).get(f.current).copied());
        let (a, b) = marked.or(self.select).unwrap_or(self.shown);
        let (start, end) = (a.min(b), a.max(b));
        let selection = self.text.chars().skip(start).take(end - start).collect::<String>();
        serde_json::json!({
            "name": self.name, "edited": self.modified, "text": self.text, "wrap": self.wrap,
            "status": self.status_line(), "monospaced": true, "finding": self.find.is_some(), "loaded": true,
            "selection": selection,
        })
    }

    /// The test bridge's editor actions: type (as the keyboard does), undo, find, save, wrap, start.
    pub fn bridge(&mut self, action: &str, text: &str) {
        match action {
            "type" => self.type_text(text),
            "undo" => self.undo(),
            "find" => {
                self.find(text);
            }
            "save" => {
                self.save();
            }
            "wrap" => self.set_wrap(!self.wrap),
            "start" => {
                self.caret = 0;
                self.select = Some((0, 0));
            }
            _ => {}
        }
    }

    /// The question on screen, for the test bridge: heading, details and buttons (the default first).
    pub fn bridge_dialog(&self) -> Option<(String, String, Vec<String>)> {
        match self.alert.as_ref()? {
            Alert::Message { title, text } => Some((title.clone(), text.clone(), vec!["OK".into()])),
            Alert::ChangedElsewhere => {
                let (heading, text) = textfile::changed_elsewhere_alert(&self.name);
                Some((heading, text, vec!["Cancel".into(), "Save Anyway".into()]))
            }
        }
    }

    /// Answers the question on screen by a button's title.
    pub fn bridge_answer(&mut self, response: &str) -> bool {
        match (&self.alert, response.to_lowercase().as_str()) {
            (Some(Alert::Message { .. }), "ok") => self.alert = None,
            (Some(Alert::ChangedElsewhere), "cancel") => self.confirm(false),
            (Some(Alert::ChangedElsewhere), "save anyway") => self.confirm(true),
            _ => return false,
        }
        true
    }

    /// Answers "changed since you opened it": true saves anyway.
    pub fn confirm(&mut self, save_anyway: bool) {
        if matches!(self.alert, Some(Alert::ChangedElsewhere)) {
            self.alert = None;
            if save_anyway {
                self.save_now(true);
            }
        }
    }

    pub fn undo(&mut self) {
        self.step(true);
    }

    pub fn redo(&mut self) {
        self.step(false);
    }

    /// Saves (⌘S). On this computer it is done when this returns; a remote save finishes on a thread
    /// (`wait_idle`). Returns false when there was nothing to save or it couldn't start.
    pub fn save(&mut self) -> bool {
        if !self.modified || self.saving {
            return false;
        }
        self.save_now(false)
    }

    /// Waits (up to a minute) for a remote save to finish.
    pub fn wait_idle(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while self.saving && std::time::Instant::now() < deadline {
            if let Ok(done) = self.rx.recv_timeout(Duration::from_millis(50)) {
                self.finish(done);
            }
        }
    }

    fn changed(&mut self) {
        self.modified = self.text != self.saved;
    }

    fn step(&mut self, back: bool) {
        let Some(ctx) = self.ctx.clone() else { return };
        let Some(mut state) = egui::text_edit::TextEditState::load(&ctx, self.id) else { return };
        let range = state.cursor.char_range().unwrap_or_else(|| CCursorRange::one(CCursor::new(self.caret)));
        let current = (range, self.text.clone());
        let mut undoer = state.undoer();
        let target = if back { undoer.undo(&current) } else { undoer.redo(&current) }.cloned();
        if let Some((range, text)) = target {
            self.text = text;
            self.caret = range.primary.index.into();
            state.cursor.set_char_range(Some(range));
        }
        state.set_undoer(undoer);
        state.store(&ctx, self.id);
        self.changed();
    }

    fn save_now(&mut self, force: bool) -> bool {
        let bytes = match textfile::encode(&self.text, self.encoding, self.line_ending) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.alert = Some(Alert::Message { title: format!("“{}” couldn't be saved", self.name), text: e.0 });
                return false;
            }
        };
        let text = self.text.clone();
        match &mut self.source {
            Source::Local(file) => {
                if !force && file.changed_elsewhere() {
                    self.alert = Some(Alert::ChangedElsewhere);
                    return false;
                }
                match file.save(&bytes) {
                    Ok(()) => {
                        self.saved = text;
                        self.changed();
                        true
                    }
                    Err(e) => {
                        self.alert = Some(Alert::Message { title: format!("“{}” couldn't be saved", self.name), text: e.0 });
                        false
                    }
                }
            }
            Source::Remote { channel, path, version, .. } => {
                let (channel, path, known) = (channel.clone(), path.clone(), version.clone());
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                self.saving = true;
                std::thread::spawn(move || {
                    let outcome = channel.with(|c| {
                        if !force
                            && let (Some(known), Some(now)) = (&known, c.existing(&path)?)
                            && known.differs_from(&version_of(&now))
                        {
                            return Ok(None);
                        }
                        Transfer::new(c).replace(&path, &bytes)?;
                        Ok(Some(c.stat(&path, true).ok().map(|a| version_of(&a))))
                    });
                    let done = match outcome {
                        Ok(Some(version)) => Saved::Done { text, version },
                        Ok(None) => Saved::ChangedElsewhere,
                        Err(e) => Saved::Failed(e.to_string()),
                    };
                    let _ = tx.send(done);
                    if let Some(wake) = wake {
                        wake();
                    }
                });
                true
            }
        }
    }

    fn finish(&mut self, done: Saved) {
        self.saving = false;
        match done {
            Saved::Done { text, version } => {
                if let Source::Remote { version: known, .. } = &mut self.source {
                    *known = version;
                }
                self.saved = text;
                self.changed();
            }
            Saved::ChangedElsewhere => self.alert = Some(Alert::ChangedElsewhere),
            Saved::Failed(message) => self.alert = Some(Alert::Message { title: format!("“{}” couldn't be saved", self.name), text: message }),
        }
    }

    fn show_match(&mut self, index: usize) {
        let Some(bar) = &mut self.find else { return };
        let matches = find_all(&self.text, &bar.query);
        if matches.is_empty() {
            return;
        }
        let index = index % matches.len();
        bar.current = index;
        let (start, end) = matches[index];
        self.caret = end;
        self.select = Some((start, end));
    }

    fn next_match(&mut self, forward: bool) {
        let Some(bar) = &self.find else { return };
        let count = find_all(&self.text, &bar.query).len();
        if count == 0 {
            return;
        }
        let next = if forward { bar.current + 1 } else { bar.current + count - 1 };
        self.show_match(next);
    }

    /// The editor's keys. The window calls this before its own shortcuts, so ⌘S saves and ⌘Z undoes here.
    pub fn shortcuts(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let _ = shared;
        if self.alert.is_some() {
            return;
        }
        let command = Modifiers::COMMAND;
        let shift = Modifiers { shift: true, ..Modifiers::COMMAND };
        let (mut save, mut find, mut undo, mut redo, mut next, mut previous) = (false, false, false, false, false, false);
        ctx.input_mut(|i| {
            redo = i.consume_key(shift, Key::Z);
            undo = i.consume_key(command, Key::Z);
            save = i.consume_key(command, Key::S);
            previous = i.consume_key(shift, Key::G);
            next = i.consume_key(command, Key::G);
            find = i.consume_key(command, Key::F);
        });
        if redo {
            self.redo();
        }
        if undo {
            self.undo();
        }
        if save {
            self.save();
        }
        if find {
            let bar = self.find.get_or_insert(FindBar { query: String::new(), current: 0, focus: true });
            bar.focus = true;
        }
        if next || previous {
            self.next_match(next);
        }
    }

    // MARK: Drawing

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) -> Vec<EditorAction> {
        let mut actions = Vec::new();
        self.ctx = Some(ui.ctx().clone());
        self.wake = Some(shared.wake.clone());
        while let Ok(done) = self.rx.try_recv() {
            let saved = matches!(done, Saved::Done { .. });
            self.finish(done);
            if saved {
                actions.push(EditorAction::Saved);
            }
        }
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, chrome.panel);
        let mut top = rect.top();
        if self.find.is_some() {
            let bar = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + FIND));
            self.find_bar(ui, bar, chrome);
            top = bar.bottom();
        }
        let text_rect = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), rect.bottom() - STATUS));
        // A Mac text view is white in light mode; the bars around it keep the window's colour.
        if !chrome.dark {
            ui.painter().rect_filled(text_rect, 0.0, egui::Color32::WHITE);
        }
        self.text_area(ui, text_rect, chrome);
        let status = Rect::from_min_max(pos2(rect.left(), rect.bottom() - STATUS), rect.max);
        if self.status_bar(ui, status, chrome) {
            // The text keeps the keyboard.
            self.focus = true;
            if self.save() && matches!(self.source, Source::Local(_)) {
                actions.push(EditorAction::Saved);
            }
        }
        self.alerts(ui.ctx(), chrome);
        if self.saving {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        actions
    }

    fn text_area(&mut self, ui: &mut egui::Ui, rect: Rect, chrome: &Chrome) {
        if let Some((start, end)) = self.select.take() {
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), self.id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(start), CCursor::new(end))));
            state.store(ui.ctx(), self.id);
        }
        let mut area = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        area.set_clip_rect(rect);
        let font = FontId::monospace(13.0);
        let wrap = self.wrap;
        let scroll = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
        let id = self.id;
        let text = &mut self.text;
        let output = scroll.id_salt(id.with("scroll")).auto_shrink([false, false]).show(&mut area, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin { left: 11, right: 11, top: 6, bottom: 6 })
                .show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(text)
                        .id(id)
                        .font(font)
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .text_color(chrome.text)
                        .desired_width(if wrap { rect.width() - 22.0 } else { f32::INFINITY })
                        .min_size(rect.size() - Vec2::new(22.0, 13.0));
                    edit.show(ui)
                })
                .inner
        });
        let output = output.inner;
        output.response.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, "Text"));
        if self.focus {
            output.response.response.request_focus();
            self.focus = false;
        }
        if let Some(range) = output.cursor_range {
            self.caret = range.primary.index.into();
        }
        // Kept by the text area even while the Find field has the keyboard.
        if let Some(range) = output.state.cursor.char_range() {
            let (a, b): (usize, usize) = (range.primary.index.into(), range.secondary.index.into());
            self.shown = (a.min(b), a.max(b));
        }
        // The current Find match stays marked while the Find field has the keyboard.
        if let Some(find) = &self.find
            && let Some(&(start, end)) = find_all(&self.text, &find.query).get(find.current)
        {
            let a = output.galley.pos_from_cursor(CCursor::new(start));
            let b = output.galley.pos_from_cursor(CCursor::new(end));
            if (a.top() - b.top()).abs() < 1.0 {
                let mark = Rect::from_min_max(a.min, pos2(b.max.x, a.max.y)).translate(output.galley_pos.to_vec2());
                area.painter().rect_filled(mark.expand(1.0), 3.0, chrome.accent_fill);
            }
        }
        if output.response.response.changed() {
            self.changed();
        }
    }

    /// The status line, Wrap Lines and Save; returns true when Save was clicked.
    fn status_bar(&mut self, ui: &mut egui::Ui, rect: Rect, chrome: &Chrome) -> bool {
        ui.painter().line_segment([pos2(rect.left(), rect.top() + 0.5), pos2(rect.right(), rect.top() + 0.5)], egui::Stroke::new(1.0, chrome.separator));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(9.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let status = self.status_line();
        bar.label(egui::RichText::new(&status).size(11.5).color(chrome.secondary)).on_hover_text("Where the caret is, how many lines there are, and how the file is stored.");
        let mut save = false;
        bar.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            // Thin padding keeps the button inside the 21-point bar instead of running past the window's edge.
            ui.spacing_mut().button_padding.y = 1.0;
            let button = ui.add_enabled(self.modified && !self.saving, egui::Button::new("Save").min_size(vec2(47.5, 19.0)));
            if button.on_hover_text(crate::commands::keys("Save (⌘S)")).on_disabled_hover_text(crate::commands::keys("Save (⌘S)\nNothing to save yet.")).clicked() {
                save = true;
            }
            if self.saving {
                ui.add(egui::Spinner::new().size(11.0));
            }
            let mut wrap = self.wrap;
            if ui.add(crate::widgets::Check::new(&mut wrap, "Wrap Lines").small()).on_hover_text("Wrap long lines at the edge instead of scrolling sideways.").changed() {
                self.set_wrap(wrap);
            }
        });
        save
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, rect: Rect, chrome: &Chrome) {
        ui.painter().line_segment([pos2(rect.left(), rect.bottom() - 0.5), pos2(rect.right(), rect.bottom() - 0.5)], egui::Stroke::new(1.0, chrome.separator));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 6.0;
        let Some(find) = &mut self.find else { return };
        let count = find_all(&self.text, &find.query).len();
        let mut close = false;
        let mut step = None;
        let mut typed = false;
        bar.label(crate::widgets::icon_text(crate::icons::MAGNIFYING_GLASS, 14.0).color(chrome.secondary));
        let field = bar.add(egui::TextEdit::singleline(&mut find.query).hint_text("Find").desired_width(220.0));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::SearchInput, true, "Find"));
        let field = field.on_hover_text(crate::commands::keys("Find (⌘F)\nReturn goes to the next match, ⇧Return to the previous one."));
        if find.focus {
            field.request_focus();
            find.focus = false;
        }
        if field.changed() {
            typed = true;
        }
        if field.lost_focus() && bar.input(|i| i.key_pressed(Key::Enter)) {
            step = Some(!bar.input(|i| i.modifiers.shift));
            field.request_focus();
        }
        if bar.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        let label = if find.query.is_empty() {
            String::new()
        } else if count == 0 {
            "Not found".into()
        } else {
            format!("{} of {count}", find.current.min(count - 1) + 1)
        };
        bar.label(egui::RichText::new(label).size(11.0).color(chrome.secondary));
        if crate::widgets::small_icon(&mut bar, chrome, crate::icons::CARET_UP, "Previous (⇧⌘G)\nGo to the previous match.", count > 0).clicked() {
            step = Some(false);
        }
        if crate::widgets::small_icon(&mut bar, chrome, crate::icons::CARET_DOWN, "Next (⌘G)\nGo to the next match.", count > 0).clicked() {
            step = Some(true);
        }
        bar.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Done").on_hover_text("Close Find (Esc).").clicked() {
                close = true;
            }
        });
        if close {
            self.find = None;
            self.focus = true;
            return;
        }
        if typed {
            let query = self.find.as_ref().map(|f| f.query.clone()).unwrap_or_default();
            let caret = self.select.map_or(self.caret, |(s, _)| s);
            let matches = find_all(&self.text, &query);
            let first = matches.iter().position(|(s, _)| *s >= caret.saturating_sub(query.chars().count())).unwrap_or(0);
            if !matches.is_empty() {
                self.show_match(first);
            }
        }
        if let Some(forward) = step {
            self.next_match(forward);
        }
    }

    fn alerts(&mut self, ctx: &egui::Context, chrome: &Chrome) {
        let Some(alert) = &self.alert else { return };
        let mut close = false;
        let mut save_anyway = false;
        let modal = egui::Modal::new(self.id.with("alert")).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18).fill(chrome.panel));
        modal.show(ctx, |ui| {
            ui.set_width(360.0);
            let (title, text) = match alert {
                Alert::Message { title, text } => (title.clone(), text.clone()),
                Alert::ChangedElsewhere => textfile::changed_elsewhere_alert(&self.name),
            };
            ui.label(egui::RichText::new(title).strong().size(14.0));
            ui.add_space(6.0);
            ui.label(text);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match alert {
                Alert::Message { .. } => {
                    if ui.button("OK").on_hover_text("Close this message.").clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                        close = true;
                    }
                }
                Alert::ChangedElsewhere => {
                    // Cancel is the default: Return and Esc both cancel.
                    let cancel = ui.add(egui::Button::new(egui::RichText::new("Cancel").color(egui::Color32::WHITE)).fill(chrome.accent)).on_hover_text("Keep the file as it is on disk; don't save.");
                    if cancel.clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                        close = true;
                    }
                    if ui.button("Save Anyway").on_hover_text("Replace the file with your text.").clicked() {
                        close = true;
                        save_anyway = true;
                    }
                }
            });
        });
        if close {
            self.alert = None;
        }
        if save_anyway {
            self.save_now(true);
        }
    }
}

fn source_key(source: &Source) -> String {
    match source {
        Source::Local(file) => file.location(),
        Source::Remote { location, .. } => location.clone(),
    }
}

fn byte_index(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
}

/// Every case-insensitive match of `query` in `text`, as character ranges.
fn find_all(text: &str, query: &str) -> Vec<(usize, usize)> {
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let hay: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()].iter().zip(&needle).all(|(a, b)| a.to_lowercase().eq(std::iter::once(*b))) {
            found.push((i, i + needle.len()));
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::find_all;

    #[test]
    fn find_ignores_case_and_counts_characters() {
        assert_eq!(find_all("Hello hello HÉLLO", "héllo"), vec![(12, 17)]);
        assert_eq!(find_all("ab AB ab", "ab"), vec![(0, 2), (3, 5), (6, 8)]);
        assert!(find_all("abc", "").is_empty());
    }
}
