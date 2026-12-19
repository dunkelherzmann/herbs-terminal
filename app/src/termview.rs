//! Draws a terminal session and turns keys, mouse and IME input into bytes for it.

use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Rgb};
use egui::{Color32, FontFamily, FontId, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Stroke, Vec2};

use crate::term::Session;

/// The colors a terminal is drawn with.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub foreground: Color32,
    pub background: Color32,
    pub cursor: Color32,
    pub cursor_text: Option<Color32>,
    pub selection: Color32,
    pub selected_text: Option<Color32>,
    pub ansi: [Color32; 16],
}

impl Palette {
    /// macOS Terminal's Basic look (dark variant), used until the profile's preset is applied.
    pub fn basic(dark: bool) -> Palette {
        let ansi = [
            (0, 0, 0), (153, 0, 0), (0, 166, 0), (153, 153, 0), (0, 0, 178), (178, 0, 178), (0, 166, 178), (191, 191, 191),
            (102, 102, 102), (229, 0, 0), (0, 217, 0), (229, 229, 0), (0, 0, 255), (229, 0, 229), (0, 229, 229), (229, 229, 229),
        ]
        .map(|(r, g, b)| Color32::from_rgb(r, g, b));
        if dark {
            Palette {
                foreground: Color32::WHITE,
                background: Color32::BLACK,
                cursor: Color32::from_gray(146),
                cursor_text: None,
                selection: Color32::from_rgb(63, 99, 139),
                selected_text: None,
                ansi,
            }
        } else {
            Palette {
                foreground: Color32::BLACK,
                background: Color32::WHITE,
                cursor: Color32::from_gray(146),
                cursor_text: None,
                selection: Color32::from_rgb(179, 215, 255),
                selected_text: None,
                ansi,
            }
        }
    }

    fn indexed(&self, index: u8) -> Color32 {
        match index {
            0..=15 => self.ansi[index as usize],
            16..=231 => {
                let i = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Color32::from_rgb(level(i / 36), level((i / 6) % 6), level(i % 6))
            }
            _ => Color32::from_gray(8 + (index - 232) * 10),
        }
    }
}

/// How a pane's text looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub palette: Palette,
    pub font_size: f32,
    pub font_family: FontFamily,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub background_opacity: f32,
    pub option_as_meta: bool,
}

/// Per-pane interaction state kept between frames.
#[derive(Default)]
pub struct PaneUi {
    dragging: bool,
    last_click: Option<(Instant, Point, u8)>,
    scroll_rest: f32,
    pub find: Option<FindState>,
    pub size_badge_until: Option<Instant>,
    /// The window is still getting its first size: the terminal keeps the size it was started with.
    pub settling: bool,
    pub last_grid: (u16, u16),
    pub flash_until: Option<Instant>,
    /// When the last flash began, and whether it was the gentle one Reduce Motion asks for.
    pub flash_started: Option<Instant>,
    pub flash_gentle: bool,
    /// How many times the visual bell has flashed (the test bridge reports it).
    pub flashes: u32,
    /// How many times the bell was handed to the system to sound (the test bridge reports it).
    pub rings: u32,
    preedit: String,
    cell: Vec2,
    /// Ctrl+wheel zoom not yet a whole step.
    zoom_rest: f32,
    /// View ▸ Allow Mouse Reporting is off for this pane: the mouse always selects.
    pub mouse_reporting_off: bool,
    /// Where the grid's first cell starts on screen, and the rectangle last given to the input method (the test
    /// bridge places its mouse events and checks the composition window by them).
    pub origin: Pos2,
    pub ime_rect: Option<Rect>,
    /// The link under the pointer, and whether it shows as one (underlined): an OSC 8 link always does, any other
    /// while ⌘ (Ctrl on Linux and Windows) is held.
    pub link: Option<Link>,
    pub link_shown: bool,
    /// The mark the last Jump to Previous or Next Mark went to, and when, so the line shows a moment's tint.
    pub mark_at: Option<(Line, Instant)>,
    /// What screen readers have been told of the output.
    pub heard: Heard,
}

// MARK: Announcing output

/// How long the screen has to stay still before its new lines are announced: a command printing many lines is read
/// once, when it's done, not line by line.
const QUIET: Duration = Duration::from_millis(250);

/// New output for screen readers. The finished lines above the cursor are compared with those already announced;
/// the line the cursor sat on then is where the next command was typed, and isn't read again.
#[derive(Default)]
pub struct Heard {
    /// The finished lines when the screen last settled.
    said: Vec<String>,
    /// The cursor's line then (the prompt), once `said` has been taken: the line typed on, to leave out.
    typed: Option<String>,
    /// The screen as last seen (finished lines, then the cursor's line), and when it last changed.
    seen: Option<(Vec<String>, String)>,
    changed: Option<Instant>,
    /// Take the screen as it is without announcing it: after a resize, a full-screen program, or a frame the pane
    /// wasn't drawn or didn't have the focus.
    rebase: bool,
    grid: (u16, u16),
    pass: u64,
    /// Announcements up to this count were made before the pane was last hidden: shown again, it doesn't repeat them.
    muted: u64,
    /// The last thing announced, and how many announcements there have been (each goes out as a new node, so the
    /// same text twice is still read twice).
    pub announcement: String,
    pub count: u64,
}

/// The finished lines at the bottom of the screen, and the cursor's line (a wrapped line counts once). None while a
/// full-screen program has the screen.
fn finished_lines(session: &Session) -> Option<(Vec<String>, String)> {
    let term = session.term.lock();
    if term.mode().contains(TermMode::ALT_SCREEN) {
        return None;
    }
    let grid = term.grid();
    let cursor = grid.cursor.point.line;
    let mut top = cursor;
    while top.0 > 0 && grid[Line(top.0 - 1)][term.last_column()].flags.contains(Flags::WRAPLINE) {
        top = Line(top.0 - 1);
    }
    let done = if top.0 > 0 {
        term.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(top.0 - 1), term.last_column())).lines().map(|l| l.trim_end().to_string()).collect()
    } else {
        Vec::new()
    };
    let input = term.bounds_to_string(Point::new(top, Column(0)), Point::new(cursor, term.last_column())).trim_end().to_string();
    Some((done, input))
}

/// The lines of `now` that weren't there in `before` (the finished lines when the screen last settled), leaving out
/// the line typed on then: `typed` holds what it showed (the prompt). That's the first new line with text, when it
/// starts with the prompt; blank lines before it go too (Windows' console can leave one). With no prompt shown then
/// (a command still running), every new line is output.
pub fn new_lines(before: &[String], now: &[String], typed: Option<&str>) -> Vec<String> {
    let fresh = 'fresh: {
        if before.is_empty() {
            break 'fresh now;
        }
        // The output scrolled the screen up by `s` lines: the old lines still on it are at its top.
        for s in 0..before.len() {
            let kept = &before[s..];
            if now.len() >= kept.len() && now[..kept.len()] == *kept {
                break 'fresh &now[kept.len()..];
            }
        }
        // All of it scrolled away, the typed line too.
        return now.to_vec();
    };
    let prompt = typed.map(str::trim_end).unwrap_or("");
    match fresh.iter().position(|l| !l.is_empty()) {
        Some(at) if !prompt.is_empty() && fresh[at].starts_with(prompt) => fresh[at + 1..].to_vec(),
        _ => fresh.to_vec(),
    }
}

/// Watches the screen for new output and announces it once it settles; returns when to look again.
pub fn listen(session: &Session, heard: &mut Heard, listening: bool, pass: u64, now: Instant) -> Option<Duration> {
    if pass > heard.pass + 1 {
        heard.muted = heard.count;
    }
    if !listening || pass > heard.pass + 1 || (session.columns, session.rows) != heard.grid {
        heard.rebase = true;
    }
    heard.pass = pass;
    heard.grid = (session.columns, session.rows);
    let Some(screen) = finished_lines(session) else {
        heard.rebase = true;
        heard.seen = None;
        return None;
    };
    if heard.seen.as_ref() != Some(&screen) {
        heard.seen = Some(screen);
        heard.changed = Some(now);
        return Some(QUIET);
    }
    let waited = now.duration_since(heard.changed?);
    if waited < QUIET {
        return Some(QUIET - waited);
    }
    heard.changed = None;
    let (done, input) = screen;
    if std::mem::take(&mut heard.rebase) {
        heard.said = done;
        heard.typed = Some(input);
        return None;
    }
    let text = new_lines(&heard.said, &done, heard.typed.as_deref()).join("\n");
    // While only the cursor's line changed (a command being typed, or edited after a pause), the prompt seen before
    // typing stays the one to look for.
    if done != heard.said || heard.typed.is_none() {
        heard.typed = Some(input);
    }
    heard.said = done;
    let text = text.trim_matches('\n');
    if !text.trim().is_empty() {
        heard.announcement = text.to_string();
        heard.count += 1;
    }
    None
}

