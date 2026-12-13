//! Get Info (spec §5): name, location, kind, size, date modified and the `ls -l` permissions of one or more items;
//! read/write/execute for owner, group and others, the special bits, an octal field in step with them, owner and group
//! (by name or number), Hidden and Locked (this Mac only) and Apply to enclosed items. Apply changes only what was
//! edited, on every item; Revert reloads. Shown as a window of its own, 420 × 485 with its title bar.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use egui::{Key, Rect, Vec2, pos2, vec2};
use ht_core::permissions::{self, FileInfo, FileInfoChange, InfoEditor, SETGID, SETUID, STICKY};
use ht_core::sftp::{self, SftpClient};

use crate::explorer::{Channel, format_size};
use crate::theme::Chrome;
use crate::window::Shared;

/// Which items Get Info describes, and how it reaches them.
pub enum InfoSource {
    /// Items on this computer, changed with this account's access.
    Local { paths: Vec<PathBuf> },
    /// Items in `folder` reached over SFTP: on a host, or as root in Administrator mode. `local_accounts` looks owner
    /// and group names up on this computer (Administrator mode here) rather than on the host.
    Remote { channel: Channel, folder: String, names: Vec<String>, local_accounts: bool },
}

/// Owner and group names a host's folder listing gave, with their numbers.
#[derive(Default, Clone)]
struct Accounts {
    users: HashMap<String, u32>,
    groups: HashMap<String, u32>,
}

enum Done {
    Loaded(Result<(Vec<FileInfo>, Accounts), String>),
    Applied(Result<(), String>),
}

pub struct InfoWindow {
    pub viewport: egui::ViewportId,
    source: InfoSource,
    editor: InfoEditor,
    accounts: Accounts,
    octal: String,
    loading: bool,
    applying: bool,
    error: Option<String>,
    /// Why the last Apply failed, shown again once the reload after it finishes.
    apply_failure: Option<String>,
    /// "Changes applied." once Apply has worked.
    notice: Option<String>,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    jobs: usize,
    title: String,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "27 Nov 2026 at 3:55", in this computer's time zone.
pub fn format_date(time: SystemTime) -> String {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    let (year, month, day, hour, minute) = local_parts(seconds);
    format!("{day} {} {year} at {hour}:{minute:02}", MONTHS[(month as usize).clamp(1, 12) - 1])
}

#[cfg(unix)]
fn local_parts(seconds: i64) -> (i64, i64, i64, i64, i64) {
    let time = seconds as libc::time_t;
    // SAFETY: `tm` is plain data that localtime_r fills in; both pointers are valid for the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let ok = unsafe { !libc::localtime_r(&time, &mut tm).is_null() };
    if !ok {
        return utc_parts(seconds);
    }
    (i64::from(tm.tm_year) + 1900, i64::from(tm.tm_mon) + 1, i64::from(tm.tm_mday), i64::from(tm.tm_hour), i64::from(tm.tm_min))
}

#[cfg(windows)]
fn local_parts(seconds: i64) -> (i64, i64, i64, i64, i64) {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // Windows counts tenths of a microsecond from 1601.
    let ticks = (seconds + 11_644_473_600).max(0) as u64 * 10_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    // SAFETY: both structures are plain data the calls fill in; null means this computer's time zone.
    unsafe {
        let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = (std::mem::zeroed(), std::mem::zeroed());
        if FileTimeToSystemTime(&file, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return utc_parts(seconds);
        }
        (i64::from(local.wYear), i64::from(local.wMonth), i64::from(local.wDay), i64::from(local.wHour), i64::from(local.wMinute))
    }
}

#[cfg(not(any(unix, windows)))]
fn local_parts(seconds: i64) -> (i64, i64, i64, i64, i64) {
    utc_parts(seconds)
}

/// Civil date from days since 1970 (Howard Hinnant's algorithm).
fn utc_parts(seconds: i64) -> (i64, i64, i64, i64, i64) {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, rest / 3600, rest % 3600 / 60)
}

/// "1,234"
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The bits of the permissions grid, with their checkbox names.
const GRID: [(&str, [u32; 3]); 3] = [("Owner", [0o400, 0o200, 0o100]), ("Group", [0o040, 0o020, 0o010]), ("Others", [0o004, 0o002, 0o001])];
const COLUMNS: [&str; 3] = ["Read", "Write", "Execute"];
const SPECIAL: [(&str, u32, &str); 3] = [
    ("Set user ID", SETUID, "Set user ID (setuid)\nA program runs with its owner's rights."),
    ("Set group ID", SETGID, "Set group ID (setgid)\nA program runs with its group's rights; in a folder, new items get its group."),
    ("Sticky", STICKY, "Sticky\nIn a shared folder, only an item's owner can rename or delete it."),
];

