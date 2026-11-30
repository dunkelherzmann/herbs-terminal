//! Saved logins and snippets: the Administrator Password questions (first use, create / change / remove, unlock,
//! lock), the Manage Logins window with its New / Edit form, the toolbar's Snippets menu and the Manage Snippets
//! window. Also the sheet look (buttons, fields, alerts) the SSH and hosts sheets share.
//!
//! Nothing here reaches into the window: each part returns what the window must do.

use std::collections::BTreeSet;
use std::path::PathBuf;

use egui::{Align, Align2, Color32, FontId, Key, Layout, Margin, RichText, Sense, Stroke, vec2};
use ht_core::vault::{
    ConflictPolicy, LoginId, LoginList, Protection, Snippet, SnippetList, Vault, VaultError, VaultState,
};
use serde_json::{Value, json};

use crate::icons;
use crate::theme::Chrome;
use crate::window::Shared;

// MARK: - The sheet look, shared by every dialog in these modules

/// How a push button looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Plain,
    /// The default action (Return): filled with the accent color.
    Default,
    /// Red text: a destructive action.
    Destructive,
}

/// The frame of a sheet or alert drawn over a window.
pub fn sheet_frame(ctx: &egui::Context, chrome: &Chrome) -> egui::Frame {
    egui::Frame::popup(&ctx.global_style())
        .inner_margin(20)
        .fill(chrome.panel)
        .corner_radius(14)
        .stroke(Stroke::NONE)
}

/// Where a sheet or question sits: near the top, `top` points down, under the window's header.
pub fn sheet_area(id: egui::Id, top: f32) -> egui::Area {
    egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, top))
}

/// Sheet spacing: 8 pt between controls, 12 pt button padding.
pub fn sheet_spacing(ui: &mut egui::Ui) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    ui.spacing_mut().button_padding = vec2(12.0, 3.0);
}

/// A push button, 24 pt high, named for screen readers by its title, with a hover hint.
pub fn push_button(ui: &mut egui::Ui, chrome: &Chrome, title: &str, hint: &str, look: Look, enabled: bool) -> egui::Response {
    let (fill, color) = button_colors(chrome, look, enabled);
    let button = egui::Button::new(RichText::new(title).color(color).size(13.0))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(6)
        .min_size(vec2(0.0, 24.0));
    let hint = crate::commands::keys(hint);
    ui.add_enabled(enabled, button).on_hover_text(&hint).on_disabled_hover_text(&hint)
}

/// On a sheet the Mac's push buttons are a shade lighter than the sheet; the default one is accent-filled while it
/// can be pressed and grey like the others when it can't.
fn button_colors(chrome: &Chrome, look: Look, enabled: bool) -> (Color32, Color32) {
    let plain = if chrome.dark { Color32::from_white_alpha(19) } else { chrome.button_hover };
    match look {
        Look::Default if enabled => (chrome.accent, Color32::WHITE),
        Look::Plain | Look::Default => (plain, chrome.text),
        Look::Destructive => (plain, chrome.danger),
    }
}

/// A borderless icon-and-title button, as in the Manage Logins and Manage Snippets bars.
pub fn bar_button(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, title: &str, hint: &str, enabled: bool) -> egui::Response {
    let color = if enabled { chrome.text } else { chrome.secondary.gamma_multiply(0.7) };
    let mut job = egui::text::LayoutJob::default();
    job.append(icon, 0.0, egui::TextFormat::simple(FontId::new(16.0, egui::FontFamily::Name(crate::fonts::ICONS.into())), color));
    job.append(title, 5.0, egui::TextFormat::simple(FontId::proportional(13.0), color));
    let button = egui::Button::new(job).frame(false).min_size(vec2(0.0, 26.0));
    let response = ui.add_enabled(enabled, button).accessible_name(title).on_hover_text(hint).on_disabled_hover_text(hint);
    // The gap between two buttons is wider than the one between an icon and its title.
    ui.add_space(8.0);
    response
}

/// A one-line text field `width` points wide and 24 high, named `name` for screen readers. `secret` hides the text.
pub fn text_field(ui: &mut egui::Ui, text: &mut String, width: f32, name: &str, hint: &str, secret: bool, placeholder: &str) -> egui::Response {
    let edit = egui::TextEdit::singleline(text)
        .password(secret)
        .hint_text(placeholder)
        .desired_width(width - 12.0)
        .min_size(vec2(width, 24.0))
        .margin(Margin::symmetric(6, 3))
        .align(Align2::LEFT_CENTER)
        .font(FontId::proportional(13.0));
    ui.add(edit).accessible_name(name).on_hover_text(hint)
}

/// A checkbox named by its title.
pub fn check_box(ui: &mut egui::Ui, value: &mut bool, title: &str, hint: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(enabled, crate::widgets::Check::new(value, title)).on_hover_text(hint).on_disabled_hover_text(hint)
}

/// A form row: the label right-aligned in a `label_width` column, then the control.
pub fn form_row<R>(ui: &mut egui::Ui, label_width: f32, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        // A fixed column: a label wider than it runs left instead of pushing its field out of line.
        let (cell, _) = ui.allocate_exact_size(vec2(label_width, 24.0), Sense::hover());
        let color = ui.visuals().widgets.noninteractive.fg_stroke.color;
        ui.painter().text(cell.right_center(), Align2::RIGHT_CENTER, label, egui::FontId::proportional(13.0), color);
        add(ui)
    })
    .inner
}

/// A notice line: an orange symbol and small text.
pub fn notice(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(icon).color(chrome.multiexec).size(12.0));
        ui.label(RichText::new(text).size(11.0).color(chrome.text));
    });
}

/// The app's own icon, as alerts show it: its tile 52 pt wide (the picture has a margin around the tile).
pub fn app_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
    let key = egui::Id::unique("app-icon-texture");
    let texture = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(key)).unwrap_or_else(|| {
        let icon = crate::app::app_icon();
        let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
        let texture = ui.ctx().load_texture("app-icon", image, egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(key, texture.clone()));
        texture
    });
    let picture = egui::Rect::from_center_size(rect.center(), vec2(63.0, 63.0));
    ui.painter().image(texture.id(), picture, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
}

/// True once per press of `key` (no modifiers other than those given), for the top-most sheet only.
pub fn key_once(ui: &egui::Ui, top: bool, modifiers: egui::Modifiers, key: Key) -> bool {
    top && ui.ctx().input_mut(|i| i.consume_key(modifiers, key))
}

// MARK: - Administrator Password questions

/// What to carry on with once a question about the Administrator Password has been answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    Nothing,
    /// Connect via SSH's Connect button (saving the login).
    Connect,
    ManageLogins,
    ManageSnippets,
    EditLogin(Option<LoginId>),
    EditSnippet(Option<String>),
    Import,
    Export(BTreeSet<LoginId>),
    /// The Snippets menu: reopen it once unlocked.
    Snippets,
    /// Manage Macros and Shell ▸ Macros ▸ Unlock….
    Macros,
    RenameMacro(String),
    /// Saving a recording under this name.
    SaveMacro(String),
}

/// What a finished question hands back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The flow for `Then` ended; `ok` is false when it was cancelled or failed.
    Done(Then, bool),
    /// A confirmation was accepted (its tag).
    Confirmed(String),
}

#[derive(Clone, Debug)]
enum Step {
    Explain(Then),
    ConfirmPlain(Then),
    CreateOrModify { then: Then, modifying: bool },
    ConfirmRemoval { then: Then, current: String },
    Unlock { then: Then },
    ConfirmExport(BTreeSet<LoginId>),
    Confirm(String),
    Message,
}

/// One alert: heading, message, secure fields, buttons (the first is the default and sits at the right).
#[derive(Clone, Debug)]
pub struct Alert {
    pub heading: String,
    pub message: String,
    /// Label and value of each secure field.
    pub fields: Vec<(String, String)>,
    pub buttons: Vec<String>,
    pub default: usize,
    pub cancel: Option<usize>,
    pub destructive: Option<usize>,
}

struct Prompt {
    alert: Alert,
    step: Step,
    frames: u32,
}

/// The questions around the Administrator Password, drawn as alerts over whatever window owns them. Each window that
/// needs them keeps one, calls the flow it wants, and calls `show` every frame after drawing its own content.
pub struct VaultPrompts {
    current: Option<Prompt>,
    pressed: Option<usize>,
    id: egui::Id,
}

const EXPLAIN: &str = "Herb's Terminal keeps saved logins inside the app. To encrypt them, create an Administrator Password; you'll enter it once each time you open Herb's Terminal to unlock your saved logins.\n\nWithout one, saved logins (including their passwords) are stored as plain text inside Herb's Terminal, which is a security risk: anyone or anything that can read your files could read them.";

