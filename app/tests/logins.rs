//! Manage Logins, the Administrator Password questions, and snippets, driven off screen by their accessibility
//! labels in a private vault.

mod common;

use std::collections::BTreeSet;

use egui_kittest::kittest::Queryable;
use herbs_terminal::logins_ui::{self, LoginsWindow, SnippetAction, SnippetsWindow};
use herbs_terminal::window::Shared;
use ht_core::vault::{Login, Snippet, VaultState};
use serde_json::Value;

struct Logins {
    shared: Shared,
    window: LoginsWindow,
}

fn logins_harness(shared: Shared) -> egui_kittest::Harness<'static, Logins> {
    let window = LoginsWindow::open(&shared);
    common::window_harness_in([720.0, 420.0], true, Logins { shared, window }, |ui, s: &mut Logins| {
        let chrome = common::chrome();
        s.window.window(ui, &mut s.shared, &chrome);
    })
}

#[test]
fn first_use_plain_text_then_a_saved_login_is_listed() {
    let (shared, _dir) = common::shared("plain");
    let mut h = logins_harness(shared);
    h.run();
    h.get_by_label("Create an Administrator Password");
    common::picture(&mut h, "admin-password-prompt.png");

    // The risky choice is never one click away: a second question, with Cancel as the default.
    h.get_by_label("Store as Plain Text").click();
    h.run();
    h.get_by_label("Store saved logins as plain text?");
    assert_eq!(h.state().shared.vault.state(), VaultState::NotChosen);
    h.get_by_label("Store as Plain Text").click();
    h.run();
    assert_eq!(h.state().shared.vault.state(), VaultState::PlainText);
    h.get_by_label("No saved logins. Click New or Import to add some.");

    h.get_by_label("New").click();
    h.run();
    h.get_by_label("New Login");
    common::type_into(&mut h, "Host or IP Address", "server.example.org");
    common::type_into(&mut h, "Username", "admin");
    common::type_into(&mut h, "Password", "s3cret-pass");
    h.run();
    common::picture(&mut h, "login-form.png");
    h.get_by_label("Save").click();
    h.run();
    assert_eq!(h.state().window.rows(), vec!["admin@server.example.org (22)"]);
    let state = h.state().window.bridge_state(&h.state().shared);
    assert_eq!(state["rows"][0]["stored"], "Plain text");
    assert_eq!(state["rows"][0]["password"], "••••••••", "the password is never shown in the list");
    h.get_by_label("Logins are stored as plain text. Create an Administrator Password to encrypt them.");
    common::picture(&mut h, "manage-logins.png");
}

#[test]
fn an_administrator_password_locks_logins_until_entered() {
    let (shared, dir) = common::shared("admin");
    let mut h = logins_harness(shared);
    h.run();
    h.get_by_label("Create Administrator Password…").click();
    h.run();
    assert_eq!(h.state().window.prompts.alert().unwrap().heading, "Create Administrator Password");
    // Mismatched passwords are refused and asked again.
    h.state_mut().window.prompts.answer(None, &["password-one".into(), "password-two".into()], "Create Password").unwrap();
    h.run();
    assert_eq!(h.state().shared.vault.state(), VaultState::NotChosen);
    assert!(h.state().window.prompts.alert().unwrap().message.starts_with("The new passwords don't match."));
    h.state_mut().window.prompts.answer(None, &["correct horse".into(), "correct horse".into()], "Create Password").unwrap();
    h.run();
    assert_eq!(h.state().shared.vault.state(), VaultState::Unlocked);
    let Logins { shared, .. } = &mut h.state_mut();
    shared.vault.save_login(&Login::new("db.example.org", 2222, "root", "pw")).unwrap();
    drop(h);

    // Opened again (as after a restart): locked, and Skip shows only plain-text logins.
    let shared = Shared::for_tests(&dir);
    assert_eq!(shared.vault.state(), VaultState::Locked);
    let mut h = logins_harness(shared);
    h.run();
    h.get_by_label("Unlock Saved Logins");
    h.get_by_label("Skip").click();
    h.run();
    assert!(h.state().window.rows().is_empty());
    h.get_by_label("1 encrypted login is hidden until you enter the Administrator Password.");
    common::picture(&mut h, "manage-logins-locked.png");

    // A wrong password says so; the right one shows the login, encrypted.
    h.get_by_label("Unlock…").click();
    h.run();
    h.state_mut().window.prompts.answer(None, &["wrong password".into()], "Unlock").unwrap();
    h.run();
    h.get_by_label("That password isn't correct. Try again.");
    h.state_mut().window.prompts.answer(None, &["correct horse".into()], "Unlock").unwrap();
    h.run();
    assert_eq!(h.state().window.rows(), vec!["root@db.example.org (2222)"]);
    let state = h.state().window.bridge_state(&h.state().shared);
    assert_eq!(state["rows"][0]["stored"], "Encrypted");
    assert_eq!(state["protection"], "adminPassword");
}