impl InfoWindow {
    /// Get Info for these items; it reads them straight away (on a thread for a host).
    pub fn open(source: InfoSource) -> InfoWindow {
        let (tx, rx) = mpsc::channel();
        let title = match &source {
            InfoSource::Local { paths } if paths.len() == 1 => format!("{} Info", ht_core::fileops::display_name(&paths[0])),
            InfoSource::Local { paths } => format!("Info for {} items", paths.len()),
            InfoSource::Remote { names, .. } if names.len() == 1 => format!("{} Info", names[0]),
            InfoSource::Remote { names, .. } => format!("Info for {} items", names.len()),
        };
        let mut window = InfoWindow {
            viewport: egui::ViewportId::from_hash_of(("get-info", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))),
            source,
            editor: InfoEditor::default(),
            accounts: Accounts::default(),
            octal: String::new(),
            loading: false,
            applying: false,
            error: None,
            apply_failure: None,
            notice: None,
            tx,
            rx,
            jobs: 0,
            title,
        };
        window.load();
        window
    }

    pub fn title(&self) -> String {
        self.title.clone()
    }

    /// The window's inner size: without the Hidden and Locked row (anything but this Mac) it is that much shorter,
    /// and where the app draws its own title band, that much taller.
    pub fn size(&self) -> [f32; 2] {
        [420.0, if self.mac_flags() { 453.0 } else { 421.0 } + crate::titlebar::band_allowance()]
    }

    fn mac_flags(&self) -> bool {
        cfg!(target_os = "macos") && matches!(self.source, InfoSource::Local { .. })
    }

    fn spawn(&mut self, work: impl FnOnce() -> Done + Send + 'static) {
        self.jobs += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    fn load(&mut self) {
        self.loading = true;
        match &self.source {
            InfoSource::Local { paths } => {
                // A few stat calls on this computer: quick enough to do in place.
                let result = permissions::load_infos(paths).map(|infos| (infos, Accounts::default())).map_err(|e| e.0);
                self.loaded(result);
            }
            InfoSource::Remote { channel, folder, names, .. } => {
                let (channel, folder, names) = (channel.clone(), folder.clone(), names.clone());
                self.spawn(move || Done::Loaded(channel.with(|c| load_remote(c, &folder, &names)).map_err(|e| e.to_string())));
            }
        }
    }

    fn loaded(&mut self, result: Result<(Vec<FileInfo>, Accounts), String>) {
        self.loading = false;
        match result {
            Ok((items, accounts)) => {
                let recursive = self.editor.recursive;
                self.editor = InfoEditor::new(items, self.mac_flags());
                self.editor.recursive = recursive;
                self.octal = self.editor.octal();
                self.accounts = accounts;
                self.error = self.apply_failure.take();
            }
            Err(message) => self.error = Some(message),
        }
    }

    fn poll(&mut self) {
        while let Ok(done) = self.rx.try_recv() {
            self.jobs = self.jobs.saturating_sub(1);
            self.handle(done);
        }
    }

    fn handle(&mut self, done: Done) {
        match done {
            Done::Loaded(result) => self.loaded(result),
            Done::Applied(result) => {
                self.applying = false;
                match result {
                    Ok(()) => {
                        self.notice = Some("Changes applied.".into());
                        self.error = None;
                    }
                    Err(message) => {
                        self.notice = None;
                        self.error = Some(message);
                    }
                }
                // Reloading shows what's on disk now; the reason Apply failed stays in view.
                self.apply_failure = self.error.clone();
                self.load();
                if self.apply_failure.is_some() && self.error.is_none() {
                    self.error = self.apply_failure.clone();
                }
            }
        }
    }

    /// Waits (up to a minute) for loading and applying to finish. For tests and the bridge.
    pub fn wait_idle(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while self.jobs > 0 && std::time::Instant::now() < deadline {
            if let Ok(done) = self.rx.recv_timeout(Duration::from_millis(50)) {
                self.jobs = self.jobs.saturating_sub(1);
                self.handle(done);
            }
        }
    }

    /// What the test bridge reads off Get Info.
    pub fn bridge_state(&mut self) -> serde_json::Value {
        self.poll();
        let items = &self.editor.items;
        let first = items.first();
        serde_json::json!({
            "open": true,
            "title": self.title,
            "names": items.iter().map(|i| i.name.clone()).collect::<Vec<_>>(),
            "folders": items.iter().filter(|i| i.is_folder).map(|i| i.name.clone()).collect::<Vec<_>>(),
            "location": first.map(|i| i.location.clone()).unwrap_or_default(),
            "size": first.and_then(|i| i.size),
            "modified": first.is_some_and(|i| i.modified.is_some()),
            "octal": self.octal,
            "symbolic": self.editor.symbolic(),
            "owner": self.editor.owner,
            "group": self.editor.group,
            "recursive": self.editor.recursive,
            "hasFolders": self.editor.has_folders(),
            "macFlags": self.editor.has_mac_flags,
            "hidden": self.editor.hidden,
            "locked": self.editor.locked,
            "busy": self.loading || self.applying || self.jobs > 0,
            "error": self.error.clone().unwrap_or_default(),
            "notice": self.notice.clone().unwrap_or_default(),
            "changed": !self.editor.change().is_empty(),
        })
    }

    /// The test bridge's edits, as a person would make them: octal, toggle (bits), owner, group, recursive, hidden,
    /// locked; then Apply or Revert.
    pub fn bridge(&mut self, request: &serde_json::Value) {
        if let Some(octal) = request["octal"].as_str() {
            self.set_field("Octal", octal);
        }
        for bit in request["toggle"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_u64) {
            self.editor.toggle(bit as u32);
            self.octal = self.editor.octal();
        }
        if let Some(owner) = request["owner"].as_str() {
            self.editor.owner = owner.to_string();
        }
        if let Some(group) = request["group"].as_str() {
            self.editor.group = group.to_string();
        }
        if let Some(on) = request["recursive"].as_bool() {
            self.editor.recursive = on;
        }
        if let Some(on) = request["hidden"].as_bool() {
            self.editor.hidden = on;
        }
        if let Some(on) = request["locked"].as_bool() {
            self.editor.locked = on;
        }
        match request["action"].as_str() {
            Some("apply") => self.apply(),
            Some("revert") => self.revert(),
            _ => {}
        }
    }

    /// The last error, if any.
    pub fn error(&self) -> Option<String> {
        self.error.clone()
    }

    // MARK: Test hooks and commands

    /// Changes a field as typing or clicking would: "Owner", "Group" and "Octal" take text; checkboxes ("Owner Read",
    /// "Others Execute", "Set user ID", "Sticky", "Hidden", "Locked", "Apply to enclosed items") take "on" or "off".
    /// Returns false for an unknown label.
    pub fn set_field(&mut self, label: &str, value: &str) -> bool {
        let on = matches!(value, "on" | "true" | "1" | "yes");
        match label {
            "Owner" => self.editor.owner = value.to_string(),
            "Group" => self.editor.group = value.to_string(),
            "Octal" => {
                self.octal = value.to_string();
                self.editor.set_octal(value);
            }
            "Hidden" => self.editor.hidden = on,
            "Locked" => self.editor.locked = on,
            "Apply to enclosed items" => self.editor.recursive = on,
            _ => {
                let bit = GRID
                    .iter()
                    .flat_map(|(row, bits)| COLUMNS.iter().zip(bits).map(move |(column, bit)| (format!("{row} {column}"), *bit)))
                    .chain(GRID.iter().map(|(row, bits)| (format!("{row} Open"), bits[2])))
                    .chain(SPECIAL.iter().map(|(name, bit, _)| (name.to_string(), *bit)))
                    .find(|(name, _)| name == label)
                    .map(|(_, bit)| bit);
                let Some(bit) = bit else { return false };
                if (self.editor.mode & bit != 0) != on {
                    self.editor.toggle(bit);
                }
                self.octal = self.editor.octal();
            }
        }
        true
    }

    /// Every field and its value: the information rows, the text fields and the checkboxes ("on" or "off").
    pub fn fields(&self) -> Vec<(String, String)> {
        let mut out = self.info_rows();
        out.push(("Owner".into(), self.editor.owner.clone()));
        out.push(("Group".into(), self.editor.group.clone()));
        out.push(("Octal".into(), self.octal.clone()));
        let flag = |on: bool| if on { "on".to_string() } else { "off".to_string() };
        for (row, bits) in GRID {
            for (column, bit) in COLUMNS.iter().zip(bits) {
                out.push((format!("{row} {column}"), flag(self.editor.mode & bit != 0)));
            }
        }
        for (name, bit, _) in SPECIAL {
            out.push((name.into(), flag(self.editor.mode & bit != 0)));
        }
        if self.editor.has_mac_flags {
            out.push(("Hidden".into(), flag(self.editor.hidden)));
            out.push(("Locked".into(), flag(self.editor.locked)));
        }
        if self.editor.has_folders() {
            out.push(("Apply to enclosed items".into(), flag(self.editor.recursive)));
        }
        out
    }

    /// Makes the edited changes (only those) on every item, then reloads.
    pub fn apply(&mut self) {
        let change = self.editor.change();
        if change.is_empty() || self.applying {
            return;
        }
        self.applying = true;
        self.error = None;
        match &self.source {
            InfoSource::Local { paths } => {
                let paths = paths.clone();
                self.spawn(move || Done::Applied(permissions::apply_change(&change, &paths).map_err(|e| e.0)));
            }
            InfoSource::Remote { channel, folder, names, local_accounts } => {
                let (channel, folder, names, local, accounts) = (channel.clone(), folder.clone(), names.clone(), *local_accounts, self.accounts.clone());
                self.spawn(move || Done::Applied(apply_remote(&channel, &change, &folder, &names, local, &accounts)));
            }
        }
    }

    /// Back to the values on disk.
    pub fn revert(&mut self) {
        self.load();
    }

    fn info_rows(&self) -> Vec<(String, String)> {
        let items = &self.editor.items;
        let Some(first) = items.first() else { return Vec::new() };
        let mut rows = Vec::new();
        if items.len() == 1 {
            rows.push(("Name".into(), first.name.clone()));
        } else {
            rows.push(("Name".into(), format!("{} items", items.len())));
        }
        rows.push(("Where".into(), first.location.clone()));
        rows.push(("Kind".into(), first.kind().into()));
        if let Some(size) = first.size {
            rows.push(("Size".into(), format!("{} ({} bytes)", format_size(size), grouped(size))));
        }
        if let Some(modified) = first.modified {
            rows.push(("Modified".into(), format_date(modified)));
        }
        rows.push(("Permissions".into(), first.permissions_text()));
        rows
    }

    // MARK: Drawing

    /// Shows the window; false once it has been closed.
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared, chrome: &Chrome) -> bool {
        let _ = shared;
        self.poll();
        if self.jobs > 0 {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(self.title.clone())
            .with_inner_size(self.size())
            .with_resizable(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_decorations(!crate::titlebar::OWN_FRAME);
        let chrome = *chrome;
        ctx.show_viewport_immediate(self.viewport, builder, |ui, _class| {
            crate::theme::follow_scheme(ui.ctx());
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                return false;
            }
            if ui.ctx().input(|i| i.key_pressed(Key::W) && i.modifiers.command) {
                return false;
            }
            self.window(ui, &chrome);
            true
        })
    }

    /// The whole window: on Linux its title band and outline, and the contents below. Tests call it too.
    pub fn window(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let title = self.title.clone();
        let rest = crate::titlebar::title_band(ui, Some(&title), false, chrome);
        let mut below = ui.new_child(egui::UiBuilder::new().max_rect(rest));
        self.contents(&mut below, chrome);
        crate::titlebar::frame_edges(ui.ctx(), ui.ctx().viewport_id(), false, chrome);
    }

    /// The window's contents, drawn in `ui`.
    pub fn contents(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        self.poll();
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, chrome.panel);
        let inner = Rect::from_min_max(rect.min + vec2(20.0, 18.0), rect.max - vec2(20.0, 20.0));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
        let ui = &mut ui;
        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
        if self.editor.items.is_empty() {
            if let Some(error) = &self.error {
                ui.label(error.as_str());
            } else {
                ui.add(egui::Spinner::new());
            }
            return;
        }
        if self.editor.items.len() > 1 {
            ui.label(egui::RichText::new(format!("{} items: changes apply to each of them.", self.editor.items.len())).size(12.0));
            ui.add_space(6.0);
        }
        let width = inner.width();
        for (label, value) in self.info_rows() {
            // Rows every 19 points: label and value painted in fixed columns, the value 100.5 points from the edge.
            let (row, _) = ui.allocate_exact_size(vec2(width, 19.0), egui::Sense::hover());
            ui.painter().text(row.left_center(), egui::Align2::LEFT_CENTER, &label, egui::FontId::proportional(13.0), chrome.secondary);
            let shown = elide_to_width(ui, &value, width - 80.5);
            let value_rect = Rect::from_min_max(pos2(row.left() + 80.5, row.top()), row.max);
            ui.painter().text(value_rect.left_center(), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.0), chrome.text);
            let hover = ui.interact(value_rect, egui::Id::unique(("info-row", label.clone())), egui::Sense::hover());
            hover.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, value.as_str()));
            hover.on_hover_text(value.as_str());
        }
        ui.add_space(12.0);
        let y = ui.cursor().min.y;
        ui.painter().line_segment([pos2(inner.left(), y + 0.5), pos2(inner.right(), y + 0.5)], egui::Stroke::new(1.0, chrome.separator));
        ui.add_space(11.5);
        let editable = !self.applying;
        for (label, hint) in [
            ("Owner", "Owner\nThe account that owns it (chown), by name or number. Giving it to someone else needs Administrator mode."),
            ("Group", "Group\nThe group whose members get the Group permissions (chgrp), by name or number."),
        ] {
            ui.horizontal(|ui| {
                ui.set_height(32.0);
                fixed_label(ui, label, 44.0, chrome.secondary);
                let text = if label == "Owner" { &mut self.editor.owner } else { &mut self.editor.group };
                let field = ui.add_enabled(editable, egui::TextEdit::singleline(text).desired_width(width - 52.0).min_size(vec2(0.0, 24.0)).margin(vec2(6.0, 4.0)));
                field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, label));
                field.on_hover_text(hint);
            });
        }
        ui.add_space(8.0);
        // The grid: columns centred at 71, 114 and 165 points from the left edge.
        let left = inner.left();
        let centers = [71.0, 114.0, 165.0];
        let execute = self.editor.execute_label();
        let header_top = ui.cursor().min.y;
        let (_, _) = ui.allocate_exact_size(vec2(width, 18.0), egui::Sense::hover());
        for (center, title) in centers.iter().zip(["Read", "Write", execute]) {
            ui.painter().text(pos2(left + center, header_top + 9.0), egui::Align2::CENTER_CENTER, title, egui::FontId::proportional(11.0), chrome.secondary);
        }
        for (row, bits) in GRID {
            let top = ui.cursor().min.y;
            let (_, _) = ui.allocate_exact_size(vec2(width, 22.0), egui::Sense::hover());
            ui.painter().text(pos2(left, top + 11.0), egui::Align2::LEFT_CENTER, row, egui::FontId::proportional(13.0), chrome.secondary);
            for ((center, column), bit) in centers.iter().zip(["Read", "Write", execute]).zip(bits) {
                let mut on = self.editor.mode & bit != 0;
                let cell = Rect::from_center_size(pos2(left + center, top + 11.0), Vec2::splat(18.0));
                // A child Ui, so the box doesn't move the row's cursor (rows stay 22 points apart).
                let response = ui.new_child(egui::UiBuilder::new().max_rect(cell)).add(crate::widgets::Check::without_text(&mut on));
                let name = format!("{row} {column}");
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, editable, on, &name));
                if response.on_hover_text(bit_hint(row, column)).changed() && editable {
                    self.editor.toggle(bit);
                    self.octal = self.editor.octal();
                }
            }
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.set_height(22.0);
            ui.spacing_mut().item_spacing.x = 10.0;
            for (name, bit, hint) in SPECIAL {
                let mut on = self.editor.mode & bit != 0;
                if ui.add_enabled(editable, crate::widgets::Check::new(&mut on, egui::RichText::new(name).size(11.0))).on_hover_text(hint).changed() {
                    self.editor.toggle(bit);
                    self.octal = self.editor.octal();
                }
            }
        });
        ui.add_space(1.0);
        ui.horizontal(|ui| {
            ui.set_height(32.0);
            fixed_label(ui, "Octal", 32.0, chrome.secondary);
            let field = ui.add_enabled(editable, egui::TextEdit::singleline(&mut self.octal).desired_width(71.0).min_size(vec2(0.0, 24.0)).margin(vec2(6.0, 4.0)));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Octal"));
            let field = field.on_hover_text("Octal\nThe same permissions as chmod takes them, e.g. 644 or 755.");
            if field.changed() {
                self.editor.set_octal(&self.octal);
            }
            if field.lost_focus() {
                self.octal = self.editor.octal();
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new(self.editor.symbolic()).monospace().size(13.0).color(chrome.secondary)).on_hover_text("The permissions as ls -l shows them.");
        });
        if self.editor.has_mac_flags {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.set_height(26.0);
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.add_enabled(editable, crate::widgets::Check::new(&mut self.editor.hidden, "Hidden")).on_hover_text("Hidden\nHide it in Finder and in the explorer unless hidden files are shown.");
                ui.add_enabled(editable, crate::widgets::Check::new(&mut self.editor.locked, "Locked"))
                    .on_hover_text("Locked\nPrevent changes, renaming and deletion until it's unlocked (the user-immutable flag).");
            });
        }
        if self.editor.has_folders() {
            ui.add_space(6.0);
            ui.add_enabled(editable, crate::widgets::Check::new(&mut self.editor.recursive, "Apply to enclosed items"))
                .on_hover_text("Apply to enclosed items\nAlso change everything inside the folder. Folders inside stay openable; links are left alone.");
        }
        if let Some(error) = &self.error {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(error.as_str()).color(chrome.danger).size(12.0));
        } else if let Some(notice) = &self.notice {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(notice.as_str()).color(chrome.secondary).size(12.0));
        }
        let changed = !self.editor.change().is_empty();
        let buttons = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 24.0), inner.max);
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(buttons).layout(egui::Layout::right_to_left(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = 8.0;
        let enter = row.input(|i| i.key_pressed(Key::Enter)) && !row.ctx().egui_wants_keyboard_input();
        let apply = row.add_enabled(changed && editable, egui::Button::new("Apply").min_size(vec2(59.0, 24.0))).on_hover_text(crate::commands::keys("Apply (Return)\nMake these changes."));
        if apply.clicked() || (enter && changed && editable) {
            self.apply();
        }
        if self.applying {
            row.add(egui::Spinner::new().size(14.0));
        }
        if row.add_enabled(changed && editable, egui::Button::new("Revert").min_size(vec2(63.0, 24.0))).on_hover_text("Revert\nGo back to the values on disk.").clicked() {
            self.revert();
        }
    }
}