impl VaultPrompts {
    pub fn new(salt: &str) -> VaultPrompts {
        VaultPrompts { current: None, pressed: None, id: egui::Id::unique(("vault-prompts", salt.to_string())) }
    }

    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }

    /// The alert on screen, for the test bridge.
    pub fn alert(&self) -> Option<&Alert> {
        self.current.as_ref().map(|p| &p.alert)
    }

    fn set(&mut self, step: Step, alert: Alert) {
        self.current = Some(Prompt { alert, step, frames: 0 });
    }

    fn alert_with(heading: &str, message: &str, fields: &[&str], buttons: &[&str], default: usize, cancel: Option<usize>, destructive: Option<usize>) -> Alert {
        Alert {
            heading: heading.into(),
            message: message.into(),
            fields: fields.iter().map(|f| (f.to_string(), String::new())).collect(),
            buttons: buttons.iter().map(|b| b.to_string()).collect(),
            default,
            cancel,
            destructive,
        }
    }

    /// The first-use explanation: Create Administrator Password… / Store as Plain Text / Not Now.
    pub fn explain(&mut self, then: Then) {
        let alert = Self::alert_with(
            "Create an Administrator Password",
            EXPLAIN,
            &[],
            &["Create Administrator Password…", "Store as Plain Text", "Not Now"],
            0,
            Some(2),
            None,
        );
        self.set(Step::Explain(then), alert);
    }

    /// Creates the Administrator Password, or changes or removes it when one is set.
    pub fn create_or_modify(&mut self, vault: &Vault, then: Then) {
        self.create_or_modify_with(vault.protection() == Protection::AdminPassword, then, None);
    }

    fn create_or_modify_with(&mut self, modifying: bool, then: Then, message: Option<String>) {
        let detail = if modifying {
            "Saved logins are re-encrypted with the new password.\n\nLeave both new password fields blank to remove the Administrator Password: saved logins are then stored as plain text, unprotected."
        } else {
            "Saved logins will be encrypted with this password. Herb's Terminal can't recover it if you forget it; you would have to delete and re-enter your logins."
        };
        let message = match message {
            Some(m) => format!("{m}\n\n{detail}"),
            None => detail.to_string(),
        };
        let alert = if modifying {
            Self::alert_with(
                "Change Administrator Password",
                &message,
                &["Current password", "New password (blank to remove)", "Confirm new password"],
                &["Change Password", "Cancel"],
                0,
                Some(1),
                None,
            )
        } else {
            Self::alert_with(
                "Create Administrator Password",
                &message,
                &["New password (at least 8 characters)", "Confirm new password"],
                &["Create Password", "Cancel"],
                0,
                Some(1),
                None,
            )
        };
        self.set(Step::CreateOrModify { then, modifying }, alert);
    }

    /// Asks for the Administrator Password to unlock saved logins for this session.
    pub fn unlock(&mut self, then: Then, cancel_title: &str, detail: Option<&str>) {
        let message = detail.unwrap_or("Enter the Administrator Password to use your saved logins.");
        let alert = Self::alert_with("Unlock Saved Logins", message, &["Administrator Password"], &["Unlock", cancel_title], 0, Some(1), None);
        self.set(Step::Unlock { then }, alert);
    }

    /// Makes sure saved logins can be written: explains first use, or asks to unlock. True when they already can.
    pub fn ensure_ready(&mut self, vault: &Vault, then: Then) -> bool {
        match vault.state() {
            VaultState::NotChosen => {
                self.explain(then);
                false
            }
            VaultState::Locked => {
                self.unlock(then, "Cancel", None);
                false
            }
            VaultState::PlainText | VaultState::Unlocked => true,
        }
    }

    /// Export writes readable passwords: it needs the Administrator Password, or a confirmation without one.
    pub fn confirm_export(&mut self, vault: &Vault, ids: BTreeSet<LoginId>) {
        let fields: &[&str] = if vault.protection() == Protection::AdminPassword { &["Administrator Password"] } else { &[] };
        let alert = Self::alert_with(
            "Export Login Data?",
            "The exported file contains every saved username and password as readable plain text. Keep it somewhere safe and delete it when you're done.",
            fields,
            &["Export", "Cancel"],
            0,
            Some(1),
            None,
        );
        self.set(Step::ConfirmExport(ids), alert);
    }

    /// A destructive confirmation: Cancel is the default, so Return or a stray click never confirms.
    pub fn confirm(&mut self, tag: &str, heading: &str, message: &str, action: &str) {
        let alert = Self::alert_with(heading, message, &[], &["Cancel", action], 0, Some(0), Some(1));
        self.set(Step::Confirm(tag.to_string()), alert);
    }

    /// An error or a message, with OK.
    pub fn message(&mut self, heading: &str, message: &str) {
        let alert = Self::alert_with(heading, message, &[], &["OK"], 0, Some(0), None);
        self.set(Step::Message, alert);
    }

    /// The test bridge's `answer`: fills the alert's fields and presses the button titled `response`.
    pub fn answer(&mut self, heading: Option<&str>, fields: &[String], response: &str) -> Result<(), String> {
        let prompt = self.current.as_mut().ok_or("no dialog")?;
        if heading.is_some_and(|h| h != prompt.alert.heading) {
            return Err("no dialog".into());
        }
        for ((_, value), new) in prompt.alert.fields.iter_mut().zip(fields) {
            value.clone_from(new);
        }
        let index = prompt.alert.buttons.iter().position(|b| b.eq_ignore_ascii_case(response)).ok_or(format!("no button {response}"))?;
        self.pressed = Some(index);
        Ok(())
    }

    /// What the bridge's `alerts` lists: heading, message, field labels and buttons.
    pub fn bridge_state(&self) -> Value {
        match &self.current {
            Some(p) => json!({
                "heading": p.alert.heading, "message": p.alert.message,
                "fields": p.alert.fields.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>(),
                "buttons": p.alert.buttons,
            }),
            None => Value::Null,
        }
    }

    /// Draws the current alert (if any) and runs the answer. Call after drawing the owner's own content.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> Option<Outcome> {
        let mut prompt = self.current.take()?;
        let mut pressed = self.pressed.take();
        let ready = prompt.frames > 0;
        prompt.frames += 1;
        let response = egui::Modal::new(self.id).area(sheet_area(self.id, 60.0)).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| draw_alert(ui, chrome, &mut prompt.alert));
        if pressed.is_none() {
            pressed = response.inner;
        }
        if pressed.is_none() && ready && response.is_top_modal && !response.any_popup_open {
            let input = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            if input(Key::Escape) {
                pressed = prompt.alert.cancel;
            } else if input(Key::Enter) {
                pressed = Some(prompt.alert.default);
            }
        }
        if prompt.frames < 3 {
            ctx.request_repaint();
        }
        match pressed {
            Some(index) => {
                ctx.request_repaint();
                self.press(shared, prompt, index)
            }
            None => {
                self.current = Some(prompt);
                None
            }
        }
    }

    fn press(&mut self, shared: &mut Shared, prompt: Prompt, index: usize) -> Option<Outcome> {
        let Prompt { mut alert, step, .. } = prompt;
        let field = |alert: &mut Alert, i: usize| alert.fields.get_mut(i).map(|(_, v)| std::mem::take(v)).unwrap_or_default();
        match step {
            Step::Explain(then) => match index {
                0 => {
                    self.create_or_modify(&shared.vault, then);
                    None
                }
                1 => {
                    let alert = Self::alert_with(
                        "Store saved logins as plain text?",
                        "Passwords you save will be readable by anyone or anything that can read your files. You can create an Administrator Password later in Manage Logins.",
                        &[],
                        &["Cancel", "Store as Plain Text"],
                        0,
                        Some(0),
                        Some(1),
                    );
                    self.set(Step::ConfirmPlain(then), alert);
                    None
                }
                _ => Some(Outcome::Done(then, false)),
            },
            Step::ConfirmPlain(then) => {
                if index != 1 {
                    return Some(Outcome::Done(then, false));
                }
                match shared.vault.choose_plain_text() {
                    Ok(()) => Some(Outcome::Done(then, true)),
                    Err(e) => {
                        self.message(&e.to_string(), "");
                        Some(Outcome::Done(then, false))
                    }
                }
            }
            Step::CreateOrModify { then, modifying } => {
                if index != 0 {
                    return Some(Outcome::Done(then, false));
                }
                let (current, new, confirm) = if modifying {
                    (field(&mut alert, 0), field(&mut alert, 1), field(&mut alert, 2))
                } else {
                    (String::new(), field(&mut alert, 0), field(&mut alert, 1))
                };
                if new != confirm {
                    self.create_or_modify_with(modifying, then, Some("The new passwords don't match.".into()));
                    return None;
                }
                if modifying && let Err(e) = shared.vault.unlock(&current) {
                    self.create_or_modify_with(modifying, then, Some(e.to_string()));
                    return None;
                }
                if modifying && new.is_empty() {
                    let alert = Self::alert_with(
                        "Remove the Administrator Password?",
                        "Saved logins, passwords included, will be stored as plain text: anyone or anything that can read your files could read them.",
                        &[],
                        &["Cancel", "Remove Password"],
                        0,
                        Some(0),
                        Some(1),
                    );
                    self.set(Step::ConfirmRemoval { then, current }, alert);
                    return None;
                }
                let current = modifying.then_some(current);
                match reprotect(shared, |v| v.set_admin_password(&new, current.as_deref())) {
                    Ok(()) => Some(Outcome::Done(then, true)),
                    Err(e) => {
                        self.create_or_modify_with(modifying, then, Some(e));
                        None
                    }
                }
            }
            Step::ConfirmRemoval { then, current } => {
                if index != 1 {
                    self.create_or_modify_with(true, then, None);
                    return None;
                }
                match reprotect(shared, |v| v.remove_admin_password(&current)) {
                    Ok(()) => Some(Outcome::Done(then, true)),
                    Err(e) => {
                        self.create_or_modify_with(true, then, Some(e));
                        None
                    }
                }
            }
            Step::Unlock { then } => {
                if index != 0 {
                    return Some(Outcome::Done(then, false));
                }
                match shared.vault.unlock(&field(&mut alert, 0)) {
                    Ok(()) => Some(Outcome::Done(then, true)),
                    Err(e) => {
                        let cancel = alert.buttons.get(1).cloned().unwrap_or_else(|| "Cancel".into());
                        alert.message = e.to_string();
                        alert.buttons = vec!["Unlock".into(), cancel];
                        self.set(Step::Unlock { then }, alert);
                        None
                    }
                }
            }
            Step::ConfirmExport(ids) => {
                if index != 0 {
                    return Some(Outcome::Done(Then::Export(ids), false));
                }
                let password = field(&mut alert, 0);
                if shared.vault.protection() == Protection::AdminPassword && !shared.vault.verify(&password) {
                    self.message("That password isn't correct. Try again.", "");
                    return Some(Outcome::Done(Then::Export(ids), false));
                }
                Some(Outcome::Done(Then::Export(ids), true))
            }
            Step::Confirm(tag) => (index == 1).then_some(Outcome::Confirmed(tag)),
            Step::Message => None,
        }
    }
}