/// The node screen readers announce: a polite live region with the last new output, beside the terminal.
fn announce(ui: &egui::Ui, id: egui::Id, at: Pos2, heard: &Heard) {
    if heard.count <= heard.muted {
        return;
    }
    let id = id.with("announcement").with(heard.count);
    ui.interact(Rect::from_min_size(at, Vec2::ZERO), id, Sense::hover());
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(egui::accesskit::Role::Status);
        node.set_live(egui::accesskit::Live::Polite);
        node.set_author_id("terminal.announcement");
        node.set_label(heard.announcement.as_str());
    });
}

// MARK: Marks

/// A mark sits in its line's first cell as an underline color nothing draws, so it moves with the line as output
/// scrolls and goes when the line is cleared or written over, as Terminal.app's do.
const MARK: AnsiColor = AnsiColor::Spec(Rgb { r: 0x4d, g: 0x41, b: 0x52 });

/// Marks the line the cursor is on (the first row of it, when it wraps): Return does it at a prompt, as Terminal.app
/// marks prompt lines.
pub fn mark_cursor_line<T: alacritty_terminal::event::EventListener>(term: &mut alacritty_terminal::Term<T>) {
    let columns = term.columns();
    let top = term.topmost_line();
    let mut line = term.grid().cursor.point.line;
    while line > top && term.grid()[Line(line.0 - 1)][Column(columns - 1)].flags.contains(Flags::WRAPLINE) {
        line = Line(line.0 - 1);
    }
    term.grid_mut()[line][Column(0)].set_underline_color(Some(MARK));
}

/// The marked lines, top to bottom.
pub fn marks<T>(term: &alacritty_terminal::Term<T>) -> Vec<Line> {
    let grid = term.grid();
    let (top, bottom) = (grid.topmost_line().0, grid.bottommost_line().0);
    (top..=bottom).map(Line).filter(|&line| grid[line][Column(0)].underline_color() == Some(MARK)).collect()
}

/// Jump to Previous Mark (⌘↑) or Next Mark (⌘↓): scrolls the mark before (or after) the last one jumped to, or
/// before the cursor's line, to the top of the view. Past the last mark it goes back to the bottom. False when
/// there's nowhere to go.
pub fn jump_to_mark(session: &Session, pane: &mut PaneUi, forward: bool) -> bool {
    let mut term = session.term.lock();
    let marks = marks(&term);
    let cursor = term.grid().cursor.point.line;
    let from = pane.mark_at.map(|m| m.0).unwrap_or(cursor);
    let target = if forward { marks.iter().copied().find(|&l| l > from && l < cursor) } else { marks.iter().rev().copied().find(|&l| l < from) };
    match target {
        Some(line) => {
            let offset = term.grid().display_offset() as i32;
            let wanted = (-line.0).clamp(0, term.history_size() as i32);
            term.scroll_display(Scroll::Delta(wanted - offset));
            pane.mark_at = Some((line, Instant::now()));
            true
        }
        None if forward && pane.mark_at.is_some() => {
            term.scroll_display(Scroll::Bottom);
            pane.mark_at = None;
            true
        }
        None => false,
    }
}

/// The last mark above the cursor's line: where the last command was typed.
fn last_mark<T>(term: &alacritty_terminal::Term<T>) -> Option<Line> {
    let cursor = term.grid().cursor.point.line;
    marks(term).into_iter().rev().find(|&l| l < cursor)
}

/// Select Last Command: selects the last command typed and what it printed, up to the prompt the cursor is on.
pub fn select_last_command(session: &Session) -> bool {
    let mut term = session.term.lock();
    let Some(start) = last_mark(&term) else { return false };
    let end = Line(term.grid().cursor.point.line.0 - 1);
    let mut selection = Selection::new(SelectionType::Lines, Point::new(start, Column(0)), Side::Left);
    selection.update(Point::new(end.max(start), term.last_column()), Side::Right);
    term.selection = Some(selection);
    drop(term);
    scroll_to_selection(session);
    true
}

/// Clear to Previous Mark (⌘L), as in Terminal.app: takes out the last command and what it printed, so the lines
/// before it run straight into the prompt. Lines above close the gap, and the scrollback's oldest rows go blank.
pub fn clear_to_previous_mark(session: &Session) -> bool {
    let mut term = session.term.lock();
    let Some(mark) = last_mark(&term) else { return false };
    let cursor = term.grid().cursor.point.line;
    let gap = cursor.0 - mark.0;
    let top = term.topmost_line();
    let grid = term.grid_mut();
    for line in (top.0..mark.0).rev() {
        let row = grid[Line(line)].clone();
        grid[Line(line + gap)] = row;
    }
    let blank = alacritty_terminal::term::cell::Cell::default();
    for line in top.0..top.0 + gap {
        grid[Line(line)].reset(&blank);
    }
    term.selection = None;
    true
}


/// A link in the terminal: the cells it covers and what it opens.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub start: Point,
    pub end: Point,
    pub target: ht_core::links::Target,
    /// Set by an OSC 8 escape: the text shown may differ from the target.
    pub osc8: bool,
    /// A path's file or folder on this computer, once the window has looked (None: not looked yet; Some(None):
    /// not there, or an address that isn't opened from a host's text, so not a link).
    pub path: Option<Option<std::path::PathBuf>>,
}

impl Link {
    pub fn contains(&self, point: Point) -> bool {
        self.start <= point && point <= self.end
    }

    /// Whether it opens anything: an address does unless it's refused; a path only once it's found on this computer.
    pub fn usable(&self) -> bool {
        match self.target {
            ht_core::links::Target::Url(_) => self.path != Some(None),
            ht_core::links::Target::Path(_) => matches!(self.path, Some(Some(_))),
        }
    }

    /// What the hover text shows: the address, or the file or folder.
    pub fn shown_target(&self) -> String {
        match (&self.target, &self.path) {
            (_, Some(Some(path))) => path.display().to_string(),
            (ht_core::links::Target::Url(url), _) | (ht_core::links::Target::Path(url), _) => url.clone(),
        }
    }
}

/// The key held to open a link with a click: ⌘ on the Mac, Ctrl on Linux and Windows.
pub fn link_key(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.mac_cmd } else { modifiers.ctrl }
}

/// The link at a cell: an OSC 8 link the program set, or a web address or path in the text of its line (wrapped
/// rows count as one line).
pub fn link_at(term: &alacritty_terminal::Term<crate::term::Listener>, point: Point) -> Option<Link> {
    let grid = term.grid();
    let columns = grid.columns();
    let (top, bottom) = (grid.topmost_line(), grid.bottommost_line());
    if point.line < top || point.line > bottom || point.column.0 >= columns {
        return None;
    }
    let wraps = |line: Line| grid[line][Column(columns - 1)].flags.contains(Flags::WRAPLINE);
    // A long line is looked at up to 20 rows either way.
    let mut first = point.line;
    while first > top && point.line.0 - first.0 < 20 && wraps(first - 1) {
        first -= 1;
    }
    let mut last = point.line;
    while last < bottom && last.0 - point.line.0 < 20 && wraps(last) {
        last += 1;
    }
    if let Some(link) = grid[point].hyperlink() {
        let same = |p: Point| grid[p].hyperlink().as_ref() == Some(&link);
        let mut start = point;
        loop {
            let previous = if start.column.0 > 0 { Point::new(start.line, start.column - 1) } else if start.line > first { Point::new(start.line - 1, Column(columns - 1)) } else { break };
            if !same(previous) {
                break;
            }
            start = previous;
        }
        let mut end = point;
        loop {
            let next = if end.column.0 + 1 < columns { Point::new(end.line, end.column + 1) } else if end.line < last { Point::new(end.line + 1, Column(0)) } else { break };
            if !same(next) {
                break;
            }
            end = next;
        }
        return Some(Link { start, end, target: ht_core::links::osc8_target(link.uri()), osc8: true, path: None });
    }
    let mut chars = Vec::new();
    let mut points = Vec::new();
    let mut at = None;
    let mut line = first;
    while line <= last {
        for column in 0..columns {
            let p = Point::new(line, Column(column));
            let cell = &grid[p];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            if p <= point {
                at = Some(chars.len());
            }
            chars.push(cell.c);
            points.push(p);
        }
        line += 1;
    }
    let (range, target) = ht_core::links::find_at(&chars, at?)?;
    Some(Link { start: points[range.start], end: points[range.end - 1], target, osc8: false, path: None })
}

impl PaneUi {
    /// The size of one cell, as last drawn.
    pub fn cell(&self) -> Vec2 {
        self.cell
    }

