//! Connect via SSH (the sheet behind the toolbar's SSH button) and the connection details shown by the same button
//! while the tab is connected. Both return what the window must do.

use std::time::SystemTime;

use egui::{Align, Key, Layout, RichText, vec2};
use ht_core::ssh::Endpoint;
use ht_core::vault::{Login, LoginId, Protection, VaultState};
use serde_json::{Value, json};

use crate::icons;
use crate::logins_ui::{Look, Outcome, Then, VaultPrompts, check_box, form_row, notice, push_button, sheet_frame, sheet_spacing, text_field};
use crate::theme::Chrome;
use crate::window::Shared;

/// What the SSH sheets ask of the window.
#[derive(Clone, PartialEq, Eq)]
pub enum SshAction {
    /// Open the remote shell in this tab. `save` says the login was saved (the dialog already did it).
    Connect { endpoint: Endpoint, password: Option<String>, save: bool },
    /// Close the sheet without connecting.
    Cancel,
    /// Open the Manage Logins window (`LoginsWindow::open`); the sheet stays.
    ManageLogins,
    /// End the remote session; the tab returns to the local shell.
    Disconnect,
    /// Connect to another host in a new tab (opens a new Connect via SSH sheet there).
    NewConnection,
    /// Close the connection details.
    Close,
}

impl std::fmt::Debug for SshAction {
    // Never prints a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshAction::Connect { endpoint, password, save } => f
                .debug_struct("Connect")
                .field("endpoint", &endpoint.label())
                .field("port", &endpoint.port)
                .field("password", &password.as_ref().map(|_| "•••"))
                .field("save", save)
                .finish(),
            SshAction::Cancel => f.write_str("Cancel"),
            SshAction::ManageLogins => f.write_str("ManageLogins"),
            SshAction::Disconnect => f.write_str("Disconnect"),
            SshAction::NewConnection => f.write_str("NewConnection"),
            SshAction::Close => f.write_str("Close"),
        }
    }
}

/// The Connect via SSH sheet: host, port, username, password, or a saved login, and whether to save it.
pub struct ConnectDialog {
    pub host: String,
    pub port: String,
    pub username: String,
    password: String,
    pub save: bool,
    selected: Option<LoginId>,
    pub error: Option<String>,
    pub prompts: VaultPrompts,
    appeared: bool,
    /// The first-use question opened before the sheet: the sheet waits behind it, unseen, as in the original.
    question_first: bool,
    frames: u32,
    id: egui::Id,
}

const LABEL_WIDTH: f32 = 117.0;
const FIELD_WIDTH: f32 = 305.0;

impl Default for ConnectDialog {
    fn default() -> Self {
        ConnectDialog::new()
    }
}

impl ConnectDialog {
    pub fn new() -> ConnectDialog {
        ConnectDialog {
            host: String::new(),
            port: "22".into(),
            username: String::new(),
            password: String::new(),
            save: false,
            selected: None,
            error: None,
            prompts: VaultPrompts::new("connect"),
            appeared: false,
            question_first: false,
            frames: 0,
            id: egui::Id::unique("connect-via-ssh"),
        }
    }

    /// Fills the form from a saved login (None: manual entry).
    pub fn select(&mut self, shared: &Shared, id: Option<LoginId>) {
        if let Some(id) = &id
            && let Ok(Some(login)) = shared.vault.login(id)
        {
            self.host = login.host;
            self.port = login.port.to_string();
            self.username = login.username;
            self.password = login.password;
            self.save = false;
        }
        self.selected = id;
    }

