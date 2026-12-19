//! The window's own colors (toolbar, tab strip, menus), light and dark, in each system's own colors: Finder's on the
//! Mac and Windows, the GNOME desktop's (libadwaita with Ubuntu's Yaru blue accent) on Linux.

use egui::Color32;

#[derive(Clone, Copy, Debug)]
pub struct Chrome {
    pub dark: bool,
    pub bar: Color32,
    /// The main window's toolbar row and tab strip: the window's own background, as in the original.
    pub header: Color32,
    pub bar_border: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub button_fill: Color32,
    pub button_hover: Color32,
    pub accent: Color32,
    pub accent_fill: Color32,
    pub tab_strip: Color32,
    pub tab_selected: Color32,
    pub tab_hover: Color32,
    pub separator: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub field_edge: Color32,
    pub danger: Color32,
    pub multiexec: Color32,
    pub multiexec_bar: Color32,
    /// A selected row while its window isn't the one in front: grey, and its text keeps its colours.
    pub selection_idle: Color32,
    /// Text that warns, such as "Plain text" in Stored.
    pub orange: Color32,
    /// Lists and content views (the explorer's file list).
    pub view: Color32,
    /// The explorer's side pane and status line.
    pub sidebar: Color32,
}

impl Chrome {
    pub fn of(dark: bool) -> Chrome {
        if cfg!(target_os = "linux") { Chrome::gnome(dark) } else { Chrome::mac(dark) }
    }

    /// GNOME's colors, from libadwaita's stylesheet as Ubuntu ships it (Yaru blue accent): header bars, sidebars,
    /// the window, entries and buttons as GNOME Files draws them.
    pub fn gnome(dark: bool) -> Chrome {
        let accent = Color32::from_rgb(0x00, 0x73, 0xe5);
        if dark {
            Chrome {
                dark,
                bar: Color32::from_rgb(0x2e, 0x2e, 0x32),
                header: Color32::from_rgb(0x2e, 0x2e, 0x32),
                bar_border: Color32::from_rgb(0x1b, 0x1b, 0x1e),
                text: Color32::WHITE,
                secondary: Color32::from_rgb(0x9f, 0x9f, 0xa1),
                button_fill: Color32::from_white_alpha(26),
                button_hover: Color32::from_white_alpha(38),
                accent,
                accent_fill: Color32::from_rgb(0x16, 0x32, 0x51),
                tab_strip: Color32::from_rgb(0x22, 0x22, 0x26),
                tab_selected: Color32::from_rgb(0x3a, 0x3a, 0x3e),
                tab_hover: Color32::from_rgb(0x30, 0x30, 0x34),
                separator: Color32::from_rgb(0x43, 0x43, 0x46),
                panel: Color32::from_rgb(0x22, 0x22, 0x26),
                field: Color32::from_rgb(0x38, 0x38, 0x3c),
                field_edge: Color32::from_rgb(0x38, 0x38, 0x3c),
                danger: Color32::from_rgb(0xc0, 0x1c, 0x28),
                multiexec: Color32::from_rgb(0xe8, 0x8a, 0x1a),
                multiexec_bar: Color32::from_rgb(0x3f, 0x30, 0x24),
                selection_idle: Color32::from_rgb(0x46, 0x46, 0x4a),
                orange: Color32::from_rgb(0xff, 0x92, 0x30),
                view: Color32::from_rgb(0x1d, 0x1d, 0x20),
                sidebar: Color32::from_rgb(0x2e, 0x2e, 0x32),
            }
        } else {
            Chrome {
                dark,
                // libadwaita's header bar is white, on white content; the sidebar's grey keeps the title row apart.
                bar: Color32::from_rgb(0xeb, 0xeb, 0xed),
                header: Color32::from_rgb(0xeb, 0xeb, 0xed),
                bar_border: Color32::from_rgb(0xd6, 0xd6, 0xd8),
                text: Color32::from_rgb(0x33, 0x33, 0x37),
                secondary: Color32::from_rgb(0x8f, 0x8f, 0x91),
                button_fill: Color32::from_black_alpha(20),
                button_hover: Color32::from_black_alpha(31),
                accent,
                accent_fill: Color32::from_rgba_unmultiplied(0x00, 0x73, 0xe5, 46),
                tab_strip: Color32::from_rgb(0xe1, 0xe1, 0xe3),
                tab_selected: Color32::from_rgb(0xfa, 0xfa, 0xfb),
                tab_hover: Color32::from_rgb(0xd8, 0xd8, 0xda),
                separator: Color32::from_rgb(0xd9, 0xd9, 0xda),
                panel: Color32::from_rgb(0xfa, 0xfa, 0xfb),
                field: Color32::from_rgb(0xeb, 0xeb, 0xec),
                field_edge: Color32::from_rgb(0xeb, 0xeb, 0xec),
                danger: Color32::from_rgb(0xe0, 0x1b, 0x24),
                multiexec: Color32::from_rgb(0xe8, 0x8a, 0x1a),
                multiexec_bar: Color32::from_rgb(0xf6, 0xe4, 0xcf),
                selection_idle: Color32::from_rgb(0xdd, 0xdd, 0xe0),
                orange: Color32::from_rgb(0xf5, 0x7c, 0x00),
                view: Color32::WHITE,
                sidebar: Color32::from_rgb(0xeb, 0xeb, 0xed),
            }
        }
    }

