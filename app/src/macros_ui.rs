//! Manage Macros: the recorded macros, to rename or delete. Recording and playing belong to the window
//! (`window.rs`); the steps are kept in the vault, as snippets are, under the Administrator Password.

use egui::{Color32, FontId, Key, Layout, Margin, RichText, Sense, vec2};
use ht_core::macros;
use ht_core::vault::{SnippetList, VaultState};
use serde_json::{Value, json};

use crate::icons;
use crate::logins_ui::{Look, Outcome, Then, VaultPrompts, banner, bar_button, bold, cell, columns, empty_state, form_row, header_text, push_button, separator, sheet_area, sheet_frame, sheet_spacing, text_field};
use crate::theme::Chrome;
use crate::window::Shared;

struct Rename {
    original: String,
    name: String,
    error: Option<String>,
    focused: bool,
}

pub struct MacrosWindow {
    list: SnippetList,
    names: Vec<String>,
    seen: Option<(VaultState, u64, Vec<String>)>,
    selection: Option<String>,
    rename: Option<Rename>,
    pub prompts: VaultPrompts,
}

impl MacrosWindow {
    /// Opens the window; a locked store asks to unlock first (Skip shows the names).
    pub fn open(shared: &Shared) -> MacrosWindow {
        let mut prompts = VaultPrompts::new("manage-macros");
        if shared.vault.is_locked() {
            prompts.unlock(Then::Macros, "Skip", Some("Enter the Administrator Password to change your macros."));
        }
        let mut window = MacrosWindow { list: SnippetList::default(), names: Vec::new(), seen: None, selection: None, rename: None, prompts };
        window.reload(shared);
        window
    }

    /// Reads the macros again once something changed them: this window, a recording just saved, or the password.
    fn reload(&mut self, shared: &Shared) {
        let names = shared.vault.macro_names().unwrap_or_default();
        let now = (shared.vault.state(), shared.vault.generation(), names.clone());
        if self.seen.as_ref() == Some(&now) {
            return;
        }
        self.list = shared.vault.macros().unwrap_or_default();
        self.names = names;
        self.seen = Some(now);
        if self.selection.as_ref().is_some_and(|s| !self.names.contains(s)) {
            self.selection = None;
        }
    }