fn fixed_label(ui: &mut egui::Ui, text: &str, width: f32, color: egui::Color32) {
    ui.allocate_ui_with_layout(vec2(width, ui.available_height()), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.label(egui::RichText::new(text).size(13.0).color(color));
    });
}

fn bit_hint(row: &str, column: &str) -> String {
    let who = match row {
        "Owner" => "the owner",
        "Group" => "members of the group",
        _ => "everyone else",
    };
    let what = match column {
        "Read" => "read it",
        "Write" => "change it",
        "Open" => "open the folder",
        _ => "run it as a program",
    };
    format!("{row} {column}\nLets {who} {what}.")
}

/// Shortens `text` in the middle until it fits `width` points in the body font: "/private/var/fol…/herbs-parity".
fn elide_to_width(ui: &egui::Ui, text: &str, width: f32) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let fits = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE).size().x) <= width;
    if fits(text) {
        return text.to_string();
    }
    let (mut low, mut high) = (8, text.chars().count());
    while low < high {
        let mid = (low + high).div_ceil(2);
        if fits(&elide_middle(text, mid)) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    elide_middle(text, low)
}

/// Shortens long text in the middle to `max` characters.
fn elide_middle(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max || max < 8 {
        return text.to_string();
    }
    let keep = max - 1;
    let head: String = text.chars().take(keep / 2).collect();
    let tail: String = text.chars().skip(count - (keep - keep / 2)).collect();
    format!("{head}…{tail}")
}

