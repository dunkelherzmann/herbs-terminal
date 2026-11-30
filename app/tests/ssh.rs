//! Connect via SSH and the connection details, driven off screen in a private vault.

mod common;

use std::time::{Duration, SystemTime};

use egui_kittest::kittest::Queryable;
use herbs_terminal::ssh_ui::{ConnectDialog, DetailsPanel, SshAction};
use herbs_terminal::window::Shared;
use ht_core::ssh::Endpoint;
use ht_core::vault::{Login, VaultState};

struct Sheet {
    shared: Shared,
    dialog: ConnectDialog,
    action: Option<SshAction>,
}

fn sheet(shared: Shared) -> egui_kittest::Harness<'static, Sheet> {
    common::harness([826.0, 519.0], Sheet { shared, dialog: ConnectDialog::new(), action: None }, |ui, s: &mut Sheet| {
        let chrome = common::chrome();
        ui.painter().rect_filled(ui.max_rect(), 0.0, egui::Color32::from_gray(0x0c));
        let ctx = ui.ctx().clone();
        if let Some(action) = s.dialog.show(&ctx, &mut s.shared, &chrome) {
            s.action = Some(action);
        }
    })
}

#[test]
fn the_connect_form_returns_the_endpoint() {
    let (mut shared, _dir) = common::shared("connect");
    shared.vault.choose_plain_text().unwrap();
    let mut h = sheet(shared);
    h.run();
    h.get_by_label("Connect via SSH");
    assert_eq!(h.state().dialog.port, "22", "port 22 by default");
    common::picture(&mut h, "ssh-connect.png");

    // Nothing to connect to yet: the sheet says why and stays.
    h.get_by_label("Connect").click();
    h.run();
    assert!(h.state().action.is_none());
    assert!(h.state().dialog.error.is_some());

    common::type_into(&mut h, "Host or IP Address", "web.example.org");
    common::type_into(&mut h, "Username", "deploy");
    common::type_into(&mut h, "Password", "pa55word");
    h.get_by_label("Connect").click();
    h.run();
    let Some(SshAction::Connect { endpoint, password, save }) = h.state().action.clone() else { panic!("no Connect") };
    assert_eq!(endpoint, Endpoint::new("web.example.org", 22, "deploy"));
    assert_eq!(password.as_deref(), Some("pa55word"));
    assert!(!save);
    assert!(h.state().shared.vault.logins().unwrap().readable.is_empty(), "Use once saves nothing");
    assert!(!format!("{:?}", h.state().action).contains("pa55word"), "a password is never printed");
}

#[test]
fn save_credentials_keeps_the_login_and_a_saved_login_fills_the_form() {
    let (mut shared, _dir) = common::shared("connect-save");
    shared.vault.choose_plain_text().unwrap();
    let mut h = sheet(shared);
    h.run();
    common::type_into(&mut h, "Host or IP Address", "db.example.org");
    common::type_into(&mut h, "Port", "");
    h.state_mut().dialog.set_field("Port", "2200");
    common::type_into(&mut h, "Username", "root");
    h.get_by_label("Save this login (plain text, not encrypted)").click();
    h.run();
    h.get_by_label("Connect").click();
    h.run();
    assert!(matches!(h.state().action, Some(SshAction::Connect { save: true, .. })));
    let saved = h.state().shared.vault.logins().unwrap().readable;
    assert_eq!(saved[0].login, Login::new("db.example.org", 2200, "root", ""));

    // A new sheet offers it under Saved Logins.
    let Sheet { shared, .. } = h.into_state();
    let mut h = sheet(shared);
    h.run();
    let id = Login::new("db.example.org", 2200, "root", "").id();
    let Sheet { shared, dialog, .. } = h.state_mut();
    dialog.select(shared, Some(id));
    assert_eq!((dialog.host.as_str(), dialog.port.as_str(), dialog.username.as_str()), ("db.example.org", "2200", "root"));
}

#[test]
fn first_use_with_save_on_explains_before_anything_is_written() {
    let (shared, _dir) = common::shared("connect-first");
    let mut h = sheet(shared);
    h.run();
    // Opening the sheet explains the Administrator Password the first time; Not Now leaves the choice for later.
    h.get_by_label("Create an Administrator Password");
    h.get_by_label("Not Now").click();
    h.run();
    common::type_into(&mut h, "Host or IP Address", "a.example.org");
    common::type_into(&mut h, "Username", "ann");
    h.get_by_label("Save this login in Herb's Terminal").click();
    h.run();
    h.get_by_label("Connect").click();
    h.run();
    h.get_by_label("Create an Administrator Password");
    assert!(h.state().action.is_none());
    h.get_by_label("Not Now").click();
    h.run();
    // Not chosen: it connects without saving.
    assert!(matches!(h.state().action, Some(SshAction::Connect { save: false, .. })));
    assert_eq!(h.state().shared.vault.state(), VaultState::NotChosen);
}

#[test]
fn cancel_and_manage_logins_are_returned() {
    let (mut shared, _dir) = common::shared("connect-buttons");
    shared.vault.choose_plain_text().unwrap();
    let mut h = sheet(shared);
    h.run();
    h.get_by_label("Manage Logins…").click();
    h.run();
    assert_eq!(h.state().action, Some(SshAction::ManageLogins));
    h.get_by_label("Cancel").click();
    h.run();
    assert_eq!(h.state().action, Some(SshAction::Cancel));
}

struct Details {
    panel: DetailsPanel,
    action: Option<SshAction>,
    _shared: Shared,
}

#[test]
fn the_connection_details_show_the_session_and_disconnect() {
    let (shared, _dir) = common::shared("details");
    let since = SystemTime::now() - Duration::from_secs(180);
    let panel = DetailsPanel::new(Endpoint::new("web.example.org", 2222, "deploy"), "/home/deploy".into(), Some(since));
    let rows = panel.rows();
    assert_eq!(rows[0], ("Account".into(), "deploy".into()));
    assert_eq!(rows[2], ("Port".into(), "2222".into()));
    assert_eq!(rows[3], ("Route".into(), "Direct SSH".into()));
    assert!(rows[5].1.ends_with("(3 minutes ago)"), "{}", rows[5].1);
    let mut h = common::harness([826.0, 519.0], Details { panel, action: None, _shared: shared }, |ui, s: &mut Details| {
        ui.painter().rect_filled(ui.max_rect(), 0.0, egui::Color32::from_gray(0x0c));
        let ctx = ui.ctx().clone();
        if let Some(a) = s.panel.show(&ctx, &common::chrome()) {
            s.action = Some(a);
        }
    });
    h.run();
    common::picture(&mut h, "connection-details.png");
    h.get_by_label("Disconnect").click();
    h.run();
    assert_eq!(h.state().action, Some(SshAction::Disconnect));
    h.get_by_label("New Connection…").click();
    h.run();
    assert_eq!(h.state().action, Some(SshAction::NewConnection));
}