/// Runs a change of the Administrator Password.
fn reprotect(shared: &mut Shared, change: impl FnOnce(&mut Vault) -> Result<(), VaultError>) -> Result<(), String> {
    change(&mut shared.vault).map_err(|e| e.to_string())
}

/// Draws an alert; returns the index of a pressed button.
fn draw_alert(ui: &mut egui::Ui, chrome: &Chrome, alert: &mut Alert) -> Option<usize> {
    sheet_spacing(ui);
    // A long message gets the original's wide alert: 661 points with the frame, its text 542 points wide.
    let (width, text_width) = if alert.message.len() > 240 { (621.0, 542.0) } else { (440.0, 370.0) };
    // Inside the window, with a margin: Linux's 80 × 24 window is narrower than the wide alert.
    let fits: f32 = (ui.ctx().content_rect().width() - 72.0).max(300.0);
    let (width, text_width) = (fits.min(width), (fits - (width - text_width)).min(text_width));
    ui.set_width(width);
    let mut pressed = None;
    // The icon 26.5 points from the top and left, the text 94 points in, the title level with the icon's middle.
    ui.add_space(6.5);
    ui.horizontal_top(|ui| {
        ui.add_space(6.5);
        app_icon(ui);
        ui.add_space(7.5);
        ui.vertical(|ui| {
            ui.set_width(text_width);
            ui.set_min_width(text_width);
            ui.add_space(17.5);
            ui.label(RichText::new(&alert.heading).family(crate::logins_ui::bold()).size(13.0).color(chrome.text));
            if !alert.message.is_empty() {
                ui.add_space(8.5);
                ui.label(RichText::new(&alert.message).size(13.0).color(chrome.text));
            }
            let first = alert.fields.is_empty();
            for (i, (label, value)) in alert.fields.iter_mut().enumerate() {
                ui.add_space(2.0);
                ui.label(RichText::new(label.as_str()).size(11.0).color(chrome.secondary));
                let response = text_field(ui, value, 260.0, label, label, true, "");
                if i == 0 && !first && !ui.ctx().memory(|m| m.focused().is_some()) {
                    response.request_focus();
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                // Button order: the first at the right, the second to its left, any others at the far left.
                let right_count = alert.buttons.len().min(2);
                let extra: Vec<usize> = (right_count..alert.buttons.len()).collect();
                // Where the window is too narrow for all of them in their usual padding, they give up some of it.
                let needed: f32 = alert.buttons.iter().map(|b| ui.painter().layout_no_wrap(b.clone(), egui::FontId::proportional(13.0), chrome.text).size().x + 44.0 + 8.0).sum();
                let tight = ((needed - ui.available_width()) / (2.0 * alert.buttons.len() as f32)).clamp(0.0, 12.0);
                ui.spacing_mut().button_padding = vec2((22.0 - tight).floor(), 5.0);
                for i in extra {
                    if alert_button(ui, chrome, alert, i).clicked() {
                        pressed = Some(i);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for i in 0..right_count {
                        if alert_button(ui, chrome, alert, i).clicked() {
                            pressed = Some(i);
                        }
                    }
                });
            });
        });
    });
    pressed
}

fn alert_button(ui: &mut egui::Ui, chrome: &Chrome, alert: &Alert, i: usize) -> egui::Response {
    let title = &alert.buttons[i];
    let look = if alert.destructive == Some(i) {
        Look::Destructive
    } else if alert.default == i {
        Look::Default
    } else {
        Look::Plain
    };
    let shortcut = if alert.default == i {
        " (Return)"
    } else if alert.cancel == Some(i) {
        " (Esc)"
    } else {
        ""
    };
    // Alerts use the Mac's large capsule buttons.
    let (fill, color) = button_colors(chrome, look, true);
    let button = egui::Button::new(RichText::new(title).color(color).size(13.0)).fill(fill).stroke(Stroke::NONE).corner_radius(14).min_size(vec2(0.0, 28.0));
    let hint = crate::commands::keys(&format!("{}{shortcut}", title.trim_end_matches('…')));
    ui.add(button).on_hover_text(&hint)
}

// MARK: - Manage Logins

#[derive(Default)]
struct LoginFields {
    original: Option<LoginId>,
    host: String,
    port: String,
    username: String,
    password: String,
    show_password: bool,
    error: Option<String>,
}

/// The Manage Logins window: the saved logins with New, Edit, Import, Export and the Administrator Password.
pub struct LoginsWindow {
    list: LoginList,
    seen: Option<(VaultState, u64)>,
    selection: Option<LoginId>,
    /// Logins ticked for Export.
    checked: BTreeSet<LoginId>,
    form: Option<LoginFields>,
    notice: Option<String>,
    pub prompts: VaultPrompts,
}

impl LoginsWindow {
    /// Opens the window. First use explains the Administrator Password; a locked store asks to unlock, and Skip
    /// shows only the logins stored as plain text.
    pub fn open(shared: &Shared) -> LoginsWindow {
        let mut prompts = VaultPrompts::new("manage-logins");
        match shared.vault.state() {
            VaultState::NotChosen => prompts.explain(Then::ManageLogins),
            VaultState::Locked => prompts.unlock(
                Then::ManageLogins,
                "Skip",
                Some("Enter the Administrator Password to see your encrypted logins. Skip to see only logins stored as plain text."),
            ),
            _ => {}
        }
        let mut window = LoginsWindow {
            list: LoginList::default(),
            seen: None,
            selection: None,
            checked: BTreeSet::new(),
            form: None,
            notice: None,
            prompts,
        };
        window.reload(&shared.vault);
        window
    }

    fn reload(&mut self, vault: &Vault) {
        self.list = vault.logins().unwrap_or_default();
        self.seen = Some((vault.state(), vault.generation()));
        let ids: BTreeSet<LoginId> = self.list.readable.iter().map(|s| s.login.id()).collect();
        self.checked.retain(|id| ids.contains(id));
        if self.selection.as_ref().is_some_and(|s| !ids.contains(s)) {
            self.selection = None;
        }
    }

    fn refresh_if_changed(&mut self, vault: &Vault) {
        if self.seen != Some((vault.state(), vault.generation())) {
            self.reload(vault);
        }
    }

