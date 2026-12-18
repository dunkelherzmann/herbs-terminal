//! Take Screenshot: the whole session, scrollback included, as one picture taller than the view.

mod common;

use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use egui::{Color32, ColorImage};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use herbs_terminal::picture::MAX_HEIGHT;
use herbs_terminal::term::{Launch, Session};
use herbs_terminal::termview::{self, Focus, Look, PaneUi, PAD_X, PAD_Y};

struct State {
    session: Session,
    look: Look,
    pane: PaneUi,
}

/// A terminal pane in a 520 × 340 point window whose shell prints `lines` lines: the first in pure red, the last in
/// pure green, numbered lines between. Returns it once the last line is printed, with the picture Take Screenshot
/// makes of it (also saved as `target/pictures/<name>.png`).
fn printed(lines: usize, name: &str) -> (Harness<'static, State>, ColorImage) {
    let (shared, dir) = common::shared(name);
    let look = shared.look(None);
    let launch = Launch { columns: 60, rows: 20, scrollback: 5000, ..printing(lines, &dir) };
    let session = Session::start(launch, std::sync::Arc::new(|| {})).expect("a shell starts");
    let state = State { session, look, pane: PaneUi::default() };
    let mut h = common::harness([520.0, 340.0], state, |ui, s| {
        let rect = ui.max_rect();
        termview::show(ui, rect, egui::Id::unique("pane"), &mut s.session, &s.look, &mut s.pane, Focus { pane: true, window: true, name: "Terminal 1" });
    });
    h.run();
    let started = Instant::now();
    while !termview::all_text(&h.state().session).contains("LAST LINE") {
        assert!(started.elapsed() < Duration::from_secs(15), "the shell didn't print its lines");
        std::thread::sleep(Duration::from_millis(50));
        h.run();
    }
    h.run();
    let ctx = h.ctx.clone();
    let picture = herbs_terminal::picture::session(&ctx, &h.state().session, &h.state().look);
    let [w, height] = picture.resolution();
    let bytes: Vec<u8> = picture.pixels().iter().flat_map(|p| p.to_array()).collect();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    std::fs::create_dir_all(&dir).unwrap();
    image::RgbaImage::from_raw(w as u32, height as u32, bytes).unwrap().save(dir.join(format!("{name}.png"))).unwrap();
    (h, picture)
}

/// A shell that prints the session: `/bin/sh` on the Mac and Linux.
#[cfg(unix)]
fn printing(lines: usize, _dir: &std::path::Path) -> Launch {
    let script = format!(
        "sleep 0.5; printf '\\033[38;2;255;0;0mFIRST LINE\\033[0m\\n'; i=2; while [ $i -lt {lines} ]; do echo \"line $i of the session\"; i=$((i+1)); done; printf '\\033[38;2;0;255;0mLAST LINE\\033[0m\\n'; exec sleep 60"
    );
    Launch { program: Some("/bin/sh".into()), args: vec!["-c".into(), script], ..Launch::default() }
}

/// The same lines from Command Prompt on Windows, through a batch file.
#[cfg(windows)]
fn printing(lines: usize, dir: &std::path::Path) -> Launch {
    let script = format!(
        "@echo off\r\nping -n 2 127.0.0.1 >nul\r\necho \u{1b}[38;2;255;0;0mFIRST LINE\u{1b}[0m\r\nfor /l %%i in (2,1,{}) do echo line %%i of the session\r\necho \u{1b}[38;2;0;255;0mLAST LINE\u{1b}[0m\r\nping -n 61 127.0.0.1 >nul\r\n",
        lines - 1
    );
    let file = dir.join("print-lines.cmd");
    std::fs::write(&file, script).unwrap();
    let cmd = std::path::Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32\\cmd.exe");
    Launch { program: Some(cmd.display().to_string()), args: vec!["/d".into(), "/c".into(), file.display().to_string()], ..Launch::default() }
}

/// Reads a picture line by line: line `n` is the band of pixels where the session's `n`th line is drawn.
struct Lines<'a> {
    picture: &'a ColorImage,
    top: f32,
    height: f32,
    background: Color32,
}

impl Lines<'_> {
    fn of<'a>(h: &Harness<'_, State>, picture: &'a ColorImage) -> Lines<'a> {
        let ppp = h.ctx.pixels_per_point();
        let cell = termview::cell_size(&h.ctx, &h.state().look.font());
        Lines { picture, top: PAD_Y * ppp, height: cell.y * ppp, background: h.state().look.palette.background }
    }

    fn any(&self, line: usize, test: impl Fn(Color32) -> bool) -> bool {
        let [w, h] = self.picture.resolution();
        let top = (self.top + line as f32 * self.height) as usize;
        (top..(top + self.height as usize).min(h)).any(|y| (0..w).any(|x| test(self.picture.pixels()[y * w + x])))
    }

    fn red(&self, line: usize) -> bool {
        self.any(line, |c| c.r() > 200 && c.g() < 80 && c.b() < 80)
    }

    fn green(&self, line: usize) -> bool {
        self.any(line, |c| c.g() > 200 && c.r() < 80 && c.b() < 80)
    }

    fn inked(&self, line: usize) -> bool {
        self.any(line, |c| c != self.background)
    }
}