    /// The Mac's colors (Finder's), which Windows uses too.
    pub fn mac(dark: bool) -> Chrome {
        if dark {
            Chrome {
                dark,
                bar: Color32::from_rgb(0x1f, 0x1f, 0x1f),
                header: Color32::from_gray(0x1e),
                bar_border: Color32::from_rgb(0x0a, 0x0a, 0x0a),
                text: Color32::from_gray(0xeb),
                secondary: Color32::from_gray(0x98),
                button_fill: Color32::from_white_alpha(17),
                button_hover: Color32::from_white_alpha(34),
                accent: Color32::from_rgb(0x0a, 0x84, 0xff),
                accent_fill: Color32::from_rgb(0x1c, 0x2f, 0x4a),
                tab_strip: Color32::from_rgb(0x16, 0x16, 0x16),
                tab_selected: Color32::from_rgb(0x2a, 0x2a, 0x2a),
                tab_hover: Color32::from_rgb(0x22, 0x22, 0x22),
                separator: Color32::from_gray(0x38),
                panel: Color32::from_rgb(0x1e, 0x1e, 0x1e),
                field: Color32::from_gray(0x17),
                field_edge: Color32::from_gray(0x29),
                danger: Color32::from_rgb(0xd7, 0x3a, 0x31),
                multiexec: Color32::from_rgb(0xe8, 0x8a, 0x1a),
                multiexec_bar: Color32::from_rgb(0x3f, 0x30, 0x24),
                selection_idle: Color32::from_gray(0x46),
                orange: Color32::from_rgb(0xff, 0x92, 0x30),
                view: Color32::from_rgb(0x1e, 0x1e, 0x1e),
                sidebar: Color32::from_rgb(0x2a, 0x2a, 0x2a),
            }
        } else {
            Chrome {
                dark,
                bar: Color32::from_rgb(0xf6, 0xf6, 0xf6),
                header: Color32::from_gray(0xec),
                bar_border: Color32::from_gray(0xd6),
                text: Color32::from_gray(0x1d),
                secondary: Color32::from_gray(0x80),
                button_fill: Color32::from_black_alpha(17),
                button_hover: Color32::from_black_alpha(30),
                accent: Color32::from_rgb(0x00, 0x7a, 0xff),
                accent_fill: Color32::from_rgba_unmultiplied(0x00, 0x7a, 0xff, 46),
                tab_strip: Color32::from_rgb(0xe3, 0xe3, 0xe3),
                tab_selected: Color32::from_rgb(0xf6, 0xf6, 0xf6),
                tab_hover: Color32::from_rgb(0xd9, 0xd9, 0xd9),
                separator: Color32::from_gray(0xd0),
                panel: Color32::from_rgb(0xf2, 0xf2, 0xf2),
                field: Color32::WHITE,
                field_edge: Color32::from_gray(0xcf),
                danger: Color32::from_rgb(0xd7, 0x3a, 0x31),
                multiexec: Color32::from_rgb(0xe8, 0x8a, 0x1a),
                multiexec_bar: Color32::from_rgb(0xf6, 0xe4, 0xcf),
                selection_idle: Color32::from_gray(0xdc),
                orange: Color32::from_rgb(0xf5, 0x7c, 0x00),
                view: Color32::WHITE,
                sidebar: Color32::from_rgb(0xe3, 0xe3, 0xe3),
            }
        }
    }
}