    /// Shows the window in its own viewport; false once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> bool {
        let mut open = true;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("manage-logins"),
            egui::ViewportBuilder::default()
                .with_title("Manage Logins")
                .with_decorations(!crate::titlebar::OWN_FRAME)
                .with_inner_size([720.0, 420.0 + crate::titlebar::band_allowance()])
                .with_min_inner_size([640.0, 300.0]),
            |ui, _| {
                crate::theme::follow_scheme(ui.ctx());
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                }
                self.window(ui, shared, chrome);
            },
        );
        open
    }

    /// The whole window: on Linux its title band and outline, and the list below. Tests call it too.
    pub fn window(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        crate::titlebar::band_panel(ui, "Manage Logins", true, chrome);
        egui::CentralPanel::no_frame().show(ui, |ui| self.ui(ui, shared, chrome));
        crate::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), true, chrome);
    }

    fn checked_ids(&self) -> BTreeSet<LoginId> {
        let ids: BTreeSet<LoginId> = self.list.readable.iter().map(|s| s.login.id()).collect();
        self.checked.intersection(&ids).cloned().collect()
    }

    fn export_title(&self) -> String {
        match self.checked_ids().len() {
            0 => "Export".into(),
            n => format!("Export ({n})"),
        }
    }

    /// The window's content (the viewport's whole area).
    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        self.refresh_if_changed(&shared.vault);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, chrome.panel);
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);

        // The bar.
        let admin = shared.vault.protection() == Protection::AdminPassword;
        let selected = self.selection.clone();
        let export_title = self.export_title();
        let checked_any = !self.checked_ids().is_empty();
        let mut command = None;
        egui::Frame::new().fill(chrome.bar).inner_margin(Margin::symmetric(8, 1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if bar_button(ui, chrome, icons::PLUS, "New", "New Login\nSave a host, port, username and password.", true).clicked() {
                    command = Some("new");
                }
                if bar_button(ui, chrome, icons::PENCIL_SIMPLE, "Edit", "Edit Login\nChange the selected login.", selected.is_some()).clicked() {
                    command = Some("edit");
                }
                bar_divider(ui, chrome);
                if bar_button(ui, chrome, icons::DOWNLOAD_SIMPLE, "Import", "Import Login Data\nAdd logins from a CSV file (host,port,username,password).", true).clicked() {
                    command = Some("import");
                }
                if bar_button(ui, chrome, icons::UPLOAD_SIMPLE, &export_title, "Export Login Data\nSave the ticked logins, passwords included, to a CSV file. Tick them in the first column, or all at once in its heading.", checked_any).clicked() {
                    command = Some("export");
                }
                bar_divider(ui, chrome);
                let (title, hint) = if admin {
                    ("Change Administrator Password", "Change Administrator Password\nChange the password that encrypts saved logins.")
                } else {
                    ("Create Administrator Password", "Create Administrator Password\nEncrypt saved logins with a password only you know.")
                };
                if bar_button(ui, chrome, icons::KEY, title, hint, shared.vault.is_available()).clicked() {
                    command = Some("admin");
                }
            });
        });
        separator(ui, chrome);

        // Banners.
        if let Some(reason) = shared.vault.unavailable_reason() {
            banner(ui, chrome, icons::WARNING, &format!("Saved logins are unavailable: {reason}"), None);
        }
        if shared.vault.is_locked() {
            let n = self.list.locked;
            let text = format!("{n} encrypted login{} hidden until you enter the Administrator Password.", if n == 1 { " is" } else { "s are" });
            if banner(ui, chrome, icons::LOCK, &text, Some(("Unlock…", "Unlock\nEnter the Administrator Password to see and use your encrypted logins."))) {
                command = Some("unlock");
            }
        } else if shared.vault.protection() == Protection::PlainText {
            banner(ui, chrome, icons::LOCK_SIMPLE_OPEN, "Logins are stored as plain text. Create an Administrator Password to encrypt them.", None);
        }

        // The column headings; the first column holds the Export checkboxes.
        let header_rect = ui.allocate_exact_size(vec2(ui.available_width(), 26.5), Sense::hover()).0;
        let columns = login_columns(header_rect);
        let all_ids: BTreeSet<LoginId> = self.list.readable.iter().map(|s| s.login.id()).collect();
        let mut all = !all_ids.is_empty() && self.checked_ids().len() == all_ids.len();
        let check_rect = egui::Rect::from_center_size(egui::pos2(columns[0].center().x, header_rect.center().y), vec2(18.0, 18.0));
        let mut header_ui = ui.new_child(egui::UiBuilder::new().max_rect(check_rect));
        if header_ui
            .add_enabled(!all_ids.is_empty(), crate::widgets::Check::without_text(&mut all))
            .accessible_name("Tick all logins for export")
            .on_hover_text("All logins\nTick or untick every login for Export.")
            .changed()
        {
            self.checked = if all { all_ids.clone() } else { BTreeSet::new() };
        }
        for (i, title) in ["Host", "Port", "Username", "Password", "Stored"].iter().enumerate() {
            header_text(ui, chrome, columns[i + 1], title);
        }
        separator(ui, chrome);

        // The list.
        let mut open_login = None;
        let mut delete_login = None;
        let list_rect = ui.available_rect_before_wrap();
        let front = ui.ctx().input(|i| i.viewport().focused).unwrap_or(true);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(4.0);
            for saved in &self.list.readable {
                let login = &saved.login;
                let id = login.id();
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                let marked = self.selection.as_ref() == Some(&id);
                // Blue with white text while the window is in front; grey with the usual colours behind others.
                let is_selected = marked && front;
                let text = if is_selected { Color32::WHITE } else { chrome.text };
                if marked {
                    ui.painter().rect_filled(rect.shrink2(vec2(8.0, 0.0)), 5.0, if front { chrome.accent } else { chrome.selection_idle });
                }
                let c = login_columns(rect);
                let mut checked = self.checked.contains(&id);
                let check_rect = egui::Rect::from_center_size(c[0].center(), vec2(18.0, 18.0));
                let mut row_ui = ui.new_child(egui::UiBuilder::new().max_rect(check_rect));
                if row_ui.add(crate::widgets::Check::without_text(&mut checked)).accessible_name(format!("Export {}", login.label())).on_hover_text("Export\nTick to include this login in Export.").changed() {
                    if checked {
                        self.checked.insert(id.clone());
                    } else {
                        self.checked.remove(&id);
                    }
                }
                cell(ui, c[1], &login.host, FontId::proportional(13.0), text);
                cell(ui, c[2], &login.port.to_string(), FontId::proportional(13.0), text);
                cell(ui, c[3], &login.username, FontId::proportional(13.0), text);
                let password = if login.password.is_empty() { "None (keys)" } else { "••••••••" };
                cell(ui, c[4], password, FontId::proportional(13.0), if is_selected { text } else { chrome.secondary });
                let (stored, icon, color) = if saved.plain_text { ("Plain text", icons::LOCK_SIMPLE_OPEN, chrome.orange) } else { ("Encrypted", icons::LOCK_SIMPLE, chrome.secondary) };
                let color = if is_selected { text } else { color };
                cell(ui, c[5], &format!("{icon} {stored}"), FontId::proportional(13.0), color);
                let label = format!("{}, port {}, {}, {}", login.host, login.port, login.username, stored);
                response.widget_info(|| {
                    let mut info = egui::WidgetInfo::labeled(egui::Role::ListItem, true, &label);
                    info.selected = Some(marked);
                    info
                });
                let response = response.on_hover_text(format!("{}\nDouble-click to edit; right-click for more.", login.label()));
                if response.clicked() {
                    self.selection = Some(id.clone());
                }
                if response.double_clicked() {
                    open_login = Some(id.clone());
                }
                response.context_menu(|ui| {
                    if ui.button("Edit…").clicked() {
                        open_login = Some(id.clone());
                        ui.close();
                    }
                    if ui.button("Delete…").clicked() {
                        delete_login = Some(id.clone());
                        ui.close();
                    }
                });
            }
        });
        if self.list.readable.is_empty() {
            let text = if shared.vault.is_locked() { "No plain-text logins. Unlock to see encrypted ones." } else { "No saved logins. Click New or Import to add some." };
            empty_state(ui, list_rect, chrome, text);
        }

        // The notice line.
        if let Some(text) = self.notice.clone() {
            let rect = egui::Rect::from_min_max(egui::pos2(full.left(), full.bottom() - 30.0), full.max);
            ui.painter().rect_filled(rect, 0.0, chrome.panel);
            ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, chrome.separator));
            let mut notice_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 4.0))).layout(Layout::left_to_right(Align::Center)));
            notice_ui.label(RichText::new(text).size(11.0).color(chrome.secondary));
            notice_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("OK").on_hover_text("OK\nDismiss this message.").clicked() {
                    self.notice = None;
                }
            });
        }

        let modal_free = !self.prompts.is_open() && self.form.is_none();
        if modal_free && ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) && self.selection.is_some() {
            delete_login = self.selection.clone();
        }
        if let Some(id) = open_login {
            self.selection = Some(id.clone());
            self.edit(shared, Some(id));
        }
        if let Some(id) = delete_login {
            self.delete(&id);
        }
        if let Some(command) = command {
            self.run(shared, command, &Value::Null);
        }

        let ctx = ui.ctx().clone();
        self.form_ui(&ctx, shared, chrome);
        if let Some(outcome) = self.prompts.show(&ctx, shared, chrome) {
            self.outcome(shared, outcome);
        }
    }

    fn outcome(&mut self, shared: &mut Shared, outcome: Outcome) {
        match outcome {
            Outcome::Done(Then::EditLogin(id), true) => self.edit(shared, id),
            Outcome::Done(Then::Import, true) => self.import(shared),
            Outcome::Done(Then::Export(ids), true) => self.export(shared, &ids),
            Outcome::Done(Then::Nothing, true) if shared.vault.protection() == Protection::AdminPassword => {
                self.notice = Some("Saved logins are encrypted with your Administrator Password.".into());
            }
            Outcome::Confirmed(tag) => {
                if let Some(id) = self.list.readable.iter().map(|s| s.login.id()).find(|id| login_tag(id) == tag) {
                    match shared.vault.delete_login(&id) {
                        Ok(()) => self.selection = None,
                        Err(e) => self.prompts.message(&e.to_string(), ""),
                    }
                }
            }
            _ => {}
        }
        self.reload(&shared.vault);
    }

    fn edit(&mut self, shared: &Shared, id: Option<LoginId>) {
        if !self.prompts.ensure_ready(&shared.vault, Then::EditLogin(id.clone())) {
            return;
        }
        let mut fields = LoginFields { port: "22".into(), ..LoginFields::default() };
        if let Some(id) = &id
            && let Ok(Some(login)) = shared.vault.login(id)
        {
            fields = LoginFields { original: Some(id.clone()), host: login.host, port: login.port.to_string(), username: login.username, password: login.password, ..fields };
        }
        self.form = Some(fields);
    }

    fn delete(&mut self, id: &LoginId) {
        let label = format!("{}@{} ({})", id.username, id.host, id.port);
        self.prompts.confirm(
            &login_tag(id),
            &format!("Delete the login for {label}?"),
            "Its saved password is removed from Herb's Terminal. This can't be undone.",
            "Delete",
        );
    }

    fn import(&mut self, shared: &mut Shared) {
        if !self.prompts.ensure_ready(&shared.vault, Then::Import) {
            return;
        }
        let path = shared.chosen_file.take().or_else(|| {
            rfd::FileDialog::new().set_title("Import Login Data").add_filter("CSV", &["csv"]).pick_file()
        });
        let Some(path) = path else { return };
        match ht_core::logins_csv::import_file(&mut shared.vault, &path, ConflictPolicy::Overwrite) {
            Ok(s) => self.notice = Some(format!("Import completed: {} added, {} updated, {} skipped.", s.added, s.updated, s.skipped)),
            Err(e) => self.prompts.message(&e.to_string(), ""),
        }
        self.reload(&shared.vault);
    }

    fn export(&mut self, shared: &mut Shared, ids: &BTreeSet<LoginId>) {
        let path: Option<PathBuf> = shared.chosen_file.take().map(|p| if p.is_dir() { p.join("logins_export.csv") } else { p }).or_else(|| {
            rfd::FileDialog::new().set_title("Export Login Data").add_filter("CSV", &["csv"]).set_file_name("logins_export.csv").save_file()
        });
        let Some(path) = path else { return };
        match ht_core::logins_csv::export_selected(&shared.vault, ids, &path) {
            Ok(n) => {
                self.notice = Some(format!("{n} login{} exported. The file contains readable passwords; delete it when you're done.", if n == 1 { "" } else { "s" }));
                shared.last_export = Some(path);
            }
            Err(e) => self.prompts.message(&e.to_string(), ""),
        }
    }

    /// Runs one of the window's commands, as its controls and the test bridge do: `select`, `check`, `check-all`,
    /// `new`, `edit`/`open`, `delete`, `import`, `export`, `admin`, `unlock`. `value` is a row number or a bool.
    pub fn run(&mut self, shared: &mut Shared, action: &str, value: &Value) {
        let row = value.as_u64().and_then(|i| self.list.readable.get(i as usize)).map(|s| s.login.id());
        match action {
            "select" => self.selection = row,
            "check" => {
                if let Some(id) = row
                    && !self.checked.remove(&id)
                {
                    self.checked.insert(id);
                }
            }
            "check-all" => {
                self.checked = if value.as_bool().unwrap_or(true) { self.list.readable.iter().map(|s| s.login.id()).collect() } else { BTreeSet::new() };
            }
            "new" => self.edit(shared, None),
            "edit" | "open" => {
                if let Some(id) = row.or_else(|| self.selection.clone()) {
                    self.edit(shared, Some(id));
                }
            }
            "delete" => {
                if let Some(id) = row.or_else(|| self.selection.clone()) {
                    self.delete(&id);
                }
            }
            "import" => self.import(shared),
            "export" => {
                let ids = self.checked_ids();
                if !ids.is_empty() {
                    self.prompts.confirm_export(&shared.vault, ids);
                }
            }
            "admin" => self.prompts.create_or_modify(&shared.vault, Then::Nothing),
            "unlock" => self.prompts.unlock(Then::Nothing, "Cancel", None),
            _ => {}
        }
    }

    /// What the bridge's `logins` op reads: the rows as shown, the lock state, Export's title, the notice.
    pub fn bridge_state(&self, shared: &Shared) -> Value {
        json!({
            "rows": self.list.readable.iter().map(|s| json!({
                "host": s.login.host, "port": s.login.port, "username": s.login.username,
                "password": if s.login.password.is_empty() { "None (keys)" } else { "••••••••" },
                "stored": if s.plain_text { "Plain text" } else { "Encrypted" },
                "checked": self.checked.contains(&s.login.id()),
                "selected": self.selection.as_ref() == Some(&s.login.id()),
            })).collect::<Vec<_>>(),
            "locked": shared.vault.is_locked(),
            "lockedCount": self.list.locked,
            "protection": protection_name(shared.vault.protection()),
            "export": self.export_title(),
            "notice": self.notice.clone().unwrap_or_default(),
            "editing": self.form.is_some(),
            "alert": self.prompts.bridge_state(),
        })
    }

    /// The visible rows as `user@host (port)`, for tests.
    pub fn rows(&self) -> Vec<String> {
        self.list.readable.iter().map(|s| s.login.label()).collect()
    }

    /// The bridge's `login-form` op: fills fields given in `request` (host, port, username, password, showPassword),
    /// then `save` or `cancel`; returns what the form shows (`open: false` when there is none).
    pub fn form_run(&mut self, shared: &mut Shared, action: &str, request: &Value) -> Value {
        let Some(form) = self.form.as_mut() else { return json!({ "open": false }) };
        if let Some(v) = request.get("host").and_then(Value::as_str) {
            form.host = v.into();
        }
        if let Some(v) = request.get("port") {
            form.port = v.as_u64().map(|p| p.to_string()).or_else(|| v.as_str().map(String::from)).unwrap_or_default();
        }
        if let Some(v) = request.get("username").and_then(Value::as_str) {
            form.username = v.into();
        }
        if let Some(v) = request.get("password").and_then(Value::as_str) {
            form.password = v.into();
        }
        if let Some(v) = request.get("showPassword").and_then(Value::as_bool) {
            form.show_password = v;
        }
        match action {
            "save" => self.save_form(shared),
            "cancel" => self.form = None,
            _ => {}
        }
        self.form_state(shared)
    }

    fn form_state(&self, shared: &Shared) -> Value {
        let Some(form) = &self.form else { return json!({ "open": false }) };
        json!({
            "open": true,
            "title": if form.original.is_none() { "New Login" } else { "Edit Login" },
            "host": form.host, "port": form.port.parse::<u64>().unwrap_or(0), "username": form.username,
            // The password is read back only while Show password is on.
            "password": if form.show_password { form.password.clone() } else { "•".repeat(form.password.chars().count()) },
            "showPassword": form.show_password,
            "canShowPassword": !shared.vault.is_locked(),
            "error": form.error.clone().unwrap_or_default(),
        })
    }

    /// Fills a field of the New / Edit Login form by its label (with or without the colon).
    pub fn set_field(&mut self, label: &str, value: &str) -> bool {
        let Some(form) = self.form.as_mut() else { return false };
        let slot = match label.trim_end_matches(':') {
            "Host or IP Address" | "Host" => &mut form.host,
            "Port" => &mut form.port,
            "Username" => &mut form.username,
            "Password" => &mut form.password,
            _ => return false,
        };
        *slot = value.into();
        true
    }

    /// Presses a button by its title: the bar's (New, Edit, Import, Export, Create/Change Administrator Password),
    /// the form's (Save, Cancel) or the alert's.
    pub fn press(&mut self, shared: &mut Shared, title: &str) -> bool {
        if self.prompts.is_open() {
            return self.prompts.answer(None, &[], title).is_ok();
        }
        if self.form.is_some() {
            match title {
                "Save" => self.save_form(shared),
                "Cancel" => self.form = None,
                _ => return false,
            }
            return true;
        }
        let action = match title {
            "New" => "new",
            "Edit" => "edit",
            "Import" => "import",
            t if t.starts_with("Export") => "export",
            "Create Administrator Password" | "Change Administrator Password" => "admin",
            "Unlock…" => "unlock",
            _ => return false,
        };
        self.run(shared, action, &Value::Null);
        true
    }

    fn save_form(&mut self, shared: &mut Shared) {
        let Some(form) = self.form.as_mut() else { return };
        let Ok(port) = form.port.trim().parse::<u16>() else {
            form.error = Some("Port must be between 1 and 65535.".into());
            return;
        };
        let login = ht_core::vault::Login::new(form.host.trim(), port, form.username.trim(), &form.password);
        let result = match &form.original {
            Some(original) => shared.vault.update_login(original, &login),
            None => shared.vault.save_login(&login),
        };
        match result {
            Ok(()) => {
                self.form = None;
                self.selection = Some(login.id());
                self.reload(&shared.vault);
            }
            Err(e) => form.error = Some(e.to_string()),
        }
    }

    fn form_ui(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let Some(form) = self.form.as_mut() else { return };
        let admin = shared.vault.protection() == Protection::AdminPassword;
        let mut action = None;
        let response = egui::Modal::new(egui::Id::unique("login-form")).area(sheet_area(egui::Id::unique("login-form"), 60.0)).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| {
            sheet_spacing(ui);
            ui.set_width(340.0);
            ui.label(RichText::new(if form.original.is_none() { "New Login" } else { "Edit Login" }).family(crate::logins_ui::bold()).size(13.0));
            ui.add_space(4.0);
            let w = 96.0;
            let host = form_row(ui, w, "Host or IP Address:", |ui| text_field(ui, &mut form.host, 236.0, "Host or IP Address", "Host\nThe server's name, IP address or ~/.ssh/config alias.", false, ""));
            if form.original.is_none() && form.host.is_empty() && !host.has_focus() && ctx.memory(|m| m.focused().is_none()) {
                host.request_focus();
            }
            form_row(ui, w, "Port:", |ui| text_field(ui, &mut form.port, 60.0, "Port", "Port\nThe server's SSH port; usually 22.", false, ""));
            form_row(ui, w, "Username:", |ui| text_field(ui, &mut form.username, 236.0, "Username", "Username\nThe account to log in as on the server.", false, ""));
            form_row(ui, w, "Password:", |ui| text_field(ui, &mut form.password, 236.0, "Password", "Password\nLeave empty to use your SSH keys or agent.", !form.show_password, "Empty to use SSH keys"));
            if !shared.vault.is_locked() {
                form_row(ui, w, "", |ui| check_box(ui, &mut form.show_password, "Show password", "Show password\nShow the stored password as text while you edit it.", true));
            }
            if let Some(error) = &form.error {
                ui.label(RichText::new(error).size(11.0).color(chrome.danger));
            }
            ui.label(RichText::new(if admin { "Saved encrypted with your Administrator Password." } else { "Saved as plain text." }).size(11.0).color(chrome.secondary));
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if push_button(ui, chrome, "Save", "Save (Return)\nSave this login.", Look::Default, true).clicked() {
                    action = Some(true);
                }
                if push_button(ui, chrome, "Cancel", "Cancel (Esc)\nClose without saving.", Look::Plain, true).clicked() {
                    action = Some(false);
                }
            });
        });
        if action.is_none() && response.is_top_modal && !self.prompts.is_open() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                action = Some(false);
            } else if ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(true);
            }
        }
        match action {
            Some(true) => self.save_form(shared),
            Some(false) => self.form = None,
            None => {}
        }
    }
}