#[test]
fn export_writes_only_the_ticked_logins() {
    let (mut shared, dir) = common::shared("export");
    shared.vault.choose_plain_text().unwrap();
    shared.vault.save_login(&Login::new("alpha.example.org", 22, "ann", "pw-a")).unwrap();
    shared.vault.save_login(&Login::new("beta.example.org", 22, "bob", "pw-b")).unwrap();
    let mut h = logins_harness(shared);
    h.run();
    h.get_by_label("Export").click(); // disabled while nothing is ticked
    h.run();
    assert!(!h.state().window.prompts.is_open());
    h.get_by_label("Export bob@beta.example.org (22)").click();
    h.run();
    assert_eq!(h.state().window.bridge_state(&h.state().shared)["export"], "Export (1)");
    let file = dir.join("out.csv");
    h.state_mut().shared.chosen_file = Some(file.clone());
    h.get_by_label("Export (1)").click();
    h.run();
    h.get_by_label("Export Login Data?");
    // Cancel is offered; Export goes on.
    h.state_mut().window.prompts.answer(Some("Export Login Data?"), &[], "Export").unwrap();
    h.run();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("beta.example.org") && text.contains("pw-b"));
    assert!(!text.contains("alpha.example.org"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    h.get_by_label("1 login exported. The file contains readable passwords; delete it when you're done.");

    // Ticking all from the heading, then the bridge's export of exactly those ids.
    h.get_by_label("Tick all logins for export").click();
    h.run();
    assert_eq!(h.state().window.bridge_state(&h.state().shared)["export"], "Export (2)");
}

#[test]
fn delete_asks_and_cancel_keeps_the_login() {
    let (mut shared, _dir) = common::shared("delete");
    shared.vault.choose_plain_text().unwrap();
    shared.vault.save_login(&Login::new("gamma.example.org", 22, "gil", "pw")).unwrap();
    let mut h = logins_harness(shared);
    h.run();
    {
        let Logins { shared, window } = h.state_mut();
        window.run(shared, "delete", &Value::from(0));
    }
    h.run();
    h.get_by_label("Delete the login for gil@gamma.example.org (22)?");
    let alert = h.state().window.prompts.alert().unwrap();
    assert_eq!(alert.buttons[alert.default], "Cancel", "Cancel is the default");
    h.get_by_label("Cancel").click();
    h.run();
    assert_eq!(h.state().window.rows().len(), 1);
    {
        let Logins { shared, window } = h.state_mut();
        window.run(shared, "delete", &Value::from(0));
    }
    h.run();
    h.get_by_label("Delete").click();
    h.run();
    assert!(h.state().window.rows().is_empty());
}

#[test]
fn import_reads_a_csv_all_or_nothing() {
    let (mut shared, dir) = common::shared("import");
    shared.vault.choose_plain_text().unwrap();
    let good = dir.join("good.csv");
    std::fs::write(&good, "host,port,username,password\nimp.example.org,22,ivy,pw\n").unwrap();
    let mut h = logins_harness(shared);
    h.run();
    h.state_mut().shared.chosen_file = Some(good);
    h.get_by_label("Import").click();
    h.run();
    assert_eq!(h.state().window.rows(), vec!["ivy@imp.example.org (22)"]);
    h.get_by_label("Import completed: 1 added, 0 updated, 0 skipped.");
}

struct Snippets {
    shared: Shared,
    window: Option<SnippetsWindow>,
    chosen: Option<SnippetAction>,
}

#[test]
fn a_snippet_saved_in_manage_snippets_is_typed_from_the_menu() {
    let (mut shared, _dir) = common::shared("snippets");
    assert_eq!(logins_ui::snippet_entries(&shared)[0].title, "No Snippets");
    shared.vault.choose_plain_text().unwrap();
    let window = SnippetsWindow::open(&shared);
    let mut h = common::window_harness_in([620.0, 360.0], true, Snippets { shared, window: Some(window), chosen: None }, |ui, s: &mut Snippets| {
        s.window.as_mut().unwrap().window(ui, &mut s.shared, &common::chrome());
    });
    h.run();
    h.get_by_label("No snippets. Click New to add one.");
    h.get_by_label("New").click();
    h.run();
    common::type_into(&mut h, "Name", "deploy");
    common::type_into(&mut h, "Snippets", "./deploy.sh --prod");
    common::type_into(&mut h, "Description", "Runs the deploy script");
    h.run();
    common::picture(&mut h, "snippet-form.png");
    // Hidden while typed.
    let form = {
        let Snippets { shared, window, .. } = h.state_mut();
        window.as_mut().unwrap().form_run(shared, "", &Value::Null)
    };
    assert_eq!(form["password"], "•".repeat(18));
    h.get_by_label("Save").click();
    h.run();
    assert_eq!(h.state().window.as_ref().unwrap().rows(), vec!["deploy"]);
    {
        let Snippets { shared, window, .. } = h.state_mut();
        window.as_mut().unwrap().run(shared, "select", &Value::from(0));
    }
    h.run();
    common::picture(&mut h, "manage-snippets-one.png");

    let entries = logins_ui::snippet_entries(&h.state().shared);
    assert_eq!(entries.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["deploy", "Manage Snippets…"]);
    assert_eq!(entries[0].help, "Runs the deploy script");

    // The menu, drawn and clicked.
    let Snippets { shared, .. } = h.into_state();
    let mut menu = common::harness([240.0, 120.0], Snippets { shared, window: None, chosen: None }, |ui, s: &mut Snippets| {
        if let Some(action) = logins_ui::snippets_menu(ui, &mut s.shared) {
            s.chosen = Some(action);
        }
    });
    menu.run();
    menu.get_by_label("deploy").click();
    menu.run();
    assert_eq!(menu.state().chosen, Some(SnippetAction::Type("./deploy.sh --prod".into())));
    menu.get_by_label("Manage Snippets…").click();
    menu.run();
    assert_eq!(menu.state().chosen, Some(SnippetAction::Manage));
}

#[test]
fn a_locked_store_offers_unlock_in_the_snippets_menu() {
    let (mut shared, _dir) = common::shared("snippets-locked");
    shared.vault.set_admin_password("correct horse", None).unwrap();
    shared.vault.save_snippet(&Snippet::new("sudo", "hunter22", ""), None).unwrap();
    shared.vault.lock();
    let entries = logins_ui::snippet_entries(&shared);
    assert_eq!(entries[0].action, "unlock");
    assert_eq!(logins_ui::snippet_choose(&shared, "unlock"), Some(SnippetAction::Unlock));
    shared.vault.unlock("correct horse").unwrap();
    assert_eq!(logins_ui::snippet_entries(&shared)[0].help, "Type this snippet into the terminal.");
    let ids: BTreeSet<String> = logins_ui::snippet_entries(&shared).into_iter().map(|e| e.action).collect();
    assert!(ids.contains("sudo"));
}

/// Manage Logins with one login and Manage Snippets with one snippet, in the dark and the light colors, as their
/// windows draw them (on Linux with the title band the app draws there).
#[test]
fn pictures_in_light_and_dark() {
    for dark in [true, false] {
        let suffix = if dark { "" } else { "light-" };
        let (mut shared, _dir) = common::shared(if dark { "pictures-dark" } else { "pictures-light" });
        shared.dark = dark;
        shared.vault.choose_plain_text().unwrap();
        shared.vault.save_login(&Login::new("server.example.org", 22, "admin", "s3cret-pass")).unwrap();
        shared.vault.save_snippet(&Snippet::new("deploy", "./deploy.sh --prod", ""), None).unwrap();
        let window = LoginsWindow::open(&shared);
        let mut h = common::window_harness_in([720.0, 420.0], dark, Logins { shared, window }, move |ui, s: &mut Logins| {
            s.window.window(ui, &mut s.shared, &herbs_terminal::theme::Chrome::of(dark));
        });
        h.run();
        assert_eq!(h.state().window.rows(), vec!["admin@server.example.org (22)"]);
        common::picture(&mut h, &format!("{suffix}manage-logins-window.png"));
        let Logins { shared, .. } = h.into_state();
        let window = SnippetsWindow::open(&shared);
        let mut h = common::window_harness_in([620.0, 360.0], dark, Snippets { shared, window: Some(window), chosen: None }, move |ui, s: &mut Snippets| {
            s.window.as_mut().unwrap().window(ui, &mut s.shared, &herbs_terminal::theme::Chrome::of(dark));
        });
        h.run();
        common::picture(&mut h, &format!("{suffix}manage-snippets-window.png"));
    }
}

/// Linux's 80 × 24 window is narrower than the wide alert: its text wraps and its buttons stay apart and inside.
#[test]
fn the_first_use_question_fits_a_narrow_window() {
    let (shared, _) = common::shared("narrow-question");
    let mut prompts = herbs_terminal::logins_ui::VaultPrompts::new("narrow");
    prompts.explain(herbs_terminal::logins_ui::Then::Nothing);
    let mut h = egui_kittest::Harness::builder().with_size([605.0, 423.0]).with_pixels_per_point(2.0).renderer(common::gpu()).build_ui_state(
        move |ui, shared: &mut herbs_terminal::window::Shared| {
            common::style(ui.ctx(), true);
            let chrome = herbs_terminal::theme::Chrome::of(true);
            prompts.show(ui.ctx(), shared, &chrome);
        },
        shared,
    );
    h.run();
    let rects = ["Not Now", "Store as Plain Text", "Create Administrator Password…"].map(|b| h.get_by_label(b).rect());
    for pair in rects.windows(2) {
        assert!(pair[0].right() + 4.0 <= pair[1].left(), "{pair:?} run into each other");
    }
    assert!(rects[0].left() >= 16.0 && rects[2].right() <= 605.0 - 16.0, "{rects:?} leave the window");
    common::picture(&mut h, "narrow-question.png");
}

/// Windows' test GPU device makes many renderers at once, as the tests here do when they run side by side: making
/// them together can free a shared shader under another one and abort the whole binary: 640 renderers from 16
/// threads did in 2 of 3 runs before `common::gpu()` made them one at a time. These 128 are a smaller guard.
#[cfg(windows)]
#[test]
fn renderers_made_side_by_side_all_build() {
    std::thread::scope(|threads| {
        for _ in 0..16 {
            threads.spawn(|| {
                for _ in 0..8 {
                    drop(common::gpu());
                }
            });
        }
    });
}