    /// Forgets a part-line of wheel scrolling, so the next turn of the wheel counts from zero.
    pub fn reset_scroll(&mut self) {
        self.scroll_rest = 0.0;
    }
}

#[derive(Default)]
pub struct FindState {
    pub query: String,
    pub current: Option<std::ops::RangeInclusive<Point>>,
    pub focus_field: bool,
    /// Aa: match upper and lower case exactly.
    pub case_sensitive: bool,
    /// .*: the query is a regular expression.
    pub regex: bool,
    /// Word: only whole words match.
    pub whole_word: bool,
}

impl FindState {
    /// A new, empty find bar whose field takes the keyboard.
    pub fn open() -> FindState {
        FindState { focus_field: true, ..FindState::default() }
    }

    /// The search as a regular expression, or None while a regular expression is incomplete.
    pub fn pattern(&self) -> Option<String> {
        let body = if self.regex { self.query.clone() } else { regex::escape(&self.query) };
        let body = if self.whole_word { format!(r"\b(?:{body})\b") } else { body };
        let pattern = if self.case_sensitive { body } else { format!("(?i){body}") };
        regex::Regex::new(&pattern).is_ok().then_some(pattern)
    }
}

/// What happened in the pane this frame that the window must act on.
#[derive(Default)]
pub struct PaneOutput {
    pub clicked: bool,
    pub resized: Option<(u16, u16)>,
    /// Text the user typed or pasted (MultiExec copies it to the other terminals).
    pub typed: Vec<u8>,
    pub response: Option<egui::Response>,
    /// Steps of Ctrl+wheel (⌘+wheel on the Mac) zoom: positive is bigger.
    pub zoom: i32,
    /// A mouse selection was just finished (copy on select).
    pub selected: bool,
    /// A middle-click the program didn't take: on Linux it pastes the primary selection.
    pub middle_clicked: bool,
    /// A ⌘-click (Ctrl-click on Linux and Windows) on a link: the window opens it.
    pub open_link: Option<Link>,
}

pub const PAD_X: f32 = 8.0;
pub const PAD_Y: f32 = 3.5;
/// The room right of the last column, where the scroll bar shows (as on the Mac, so 100 × 30 is 826 × 519 pt).
pub const PAD_RIGHT: f32 = 13.0;

impl Look {
    /// The terminal's face: the profile's font, or the stock face (SF Mono Terminal on the Mac).
    pub fn font(&self) -> FontId {
        FontId::new(self.font_size, self.font_family.clone())
    }

    /// Bold text: the stock face's bold, or the profile's font as it is.
    pub fn bold_font(&self) -> FontId {
        let family = if self.font_family == FontFamily::Monospace { FontFamily::Name("mono-bold".into()) } else { self.font_family.clone() };
        FontId::new(self.font_size, family)
    }
}

/// The size of one character cell in a font.
pub fn cell_size(ctx: &egui::Context, font: &FontId) -> Vec2 {
    ctx.fonts_mut(|fonts| {
        let width = fonts.glyph_width(font, 'M');
        let height = fonts.row_height(font);
        Vec2::new(width, height.ceil())
    })
}

/// Whether a pane has the focus, and whether its window does: keys reach it only when both do.
#[derive(Clone, Copy)]
pub struct Focus<'a> {
    pub pane: bool,
    pub window: bool,
    /// What screen readers call the terminal: its tab's name.
    pub name: &'a str,
}

/// Draws the pane into `rect` and handles its input.
pub fn show(ui: &mut egui::Ui, rect: Rect, id: egui::Id, session: &mut Session, look: &Look, pane: &mut PaneUi, focus: Focus) -> PaneOutput {
    let (focused, window_focused) = (focus.pane, focus.window);
    let mut out = PaneOutput::default();
    let ctx = ui.ctx().clone();
    let cell = cell_size(&ctx, &look.font());
    pane.cell = cell;
    let columns = (((rect.width() - PAD_X - PAD_RIGHT) / cell.x).floor() as i32).max(2) as u16;
    let rows = (((rect.height() - 2.0 * PAD_Y) / cell.y).floor() as i32).max(1) as u16;
    if (columns, rows) != (session.columns, session.rows) && !pane.settling {
        session.resize(columns, rows, cell.x as u16, cell.y as u16);
        out.resized = Some((columns, rows));
    }

    session.restore_when_settled();

    let response = ui.interact(rect, id, Sense::click_and_drag());
    // Screen readers find a terminal named after its tab.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Terminal, true, focus.name));
    if response.clicked() || response.drag_started() || response.secondary_clicked() {
        out.clicked = true;
        response.request_focus();
    }
    // The pane in use takes the keyboard when nothing has it, or when another terminal pane still does (after a
    // split or a pane switch); a pane no longer in use lets it go.
    let held_by_other_pane = ctx
        .memory(|m| m.focused())
        .is_some_and(|f| f != id && ctx.data(|d| d.get_temp::<bool>(f.with("is-terminal")).unwrap_or(false)));
    if focused
        && !response.has_focus()
        && pane.find.as_ref().is_none_or(|f| !f.focus_field)
        && (ctx.memory(|m| m.focused().is_none()) || held_by_other_pane)
    {
        response.request_focus();
    }
    if !focused && response.has_focus() {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    let has_focus = focused && (response.has_focus() || ctx.memory(|m| m.focused().is_none()));
    if response.has_focus() {
        // Keep Tab, arrows and Escape for the terminal instead of egui's focus moves.
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
        });
    }

    // The text sits 2 points lower than the even padding, as in the original (the bottom keeps 1.5 points).
    let origin = rect.min + Vec2::new(PAD_X, PAD_Y + 2.0);
    pane.origin = origin;
    describe_screen(ui, id, session, look, origin);
    if let Some(wait) = listen(session, &mut pane.heard, focused, ctx.cumulative_pass_nr(), Instant::now()) {
        ctx.request_repaint_after(wait);
    }
    announce(ui, id, origin, &pane.heard);
    let to_point = |pos: Pos2, display_offset: usize| -> (Point, Side) {
        let x = ((pos.x - origin.x) / cell.x).max(0.0);
        let col = (x.floor() as usize).min(columns as usize - 1);
        let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        let row = (((pos.y - origin.y) / cell.y).floor() as i32).clamp(0, rows as i32 - 1);
        (Point::new(Line(row - display_offset as i32), Column(col)), side)
    };

    // Input. With Allow Mouse Reporting off, programs don't get the mouse.
    let mut mode = *session.term.lock().mode();
    if pane.mouse_reporting_off {
        mode.remove(TermMode::MOUSE_MODE);
    }
    let mouse_mode = mode.intersects(TermMode::MOUSE_MODE);
    let shift = ui.input(|i| i.modifiers.shift);
    let link_key = link_key(ui.input(|i| i.modifiers));

    // The link under the pointer, kept while it's the same one so the window looks a path up only once.
    pane.link_shown = false;
    match response.hover_pos() {
        Some(pos) => {
            let term = session.term.lock();
            let (point, _) = to_point(pos, term.grid().display_offset());
            let found = link_at(&term, point);
            let same = |a: &Link, b: &Link| a.start == b.start && a.end == b.end && a.target == b.target;
            if !(found.as_ref().zip(pane.link.as_ref()).is_some_and(|(a, b)| same(a, b))) {
                pane.link = found;
            }
        }
        None => pane.link = None,
    }
    let mut link_clicked = false;
    // Not while a drag selects.
    if let Some(link) = pane.link.clone().filter(|l| (l.osc8 || link_key) && l.usable() && !response.dragged()) {
        pane.link_shown = true;
        if link_key {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let open_with = if cfg!(target_os = "macos") { "⌘-click" } else { "Ctrl+click" };
        let hint = format!("{}\n{open_with} to open it", link.shown_target());
        egui::Tooltip::always_open(ctx.clone(), ui.layer_id(), id.with("link"), egui::PopupAnchor::Pointer).gap(12.0).show(|ui| {
            ui.label(hint);
        });
        // A click with the key held opens it, even when the program has the mouse (a drag still selects).
        if link_key && response.clicked() {
            link_clicked = true;
            out.open_link = Some(link);
        }
    }

    if let Some(pos) = response.interact_pointer_pos().or_else(|| response.hover_pos()) {
        let display_offset = session.term.lock().grid().display_offset();
        let (point, side) = to_point(pos, display_offset);
        if link_clicked {
            // The click was the link's.
            session.term.lock().selection = None;
        } else if mouse_mode && !shift {
            report_mouse(ui, &response, session, mode, point, display_offset);
        } else {
            out.selected = select_with_mouse(ui, &response, session, pane, point, side);
            out.middle_clicked = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle)) && response.contains_pointer();
        }
    }
    if response.hovered() {
        // Ctrl+wheel (⌘+wheel on the Mac) zooms, as in Ptyxis and Hyper: egui turns it into a zoom factor, about
        // one step for each notch of the wheel.
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            // A turn the other way starts counting afresh.
            if pane.zoom_rest * zoom.ln() < 0.0 {
                pane.zoom_rest = 0.0;
            }
            pane.zoom_rest += zoom.ln();
            let steps = (pane.zoom_rest / ZOOM_NOTCH).trunc();
            pane.zoom_rest -= steps * ZOOM_NOTCH;
            out.zoom += steps as i32;
        }
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            scroll_wheel(session, pane, mode, scroll / cell.y, &response, ui, &to_point);
        }
    }

    if has_focus && window_focused {
        let events = ui.input(|i| i.events.clone());
        // Return marks the line it's pressed on, outside full-screen programs (as Terminal.app marks prompt lines).
        let enter = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, modifiers, .. } if !modifiers.ctrl && !modifiers.alt && !modifiers.command));
        if enter && !mode.contains(TermMode::ALT_SCREEN) {
            mark_cursor_line(&mut *session.term.lock());
            pane.mark_at = None;
        }
        for bytes in encode_events(&events, mode, look.option_as_meta, pane) {
            {
                let mut term = session.term.lock();
                term.scroll_display(Scroll::Bottom);
                term.selection = None;
            }
            session.send(&bytes);
            out.typed.extend_from_slice(&bytes);
        }
        // Tell the input method where the cursor is, so its candidate list opens under the line.
        let term = session.term.lock();
        let cursor = term.grid().cursor.point;
        let at = origin + Vec2::new(cursor.column.0 as f32 * cell.x, (cursor.line.0 + term.grid().display_offset() as i32) as f32 * cell.y);
        let cursor_rect = Rect::from_min_size(at, cell);
        pane.ime_rect = Some(cursor_rect);
        ctx.output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: egui::IMEPurpose::Terminal, rect, cursor_rect, should_interrupt_composition: false }));
    }

    paint(ui, rect, origin, session, look, pane, has_focus && window_focused);

    if let Some(until) = pane.flash_until {
        let now = Instant::now();
        if now < until {
            let (length, strongest) = if pane.flash_gentle { (0.5, 24.0) } else { (0.25, 60.0) };
            let left = (until - now).as_secs_f32() / length;
            ui.painter().rect_filled(rect, 0.0, Color32::from_white_alpha((left * strongest) as u8));
            ctx.request_repaint();
        } else {
            pane.flash_until = None;
        }
    }
    // The mark just jumped to keeps its tint for a moment (drawn under the text).
    if pane.mark_at.is_some_and(|(_, at)| at.elapsed().as_secs_f32() < 0.8) {
        ctx.request_repaint();
    }
    if let Some(until) = pane.size_badge_until {
        if Instant::now() < until {
            let text = format!("{columns} × {rows}");
            let galley = ui.painter().layout_no_wrap(text, FontId::proportional(18.0), Color32::WHITE);
            let badge = Rect::from_center_size(rect.center(), galley.size() + Vec2::new(24.0, 12.0));
            ui.painter().rect_filled(badge, 8.0, Color32::from_black_alpha(170));
            ui.painter().galley(badge.center() - galley.size() / 2.0, galley, Color32::WHITE);
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            pane.size_badge_until = None;
        }
    }
    pane.last_grid = (columns, rows);
    out.response = Some(response);
    out
}