fn login_tag(id: &LoginId) -> String {
    format!("delete-login:{}@{}:{}", id.username, id.host.to_lowercase(), id.port)
}

fn protection_name(p: Protection) -> &'static str {
    match p {
        Protection::Unset => "unset",
        Protection::PlainText => "plainText",
        Protection::AdminPassword => "adminPassword",
    }
}

/// Columns of Manage Logins: check 22, Host (the rest), Port 52, Username 120, Password 90, Stored 100.
fn login_columns(rect: egui::Rect) -> [egui::Rect; 6] {
    let widths = [22.0, 0.0, 52.0, 120.0, 90.0, 100.0];
    columns(rect, &widths)
}

/// Splits `rect` (16 pt inset, 8 pt gaps) into columns; a zero width takes what is left.
pub(crate) fn columns<const N: usize>(rect: egui::Rect, widths: &[f32; N]) -> [egui::Rect; N] {
    let inner = rect.shrink2(vec2(16.0, 0.0));
    let fixed: f32 = widths.iter().sum::<f32>() + 8.0 * (N as f32 - 1.0);
    let flex = (inner.width() - fixed).max(40.0);
    let mut x = inner.left();
    std::array::from_fn(|i| {
        let w = if widths[i] == 0.0 { flex } else { widths[i] };
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, rect.height()));
        x += w + 8.0;
        r
    })
}

