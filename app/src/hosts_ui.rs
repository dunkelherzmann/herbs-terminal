//! Run Command on Hosts: one command on several machines at once, each over its own
//! non-interactive ssh channel, with every host's result reported on its own. Runs on a thread; never blocks.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use egui::{Align, Key, Layout, RichText};
use ht_core::multihost::{self, HostResult, HostTarget, Options, Outcome as RunOutcome, Stop};
use ht_core::ssh::Endpoint;
use serde_json::{Value, json};

use crate::logins_ui::{Look, Outcome, Then, VaultPrompts, push_button, sheet_frame, sheet_spacing};
use crate::theme::Chrome;
use crate::window::Shared;

/// The Run Command on Hosts sheet.
pub struct HostsWindow {
    live: Option<HostTarget>,
    targets: Vec<HostTarget>,
    pub selected: BTreeSet<String>,
    pub command: String,
    results: Arc<Mutex<Vec<HostResult>>>,
    run: Option<(JoinHandle<()>, Stop)>,
    /// The ssh program (tests use a stand-in).
    pub ssh: Option<PathBuf>,
    pub prompts: VaultPrompts,
    frames: u32,
}

impl HostsWindow {
    /// Opens the sheet. `live` is the tab's own connection, listed first ("This tab").
    pub fn new(shared: &Shared, live: Option<(Endpoint, Option<String>)>) -> HostsWindow {
        let live = live.map(|(endpoint, password)| HostTarget { endpoint, password, source: "This tab".into() });
        let mut window = HostsWindow {
            live,
            targets: Vec::new(),
            selected: BTreeSet::new(),
            command: String::new(),
            results: Arc::new(Mutex::new(Vec::new())),
            run: None,
            ssh: None,
            prompts: VaultPrompts::new("hosts"),
            frames: 0,
        };
        window.refresh(shared);
        window
    }

    /// The hosts offered: the live connection, then every readable saved login.
    fn refresh(&mut self, shared: &Shared) {
        let mut targets: Vec<HostTarget> = self.live.iter().cloned().collect();
        for saved in shared.vault.logins().map(|l| l.readable).unwrap_or_default() {
            let l = saved.login;
            let target = HostTarget {
                endpoint: Endpoint::new(l.host, l.port, l.username),
                password: Some(l.password).filter(|p| !p.is_empty()),
                source: "Saved login".into(),
            };
            if !targets.iter().any(|t| t.id() == target.id()) {
                targets.push(target);
            }
        }
        self.targets = targets;
    }