/// The zoom factor's logarithm for one step, a little under a wheel notch's (egui gives exp(points / 200), and a
/// notch is 40 points), so each notch is one step.
const ZOOM_NOTCH: f32 = 0.18;

/// Selects with the mouse; true when a selection with text in it was just finished.
fn select_with_mouse(ui: &egui::Ui, response: &egui::Response, session: &mut Session, pane: &mut PaneUi, point: Point, side: Side) -> bool {
    let mut term = session.term.lock();
    // A press starts a selection; a drag that follows only extends it (counting the drag's start as another
    // click would make a plain drag select by words).
    if !pane.dragging && (response.drag_started_by(PointerButton::Primary) || response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed())) {
        let now = Instant::now();
        let clicks = match pane.last_click {
            Some((at, p, n)) if now.duration_since(at) < Duration::from_millis(400) && p.line == point.line && n < 3 => n + 1,
            _ => 1,
        };
        pane.last_click = Some((now, point, clicks));
        // A drag with Option (Ctrl on Linux and Windows, as in Ptyxis) selects a rectangle.
        let block = ui.input(|i| if cfg!(target_os = "macos") { i.modifiers.alt } else { i.modifiers.ctrl });
        let kind = match clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ if block => SelectionType::Block,
            _ => SelectionType::Simple,
        };
        if ui.input(|i| i.modifiers.shift)
            && let Some(selection) = term.selection.as_mut() {
                selection.update(point, side);
                pane.dragging = true;
                return false;
            }
        let mut selection = Selection::new(kind, point, side);
        if kind != SelectionType::Simple {
            selection.include_all();
        }
        term.selection = Some(selection);
        pane.dragging = true;
    } else if pane.dragging && response.dragged_by(PointerButton::Primary)
        && let Some(selection) = term.selection.as_mut() {
            selection.update(point, side);
        }
    if response.drag_stopped() || ui.input(|i| i.pointer.primary_released()) {
        let was_selecting = std::mem::take(&mut pane.dragging);
        if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            term.selection = None;
        }
        return was_selecting && term.selection.is_some();
    }
    false
}

fn report_mouse(ui: &egui::Ui, response: &egui::Response, session: &Session, mode: TermMode, point: Point, display_offset: usize) {
    let line = (point.line.0 + display_offset as i32).max(0) as usize;
    let col = point.column.0;
    let modifiers = ui.input(|i| i.modifiers);
    let mods = (if modifiers.shift { 4 } else { 0 }) + (if modifiers.alt { 8 } else { 0 }) + (if modifiers.ctrl { 16 } else { 0 });
    let send = |button: u8, pressed: bool, motion: bool| {
        let code = button + mods + if motion { 32 } else { 0 };
        let bytes = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{};{};{}{}", code, col + 1, line + 1, if pressed { 'M' } else { 'm' }).into_bytes()
        } else {
            let b = if pressed { code } else { 3 + mods };
            let enc = |v: usize| (32 + v + 1).min(255) as u8;
            vec![0x1b, b'[', b'M', 32 + b, enc(col), enc(line)]
        };
        session.write(&bytes);
    };
    let buttons = [(PointerButton::Primary, 0u8), (PointerButton::Middle, 1), (PointerButton::Secondary, 2)];
    for (button, code) in buttons {
        if ui.input(|i| i.pointer.button_pressed(button)) && response.contains_pointer() {
            send(code, true, false);
        }
        if ui.input(|i| i.pointer.button_released(button)) && response.contains_pointer() {
            send(code, false, false);
        }
    }
    let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
    if moved {
        let down = ui.input(|i| i.pointer.primary_down());
        if down && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            send(0, true, true);
        } else if !down && mode.contains(TermMode::MOUSE_MOTION) {
            send(3, true, true);
        }
    }
}

fn scroll_wheel(
    session: &mut Session,
    pane: &mut PaneUi,
    mode: TermMode,
    lines: f32,
    response: &egui::Response,
    ui: &egui::Ui,
    to_point: &dyn Fn(Pos2, usize) -> (Point, Side),
) {
    pane.scroll_rest += lines;
    let whole = pane.scroll_rest.trunc() as i32;
    if whole == 0 {
        return;
    }
    pane.scroll_rest -= whole as f32;
    if mode.intersects(TermMode::MOUSE_MODE) && !ui.input(|i| i.modifiers.shift) {
        let pos = response.hover_pos().unwrap_or_default();
        let (point, _) = to_point(pos, 0);
        let button = if whole > 0 { 64 } else { 65 };
        for _ in 0..whole.unsigned_abs().min(10) {
            let bytes = if mode.contains(TermMode::SGR_MOUSE) {
                format!("\x1b[<{};{};{}M", button, point.column.0 + 1, point.line.0.max(0) + 1).into_bytes()
            } else {
                vec![0x1b, b'[', b'M', 32 + button, (33 + point.column.0).min(255) as u8, (33 + point.line.0.max(0)).min(255) as u8]
            };
            session.write(&bytes);
        }
    } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let key: &[u8] = if whole > 0 { b"\x1bOA" } else { b"\x1bOB" };
        for _ in 0..whole.unsigned_abs().min(20) {
            session.write(key);
        }
    } else {
        session.term.lock().scroll_display(Scroll::Delta(whole));
    }
}