pub(crate) fn header_text(ui: &egui::Ui, chrome: &Chrome, rect: egui::Rect, title: &str) {
    ui.painter().text(egui::pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, title, FontId::new(11.0, egui::FontFamily::Name("ui-bold".into())), chrome.secondary);
}

pub(crate) fn cell(ui: &egui::Ui, rect: egui::Rect, text: &str, font: FontId, color: Color32) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.text(egui::pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, text, font, color);
}

/// The text centered in an empty list (a label, so screen readers read it).
pub(crate) fn empty_state(ui: &mut egui::Ui, rect: egui::Rect, chrome: &Chrome, text: &str) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::centered_and_justified(egui::Direction::TopDown)));
    child.label(RichText::new(text).size(13.0).color(chrome.secondary));
}

pub(crate) fn separator(ui: &mut egui::Ui, chrome: &Chrome) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, chrome.separator));
}

fn bar_divider(ui: &mut egui::Ui, chrome: &Chrome) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 16.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, chrome.separator));
    ui.add_space(4.0);
}

/// A tinted notice across the window; true when its button was pressed.
pub(crate) fn banner(ui: &mut egui::Ui, chrome: &Chrome, icon: &str, text: &str, button: Option<(&str, &str)>) -> bool {
    let mut pressed = false;
    // A 25-point band, as in the original.
    egui::Frame::new().fill(chrome.multiexec.gamma_multiply(0.16)).inner_margin(Margin::symmetric(12, 3)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().interact_size.y = 19.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(icon).family(egui::FontFamily::Name(crate::fonts::ICONS.into())).color(chrome.multiexec).size(14.0));
            ui.label(RichText::new(text).size(11.0).color(chrome.text));
            if let Some((title, hint)) = button {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button(title).on_hover_text(hint).clicked() {
                        pressed = true;
                    }
                });
            }
        });
    });
    pressed
}

// MARK: - Snippets menu

/// What the Snippets menu asks the window to do.
#[derive(Clone, PartialEq, Eq)]
pub enum SnippetAction {
    /// Type this text into the focused terminal (through the keyboard's path, without Return).
    Type(String),
    /// Open Manage Snippets.
    Manage,
    /// Ask for the Administrator Password (`VaultPrompts::unlock` with `Then::Snippets`), then show the menu again.
    Unlock,
}

impl std::fmt::Debug for SnippetAction {
    // A snippet's text is a secret: never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnippetAction::Type(_) => f.write_str("Type(<hidden>)"),
            SnippetAction::Manage => f.write_str("Manage"),
            SnippetAction::Unlock => f.write_str("Unlock"),
        }
    }
}

/// One entry of the Snippets menu: title, hover hint, and what it does ("unlock", "manage", a snippet's name, or ""
/// for the disabled "No Snippets").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetEntry {
    pub title: String,
    pub help: String,
    pub action: String,
}

