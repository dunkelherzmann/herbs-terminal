//! The terminal inspector: a small window that shows, as it happens, what the focused terminal runs and how it's set
//! up, as Terminal.app's and Ptyxis's inspectors do. It follows the window's current tab and pane.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::TermMode;
use egui::{FontId, Key, Rect, pos2, vec2};

use crate::tab::{Connection, Tab};
use crate::theme::Chrome;
use crate::window::Shared;

pub const TITLE: &str = "Terminal Inspector";
const WIDTH: f32 = 420.0;
const ROW: f32 = 20.0;
/// The values' column.
const VALUES: f32 = 130.0;

/// The inspector's rows: groups of (label, value, what it is).
pub type Groups = Vec<(&'static str, Vec<(&'static str, String, &'static str)>)>;

pub struct Inspector {
    pub viewport: egui::ViewportId,
    /// The rows, read by the main window, which has the terminal.
    pub groups: Groups,
}

impl Inspector {
    pub fn new(id: u64) -> Inspector {
        Inspector { viewport: egui::ViewportId::from_hash_of(("inspector", id)), groups: Vec::new() }
    }

    pub fn size(&self) -> egui::Vec2 {
        let rows: usize = self.groups.iter().map(|g| g.1.len()).sum();
        vec2(WIDTH, crate::titlebar::band_allowance() + 32.0 + self.groups.len() as f32 * 34.0 + rows as f32 * ROW)
    }

    /// Draws the window; false when it was closed.
    pub fn show(&self, ctx: &egui::Context, chrome: &Chrome) -> bool {
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size(self.size())
            .with_resizable(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_decorations(!crate::titlebar::OWN_FRAME);
        ctx.show_viewport_immediate(self.viewport, builder, |ui, _class| {
            crate::theme::follow_scheme(ui.ctx());
            let close = ui.ctx().input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape) || i.key_pressed(Key::W) && i.modifiers.command);
            self.window(ui, chrome);
            // What runs and where the cursor is change on their own.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            !close
        })
    }

    /// The whole window: on Linux its title band and outline, and the contents below. Tests call it too.
    pub fn window(&self, ui: &mut egui::Ui, chrome: &Chrome) {
        let rest = crate::titlebar::title_band(ui, Some(TITLE), false, chrome);
        ui.painter().rect_filled(rest, 0.0, chrome.panel);
        let mut y = rest.top() + 14.0;
        let (left, right) = (rest.left() + 20.0, rest.right() - 20.0);
        for (heading, rows) in &self.groups {
            let font = FontId::new(13.0, egui::FontFamily::Name(crate::fonts::UI_TITLE.into()));
            ui.painter().text(pos2(left, y + ROW / 2.0), egui::Align2::LEFT_CENTER, heading, font, chrome.text);
            y += ROW + 2.0;
            for (label, value, hint) in rows {
                ui.painter().text(pos2(left, y + ROW / 2.0), egui::Align2::LEFT_CENTER, label, FontId::proportional(13.0), chrome.secondary);
                let room = Rect::from_min_max(pos2(left + VALUES, y), pos2(right, y + ROW));
                let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)));
                // Selectable, so a process ID or a folder can be copied.
                let r = cell.add(egui::Label::new(egui::RichText::new(value).size(13.0).color(chrome.text)).truncate().selectable(true));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {value}")));
                r.on_hover_text(format!("{value}\n{hint}"));
                y += ROW;
            }
            y += 12.0;
        }
        crate::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), false, chrome);
    }
}