/// Turns one egui input event into the bytes a terminal program expects; None for events that aren't typing.
/// What a frame's input types into the terminal, one piece per event. With Option (Alt) as Meta, a key that typed
/// Esc+letter drops the Text event the system sends after it for the same key, so Alt+b is Esc b, not Esc b b.
pub fn encode_events(events: &[egui::Event], mode: TermMode, option_as_meta: bool, pane: &mut PaneUi) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut meta_typed = false;
    for event in events {
        if matches!(event, egui::Event::Text(_)) && std::mem::take(&mut meta_typed) {
            continue;
        }
        if let egui::Event::Key { pressed: true, modifiers, .. } = event {
            meta_typed = false;
            if let Some(bytes) = encode_event(event, mode, option_as_meta, pane) {
                meta_typed = option_as_meta && modifiers.alt && !modifiers.ctrl && bytes.len() > 1 && bytes[0] == 0x1b
                    && !bytes.starts_with(b"\x1b[") && !bytes.starts_with(b"\x1bO");
                if !bytes.is_empty() {
                    out.push(bytes);
                }
            }
            continue;
        }
        if let Some(bytes) = encode_event(event, mode, option_as_meta, pane).filter(|b| !b.is_empty()) {
            out.push(bytes);
        }
    }
    out
}

pub fn encode_event(event: &egui::Event, mode: TermMode, option_as_meta: bool, pane: &mut PaneUi) -> Option<Vec<u8>> {
    match event {
        egui::Event::Text(text) => {
            if !pane.preedit.is_empty() {
                return None;
            }
            Some(text.as_bytes().to_vec())
        }
        egui::Event::Ime(ime) => match ime {
            egui::ImeEvent::Preedit { text, .. } => {
                pane.preedit = text.clone();
                None
            }
            egui::ImeEvent::Commit(text) => {
                pane.preedit.clear();
                Some(text.as_bytes().to_vec())
            }
            _ => None,
        },
        egui::Event::Paste(text) => Some(paste_bytes(text, mode)),
        egui::Event::Key { key, pressed: true, modifiers, .. } => encode_key(*key, *modifiers, mode, option_as_meta),
        _ => None,
    }
}

/// Pasted text, wrapped for bracketed paste when the program asked for it. Control characters other than Tab and
/// line breaks are taken out first, as VTE and xterm do: an Esc in copied text could otherwise end the bracketed
/// paste early or send keys of its own, and a Ctrl+C could stop the program.
pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let clean: String = text.chars().filter(|&c| matches!(c, '\t' | '\r') || !c.is_control()).collect();
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.into_bytes()
    }
}