/// What the Snippets menu offers now (the bridge's `saved-passwords` op lists these).
pub fn snippet_entries(shared: &Shared) -> Vec<SnippetEntry> {
    let entry = |title: &str, help: &str, action: &str| SnippetEntry { title: title.into(), help: help.into(), action: action.into() };
    let mut entries = Vec::new();
    let list: SnippetList = shared.vault.snippets().unwrap_or_default();
    if shared.vault.is_locked() {
        entries.push(entry("Unlock…", "Unlock\nEnter the Administrator Password to use your snippets.", "unlock"));
    } else if list.readable.is_empty() {
        entries.push(entry("No Snippets", "", ""));
    } else {
        for saved in &list.readable {
            let s = &saved.snippet;
            let help = if s.description.is_empty() { "Type this snippet into the terminal." } else { s.description.as_str() };
            entries.push(entry(&s.name, help, &s.name));
        }
    }
    entries.push(entry("Manage Snippets…", "Manage Snippets\nAdd, change or remove snippets.", "manage"));
    entries
}

/// Runs a Snippets menu entry by its action, as choosing it does (the bridge's `saved-passwords` `choose`).
pub fn snippet_choose(shared: &Shared, action: &str) -> Option<SnippetAction> {
    match action {
        "" => None,
        "unlock" => Some(SnippetAction::Unlock),
        "manage" => Some(SnippetAction::Manage),
        name => shared.vault.snippet_text(name).ok().flatten().map(SnippetAction::Type),
    }
}

/// The toolbar's Snippets menu, drawn into an open menu's `ui`.
pub fn snippets_menu(ui: &mut egui::Ui, shared: &mut Shared) -> Option<SnippetAction> {
    let mut chosen = None;
    for entry in snippet_entries(shared) {
        if entry.action == "manage" {
            ui.separator();
        }
        let response = ui.add_enabled(!entry.action.is_empty(), egui::Button::new(entry.title.as_str()).frame(false));
        let response = if entry.help.is_empty() { response } else { response.on_hover_text(&entry.help) };
        if response.clicked() {
            chosen = snippet_choose(shared, &entry.action);
            ui.close();
        }
    }
    chosen
}

// MARK: - Manage Snippets

#[derive(Default)]
struct SnippetFields {
    original: Option<String>,
    name: String,
    text: String,
    description: String,
    show: bool,
    error: Option<String>,
}

/// The Manage Snippets window: the snippets with New, Edit and Delete.
pub struct SnippetsWindow {
    list: SnippetList,
    seen: Option<(VaultState, u64)>,
    selection: Option<String>,
    form: Option<SnippetFields>,
    pub prompts: VaultPrompts,
}

impl SnippetsWindow {
    /// Opens the window; a locked store asks to unlock first (Skip shows only plain-text snippets).
    pub fn open(shared: &Shared) -> SnippetsWindow {
        let mut prompts = VaultPrompts::new("manage-snippets");
        if shared.vault.is_locked() {
            prompts.unlock(Then::ManageSnippets, "Skip", Some("Enter the Administrator Password to see your snippets."));
        }
        let mut window = SnippetsWindow { list: SnippetList::default(), seen: None, selection: None, form: None, prompts };
        window.reload(&shared.vault);
        window
    }

    fn reload(&mut self, vault: &Vault) {
        self.list = vault.snippets().unwrap_or_default();
        self.seen = Some((vault.state(), vault.generation()));
        if self.selection.as_ref().is_some_and(|s| !self.list.readable.iter().any(|r| r.snippet.id() == s.to_lowercase())) {
            self.selection = None;
        }
    }