/// Keeps the system-drawn frame of the viewport being drawn (its title bar on the Mac, its caption on Windows) in the
/// app's Color scheme: call it inside every window's drawing. The scheme comes from `set_scheme`; it is sent to each
/// window once per change.
pub fn follow_scheme(ctx: &egui::Context) {
    let Some(scheme) = ctx.data(|d| d.get_temp::<egui::SystemTheme>(egui::Id::unique("app-color-scheme"))) else { return };
    let key = egui::Id::unique(("applied-color-scheme", ctx.viewport_id()));
    // Sent over the window's first frames after each change: a command sent while the window is still being made
    // is lost, and a new window doesn't say when it's ready.
    // A window closed and opened again under the same id starts its frame count over: that counts as new too.
    let now = ctx.cumulative_frame_nr();
    let (seen, frames, last) = ctx.data(|d| d.get_temp::<(egui::SystemTheme, u32, u64)>(key)).unwrap_or((scheme, 0, now));
    let frames = if seen == scheme && now >= last { frames } else { 0 };
    ctx.data_mut(|d| d.insert_temp(key, (scheme, frames.saturating_add(1), now)));
    if frames < 30 {
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(scheme));
    }
}

/// The Color scheme every window's frame should follow (see `follow_scheme`).
pub fn set_scheme(ctx: &egui::Context, scheme: egui::SystemTheme) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("app-color-scheme"), scheme));
}

/// egui's own widgets in the same look.
pub fn apply(ctx: &egui::Context, chrome: &Chrome) {
    let mut visuals = if chrome.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = chrome.panel;
    visuals.window_fill = chrome.panel;
    visuals.extreme_bg_color = chrome.field;
    visuals.selection.bg_fill = chrome.accent;
    visuals.selection.stroke.color = Color32::WHITE;
    visuals.hyperlink_color = chrome.accent;
    visuals.window_corner_radius = egui::CornerRadius::same(10);
    visuals.menu_corner_radius = egui::CornerRadius::same(8);
    visuals.widgets.noninteractive.fg_stroke.color = chrome.text;
    // A disabled control is drawn at this opacity over what is behind it: egui's 0.5 left a disabled button's label
    // at 2.61:1 (light) and 3.73:1 (dark); 0.8 keeps it at least 4.5:1 and still visibly dimmed.
    visuals.disabled_alpha = DISABLED_ALPHA;
    visuals.window_stroke = egui::Stroke::new(1.0, if chrome.dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(26) });
    ctx.set_visuals(visuals);
    // Replace, not add: the first style registered wins, so after a switch to light the dark edges would stay.
    ctx.replace_widget_theme(Fields { edge: chrome.field_edge, focus: chrome.accent, field: chrome.field });
    ctx.global_style_mut(|style| {
        style.interaction.tooltip_delay = 0.5;
        style.interaction.show_tooltips_only_when_still = false;
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
        style.spacing.menu_margin = egui::Margin::same(5);
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
        style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(15.0));
    });
}

/// How opaque a disabled control is drawn.
pub const DISABLED_ALPHA: f32 = 0.8;