    pub fn host_ids(&self) -> Vec<String> {
        self.targets.iter().map(HostTarget::id).collect()
    }

    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|(handle, _)| !handle.is_finished())
    }

    fn chosen(&self) -> Vec<HostTarget> {
        self.targets.iter().filter(|t| self.selected.contains(&t.id())).cloned().collect()
    }

    /// Each host's result so far.
    pub fn results(&self) -> Vec<HostResult> {
        self.results.lock().map(|r| r.clone()).unwrap_or_default()
    }

    /// Runs the command on the ticked hosts, on a thread.
    pub fn start(&mut self, shared: &Shared) {
        let targets = self.chosen();
        let command = self.command.trim().to_string();
        if self.is_running() || targets.is_empty() || command.is_empty() {
            return;
        }
        let running: Vec<HostResult> = targets
            .iter()
            .map(|t| HostResult {
                id: t.id(),
                label: t.endpoint.label(),
                outcome: RunOutcome::Running,
                exit_code: None,
                output: String::new(),
                truncated: false,
                duration: Duration::ZERO,
            })
            .collect();
        if let Ok(mut r) = self.results.lock() {
            *r = running;
        }
        let stop = Stop::new();
        let (results, wake, ssh, thread_stop) = (self.results.clone(), shared.wake.clone(), self.ssh.clone(), stop.clone());
        let handle = std::thread::spawn(move || {
            let mut options = Options::default();
            if let Some(ssh) = ssh {
                options.ssh = ssh;
            }
            let on_result = |result: &HostResult| {
                if let Ok(mut all) = results.lock()
                    && let Some(slot) = all.iter_mut().find(|r| r.id == result.id)
                {
                    // A host stopped by Stop stays "stopped".
                    if slot.outcome != RunOutcome::Cancelled {
                        *slot = result.clone();
                    }
                }
                wake();
            };
            multihost::run(&targets, &command, &options, &thread_stop, on_result);
            wake();
        });
        self.run = Some((handle, stop));
    }

    /// Ends the command on hosts still running it; they are reported as stopped.
    pub fn stop(&mut self) {
        if let Some((_, stop)) = &self.run {
            stop.stop();
        }
    }

    /// Shows the sheet; false once it is closed (Close or Esc). A run in progress is stopped on close.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> bool {
        let ready = self.frames > 0;
        self.frames += 1;
        let running = self.is_running();
        if running {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        let results = self.results();
        let chosen: Vec<String> = self.chosen().iter().map(|t| t.endpoint.label()).collect();
        let mut pressed = None;
        let response = egui::Modal::new(egui::Id::unique("run-on-hosts")).frame(sheet_frame(ctx, chrome)).show(ctx, |ui| {
            sheet_spacing(ui);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.set_width(520.0);
            ui.label(RichText::new("Run Command on Hosts").family(crate::logins_ui::bold()).size(13.0).color(chrome.text));
            if shared.vault.is_locked() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Saved logins are locked with your Administrator Password.").size(11.0).color(chrome.secondary));
                    if push_button(ui, chrome, "Unlock…", "Unlock\nEnter the Administrator Password to pick saved hosts.", Look::Plain, true).clicked() {
                        pressed = Some("unlock");
                    }
                });
            }
            if self.targets.is_empty() {
                ui.label(RichText::new("No hosts yet. Save a login in Connect via SSH, or connect this tab, and it appears here.").size(13.0).color(chrome.secondary));
            } else {
                ui.label(RichText::new("Hosts").family(crate::logins_ui::bold()).size(11.0).color(chrome.text));
                egui::Frame::new().fill(chrome.field).corner_radius(6).inner_margin(6).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().id_salt("hosts").max_height(128.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for target in &self.targets {
                            let id = target.id();
                            let mut on = self.selected.contains(&id);
                            let port = if target.endpoint.port == 22 { String::new() } else { format!(":{}", target.endpoint.port) };
                            let name = format!("{}{port}", target.endpoint.label());
                            ui.horizontal(|ui| {
                                let r = ui
                                    .add(crate::widgets::Check::new(&mut on, RichText::new(&name).size(13.0)))
                                    .on_hover_text(format!("{}\nInclude this host when the command runs.", target.endpoint.label()));
                                if r.changed() {
                                    if on {
                                        self.selected.insert(id.clone());
                                    } else {
                                        self.selected.remove(&id);
                                    }
                                }
                                ui.label(RichText::new(&target.source).size(11.0).color(chrome.secondary));
                            });
                        }
                    });
                });
                let edit = egui::TextEdit::multiline(&mut self.command)
                    .hint_text("Command to run on each host")
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY);
                ui.add(edit)
                    .accessible_name("Command")
                    .on_hover_text(crate::commands::keys("Command\nRuns once per host in that account's login shell, without a terminal. Nothing is retried. ⌘Return runs it."));
                let what = if chosen.is_empty() {
                    "Select at least one host.".to_string()
                } else {
                    format!("Runs on {} in each account's login shell, without a terminal.", chosen.join(", "))
                };
                ui.label(RichText::new(what).size(11.0).color(chrome.secondary));
            }
            if !results.is_empty() {
                ui.separator();
                egui::ScrollArea::vertical().id_salt("results").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for result in &results {
                        result_row(ui, chrome, result);
                        ui.add_space(6.0);
                    }
                });
            }
            ui.horizontal(|ui| {
                if running {
                    ui.add(egui::Spinner::new().size(14.0));
                    if push_button(ui, chrome, "Stop", "Stop\nEnd the command on hosts that are still running it.", Look::Plain, true).clicked() {
                        pressed = Some("stop");
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_run = !running && !chosen.is_empty() && !self.command.trim().is_empty();
                    if push_button(ui, chrome, "Run", "Run (⌘Return)\nSend the command to every selected host at once.", Look::Default, can_run).clicked() {
                        pressed = Some("run");
                    }
                    if push_button(ui, chrome, "Close", "Close (Esc)\nClose this panel.", Look::Plain, true).clicked() {
                        pressed = Some("close");
                    }
                });
            });
        });
        let top = ready && response.is_top_modal && !self.prompts.is_open();
        if pressed.is_none() && top {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                pressed = Some("close");
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter)) {
                pressed = Some("run");
            }
        }
        let mut open = true;
        match pressed {
            Some("run") => self.start(shared),
            Some("stop") => self.stop(),
            Some("unlock") => self.prompts.unlock(Then::Nothing, "Cancel", None),
            Some("close") => {
                self.stop();
                open = false;
            }
            _ => {}
        }
        if let Some(Outcome::Done(_, true)) = self.prompts.show(ctx, shared, chrome) {
            self.refresh(shared);
        }
        open
    }

    /// What the bridge's `hosts-state` op reads.
    pub fn bridge_state(&self) -> Value {
        json!({
            "hosts": self.host_ids(),
            "selected": self.selected.iter().collect::<Vec<_>>(),
            "running": self.is_running(),
            "results": self.results().iter().map(|r| json!({ "host": r.id, "summary": r.summary(), "output": r.output })).collect::<Vec<_>>(),
        })
    }

    /// The bridge's `hosts-run` op: ticks `hosts`, sets the command and presses Run, as the controls would.
    pub fn bridge_run(&mut self, shared: &Shared, hosts: &[String], command: &str) {
        self.selected = hosts.iter().cloned().collect();
        command.clone_into(&mut self.command);
        self.start(shared);
    }
}

fn result_row(ui: &mut egui::Ui, chrome: &Chrome, result: &HostResult) {
    ui.horizontal(|ui| {
        let (mark, color, name) = match &result.outcome {
            RunOutcome::Running => ("", chrome.secondary, "Running"),
            RunOutcome::Succeeded => ("✓", chrome.accent, "Succeeded"),
            RunOutcome::Failed(_) => ("✗", chrome.danger, "Failed"),
            RunOutcome::NotReached(_) | RunOutcome::TimedOut => ("⚠", chrome.multiexec, "Not reached"),
            RunOutcome::Cancelled => ("■", chrome.secondary, "Stopped"),
        };
        if mark.is_empty() {
            ui.add(egui::Spinner::new().size(12.0));
        } else {
            ui.label(RichText::new(mark).family(crate::logins_ui::bold()).size(14.0).color(color)).on_hover_text(name);
        }
        ui.label(RichText::new(&result.label).family(crate::logins_ui::bold()).size(12.0).color(chrome.text));
        ui.label(RichText::new(result.summary()).size(11.0).color(chrome.secondary));
    });
    if !result.output.is_empty() {
        egui::Frame::new().fill(chrome.button_fill).corner_radius(4).inner_margin(6).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(result.output.trim_end()).monospace().size(11.0).color(chrome.text)).selectable(true));
        });
    }
}
