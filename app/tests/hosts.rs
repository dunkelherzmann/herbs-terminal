//! Run Command on Hosts with a stand-in ssh, so nothing leaves this computer.

mod common;

use std::time::{Duration, Instant};

use egui_kittest::kittest::Queryable;
use herbs_terminal::hosts_ui::HostsWindow;
use herbs_terminal::window::Shared;
use ht_core::multihost::Outcome;
use ht_core::ssh::Endpoint;
use ht_core::vault::Login;

struct Sheet {
    shared: Shared,
    window: HostsWindow,
    open: bool,
}

/// An ssh that prints what it was asked to run, and fails on the host named "bad": a batch file on Windows.
#[cfg(windows)]
fn stand_in_ssh(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("ssh.cmd");
    let script = "@echo off\r\necho %* | findstr /c:\"bad.example.org\" >nul && (echo nope& exit /b 3)\r\nfor %%a in (%*) do set \"last=%%~a\"\r\necho ran: %last%\r\n";
    std::fs::write(&path, script).unwrap();
    path
}

/// An ssh that prints what it was asked to run, and fails on the host named "bad".
#[cfg(unix)]
fn stand_in_ssh(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("ssh");
    std::fs::write(&path, "#!/bin/sh\nfor last; do :; done\ncase \"$*\" in *bad.example.org*) echo nope; exit 3;; esac\necho \"ran: $last\"\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

#[test]
fn a_command_runs_on_the_ticked_hosts_and_each_reports() {
    let (mut shared, dir) = common::shared("hosts");
    shared.vault.choose_plain_text().unwrap();
    shared.vault.save_login(&Login::new("good.example.org", 22, "ann", "")).unwrap();
    shared.vault.save_login(&Login::new("bad.example.org", 22, "bob", "")).unwrap();
    let mut window = HostsWindow::new(&shared, Some((Endpoint::new("live.example.org", 2222, "me"), None)));
    window.ssh = Some(stand_in_ssh(&dir));
    assert_eq!(window.host_ids(), ["me@live.example.org:2222", "bob@bad.example.org:22", "ann@good.example.org:22"], "the tab's connection first");
    let mut h = common::harness([826.0, 600.0], Sheet { shared, window, open: true }, |ui, s: &mut Sheet| {
        ui.painter().rect_filled(ui.max_rect(), 0.0, egui::Color32::from_gray(0x0c));
        let ctx = ui.ctx().clone();
        if s.open {
            s.open = s.window.show(&ctx, &mut s.shared, &common::chrome());
        }
    });
    h.run();
    h.get_by_label("Select at least one host.");
    h.get_by_label("ann@good.example.org").click();
    h.run();
    h.get_by_label("bob@bad.example.org").click();
    h.run();
    common::type_into(&mut h, "Command", "uptime");
    h.get_by_label("Runs on bob@bad.example.org, ann@good.example.org in each account's login shell, without a terminal.");
    h.get_by_label("Run").click();
    h.run_steps(2);
    let started = Instant::now();
    while h.state().window.is_running() && started.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(50));
    }
    h.run();
    let results = h.state().window.results();
    let good = results.iter().find(|r| r.id.contains("good")).unwrap();
    let bad = results.iter().find(|r| r.id.contains("bad")).unwrap();
    assert_eq!(good.outcome, Outcome::Succeeded);
    assert_eq!(good.output.trim(), "ran: uptime");
    assert_eq!(bad.outcome, Outcome::Failed(3));
    assert!(bad.summary().starts_with("exit 3 · "));
    let state = h.state().window.bridge_state();
    assert_eq!(state["running"], false);
    common::picture(&mut h, "run-on-hosts.png");
    h.get_by_label("Close").click();
    h.run();
    assert!(!h.state().open);
}

#[test]
fn without_hosts_it_says_how_to_add_some() {
    let (shared, _dir) = common::shared("hosts-empty");
    let window = HostsWindow::new(&shared, None);
    let mut h = common::harness([826.0, 519.0], Sheet { shared, window, open: true }, |ui, s: &mut Sheet| {
        ui.painter().rect_filled(ui.max_rect(), 0.0, egui::Color32::from_gray(0x0c));
        let ctx = ui.ctx().clone();
        if s.open {
            s.open = s.window.show(&ctx, &mut s.shared, &common::chrome());
        }
    });
    h.run();
    h.get_by_label("No hosts yet. Save a login in Connect via SSH, or connect this tab, and it appears here.");
    common::picture(&mut h, "run-on-hosts-empty.png");
}