fn load_remote(client: &mut SftpClient, folder: &str, names: &[String]) -> sftp::Result<(Vec<FileInfo>, Accounts)> {
    // A listing carries owner and group names; stat alone only has the numbers.
    let listed: HashMap<String, sftp::Attrs> = match client.list(folder) {
        Ok(entries) => entries.into_iter().map(|e| (e.name, e.attrs)).collect(),
        Err(e) if e.channel_is_fine() => HashMap::new(),
        Err(e) => return Err(e),
    };
    let mut accounts = Accounts::default();
    for attrs in listed.values() {
        if let (Some(name), Some(uid)) = (&attrs.owner, attrs.uid) {
            accounts.users.insert(name.clone(), uid);
        }
        if let (Some(name), Some(gid)) = (&attrs.group, attrs.gid) {
            accounts.groups.insert(name.clone(), gid);
        }
    }
    let mut infos = Vec::new();
    for name in names {
        let path = sftp::remote_join(folder, name);
        let own = client.lstat(&path)?;
        let attrs = if own.is_link() { client.stat(&path, true).unwrap_or_else(|_| own.clone()) } else { own.clone() };
        let entry = listed.get(name);
        infos.push(FileInfo {
            name: name.clone(),
            location: folder.to_string(),
            is_folder: attrs.is_dir(),
            is_link: own.is_link(),
            size: attrs.size,
            modified: attrs.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(u64::from(t))),
            mode: attrs.mode.unwrap_or(0) & 0o7777,
            owner: entry.and_then(|e| e.owner.clone()).or_else(|| attrs.uid.map(|u| u.to_string())).unwrap_or_default(),
            group: entry.and_then(|e| e.group.clone()).or_else(|| attrs.gid.map(|g| g.to_string())).unwrap_or_default(),
            hidden: None,
            locked: None,
        });
    }
    Ok((infos, accounts))
}