/// What the inspector shows of a tab's focused terminal.
pub fn groups(tab: &Tab, shared: &Shared) -> Groups {
    let Some(pane) = tab.focused_pane() else { return Vec::new() };
    let on = |yes: bool| if yes { "On" } else { "Off" }.to_string();
    let session = &pane.session;
    let (mode, cursor, history, offset) = {
        let term = session.term.lock();
        (*term.mode(), term.grid().cursor.point, term.history_size(), term.grid().display_offset())
    };
    let profile = shared.settings.profile(pane.profile.as_deref());
    let look = shared.look_in(pane.profile.as_deref(), tab.zoom);
    let program = match session.foreground() {
        Some((pid, name)) => format!("{name} ({pid})"),
        None if pane.exited => "None: the shell has ended".into(),
        None => "The shell".into(),
    };
    let connection = match &tab.connection {
        Connection::Connected { user, host, port, .. } if *port == 22 => format!("{user}@{host}"),
        Connection::Connected { user, host, port, .. } => format!("{user}@{host}:{port}"),
        Connection::Connecting { target } => format!("Connecting to {target}"),
        _ => "This computer".into(),
    };
    let cell = pane.ui.cell();
    let mouse = if pane.ui.mouse_reporting_off {
        "Not allowed".to_string()
    } else {
        on(mode.intersects(TermMode::MOUSE_MODE))
    };
    vec![
        (
            "Terminal",
            vec![
                ("Tab", tab.name(), "The tab's name."),
                ("Profile", profile.name.clone(), "The profile this terminal uses."),
                ("Size", format!("{} × {}", session.columns, session.rows), "Columns × rows."),
                ("Cell", format!("{:.1} × {:.1} pt, text {} pt", cell.x, cell.y, look.font_size), "The size of one character, and of the text."),
                ("Cursor", format!("column {}, row {}", cursor.column.0 + 1, cursor.line.0 + 1), "Where the program's cursor is, counted from 1."),
                ("Scrollback", if offset > 0 { format!("{history} lines, {offset} back") } else { format!("{history} lines") }, "Lines scrolled off the top, and how far back the view is."),
                ("Read-only", on(session.read_only), "Whether typing is kept from the program (Shell ▸ Read-Only)."),
            ],
        ),
        (
            "Program",
            vec![
                ("Shell process", session.shell_pid().to_string(), "The shell's process ID."),
                ("Running", program, "The program in front, and its process ID."),
                ("Folder", pane.folder().unwrap_or_else(|| "Unknown".into()), "The folder the shell is in, on this computer."),
                ("Connected to", connection, "The account and host this tab is logged in to."),
                ("Terminal type", "xterm-256color".into(), "What programs are told the terminal is (TERM)."),
            ],
        ),
        (
            "Modes",
            vec![
                ("Screen", if mode.contains(TermMode::ALT_SCREEN) { "Alternate" } else { "Main" }.into(), "Full-screen programs such as vim use the alternate screen."),
                ("Mouse reporting", mouse, "Whether the program gets the mouse."),
                ("Bracketed paste", on(mode.contains(TermMode::BRACKETED_PASTE)), "Whether the program asked for pastes to be marked."),
                ("Cursor keys", if mode.contains(TermMode::APP_CURSOR) { "Application" } else { "Normal" }.into(), "How the arrow keys are sent."),
                ("Focus reporting", on(mode.contains(TermMode::FOCUS_IN_OUT)), "Whether the program asked to be told when the window comes to the front."),
                ("Line wrap", on(mode.contains(TermMode::LINE_WRAP)), "Whether text past the last column goes to the next row."),
            ],
        ),
    ]
}

/// Example rows, for the window test's picture.
pub fn sample() -> Groups {
    vec![
        (
            "Terminal",
            vec![
                ("Tab", "Build Logs".into(), ""),
                ("Profile", "Basic".into(), ""),
                ("Size", "80 × 24".into(), ""),
                ("Cell", "8.0 × 16.0 pt, text 13 pt".into(), ""),
                ("Cursor", "column 3, row 24".into(), ""),
                ("Scrollback", "1204 lines".into(), ""),
                ("Read-only", "Off".into(), ""),
            ],
        ),
        (
            "Program",
            vec![
                ("Shell process", "48213".into(), ""),
                ("Running", "ssh (48390)".into(), ""),
                ("Folder", "/Users/parity/Projects/herbs-terminal/a-folder-with-a-long-name".into(), ""),
                ("Connected to", "admin@web1".into(), ""),
                ("Terminal type", "xterm-256color".into(), ""),
            ],
        ),
        (
            "Modes",
            vec![
                ("Screen", "Main".into(), ""),
                ("Mouse reporting", "Off".into(), ""),
                ("Bracketed paste", "On".into(), ""),
                ("Cursor keys", "Normal".into(), ""),
                ("Focus reporting", "Off".into(), ""),
                ("Line wrap", "On".into(), ""),
            ],
        ),
    ]
}