    /// Draws the sheet over the window. `Connect` and `Cancel` mean the window should drop the dialog.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> Option<SshAction> {
        if !self.appeared {
            // The first time SSH is used, explain the Administrator Password; later, offer to unlock.
            self.appeared = true;
            match shared.vault.state() {
                VaultState::NotChosen => self.prompts.explain(Then::Nothing),
                VaultState::Locked => self.prompts.unlock(Then::Nothing, "Cancel", None),
                _ => {}
            }
            self.question_first = self.prompts.is_open();
        }
        if self.question_first {
            if self.prompts.is_open() {
                self.prompts.show(ctx, shared, chrome);
                return None;
            }
            self.question_first = false;
        }
        let ready = self.frames > 0;
        self.frames += 1;
        let mut pressed: Option<&'static str> = None;
        let logins = shared.vault.logins().map(|l| l.readable).unwrap_or_default();
        let response = egui::Modal::new(self.id).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| {
            sheet_spacing(ui);
            ui.set_width(430.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Connect via SSH").family(crate::logins_ui::bold()).size(13.0).color(chrome.text)));
            ui.add_space(6.0);
            if !logins.is_empty() {
                let current = self.selected.as_ref().and_then(|id| logins.iter().find(|s| s.login.id() == *id)).map(|s| s.login.label()).unwrap_or_else(|| "Manual Entry".into());
                let mut choice = self.selected.clone();
                form_row(ui, LABEL_WIDTH, "Saved Logins:", |ui| {
                    egui::ComboBox::from_id_salt("saved-logins")
                        .selected_text(current)
                        .width(FIELD_WIDTH - 8.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut choice, None, "Manual Entry");
                            for saved in &logins {
                                ui.selectable_value(&mut choice, Some(saved.login.id()), saved.login.label());
                            }
                        })
                        .response
                        .on_hover_text("Saved Logins\nFill in host, port, username and password from a login saved in Herb's Terminal.")
                });
                if choice != self.selected {
                    self.select(shared, choice);
                }
            }
            if let Some(reason) = shared.vault.unavailable_reason() {
                notice(ui, chrome, icons::WARNING, &format!("Saved logins are unavailable: {reason}"));
            }
            if shared.vault.is_locked() {
                ui.horizontal(|ui| {
                    notice(ui, chrome, icons::LOCK, "Saved logins are locked with your Administrator Password.");
                    if push_button(ui, chrome, "Unlock…", "Unlock\nEnter the Administrator Password to use saved logins this session.", Look::Plain, true).clicked() {
                        pressed = Some("unlock");
                    }
                });
            } else if shared.vault.protection() == Protection::PlainText {
                notice(ui, chrome, icons::LOCK_SIMPLE_OPEN, "Saved logins are stored as plain text. Create an Administrator Password in Manage Logins to encrypt them.");
            }
            let host = form_row(ui, LABEL_WIDTH, "Host or IP Address:", |ui| {
                text_field(ui, &mut self.host, FIELD_WIDTH, "Host or IP Address", "Host\nThe server's name, IP address or ~/.ssh/config alias.", false, "")
            });
            if !ready && !self.prompts.is_open() {
                host.request_focus();
            }
            form_row(ui, LABEL_WIDTH, "Port:", |ui| text_field(ui, &mut self.port, 42.5, "Port", "Port\nThe server's SSH port; usually 22.", false, ""));
            form_row(ui, LABEL_WIDTH, "Username:", |ui| {
                text_field(ui, &mut self.username, FIELD_WIDTH, "Username", "Username\nThe account to log in as on the server.", false, "")
            });
            form_row(ui, LABEL_WIDTH, "Password:", |ui| {
                text_field(ui, &mut self.password, FIELD_WIDTH, "Password", "Password\nLeave empty to use your SSH keys or agent.", true, "")
            });
            let (title, hint) = match shared.vault.protection() {
                Protection::PlainText => ("Save this login (plain text, not encrypted)", "Save this login\nKeep this login inside Herb's Terminal as plain text."),
                Protection::AdminPassword => ("Save this login (encrypted with Administrator Password)", "Save this login\nKeep this login inside Herb's Terminal, encrypted with your Administrator Password."),
                Protection::Unset => ("Save this login in Herb's Terminal", "Save this login\nKeep this login inside Herb's Terminal. You choose how it's protected first."),
            };
            let can_save = shared.vault.is_available() && !shared.vault.is_locked();
            form_row(ui, LABEL_WIDTH, "", |ui| check_box(ui, &mut self.save, title, hint, can_save));
            if let Some(error) = &self.error {
                ui.label(RichText::new(error).size(11.0).color(chrome.danger));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if push_button(ui, chrome, "Manage Logins…", "Manage Logins\nSee, add and edit saved logins, import or export them, and set the Administrator Password.", Look::Plain, shared.vault.is_available()).clicked() {
                    pressed = Some("manage");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if push_button(ui, chrome, "Connect", "Connect (Return)\nOpen the remote shell in this tab; the explorer follows the host.", Look::Default, true).clicked() {
                        pressed = Some("connect");
                    }
                    if push_button(ui, chrome, "Cancel", "Cancel (Esc)\nClose without connecting.", Look::Plain, true).clicked() {
                        pressed = Some("cancel");
                    }
                });
            });
        });
        if pressed.is_none() && ready && response.is_top_modal && !response.any_popup_open && !self.prompts.is_open() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                pressed = Some("cancel");
            } else if ctx.input(|i| i.key_pressed(Key::Enter)) {
                pressed = Some("connect");
            }
        }
        let mut action = pressed.and_then(|p| self.act(shared, p));
        if let Some(Outcome::Done(Then::Connect, ok)) = self.prompts.show(ctx, shared, chrome) {
            if !ok || shared.vault.state() == VaultState::NotChosen {
                self.save = false;
            }
            action = self.connect(shared);
        }
        action
    }

    fn act(&mut self, shared: &mut Shared, what: &str) -> Option<SshAction> {
        match what {
            "cancel" => Some(SshAction::Cancel),
            "manage" => Some(SshAction::ManageLogins),
            "unlock" => {
                self.prompts.unlock(Then::Nothing, "Cancel", None);
                None
            }
            "connect" => {
                // First SSH use with saving on: explain protection before anything is written.
                if self.save && shared.vault.state() == VaultState::NotChosen {
                    self.prompts.explain(Then::Connect);
                    return None;
                }
                self.connect(shared)
            }
            _ => None,
        }
    }

    fn connect(&mut self, shared: &mut Shared) -> Option<SshAction> {
        let Ok(port) = self.port.trim().parse::<u16>() else {
            self.error = Some("Port must be between 1 and 65535.".into());
            return None;
        };
        let login = Login::new(self.host.trim(), port, self.username.trim(), &self.password);
        if let Err(e) = login.validate() {
            self.error = Some(e.to_string());
            return None;
        }
        let save = self.save && shared.vault.is_available() && shared.vault.protection() != Protection::Unset;
        if save && let Err(e) = shared.vault.save_login(&login) {
            self.error = Some(e.to_string());
            return None;
        }
        self.error = None;
        Some(SshAction::Connect {
            endpoint: Endpoint::new(login.host.clone(), port, login.username.clone()),
            password: Some(login.password.clone()).filter(|p| !p.is_empty()),
            save,
        })
    }

    /// Fills a field by its label (Host or IP Address, Port, Username, Password), for the test bridge.
    pub fn set_field(&mut self, label: &str, value: &str) -> bool {
        let slot = match label.trim_end_matches(':') {
            "Host or IP Address" | "Host" => &mut self.host,
            "Port" => &mut self.port,
            "Username" => &mut self.username,
            "Password" => &mut self.password,
            _ => return false,
        };
        *slot = value.into();
        true
    }

    /// Presses a button by title (Connect, Cancel, Manage Logins…, Unlock…, or the open alert's).
    pub fn press(&mut self, shared: &mut Shared, title: &str) -> Option<SshAction> {
        if self.prompts.is_open() {
            let _ = self.prompts.answer(None, &[], title);
            return None;
        }
        match title {
            "Connect" => self.act(shared, "connect"),
            "Cancel" => self.act(shared, "cancel"),
            "Manage Logins…" if shared.vault.is_available() => self.act(shared, "manage"),
            "Unlock…" => self.act(shared, "unlock"),
            _ => None,
        }
    }

    /// What the form shows (the password only as dots).
    pub fn bridge_state(&self) -> Value {
        json!({
            "host": self.host, "port": self.port, "username": self.username,
            "password": "•".repeat(self.password.chars().count()), "save": self.save,
            "error": self.error.clone().unwrap_or_default(), "alert": self.prompts.bridge_state(),
        })
    }
}