fn account(name: Option<&str>, group: bool, local: bool, accounts: &Accounts) -> Result<Option<u32>, String> {
    let Some(name) = name else { return Ok(None) };
    if let Ok(id) = name.parse::<u32>() {
        return Ok(Some(id));
    }
    if local {
        let found = if group { permissions::local_group(name) } else { permissions::local_user(name) };
        return found.map(Some).map_err(|e| e.0);
    }
    let table = if group { &accounts.groups } else { &accounts.users };
    table.get(name).copied().map(Some).ok_or_else(|| {
        let what = if group { "group" } else { "user" };
        format!("No {what} named “{name}” owns anything in this folder on the host, so its number isn't known here. Enter the {what}'s number instead.")
    })
}

fn apply_remote(channel: &Channel, change: &FileInfoChange, folder: &str, names: &[String], local: bool, accounts: &Accounts) -> Result<(), String> {
    let uid = account(change.owner.as_deref(), false, local, accounts)?;
    let gid = account(change.group.as_deref(), true, local, accounts)?;
    channel
        .with(|c| {
            for name in names {
                apply_one(c, change, uid, gid, &sftp::remote_join(folder, name), true)?;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())
}

fn apply_one(client: &mut SftpClient, change: &FileInfoChange, uid: Option<u32>, gid: Option<u32>, path: &str, top: bool) -> sftp::Result<()> {
    let own = client.lstat(path)?;
    // Inside a folder, links are skipped: SFTP would change whatever they point at.
    if !top && own.is_link() {
        return Ok(());
    }
    let attrs = if own.is_link() { client.stat(path, true)? } else { own.clone() };
    let name = sftp::file_name(path).to_string();
    if let Some(mode) = change.mode {
        let mode = if attrs.is_dir() && !top { permissions::folder_mode(mode) } else { mode };
        client.chmod(path, mode & 0o7777)?;
    }
    if uid.is_some() || gid.is_some() {
        let (Some(new_uid), Some(new_gid)) = (uid.or(attrs.uid), gid.or(attrs.gid)) else {
            return Err(sftp::Error::other(format!("The server didn't report who owns “{name}”.")));
        };
        client.chown(path, new_uid, new_gid).map_err(|e| {
            if e.status_code() == Some(sftp::FX_PERMISSION_DENIED) || e.status_code() == Some(sftp::FX_FAILURE) {
                sftp::Error::other(format!("Only root can give “{name}” to another owner. Turn on Administrator mode (the lock) and try again."))
            } else {
                e
            }
        })?;
    }
    if change.recursive && attrs.is_dir() && !own.is_link() {
        for entry in client.list(path)? {
            apply_one(client, change, uid, gid, &sftp::remote_join(path, &entry.name), false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_numbers_read_as_on_the_mac() {
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0));
        assert_eq!(utc_parts(1_795_017_300), (2026, 11, 18, 15, 55));
        assert_eq!(grouped(41), "41");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(elide_middle("abcdefghijklmnop", 9), "abcd…mnop");
    }
}
