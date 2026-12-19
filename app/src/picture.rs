//! Screenshots of a terminal, drawn in the pane's font and colors: the visible screen as it is in view, or the whole
//! session, scrollback and screen, as one tall picture. The whole session is the picture counterpart of Export
//! Session, which saves the same lines as text.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use egui::epaint::text::Galley;
use egui::{Color32, ColorImage, FontId, Pos2, Rect, Vec2};

use crate::term::Session;
use crate::termview::{self, Canvas, Cell, Look, PAD_X, PAD_Y};

/// The tallest picture, in pixels. A longer session keeps its newest lines.
pub const MAX_HEIGHT: usize = 32_768;

/// Draws every line of the session, from the first line of scrollback to the last line with text, at the window's
/// pixel density. Blank lines above the first text and below the last are left out, as Export Text As does.
pub fn session(ctx: &egui::Context, session: &Session, look: &Look) -> ColorImage {
    prepare(ctx, session, look, Span::Session).render()
}

/// Draws the lines in view, as the pane shows them, at the window's pixel density.
pub fn screen(ctx: &egui::Context, session: &Session, look: &Look) -> ColorImage {
    prepare(ctx, session, look, Span::Screen).render()
}

/// What a screenshot holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Span {
    /// The lines in view now, scrolled back or not, blank ones included.
    Screen,
    /// Every line, from the first line of scrollback to the last line with text.
    Session,
}

/// The picture laid out, ready to be drawn on any thread: the text is laid out here, on the window's thread (it
/// needs the window's fonts), and [`Prepared::render`] does the pixel work, which takes a moment for a long session.
pub fn prepare(ctx: &egui::Context, session: &Session, look: &Look, span: Span) -> Prepared {
    let ppp = ctx.pixels_per_point();
    let cell = termview::cell_size(ctx, &look.font());
    let palette = &look.palette;

    let rows: (Vec<Vec<Cell>>, usize) = {
        let term = session.term.lock();
        let colors = term.colors();
        let grid = term.grid();
        let columns = term.columns();
        let range = match span {
            Span::Session => term.topmost_line().0..=term.bottommost_line().0,
            Span::Screen => {
                let offset = grid.display_offset() as i32;
                -offset..=term.screen_lines() as i32 - 1 - offset
            }
        };
        let lines: Vec<Vec<Cell>> = range
            .map(|line| {
                let row = &grid[Line(line)];
                (0..columns)
                    .filter_map(|col| {
                        let c = &row[Column(col)];
                        if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                            return None;
                        }
                        let (ch, fg, bg) = termview::styled(c, palette, colors);
                        Some((col, ch, fg, bg, c.flags, false))
                    })
                    .collect()
            })
            .collect();
        // The screen as it is; the session without the blank lines around its text.
        if span == Span::Screen {
            return finish(ctx, look, lines, columns, ppp, cell);
        }
        let has_text = |cells: &Vec<Cell>| cells.iter().any(|&(_, ch, _, bg, _, _)| (ch != ' ' && ch != '\0') || bg != palette.background);
        let first = lines.iter().position(has_text).unwrap_or(0);
        let last = lines.iter().rposition(has_text).unwrap_or(0);
        let fit = (((MAX_HEIGHT as f32 / ppp - 2.0 * PAD_Y) / cell.y).floor() as usize).max(1);
        let first = first.max((last + 1).saturating_sub(fit));
        (lines[first..=last].to_vec(), columns)
    };
    finish(ctx, look, rows.0, rows.1, ppp, cell)
}

/// Lays out the rows chosen for a picture, `columns` wide.
fn finish(ctx: &egui::Context, look: &Look, rows: Vec<Vec<Cell>>, columns: usize, ppp: f32, cell: Vec2) -> Prepared {
    let palette = &look.palette;

    let size_points = Vec2::new(columns as f32 * cell.x + 2.0 * PAD_X, rows.len() as f32 * cell.y + 2.0 * PAD_Y);
    let size = [(size_points.x * ppp).ceil() as usize, ((size_points.y * ppp).ceil() as usize).min(MAX_HEIGHT)];
    let mut layout = |job: egui::text::LayoutJob| ctx.fonts_mut(|f| f.layout_job(job));
    let mut picture = Picture { layout: &mut layout, ops: Vec::new() };
    termview::draw_rows(&mut picture, Pos2::new(PAD_X, PAD_Y), cell, &rows, look);
    Prepared { ops: picture.ops, atlas: ctx.fonts(|f| f.image()), ppp, size, background: palette.background.to_opaque() }
}