pub fn encode_key(key: Key, modifiers: Modifiers, mode: TermMode, option_as_meta: bool) -> Option<Vec<u8>> {
    // ⌘ combinations are the app's shortcuts, never typing.
    if modifiers.mac_cmd || (cfg!(not(target_os = "macos")) && modifiers.ctrl && modifiers.shift) {
        return None;
    }
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let mod_param = 1 + (modifiers.shift as u8) + 2 * (modifiers.alt as u8) + 4 * (modifiers.ctrl as u8);
    let csi = |final_byte: char| -> Vec<u8> {
        if mod_param > 1 {
            format!("\x1b[1;{mod_param}{final_byte}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if mod_param > 1 { format!("\x1b[{n};{mod_param}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() }
    };
    let bytes = match key {
        Key::Enter => b"\r".to_vec(),
        Key::Tab => {
            if modifiers.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        Key::Backspace => {
            if modifiers.alt && option_as_meta {
                b"\x1b\x7f".to_vec()
            } else if modifiers.ctrl {
                b"\x08".to_vec()
            } else {
                b"\x7f".to_vec()
            }
        }
        Key::Escape => b"\x1b".to_vec(),
        Key::ArrowUp => csi('A'),
        Key::ArrowDown => csi('B'),
        Key::ArrowRight => csi('C'),
        Key::ArrowLeft => csi('D'),
        Key::Home => csi('H'),
        Key::End => csi('F'),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::F1 => if mod_param > 1 { csi('P') } else { b"\x1bOP".to_vec() },
        Key::F2 => if mod_param > 1 { csi('Q') } else { b"\x1bOQ".to_vec() },
        Key::F3 => if mod_param > 1 { csi('R') } else { b"\x1bOR".to_vec() },
        Key::F4 => if mod_param > 1 { csi('S') } else { b"\x1bOS".to_vec() },
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ => {
            // Control and Option combinations with letters and symbols: egui sends no Text for these.
            let name = key.symbol_or_name();
            let ch = name.chars().next().filter(|_| name.chars().count() == 1)?;
            if modifiers.ctrl && !modifiers.alt {
                let c = ch.to_ascii_lowercase();
                let code = match c {
                    'a'..='z' => c as u8 - b'a' + 1,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '6' | '^' => 0x1e,
                    '-' | '_' | '7' | '/' => 0x1f,
                    ' ' | '2' | '@' => 0,
                    '8' => 0x7f,
                    _ => return None,
                };
                vec![code]
            } else if modifiers.alt && option_as_meta {
                let c = if modifiers.shift { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() };
                let mut v = vec![0x1b];
                if modifiers.ctrl && c.is_ascii_alphabetic() {
                    v.push(c.to_ascii_lowercase() as u8 - b'a' + 1);
                } else {
                    v.extend(c.to_string().as_bytes());
                }
                v
            } else {
                return None;
            }
        }
    };
    Some(bytes)
}

fn resolve(color: AnsiColor, palette: &Palette, colors: &alacritty_terminal::term::color::Colors) -> Color32 {
    let from_rgb = |rgb: Rgb| Color32::from_rgb(rgb.r, rgb.g, rgb.b);
    match color {
        AnsiColor::Spec(rgb) => from_rgb(rgb),
        AnsiColor::Indexed(i) => {
            colors[i as usize].map(from_rgb).unwrap_or_else(|| palette.indexed(i))
        }
        AnsiColor::Named(named) => {
            if let Some(rgb) = colors[named] {
                return from_rgb(rgb);
            }
            match named {
                NamedColor::Foreground | NamedColor::BrightForeground => palette.foreground,
                NamedColor::DimForeground => palette.foreground.gamma_multiply(0.66),
                NamedColor::Background => palette.background,
                NamedColor::Cursor => palette.cursor,
                n if (n as usize) < 16 => palette.ansi[n as usize],
                n => {
                    // Dim colors: the normal color, darker.
                    let base = (n as usize).saturating_sub(NamedColor::DimBlack as usize);
                    palette.ansi[base.min(7)].gamma_multiply(0.66)
                }
            }
        }
    }
}

/// One cell to draw: column, character, foreground, background, attributes, and whether it's selected.
pub(crate) type Cell = (usize, char, Color32, Color32, Flags, bool);

/// Where the terminal's cells are drawn: the window, or a picture (Take Screenshot).
pub(crate) trait Canvas {
    fn fill(&mut self, rect: Rect, color: Color32);
    /// Text laid out on one line, ready to place.
    fn layout(&mut self, text: &str, font: &FontId, color: Color32, italic: bool) -> std::sync::Arc<egui::Galley>;
    fn place(&mut self, left_top: Pos2, galley: std::sync::Arc<egui::Galley>, color: Color32);
    /// A line one point thick.
    fn line(&mut self, from: Pos2, to: Pos2, color: Color32);
}

impl Canvas for egui::Painter {
    fn fill(&mut self, rect: Rect, color: Color32) {
        self.rect_filled(rect, 0.0, color);
    }
    fn layout(&mut self, text: &str, font: &FontId, color: Color32, italic: bool) -> std::sync::Arc<egui::Galley> {
        self.layout_job(line_job(text, font, color, italic))
    }
    fn place(&mut self, left_top: Pos2, galley: std::sync::Arc<egui::Galley>, color: Color32) {
        // macOS draws terminal text with font smoothing, about one pixel heavier than plain rendering: a second
        // pass one pixel to the right gives the same weight without changing the glyphs' width.
        if cfg!(target_os = "macos") {
            let pixel = 1.0 / self.ctx().pixels_per_point();
            self.galley(left_top + Vec2::new(pixel, 0.0), galley.clone(), color);
        }
        self.galley(left_top, galley, color);
    }
    fn line(&mut self, from: Pos2, to: Pos2, color: Color32) {
        self.line_segment([from, to], Stroke::new(1.0, color));
    }
}

/// One line of text in one style. Italic text is the upright face leaning, as most terminals draw it when the face
/// has no italic of its own.
pub(crate) fn line_job(text: &str, font: &FontId, color: Color32, italic: bool) -> egui::text::LayoutJob {
    let format = egui::TextFormat { font_id: font.clone(), color, italics: italic, ..Default::default() };
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), format);
    job.wrap.max_width = f32::INFINITY;
    job
}

/// Where a line's letters stand, below its top.
fn baseline(galley: &egui::Galley) -> f32 {
    galley.rows.first().and_then(|row| row.glyphs.first().map(|g| row.pos.y + g.pos.y)).unwrap_or(0.0)
}

/// Copy as HTML, as in Ptyxis: the selected text in a `<pre>` with the terminal's background, and a span for
/// each run of one color, bold, italic or underline. None without a selection.
pub fn selection_html(session: &Session, palette: &Palette, font_name: &str) -> Option<String> {
    let term = session.term.lock();
    let range = term.selection.as_ref().and_then(|s| s.to_range(&*term))?;
    let colors = term.colors();
    let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    let escape = |ch: char, out: &mut String| match ch {
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '&' => out.push_str("&amp;"),
        '"' => out.push_str("&quot;"),
        c => out.push(c),
    };
    let mut lines: Vec<String> = Vec::new();
    for line in range.start.line.0..=range.end.line.0 {
        let row = &term.grid()[Line(line)];
        let last = term.last_column().0;
        let (from, to) = if range.is_block {
            (range.start.column.0, range.end.column.0)
        } else {
            (if line == range.start.line.0 { range.start.column.0 } else { 0 }, if line == range.end.line.0 { range.end.column.0 } else { last })
        };
        // Cells as (char, style); trailing blanks dropped, as the plain copy drops them.
        let mut cells: Vec<(char, String)> = Vec::new();
        for column in from..=to.min(last) {
            let cell = &row[Column(column)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let (ch, fg, bg) = styled(cell, palette, colors);
            let mut style = format!("color:{}", hex(fg));
            if bg != palette.background {
                style += &format!(";background-color:{}", hex(bg));
            }
            if cell.flags.intersects(Flags::BOLD) {
                style += ";font-weight:bold";
            }
            if cell.flags.intersects(Flags::ITALIC) {
                style += ";font-style:italic";
            }
            if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                style += ";text-decoration:underline";
            }
            cells.push((ch, style));
        }
        while cells.last().is_some_and(|(ch, _)| *ch == ' ') {
            cells.pop();
        }
        let mut out = String::new();
        let mut i = 0;
        while i < cells.len() {
            let style = &cells[i].1;
            out += &format!("<span style=\"{style}\">");
            while i < cells.len() && cells[i].1 == *style {
                escape(cells[i].0, &mut out);
                i += 1;
            }
            out += "</span>";
        }
        lines.push(out);
    }
    let family = font_name.replace('"', "");
    Some(format!(
        "<pre style=\"font-family:'{family}',monospace;background-color:{};color:{};padding:8px\">{}</pre>",
        hex(palette.background),
        hex(palette.foreground),
        lines.join("\n")
    ))
}

/// A grid cell's character and colors as drawn: dim, inverse and hidden applied.
pub(crate) fn styled(c: &alacritty_terminal::term::cell::Cell, palette: &Palette, colors: &alacritty_terminal::term::color::Colors) -> (char, Color32, Color32) {
    let mut fg = resolve(c.fg, palette, colors);
    let mut bg = resolve(c.bg, palette, colors);
    if c.flags.contains(Flags::DIM) {
        // Mixed with the background rather than see-through: the Mac draws text twice, which would undo half of it.
        fg = bg.to_opaque().lerp_to_gamma(fg, 0.66);
    }
    if c.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    let ch = if c.flags.contains(Flags::HIDDEN) { ' ' } else { c.c };
    (ch, fg, bg)
}

fn paint(ui: &egui::Ui, rect: Rect, origin: Pos2, session: &Session, look: &Look, pane: &PaneUi, focused: bool) {
    let cell = pane.cell;
    let mut painter = ui.painter_at(rect);
    let palette = &look.palette;
    let background = palette.background.gamma_multiply(look.background_opacity);
    painter.rect_filled(rect, 0.0, background);
    let term = session.term.lock();
    // The mark just jumped to: a tint under its line that fades over 0.8 s, the text kept in its own colours.
    if let Some((line, at)) = pane.mark_at {
        let left = 1.0 - at.elapsed().as_secs_f32() / 0.8;
        let row = line.0 + term.grid().display_offset() as i32;
        if left > 0.0 && row >= 0 && row < term.screen_lines() as i32 {
            let band = Rect::from_min_size(egui::pos2(rect.left(), origin.y + row as f32 * cell.y), Vec2::new(rect.width(), cell.y));
            painter.rect_filled(band, 0.0, palette.selection.gamma_multiply(0.6 * left));
        }
    }
    let content = term.renderable_content();
    let colors = content.colors;
    let display_offset = content.display_offset as i32;
    let selection = content.selection;
    let find = pane.find.as_ref().and_then(|f| f.current.clone());
    let regular = look.font();
    let cursor_point = content.cursor.point;
    let cursor_shape = content.cursor.shape;

    let mut rows: Vec<Vec<Cell>> = vec![Vec::new(); term.screen_lines()];
    for indexed in content.display_iter {
        let row = (indexed.point.line.0 + display_offset) as usize;
        if row >= rows.len() {
            continue;
        }
        let c = &indexed.cell;
        if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let (ch, mut fg, mut bg) = styled(c, palette, colors);
        let mut flags = c.flags;
        if pane.link_shown && pane.link.as_ref().is_some_and(|l| l.contains(indexed.point)) {
            flags.insert(Flags::UNDERLINE);
        }
        let selected = selection.is_some_and(|s| s.contains(indexed.point))
            || find.as_ref().is_some_and(|m| m.contains(&indexed.point));
        if selected {
            bg = palette.selection;
            if let Some(text) = palette.selected_text {
                fg = text;
            }
        }
        rows[row].push((indexed.point.column.0, ch, fg, bg, flags, selected));
    }
    draw_rows(&mut painter, origin, cell, &rows, look);

    // The cursor.
    if content.mode.contains(TermMode::SHOW_CURSOR) && cursor_shape != CursorShape::Hidden {
        let row = cursor_point.line.0 + display_offset;
        if row >= 0 && (row as usize) < rows.len() {
            let at = Pos2::new(origin.x + cursor_point.column.0 as f32 * cell.x, origin.y + row as f32 * cell.y);
            let wide = rows[row as usize]
                .iter()
                .find(|c| c.0 == cursor_point.column.0)
                .is_some_and(|c| c.4.contains(Flags::WIDE_CHAR));
            let r = Rect::from_min_size(at, Vec2::new(cell.x * if wide { 2.0 } else { 1.0 }, cell.y));
            let blink_off = look.cursor_blink && focused && {
                let t = ui.input(|i| i.time);
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                (t * 2.0) as i64 % 2 == 1
            };
            let shape = if focused { look.cursor_shape } else { CursorShape::HollowBlock };
            let shape = if cursor_shape == CursorShape::Block || cursor_shape == CursorShape::HollowBlock { shape } else { cursor_shape };
            if !blink_off {
                match shape {
                    CursorShape::Block => {
                        painter.rect_filled(r, 0.0, palette.cursor);
                        if let Some(c) = rows[row as usize].iter().find(|c| c.0 == cursor_point.column.0)
                            && c.1 != ' ' {
                                let fg = palette.cursor_text.unwrap_or(palette.background);
                                let row = [(c.0, c.1, fg, palette.cursor, c.4 & (Flags::WIDE_CHAR | Flags::BOLD_ITALIC), false)];
                                let top = Pos2::new(origin.x, r.min.y);
                                draw_rows(&mut painter, top, cell, &[row.to_vec()], look);
                            }
                    }
                    CursorShape::Underline => {
                        painter.rect_filled(Rect::from_min_max(Pos2::new(r.min.x, r.max.y - 2.0), r.max), 0.0, palette.cursor);
                    }
                    CursorShape::Beam => {
                        painter.rect_filled(Rect::from_min_size(r.min, Vec2::new(2.0, cell.y)), 0.0, palette.cursor);
                    }
                    _ => {
                        painter.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.0, palette.cursor), egui::StrokeKind::Inside);
                    }
                }
            }
            if !pane.preedit.is_empty() {
                let galley = painter.layout_no_wrap(pane.preedit.clone(), regular.clone(), palette.foreground);
                let box_rect = Rect::from_min_size(at, Vec2::new(galley.size().x, cell.y));
                painter.rect_filled(box_rect, 0.0, palette.background);
                painter.galley(at, galley, palette.foreground);
                painter.line_segment([box_rect.left_bottom(), box_rect.right_bottom()], Stroke::new(1.0, palette.foreground));
            }
        }
    }
}