    /// Shows the window in its own viewport; false once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> bool {
        let mut open = true;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("manage-macros"),
            egui::ViewportBuilder::default()
                .with_title("Manage Macros")
                .with_decorations(!crate::titlebar::OWN_FRAME)
                .with_inner_size([520.0, 320.0 + crate::titlebar::band_allowance()])
                .with_min_inner_size([420.0, 220.0]),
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
        crate::titlebar::band_panel(ui, "Manage Macros", true, chrome);
        egui::CentralPanel::no_frame().show(ui, |ui| self.ui(ui, shared, chrome));
        crate::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), true, chrome);
    }

    /// What a macro types and how it's stored; a locked one shows its name only.
    fn row(&self, name: &str) -> (String, &'static str) {
        match self.list.readable.iter().find(|s| s.snippet.name == name) {
            Some(s) => {
                let summary = macros::from_text(&s.snippet.text).map_or("Can't be read".into(), |steps| macros::summary(&steps));
                (summary, if s.plain_text { "Plain text" } else { "Encrypted" })
            }
            None => ("Locked".into(), "Encrypted"),
        }
    }

    /// The window's content.
    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &mut Shared, chrome: &Chrome) {
        self.reload(shared);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, chrome.panel);
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
        let mut command = None;
        let selected = self.selection.is_some();
        egui::Frame::new().fill(chrome.bar).inner_margin(Margin::symmetric(8, 1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if bar_button(ui, chrome, icons::PENCIL_SIMPLE, "Rename", "Rename Macro\nGive the selected macro another name.", selected).clicked() {
                    command = Some("rename");
                }
                if bar_button(ui, chrome, icons::TRASH, "Delete", "Delete Macro\nRemove the selected macro, after asking.", selected).clicked() {
                    command = Some("delete");
                }
            });
        });
        separator(ui, chrome);
        if shared.vault.is_locked() {
            let n = self.list.locked;
            let text = format!("{n} macro{} locked until you enter the Administrator Password.", if n == 1 { " is" } else { "s are" });
            if banner(ui, chrome, icons::LOCK, &text, Some(("Unlock…", "Unlock\nEnter the Administrator Password to change your macros."))) {
                command = Some("unlock");
            }
        }
        let widths = [0.0, 150.0, 100.0];
        let header = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover()).0;
        let c = columns(header, &widths);
        for (i, title) in ["Name", "Types", "Stored"].iter().enumerate() {
            header_text(ui, chrome, c[i], title);
        }
        separator(ui, chrome);

        let list_rect = ui.available_rect_before_wrap();
        let front = ui.ctx().input(|i| i.viewport().focused).unwrap_or(true);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(8.0);
            for name in self.names.clone() {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                let marked = self.selection.as_ref() == Some(&name);
                let lit = marked && front;
                if marked {
                    ui.painter().rect_filled(rect.shrink2(vec2(10.0, 2.0)), 6.0, if front { chrome.accent } else { chrome.selection_idle });
                }
                let (types, stored) = self.row(&name);
                let c = columns(rect, &widths);
                cell(ui, c[0], &name, FontId::proportional(13.0), if lit { Color32::WHITE } else { chrome.text });
                cell(ui, c[1], &types, FontId::proportional(13.0), if lit { Color32::WHITE } else { chrome.secondary });
                let (icon, color) = if stored == "Plain text" { (icons::LOCK_SIMPLE_OPEN, chrome.orange) } else { (icons::LOCK_SIMPLE, chrome.secondary) };
                cell(ui, c[2], &format!("{icon} {stored}"), FontId::proportional(13.0), if lit { Color32::WHITE } else { color });
                let label = format!("{name}, {types}, {stored}");
                response.widget_info(|| {
                    let mut info = egui::WidgetInfo::labeled(egui::Role::ListItem, true, &label);
                    info.selected = Some(marked);
                    info
                });
                let response = response.on_hover_text(format!("{name}\nPlay it from Shell ▸ Macros. Double-click to rename it."));
                if response.clicked() || response.secondary_clicked() {
                    self.selection = Some(name.clone());
                }
                if response.double_clicked() {
                    command = Some("rename");
                }
                response.context_menu(|ui| {
                    if ui.button("Rename…").clicked() {
                        command = Some("rename");
                        ui.close();
                    }
                    if ui.button("Delete…").clicked() {
                        command = Some("delete");
                        ui.close();
                    }
                });
            }
        });
        if self.names.is_empty() {
            empty_state(ui, list_rect, chrome, "No macros. Record one with Shell ▸ Macros ▸ Start Recording.");
        }
        let free = !self.prompts.is_open() && self.rename.is_none();
        if free && selected && ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
            command = Some("delete");
        }
        if let Some(command) = command {
            self.run(shared, command, &Value::Null);
        }
        let ctx = ui.ctx().clone();
        self.rename_form(&ctx, shared, chrome);
        if let Some(outcome) = self.prompts.show(&ctx, shared, chrome) {
            match outcome {
                Outcome::Done(Then::RenameMacro(name), true) => self.start_rename(shared, &name),
                Outcome::Confirmed(tag) => {
                    if let Some(name) = tag.strip_prefix("delete-macro:") {
                        match shared.vault.delete_macro(name) {
                            Ok(()) => self.selection = None,
                            Err(e) => self.prompts.message(&e.to_string(), ""),
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn start_rename(&mut self, shared: &Shared, name: &str) {
        if self.prompts.ensure_ready(&shared.vault, Then::RenameMacro(name.to_string())) {
            self.rename = Some(Rename { original: name.to_string(), name: name.to_string(), error: None, focused: false });
        }
    }

    /// Runs a command as the controls and the bridge do: `select` (a macro's name), `rename`, `delete`, `unlock`.
    pub fn run(&mut self, shared: &mut Shared, action: &str, value: &Value) {
        self.reload(shared);
        match action {
            "select" => self.selection = value.as_str().map(String::from).filter(|n| self.names.contains(n)),
            "rename" => {
                if let Some(name) = self.selection.clone() {
                    self.start_rename(shared, &name);
                }
            }
            "delete" => {
                if let Some(name) = self.selection.clone() {
                    self.prompts.confirm(&format!("delete-macro:{name}"), &format!("Delete the macro “{name}”?"), "It's removed from Herb's Terminal. This can't be undone.", "Delete");
                }
            }
            "unlock" => self.prompts.unlock(Then::Nothing, "Cancel", Some("Enter the Administrator Password to change your macros.")),
            // The rename form's field and its buttons.
            "name" => {
                if let (Some(form), Some(name)) = (self.rename.as_mut(), value.as_str()) {
                    form.name = name.into();
                }
            }
            "save" => self.save(shared),
            "cancel" => self.rename = None,
            _ => {}
        }
    }

    fn save(&mut self, shared: &mut Shared) {
        let Some(form) = self.rename.as_mut() else { return };
        match shared.vault.rename_macro(&form.original, &form.name) {
            Ok(()) => {
                self.selection = Some(form.name.trim().to_string());
                self.rename = None;
                self.reload(shared);
            }
            Err(e) => form.error = Some(e.to_string()),
        }
    }

    fn rename_form(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) {
        let Some(form) = self.rename.as_mut() else { return };
        let mut action = None;
        let response = egui::Modal::new(egui::Id::unique("macro-rename")).area(sheet_area(egui::Id::unique("macro-rename"), 60.0)).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| {
            sheet_spacing(ui);
            ui.set_width(300.0);
            ui.label(RichText::new("Rename Macro").family(bold()).size(13.0));
            ui.add_space(4.0);
            let name = form_row(ui, 46.0, "Name:", |ui| text_field(ui, &mut form.name, 246.0, "Name", "Name\nHow the macro appears in Shell ▸ Macros.", false, ""));
            if !form.focused {
                form.focused = true;
                name.request_focus();
            }
            if let Some(error) = &form.error {
                ui.label(RichText::new(error).size(11.0).color(chrome.danger));
            }
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if push_button(ui, chrome, "Rename", "Rename (Return)\nKeep the new name.", Look::Default, true).clicked() {
                    action = Some(true);
                }
                if push_button(ui, chrome, "Cancel", "Cancel (Esc)\nKeep the old name.", Look::Plain, true).clicked() {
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
            Some(true) => self.save(shared),
            Some(false) => self.rename = None,
            None => {}
        }
    }

    /// What the bridge's `macros` op reads.
    pub fn bridge_state(&self) -> Value {
        json!({
            "rows": self.names.iter().map(|n| { let (types, stored) = self.row(n); json!({"name": n, "types": types, "stored": stored, "selected": self.selection.as_ref() == Some(n)}) }).collect::<Vec<_>>(),
            "renaming": self.rename.as_ref().map(|r| json!({"name": r.name, "error": r.error})),
        })
    }
}