    /// Shows the window in its own viewport; false once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> bool {
        let mut open = true;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("manage-snippets"),
            egui::ViewportBuilder::default()
                .with_title("Manage Snippets")
                .with_decorations(!crate::titlebar::OWN_FRAME)
                .with_inner_size([620.0, 360.0 + crate::titlebar::band_allowance()])
                .with_min_inner_size([520.0, 260.0]),
            |ui, _| {
                crate::theme::follow_scheme(ui.ctx());
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                }
                self.window(ui, shared, chrome);
            },
        );
        open
    }

    /// The whole window: on Linux its title band and outline, and the list below. Tests call it too.
    pub fn window(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        crate::titlebar::band_panel(ui, "Manage Snippets", true, chrome);
        egui::CentralPanel::no_frame().show(ui, |ui| self.ui(ui, shared, chrome));
        crate::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), true, chrome);
    }

    fn selected_index(&self) -> Option<usize> {
        let sel = self.selection.as_ref()?.to_lowercase();
        self.list.readable.iter().position(|s| s.snippet.id() == sel)
    }

    /// The window's content.
    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        if self.seen != Some((shared.vault.state(), shared.vault.generation())) {
            self.reload(&shared.vault);
        }
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, chrome.panel);
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
        let has_selection = self.selected_index().is_some();
        let mut command = None;
        egui::Frame::new().fill(chrome.bar).inner_margin(Margin::symmetric(8, 1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if bar_button(ui, chrome, icons::PLUS, "New", "New Snippet\nSave a name, a snippet and a description.", true).clicked() {
                    command = Some("new");
                }
                if bar_button(ui, chrome, icons::PENCIL_SIMPLE, "Edit", "Edit Snippet\nChange the selected snippet.", has_selection).clicked() {
                    command = Some("edit");
                }
                if bar_button(ui, chrome, icons::TRASH, "Delete", "Delete Snippet\nRemove the selected snippet, after asking.", has_selection).clicked() {
                    command = Some("delete");
                }
            });
        });
        separator(ui, chrome);
        if shared.vault.is_locked() {
            let n = self.list.locked;
            let text = format!("{n} snippet{} hidden until you enter the Administrator Password.", if n == 1 { " is" } else { "s are" });
            if banner(ui, chrome, icons::LOCK, &text, Some(("Unlock…", "Unlock\nEnter the Administrator Password to see and use your snippets."))) {
                command = Some("unlock");
            }
        }
        let header_rect = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover()).0;
        let widths = [150.0, 0.0, 90.0, 100.0];
        let c = columns(header_rect, &widths);
        for (i, title) in ["Name", "Description", "Snippets", "Stored"].iter().enumerate() {
            header_text(ui, chrome, c[i], title);
        }
        separator(ui, chrome);

        let mut open_snippet = None;
        let mut delete_snippet = None;
        let list_rect = ui.available_rect_before_wrap();
        let front = ui.ctx().input(|i| i.viewport().focused).unwrap_or(true);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(8.0);
            for saved in &self.list.readable {
                let s = &saved.snippet;
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                let marked = self.selection.as_ref().is_some_and(|n| n.to_lowercase() == s.id());
                let is_selected = marked && front;
                let text = if is_selected { Color32::WHITE } else { chrome.text };
                if marked {
                    ui.painter().rect_filled(rect.shrink2(vec2(10.0, 2.0)), 6.0, if front { chrome.accent } else { chrome.selection_idle });
                }
                let c = columns(rect, &widths);
                cell(ui, c[0], &s.name, FontId::proportional(13.0), text);
                cell(ui, c[1], &s.description, FontId::proportional(13.0), if is_selected { text } else { chrome.secondary });
                cell(ui, c[2], "••••••••", FontId::proportional(13.0), if is_selected { text } else { chrome.secondary });
                let (stored, icon, color) = if saved.plain_text { ("Plain text", icons::LOCK_SIMPLE_OPEN, chrome.orange) } else { ("Encrypted", icons::LOCK_SIMPLE, chrome.secondary) };
                cell(ui, c[3], &format!("{icon} {stored}"), FontId::proportional(13.0), if is_selected { text } else { color });
                let label = format!("{}, {}, {}", s.name, s.description, stored);
                response.widget_info(|| {
                    let mut info = egui::WidgetInfo::labeled(egui::Role::ListItem, true, &label);
                    info.selected = Some(marked);
                    info
                });
                let hint = if s.description.is_empty() { s.name.clone() } else { format!("{}\n{}", s.name, s.description) };
                let response = response.on_hover_text(hint);
                if response.clicked() {
                    self.selection = Some(s.name.clone());
                }
                if response.double_clicked() {
                    open_snippet = Some(s.name.clone());
                }
                response.context_menu(|ui| {
                    if ui.button("Edit…").clicked() {
                        open_snippet = Some(s.name.clone());
                        ui.close();
                    }
                    if ui.button("Delete…").clicked() {
                        delete_snippet = Some(s.name.clone());
                        ui.close();
                    }
                });
            }
        });
        if self.list.readable.is_empty() {
            let text = if shared.vault.is_locked() { "Unlock to see your snippets." } else { "No snippets. Click New to add one." };
            empty_state(ui, list_rect, chrome, text);
        }
        let modal_free = !self.prompts.is_open() && self.form.is_none();
        if modal_free && ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
            delete_snippet = self.selection.clone();
        }
        if let Some(name) = open_snippet {
            self.selection = Some(name.clone());
            self.edit(shared, Some(name));
        }
        if let Some(name) = delete_snippet {
            self.delete(&name);
        }
        if let Some(command) = command {
            self.run(shared, command, &Value::Null);
        }
        let ctx = ui.ctx().clone();
        self.form_ui(&ctx, shared, chrome);
        if let Some(outcome) = self.prompts.show(&ctx, shared, chrome) {
            match outcome {
                Outcome::Done(Then::EditSnippet(name), true) => self.edit(shared, name),
                Outcome::Confirmed(tag) => {
                    if let Some(name) = tag.strip_prefix("delete-snippet:") {
                        match shared.vault.delete_snippet(name) {
                            Ok(()) => self.selection = None,
                            Err(e) => self.prompts.message(&e.to_string(), ""),
                        }
                    }
                }
                _ => {}
            }
            self.reload(&shared.vault);
        }
    }

    fn edit(&mut self, shared: &Shared, name: Option<String>) {
        if !self.prompts.ensure_ready(&shared.vault, Then::EditSnippet(name.clone())) {
            return;
        }
        let mut fields = SnippetFields::default();
        if let Some(name) = &name
            && let Ok(Some(s)) = shared.vault.snippet(name)
        {
            fields = SnippetFields { original: Some(s.name.clone()), name: s.name, text: s.text, description: s.description, ..fields };
        }
        self.form = Some(fields);
    }

    fn delete(&mut self, name: &str) {
        self.prompts.confirm(
            &format!("delete-snippet:{name}"),
            &format!("Delete the snippet “{name}”?"),
            "It's removed from Herb's Terminal. This can't be undone.",
            "Delete",
        );
    }

    /// Runs a command as the controls and the bridge's `passwords` op do: `select`, `new`, `edit`/`open`, `delete`,
    /// `unlock`. `value` is a row number.
    pub fn run(&mut self, shared: &mut Shared, action: &str, value: &Value) {
        let row = value.as_u64().and_then(|i| self.list.readable.get(i as usize)).map(|s| s.snippet.name.clone());
        let selected = self.selected_index().map(|i| self.list.readable[i].snippet.name.clone());
        match action {
            "select" => self.selection = row,
            "new" => self.edit(shared, None),
            "edit" | "open" => {
                if let Some(name) = row.or(selected) {
                    self.edit(shared, Some(name));
                }
            }
            "delete" => {
                if let Some(name) = row.or(selected) {
                    self.delete(&name);
                }
            }
            "unlock" => self.prompts.unlock(Then::Nothing, "Cancel", Some("Enter the Administrator Password to see your snippets.")),
            _ => {}
        }
    }

    /// What the bridge's `passwords` op reads.
    pub fn bridge_state(&self, shared: &Shared) -> Value {
        json!({
            "rows": self.list.readable.iter().map(|s| json!({
                "name": s.snippet.name, "description": s.snippet.description, "password": "••••••••",
                "stored": if s.plain_text { "Plain text" } else { "Encrypted" },
                "selected": self.selection.as_ref().is_some_and(|n| n.to_lowercase() == s.snippet.id()),
            })).collect::<Vec<_>>(),
            "locked": shared.vault.is_locked(),
            "lockedCount": self.list.locked,
            "editing": self.form.is_some(),
            "alert": self.prompts.bridge_state(),
        })
    }

    /// The visible rows' names, for tests.
    pub fn rows(&self) -> Vec<String> {
        self.list.readable.iter().map(|s| s.snippet.name.clone()).collect()
    }

    /// Fills a field of the New / Edit Snippet form by its label: Name, Snippets, Description.
    pub fn set_field(&mut self, label: &str, value: &str) -> bool {
        let Some(form) = self.form.as_mut() else { return false };
        let slot = match label.trim_end_matches(':') {
            "Name" => &mut form.name,
            "Snippets" | "Snippet" => &mut form.text,
            "Description" => &mut form.description,
            _ => return false,
        };
        *slot = value.into();
        true
    }

    /// Presses a button by title: New, Edit, Delete, the form's Save / Cancel, or the alert's.
    pub fn press(&mut self, shared: &mut Shared, title: &str) -> bool {
        if self.prompts.is_open() {
            return self.prompts.answer(None, &[], title).is_ok();
        }
        if self.form.is_some() {
            match title {
                "Save" => self.save_form(shared),
                "Cancel" => self.form = None,
                _ => return false,
            }
            return true;
        }
        let action = match title {
            "New" => "new",
            "Edit" => "edit",
            "Delete" => "delete",
            "Unlock…" => "unlock",
            _ => return false,
        };
        self.run(shared, action, &Value::Null);
        true
    }

    /// The bridge's `password-form` op: fills name, password (the snippet), description, showPassword; then
    /// `save` or `cancel`.
    pub fn form_run(&mut self, shared: &mut Shared, action: &str, request: &Value) -> Value {
        let Some(form) = self.form.as_mut() else { return json!({ "open": false }) };
        if let Some(v) = request.get("name").and_then(Value::as_str) {
            form.name = v.into();
        }
        if let Some(v) = request.get("password").and_then(Value::as_str) {
            form.text = v.into();
        }
        if let Some(v) = request.get("description").and_then(Value::as_str) {
            form.description = v.into();
        }
        if let Some(v) = request.get("showPassword").and_then(Value::as_bool) {
            form.show = v;
        }
        match action {
            "save" => self.save_form(shared),
            "cancel" => self.form = None,
            _ => {}
        }
        match &self.form {
            None => json!({ "open": false }),
            Some(form) => json!({
                "open": true,
                "title": if form.original.is_none() { "New Snippet" } else { "Edit Snippet" },
                "name": form.name, "description": form.description, "showPassword": form.show,
                "password": if form.show { form.text.clone() } else { "•".repeat(form.text.chars().count()) },
                "error": form.error.clone().unwrap_or_default(),
            }),
        }
    }

    fn save_form(&mut self, shared: &mut Shared) {
        let Some(form) = self.form.as_mut() else { return };
        let snippet = Snippet::new(&form.name, &form.text, form.description.trim());
        match shared.vault.save_snippet(&snippet, form.original.as_deref()) {
            Ok(()) => {
                self.selection = Some(snippet.name.trim().to_string());
                self.form = None;
                self.reload(&shared.vault);
            }
            Err(e) => form.error = Some(e.to_string()),
        }
    }

    fn form_ui(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let Some(form) = self.form.as_mut() else { return };
        let admin = shared.vault.protection() == Protection::AdminPassword;
        let mut action = None;
        let response = egui::Modal::new(egui::Id::unique("snippet-form")).area(sheet_area(egui::Id::unique("snippet-form"), 60.0)).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| {
            sheet_spacing(ui);
            ui.set_width(340.0);
            ui.label(RichText::new(if form.original.is_none() { "New Snippet" } else { "Edit Snippet" }).family(crate::logins_ui::bold()).size(13.0));
            ui.add_space(4.0);
            let w = 76.0;
            let name = form_row(ui, w, "Name:", |ui| text_field(ui, &mut form.name, 256.0, "Name", "Name\nHow the snippet appears in the Snippets menu.", false, ""));
            if form.original.is_none() && form.name.is_empty() && ctx.memory(|m| m.focused().is_none()) {
                name.request_focus();
            }
            form_row(ui, w, "Text:", |ui| text_field(ui, &mut form.text, 256.0, "Snippets", "Snippet\nThe text typed into the terminal when you choose it; hidden unless Show snippet is on.", !form.show, ""));
            form_row(ui, w, "Description:", |ui| text_field(ui, &mut form.description, 256.0, "Description", "Description\nShown as the menu entry's hint.", false, "Optional"));
            form_row(ui, w, "", |ui| check_box(ui, &mut form.show, "Show snippet", "Show snippet\nShow the snippet as text while you edit it.", true));
            if let Some(error) = &form.error {
                ui.label(RichText::new(error).size(11.0).color(chrome.danger));
            }
            ui.add_space(4.0);
            ui.label(RichText::new(if admin { "Saved encrypted with your Administrator Password." } else { "Saved as plain text." }).size(11.0).color(chrome.secondary));
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if push_button(ui, chrome, "Save", "Save (Return)\nSave this snippet.", Look::Default, true).clicked() {
                    action = Some(true);
                }
                if push_button(ui, chrome, "Cancel", "Cancel (Esc)\nClose without saving.", Look::Plain, true).clicked() {
                    action = Some(false);
                }
            });
        });
        if action.is_none() && response.is_top_modal && !self.prompts.is_open() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                action = Some(false);
            } else if ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(true);
            }
        }
        match action {
            Some(true) => self.save_form(shared),
            Some(false) => self.form = None,
            None => {}
        }
    }
}

/// The system face at semibold weight, for headings (egui's `strong` only brightens the color).
pub fn bold() -> egui::FontFamily {
    egui::FontFamily::Name("ui-bold".into())
}