/// Draws rows of cells from `origin`: each row's backgrounds, then its text. Runs of plain ASCII with one style draw
/// as one string; everything else draws cell by cell.
pub(crate) fn draw_rows(canvas: &mut impl Canvas, origin: Pos2, cell: Vec2, rows: &[Vec<Cell>], look: &Look) {
    let palette = &look.palette;
    let regular = look.font();
    let bold = look.bold_font();
    for (row, cells) in rows.iter().enumerate() {
        let y = origin.y + row as f32 * cell.y;
        for &(col, _, _, bg, flags, _) in cells {
            if bg != palette.background {
                let width = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
                canvas.fill(Rect::from_min_size(Pos2::new(origin.x + col as f32 * cell.x, y), Vec2::new(cell.x * width, cell.y)), bg);
            }
        }
        let mut i = 0;
        while i < cells.len() {
            let (col, ch, fg, _, flags, _) = cells[i];
            if ch == ' ' || ch == '\0' {
                decorate(canvas, origin, cell, col, row, fg, flags);
                i += 1;
                continue;
            }
            let font = if flags.contains(Flags::BOLD) { &bold } else { &regular };
            let italic = flags.contains(Flags::ITALIC);
            if ch.is_ascii() {
                let mut text = String::new();
                let mut j = i;
                let mut next_col = col;
                while j < cells.len() {
                    let (c2, ch2, fg2, _, flags2, _) = cells[j];
                    if c2 != next_col || !ch2.is_ascii() || fg2 != fg || (flags2 ^ flags).intersects(Flags::BOLD_ITALIC) || ch2 == '\0' {
                        break;
                    }
                    text.push(ch2);
                    decorate(canvas, origin, cell, c2, row, fg, flags2);
                    next_col += 1;
                    j += 1;
                }
                let trimmed = text.trim_end();
                if !trimmed.is_empty() {
                    let galley = canvas.layout(trimmed, font, fg, italic);
                    canvas.place(Pos2::new(origin.x + col as f32 * cell.x, y), galley, fg);
                }
                i = j;
            } else {
                let width = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
                // Centered in its cells, on the line the letters beside it stand on: its own face may have other heights.
                let galley = canvas.layout(ch.encode_utf8(&mut [0; 4]), font, fg, italic);
                let line = baseline(&canvas.layout("M", font, fg, false));
                let x = origin.x + (col as f32 + width / 2.0) * cell.x - galley.size().x / 2.0;
                let mut down = line - baseline(&galley);
                // A wide character taller than the letters' row has room over it keeps inside its row (Consolas with
                // YaHei on Windows).
                if flags.contains(Flags::WIDE_CHAR)
                    && let Some((row, glyph)) = galley.rows.first().and_then(|r| r.glyphs.first().map(|g| (r, g)))
                {
                    let top = row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y;
                    down = down.min(cell.y - top - glyph.uv_rect.size.y).max(-top);
                }
                canvas.place(Pos2::new(x, y + down), galley, fg);
                decorate(canvas, origin, cell, col, row, fg, flags);
                i += 1;
            }
        }
    }
}

fn decorate(canvas: &mut impl Canvas, origin: Pos2, cell: Vec2, col: usize, row: usize, fg: Color32, flags: Flags) {
    if !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
        return;
    }
    let x0 = origin.x + col as f32 * cell.x;
    let y0 = origin.y + row as f32 * cell.y;
    if flags.intersects(Flags::ALL_UNDERLINES) {
        let y = y0 + cell.y - 1.5;
        canvas.line(Pos2::new(x0, y), Pos2::new(x0 + cell.x, y), fg);
    }
    if flags.contains(Flags::STRIKEOUT) {
        let y = y0 + cell.y / 2.0;
        canvas.line(Pos2::new(x0, y), Pos2::new(x0 + cell.x, y), fg);
    }
}

/// Finds the query (with the bar's Aa, .* and Word choices) from the current match or the bottom, and selects and
/// scrolls to it.
pub fn find(session: &Session, find: &mut FindState, backwards: bool) -> bool {
    if find.query.is_empty() {
        find.current = None;
        return false;
    }
    let Some(Ok(mut search)) = find.pattern().map(|p| RegexSearch::new(&p)) else {
        return false;
    };
    let mut term = session.term.lock();
    let origin = match (&find.current, backwards) {
        (Some(m), false) => *m.end(),
        (Some(m), true) => *m.start(),
        (None, _) => {
            // Start from the match nearest the prompt: the cursor, searching upwards.
            let p = term.grid().cursor.point;
            Point::new(p.line, Column(term.columns().saturating_sub(1)))
        }
    };
    let direction = if backwards || find.current.is_none() { Direction::Left } else { Direction::Right };
    let origin = if find.current.is_some() {
        if backwards {
            origin.sub(&*term, alacritty_terminal::index::Boundary::None, 1)
        } else {
            origin.add(&*term, alacritty_terminal::index::Boundary::None, 1)
        }
    } else {
        origin
    };
    let found = term.search_next(&mut search, origin, direction, Side::Left, None);
    match found {
        Some(m) => {
            scroll_into_view(&mut term, m.start().line);
            find.current = Some(m);
            true
        }
        None => {
            find.current = None;
            false
        }
    }
}

/// Jump to Selection (⌘J): scrolls the selected text into the middle of the view when it's out of sight.
pub fn scroll_to_selection(session: &Session) {
    let mut term = session.term.lock();
    let Some(range) = term.selection.as_ref().and_then(|s| s.to_range(&*term)) else { return };
    scroll_into_view(&mut term, range.start.line);
}

/// Scrolls a line that's out of sight into the middle of the view.
fn scroll_into_view<T: alacritty_terminal::event::EventListener>(term: &mut alacritty_terminal::Term<T>, line: alacritty_terminal::index::Line) {
    let screen = term.screen_lines() as i32;
    let offset = term.grid().display_offset() as i32;
    let visible_top = -offset;
    if line.0 < visible_top || line.0 >= visible_top + screen {
        let target = (-line.0 + screen / 2).clamp(0, term.history_size() as i32);
        term.scroll_display(Scroll::Delta(target - offset));
    }
}

/// The session's newest `lines` lines with their colors and styles, as text a terminal can show again (session
/// restore). It's made from the grid, so it holds only characters and style codes, nothing a program could have
/// hidden in its output. A full-screen program's screen isn't part of it.
pub fn restorable(session: &Session, lines: usize) -> Vec<u8> {
    let term = session.term.lock();
    let grid = term.grid();
    let (columns, cursor) = (term.columns(), grid.cursor.point.line.0);
    let bottom = if term.mode().contains(TermMode::ALT_SCREEN) { -1 } else { term.bottommost_line().0 };
    let filled = |line: i32| (0..columns).any(|c| !matches!(grid[Line(line)][Column(c)].c, ' ' | '\0'));
    let mut last = bottom;
    while last >= term.topmost_line().0 && !filled(last) && last > cursor.min(bottom) - 1 {
        last -= 1;
    }
    let first = term.topmost_line().0.max(last - lines as i32 + 1);
    let mut out = String::new();
    let plain = (AnsiColor::Named(NamedColor::Foreground), AnsiColor::Named(NamedColor::Background), Flags::empty());
    for line in first..=last {
        let row = &grid[Line(line)];
        let wraps = row[Column(columns - 1)].flags.contains(Flags::WRAPLINE);
        let mut end = columns;
        while !wraps && end > 0 && matches!(row[Column(end - 1)].c, ' ' | '\0' | '\t') && row[Column(end - 1)].bg == plain.1 {
            end -= 1;
        }
        let mut style = plain;
        for column in 0..end {
            let cell = &row[Column(column)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let shown = Flags::BOLD | Flags::DIM | Flags::ITALIC | Flags::UNDERLINE | Flags::INVERSE | Flags::HIDDEN | Flags::STRIKEOUT;
            let wanted = (cell.fg, cell.bg, cell.flags & shown);
            if wanted != style {
                out += &style_code(wanted);
                style = wanted;
            }
            out.push(if cell.c.is_control() { ' ' } else { cell.c });
            out.extend(cell.zerowidth().into_iter().flatten().filter(|c| !c.is_control()));
        }
        if style != plain {
            out += "\x1b[0m";
        }
        if !wraps || line == last {
            out += "\r\n";
        }
    }
    out.into_bytes()
}

fn style_code((fg, bg, flags): (AnsiColor, AnsiColor, Flags)) -> String {
    let mut codes = vec!["0".to_string()];
    for (flag, code) in [(Flags::BOLD, 1), (Flags::DIM, 2), (Flags::ITALIC, 3), (Flags::UNDERLINE, 4), (Flags::INVERSE, 7), (Flags::HIDDEN, 8), (Flags::STRIKEOUT, 9)] {
        if flags.contains(flag) {
            codes.push(code.to_string());
        }
    }
    let mut color = |color: AnsiColor, base: usize| match color {
        AnsiColor::Named(n) if (n as usize) < 8 => codes.push((base + n as usize).to_string()),
        AnsiColor::Named(n) if (n as usize) < 16 => codes.push((base + 60 + n as usize - 8).to_string()),
        AnsiColor::Named(_) => {}
        AnsiColor::Indexed(i) => codes.push(format!("{};5;{i}", base + 8)),
        AnsiColor::Spec(c) => codes.push(format!("{};2;{};{};{}", base + 8, c.r, c.g, c.b)),
    };
    color(fg, 30);
    color(bg, 40);
    format!("\x1b[{}m", codes.join(";"))
}

/// The whole text of the terminal, scrollback included (Export Text As, the test bridge).
pub fn all_text(session: &Session) -> String {
    let term = session.term.lock();
    let top = Point::new(term.topmost_line(), Column(0));
    let bottom = Point::new(term.bottommost_line(), term.last_column());
    let text = term.bounds_to_string(top, bottom);
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end()).collect();
    let mut joined = lines.join("\n");
    while joined.ends_with('\n') {
        joined.pop();
    }
    joined.trim_start_matches('\n').to_string()
}