/// Text fields as the Mac draws them: darker than the window, with a hairline edge that turns the accent colour
/// while the field has the keyboard. The frame keeps its size and the text its place in every state: egui takes a
/// hovered or focused field's own stroke width out of its inside, which, with this edge's width in every state, moved
/// the text a point up and left. An edge in the field's own colour (GNOME's entries have none to see) follows the fill,
/// so a disabled field drawn in another fill only fades, as libadwaita's do, rather than gain an outline.
struct Fields {
    edge: Color32,
    focus: Color32,
    field: Color32,
}

impl egui::theme::StyleProvider<egui::widget_style::TextEditStyle> for Fields {
    fn style(&mut self, args: &egui::widget_style::StyleArgs<'_>) -> egui::widget_style::TextEditStyle {
        let mut style: egui::widget_style::TextEditStyle = egui::theme::StyleProvider::style(&mut egui::theme::DefaultStyle, args);
        if style.atom_layout.frame.fill != Color32::TRANSPARENT {
            let focused = args.state == egui::widget_style::WidgetState::Active;
            let frame = &mut style.atom_layout.frame;
            let edge = if self.edge == self.field { frame.fill } else { self.edge };
            frame.stroke = egui::Stroke::new(1.0, if focused { self.focus } else { edge });
            frame.outer_margin = egui::Margin::ZERO;
            frame.inner_margin = args.style.spacing.button_padding.into();
        }
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::widget_style::{StyleArgs, TextEditStyle, WidgetState};

    /// A text field's frame and its text sit in the same place resting, hovered and focused (EF1).
    #[test]
    fn fields_keep_their_text_still_in_every_state() {
        let ctx = egui::Context::default();
        let mut margins = Vec::new();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            for state in [WidgetState::Inactive, WidgetState::Hovered, WidgetState::Active] {
                let classes = egui::class::Classes::default();
                let args = StyleArgs { classes: &classes, state, stack: ui.stack(), style: ui.style(), ctx: ui.ctx() };
                let mut fields = Fields { edge: Color32::GRAY, focus: Color32::BLUE, field: Color32::WHITE };
                let style: TextEditStyle = egui::theme::StyleProvider::style(&mut fields, &args);
                let frame = style.atom_layout.frame;
                margins.push((state, frame.total_margin(), frame.outer_margin));
            }
        });
        output.textures_delta.clear();
        let (_, rest, _) = margins[0];
        for (state, total, outer) in &margins {
            assert_eq!(*total, rest, "the text moves when the field is {state:?}");
            assert_eq!(*outer, egui::Margin::ZERO, "the frame grows when the field is {state:?}");
        }
    }

    /// GNOME's entries have no edge to see: drawn in another fill (the Sign in bar's disabled field), the edge takes
    /// that fill, so the field only fades rather than gain an outline. A visible edge (the Mac's) stays (EF2).
    #[test]
    fn an_edge_in_the_fields_colour_follows_its_fill() {
        let ctx = egui::Context::default();
        let mut strokes = Vec::new();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let grey = Color32::from_gray(0xd8);
            ui.visuals_mut().text_edit_bg_color = Some(grey);
            let classes = egui::class::Classes::default();
            let args = StyleArgs { classes: &classes, state: WidgetState::Inactive, stack: ui.stack(), style: ui.style(), ctx: ui.ctx() };
            let field = Color32::from_rgb(0xeb, 0xeb, 0xec);
            for edge in [field, Color32::from_gray(0xcf)] {
                let mut fields = Fields { edge, focus: Color32::BLUE, field };
                let style: TextEditStyle = egui::theme::StyleProvider::style(&mut fields, &args);
                strokes.push((style.atom_layout.frame.stroke.color, style.atom_layout.frame.fill));
            }
        });
        output.textures_delta.clear();
        assert_eq!(strokes[0].0, strokes[0].1, "GNOME's edge doesn't follow the disabled fill");
        assert_eq!(strokes[1].0, Color32::from_gray(0xcf), "the Mac's edge changed");
    }
}