/// A picture ready to draw: its steps, the glyphs they use, and its size.
pub struct Prepared {
    pub(crate) ops: Vec<Op>,
    pub(crate) atlas: ColorImage,
    pub(crate) ppp: f32,
    pub(crate) size: [usize; 2],
    pub(crate) background: Color32,
}

/// The drawing steps for a picture, run once every glyph is in the font atlas. `layout` lays text out in the fonts
/// the picture uses: the window's, or the printer's own (`print.rs`).
pub(crate) struct Picture<'a> {
    pub layout: &'a mut dyn FnMut(egui::text::LayoutJob) -> std::sync::Arc<Galley>,
    pub ops: Vec<Op>,
}

pub(crate) enum Op {
    Fill(Rect, Color32),
    Text(Pos2, std::sync::Arc<Galley>, Color32),
}

impl Canvas for Picture<'_> {
    fn fill(&mut self, rect: Rect, color: Color32) {
        self.ops.push(Op::Fill(rect, color));
    }

    fn layout(&mut self, text: &str, font: &FontId, color: Color32, italic: bool) -> std::sync::Arc<Galley> {
        (self.layout)(termview::line_job(text, font, color, italic))
    }

    fn place(&mut self, left_top: Pos2, galley: std::sync::Arc<Galley>, color: Color32) {
        self.ops.push(Op::Text(left_top, galley, color));
    }

    fn line(&mut self, from: Pos2, to: Pos2, color: Color32) {
        self.ops.push(Op::Fill(Rect::from_min_max(Pos2::new(from.x.min(to.x), from.y - 0.5), Pos2::new(from.x.max(to.x), to.y + 0.5)), color));
    }
}

impl Prepared {
    /// Draws the picture. Safe to call on a background thread.
    pub fn render(self) -> ColorImage {
        let mut image = ColorImage::filled(self.size, self.background);
        let atlas = self.atlas;
        let ppp = self.ppp;
        let px = |v: f32| (v * ppp).round() as i64;
        for op in &self.ops {
            match op {
                Op::Fill(rect, color) => {
                    for y in px(rect.min.y)..px(rect.max.y) {
                        for x in px(rect.min.x)..px(rect.max.x) {
                            blend(&mut image, x, y, *color);
                        }
                    }
                }
                Op::Text(at, galley, color) => {
                    let italic = galley.job.sections.first().is_some_and(|s| s.format.italics);
                    for row in &galley.rows {
                        for glyph in &row.glyphs {
                            let uv = glyph.uv_rect;
                            if uv.is_nothing() {
                                continue;
                            }
                            let left_top = *at + row.pos.to_vec2() + glyph.pos.to_vec2() + uv.offset;
                            let (x0, y0) = (px(left_top.x), px(left_top.y));
                            let height = (uv.max[1] - uv.min[1]) as i64;
                            for v in uv.min[1]..uv.max[1] {
                                // Italic: a quarter of the height over at the top, as the window draws it.
                                let lean = if italic { (height - (v - uv.min[1]) as i64) / 4 } else { 0 };
                                for u in uv.min[0]..uv.max[0] {
                                    let texel = atlas.pixels()[v as usize * atlas.width() + u as usize];
                                    let source = if glyph.is_color { texel } else { color.gamma_multiply_u8(texel.a()) };
                                    blend(&mut image, x0 + lean + (u - uv.min[0]) as i64, y0 + (v - uv.min[1]) as i64, source);
                                }
                            }
                        }
                    }
                }
            }
        }
        image
    }
}

/// Puts a premultiplied color over one pixel.
fn blend(image: &mut ColorImage, x: i64, y: i64, source: Color32) {
    let [width, height] = image.resolution();
    if x < 0 || y < 0 || x as usize >= width || y as usize >= height || source.a() == 0 {
        return;
    }
    let pixel = &mut image.pixels_mut()[y as usize * width + x as usize];
    let keep = 255 - source.a() as u32;
    let mix = |s: u8, d: u8| (s as u32 + (d as u32 * keep + 127) / 255).min(255) as u8;
    *pixel = Color32::from_rgba_premultiplied(mix(source.r(), pixel.r()), mix(source.g(), pixel.g()), mix(source.b(), pixel.b()), mix(source.a(), pixel.a()));
}