/// Tells screen readers what the screen shows, line by line, with the caret at the terminal's cursor (only while
/// assistive technology is listening: otherwise egui has no tree to build).
fn describe_screen(ui: &egui::Ui, id: egui::Id, session: &Session, look: &Look, origin: Pos2) {
    if ui.ctx().accesskit_node_builder(id, |node| node.set_author_id("terminal")).is_none() {
        return;
    }
    let (text, caret) = screen_with_caret(session);
    let galley = ui.painter().layout_no_wrap(text, look.font(), Color32::WHITE);
    let caret = egui::text_selection::CCursorRange::one(egui::text::CCursor::new(caret));
    egui::text_selection::accesskit_text::update_accesskit_for_text_widget(
        ui.ctx(),
        id,
        Some(caret),
        egui::emath::TSTransform::from_translation(origin.to_vec2()),
        &galley,
    );
}

/// The visible screen's lines and the cursor's place in them, in characters (lines padded to reach the cursor).
pub fn screen_with_caret(session: &Session) -> (String, usize) {
    let mut lines: Vec<String> = screen_text(session).split('\n').map(String::from).collect();
    let term = session.term.lock();
    let cursor = term.grid().cursor.point;
    let row = cursor.line.0 + term.grid().display_offset() as i32;
    drop(term);
    if row < 0 || row as usize >= lines.len() {
        return (lines.join("\n"), 0);
    }
    let (row, column) = (row as usize, cursor.column.0);
    let line = &mut lines[row];
    let have = line.chars().count();
    if have < column {
        line.extend(std::iter::repeat_n(' ', column - have));
    }
    let caret = lines[..row].iter().map(|l| l.chars().count() + 1).sum::<usize>() + column;
    (lines.join("\n"), caret)
}

/// The visible screen's text.
pub fn screen_text(session: &Session) -> String {
    let term = session.term.lock();
    let offset = term.grid().display_offset() as i32;
    let top = Point::new(Line(-offset), Column(0));
    let bottom = Point::new(Line(term.screen_lines() as i32 - 1 - offset), term.last_column());
    term.bounds_to_string(top, bottom).lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n")
}

/// How many times `query` appears in the terminal, scrollback included, ignoring case.
pub fn count_matches(session: &Session, query: &str) -> usize {
    if query.is_empty() {
        return 0;
    }
    let needle = query.to_lowercase();
    all_text(session).to_lowercase().lines().map(|l| l.matches(needle.as_str()).count()).sum()
}

/// The text of the current find match, or of the selection.
pub fn current_match_text(session: &Session, find: Option<&FindState>) -> Option<String> {
    let term = session.term.lock();
    if let Some(m) = find.and_then(|f| f.current.clone()) {
        return Some(term.bounds_to_string(*m.start(), *m.end()));
    }
    term.selection_to_string()
}

#[cfg(test)]
mod meta_tests {
    use super::*;

    fn key(key: Key, alt: bool) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers { alt, ..Modifiers::NONE } }
    }

    #[test]
    fn alt_as_meta_types_esc_and_the_letter_once() {
        let mut pane = PaneUi::default();
        let events = [key(Key::B, true), egui::Event::Text("b".into()), key(Key::F, false), egui::Event::Text("f".into())];
        let typed: Vec<u8> = encode_events(&events, TermMode::empty(), true, &mut pane).concat();
        assert_eq!(typed, b"\x1bbf");
        // Without Meta, Option types what the system gives (∫ on the Mac).
        let events = [key(Key::B, true), egui::Event::Text("∫".into())];
        let typed: Vec<u8> = encode_events(&events, TermMode::empty(), false, &mut pane).concat();
        assert_eq!(typed, "∫".as_bytes());
    }
}

#[cfg(test)]
mod find_tests {
    use super::FindState;

    fn matches(state: &FindState, text: &str) -> bool {
        state.pattern().is_some_and(|p| regex::Regex::new(&p).unwrap().is_match(text))
    }

    #[test]
    fn the_find_bar_options_shape_the_search() {
        let mut s = FindState { query: "err".into(), ..FindState::default() };
        assert!(matches(&s, "ERROR") && matches(&s, "a.err"));
        s.case_sensitive = true;
        assert!(!matches(&s, "ERROR") && matches(&s, "stderr"));
        s.whole_word = true;
        assert!(!matches(&s, "stderr") && matches(&s, "an err here"));
        let mut r = FindState { query: "a.c".into(), ..FindState::default() };
        assert!(!matches(&r, "abc"));
        r.regex = true;
        assert!(matches(&r, "abc"));
        r.query = "(".into();
        assert!(r.pattern().is_none(), "an incomplete regular expression finds nothing");
    }
}

#[cfg(test)]
mod announce_tests {
    use super::new_lines;

    fn lines(text: &str) -> Vec<String> {
        text.split('|').filter(|l| !l.is_empty()).map(String::from).collect()
    }

    #[test]
    fn new_output_is_read_without_the_typed_command() {
        // The prompt line, now holding the typed command, is the first new line; the output follows it.
        let p = Some("$");
        assert_eq!(new_lines(&lines("login|"), &lines("login|$ echo hi|hi|"), p), lines("hi|"));
        // Output that scrolled the screen keeps only what's new.
        assert_eq!(new_lines(&lines("a|b|c|"), &lines("c|$ seq 2|1|2|"), p), lines("1|2|"));
        // After a clear, the command was typed on the top line.
        assert_eq!(new_lines(&[], &lines("$ ls|x|"), p), lines("x|"));
        // Windows' console can put a blank line above the typed one.
        let old = vec!["a".to_string()];
        let now = vec!["a".to_string(), String::new(), "$ echo NE^W".to_string(), "NEW".to_string()];
        assert_eq!(new_lines(&old, &now, p), lines("NEW|"));
        // Only the first line with text can be the typed one: a later line starting like the prompt is output.
        let now = vec!["a".to_string(), "$ ls".to_string(), "x".to_string(), String::new(), "$ y".to_string()];
        assert_eq!(new_lines(&old, &now, p), vec!["x".to_string(), String::new(), "$ y".to_string()]);
        // A slow command: the screen settled after Return with the cursor on an empty line, so all that follows is
        // output, its first line too.
        assert_eq!(new_lines(&lines("$ sleep 1; echo hi|"), &lines("$ sleep 1; echo hi|hi|"), Some("")), lines("hi|"));
        assert_eq!(new_lines(&lines("a|"), &lines("a|64 bytes|"), None), lines("64 bytes|"));
        // Output that starts with no prompt (a job's "Done" above the prompt) is read whole.
        assert_eq!(new_lines(&lines("a|"), &lines("a|[1]+ Done|"), p), lines("[1]+ Done|"));
        // The first output of a new terminal is all read.
        assert_eq!(new_lines(&[], &lines("Last login|"), None), lines("Last login|"));
        // Output longer than the screen: everything on it is new.
        assert_eq!(new_lines(&lines("a|b|"), &lines("7|8|9|"), p), lines("7|8|9|"));
        // Typing without Return announces nothing.
        assert!(new_lines(&lines("a|b|"), &lines("a|b|"), p).is_empty());
    }
}

#[cfg(test)]
mod paste_tests {
    use super::{TermMode, paste_bytes};

    #[test]
    fn a_paste_loses_its_control_characters_but_keeps_tabs_and_lines() {
        let text = "ls\t-l\u{1b}[201~\u{3}\u{7f}\u{9b}x\r\nnext\n";
        assert_eq!(paste_bytes(text, TermMode::empty()), b"ls\t-l[201~x\rnext\r");
        assert_eq!(paste_bytes(text, TermMode::BRACKETED_PASTE), b"\x1b[200~ls\t-l[201~x\rnext\r\x1b[201~");
    }
}