#[test]
fn the_screenshot_holds_the_whole_session_first_line_to_last() {
    const LINES: usize = 300;
    let (mut h, picture) = printed(LINES, "screenshot-session");
    common::picture(&mut h, "screenshot-view.png");
    let view = h.render().expect("drawing off screen");
    let [w, height] = picture.resolution();
    assert!(height > 3 * view.height() as usize, "the picture ({height} px) isn't much taller than the view ({} px)", view.height());

    let lines = Lines::of(&h, &picture);
    assert!(lines.red(0), "the first line isn't at the top of the picture");
    assert!(lines.green(LINES - 1), "the last line isn't at the bottom of the picture");
    assert!((1..LINES).all(|n| !lines.red(n)), "red text outside the first line");
    assert!((0..LINES).all(|n| lines.inked(n)), "a line of the session is missing");
    assert!(!lines.inked(LINES), "something below the last line");
    // As wide as the terminal's columns.
    let ppp = h.ctx.pixels_per_point();
    let cell = termview::cell_size(&h.ctx, &h.state().look.font());
    assert_eq!(w, ((h.state().session.columns as f32 * cell.x + 2.0 * PAD_X) * ppp).ceil() as usize);
}

#[test]
fn a_session_taller_than_the_limit_keeps_its_newest_lines() {
    const LINES: usize = 1200;
    let (h, picture) = printed(LINES, "screenshot-limit");
    let height = picture.resolution()[1];
    assert!(height <= MAX_HEIGHT && height > MAX_HEIGHT - 200, "the picture is {height} px tall, not just under {MAX_HEIGHT}");
    let lines = Lines::of(&h, &picture);
    let fit = ((height as f32 - 2.0 * lines.top) / lines.height).round() as usize;
    assert!(fit < LINES, "all {LINES} lines fit, so the limit wasn't reached");
    assert!(lines.green(fit - 1), "the newest line isn't at the bottom");
    assert!((0..fit).all(|n| !lines.red(n)), "the oldest line is in, so the newest can't all be");
    assert!((0..fit).all(|n| lines.inked(n)), "a line is missing");
}

#[test]
fn screen_readers_find_the_terminal_by_its_tab_name_with_the_screen_text() {
    let (h, _) = printed(5, "terminal-accessibility");
    let terminal = h.get_by_label("Terminal 1");
    let node = terminal.accesskit_node();
    assert_eq!(node.role(), egui::accesskit::Role::Terminal);
    assert_eq!(node.author_id(), Some("terminal"));
    // The screen's lines, as text runs screen readers read and move the caret through.
    let lines: Vec<String> = node.children().filter(|c| c.role() == egui::accesskit::Role::TextRun).filter_map(|c| c.value()).collect();
    assert!(lines.iter().any(|l| l.contains("LAST LINE")), "the terminal's lines are {lines:?}");
    assert!(node.supports_text_ranges(), "the terminal has no text for screen readers");
}

#[test]
fn the_visible_screen_picture_holds_only_the_lines_in_view() {
    const LINES: usize = 300;
    let (mut h, _) = printed(LINES, "screenshot-screen");
    let ctx = h.ctx.clone();
    let rows = h.state().session.term.lock().screen_lines();
    let ppp = ctx.pixels_per_point();
    let cell = termview::cell_size(&ctx, &h.state().look.font());
    let picture = herbs_terminal::picture::screen(&ctx, &h.state().session, &h.state().look);
    assert_eq!(picture.resolution()[1], ((rows as f32 * cell.y + 2.0 * PAD_Y) * ppp).ceil() as usize, "the picture isn't one screen tall");
    let lines = Lines::of(&h, &picture);
    // The newest lines: LAST LINE on the screen's second-to-last row (the shell's cursor sits on the last).
    assert!(lines.green(rows - 2), "the last line printed isn't in the picture");
    assert!((0..rows).all(|n| !lines.red(n)), "the first line of the session is in a picture of the screen");

    // Scrolled back to the top, the picture shows what the view shows: the first line.
    h.state().session.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Top);
    h.run();
    let scrolled = herbs_terminal::picture::screen(&ctx, &h.state().session, &h.state().look);
    let lines = Lines::of(&h, &scrolled);
    assert!(lines.red(0), "scrolled to the top, the first line isn't at the top of the picture");
    assert!((0..rows).all(|n| !lines.green(n)), "scrolled to the top, the last line is still in the picture");
}