/// The connection details, shown by the SSH button while the tab is connected.
pub struct DetailsPanel {
    pub endpoint: Endpoint,
    pub remote_home: String,
    pub connected_at: Option<SystemTime>,
    frames: u32,
}

impl DetailsPanel {
    pub fn new(endpoint: Endpoint, remote_home: String, connected_at: Option<SystemTime>) -> DetailsPanel {
        DetailsPanel { endpoint, remote_home, connected_at, frames: 0 }
    }

    /// The rows shown: label and value.
    pub fn rows(&self) -> Vec<(String, String)> {
        let d = self.endpoint.details();
        let mut rows = vec![
            ("Account".to_string(), d.user),
            ("Host".into(), d.host),
            ("Port".into(), d.port.to_string()),
            ("Route".into(), d.route.label().to_string()),
            ("Remote home".into(), self.remote_home.clone()),
        ];
        if let Some(since) = self.connected_at {
            rows.push(("Connected".into(), connected_text(since, SystemTime::now())));
        }
        rows.push(("Explorer".into(), "Following this host over the shared SSH connection".into()));
        rows
    }

    pub fn show(&mut self, ctx: &egui::Context, chrome: &Chrome) -> Option<SshAction> {
        let ready = self.frames > 0;
        self.frames += 1;
        let rows = self.rows();
        let mut action = None;
        let response = egui::Modal::new(egui::Id::unique("connection-details")).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| {
            sheet_spacing(ui);
            ui.set_width(380.0);
            ui.label(RichText::new("Connection").family(crate::logins_ui::bold()).size(13.0).color(chrome.text));
            egui::Grid::new("connection-rows").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                for (label, value) in &rows {
                    ui.label(RichText::new(label).size(13.0).color(chrome.secondary));
                    ui.add(egui::Label::new(RichText::new(value).size(13.0).color(chrome.text)).selectable(true));
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if push_button(ui, chrome, "New Connection…", &crate::window::hint("New Connection", &crate::commands::Command::ConnectSsh, "Connect to another host in a new tab; this session stays open."), Look::Plain, true).clicked() {
                    action = Some(SshAction::NewConnection);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if push_button(ui, chrome, "Disconnect", "Disconnect (Return)\nEnd the remote session; this tab returns to the local shell and local files.", Look::Destructive, true).clicked() {
                        action = Some(SshAction::Disconnect);
                    }
                    if push_button(ui, chrome, "Close", "Close (Esc)\nClose this panel and stay connected.", Look::Plain, true).clicked() {
                        action = Some(SshAction::Close);
                    }
                });
            });
        });
        if action.is_none() && ready && response.is_top_modal {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                action = Some(SshAction::Close);
            } else if ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(SshAction::Disconnect);
            }
        }
        action
    }

    /// Presses a button by title, for the test bridge.
    pub fn press(&self, title: &str) -> Option<SshAction> {
        match title {
            "New Connection…" => Some(SshAction::NewConnection),
            "Disconnect" => Some(SshAction::Disconnect),
            "Close" => Some(SshAction::Close),
            _ => None,
        }
    }
}

/// "14:05 (3 minutes ago)": the local time and how long ago.
pub fn connected_text(since: SystemTime, now: SystemTime) -> String {
    let secs = since.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let clock = local_clock(secs);
    let ago = now.duration_since(since).map(|d| d.as_secs()).unwrap_or(0);
    let plural = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    let relative = match ago {
        0..=59 => "now".to_string(),
        60..=3599 => plural(ago / 60, "minute"),
        3600..=86_399 => plural(ago / 3600, "hour"),
        _ => plural(ago / 86_400, "day"),
    };
    format!("{clock} ({relative})")
}

#[cfg(unix)]
fn local_clock(secs: i64) -> String {
    let t: libc::time_t = secs as libc::time_t;
    // SAFETY: localtime_r only writes into the tm we pass.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

#[cfg(not(unix))]
fn local_clock(secs: i64) -> String {
    let day = secs.rem_euclid(86_400);
    format!("{:02}:{:02} UTC", day / 3600, day % 3600 / 60)
}
