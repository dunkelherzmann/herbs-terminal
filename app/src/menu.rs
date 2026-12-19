//! Draws a menu model (commands.rs) as egui menus, with shortcuts at the right and hover hints.

use crate::commands::{Command, MenuItem, shortcut_text};

/// Draws `items` into an open menu; returns the command picked, if any.
pub fn show(ui: &mut egui::Ui, items: &[MenuItem]) -> Option<Command> {
    let mut picked = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    // Titles leave room for a check mark only in a menu that has one.
    let inset = if items.iter().any(|i| matches!(i, MenuItem::Item { checked: Some(_), .. })) { 18.0 } else { 10.0 };
    // At least the Mac's usual 205 points, and wider where a title and its shortcut need it (the system faces of
    // Linux and Windows are wider than the Mac's).
    ui.set_min_width(needed_width(ui, items, inset).max(205.0));
    ui.data_mut(|d| d.insert_temp(ui.scope_id().with("title-inset"), inset));
    for item in items {
        match item {
            MenuItem::Separator => {
                let width = if ui.layout().horizontal_justify() { ui.available_width() } else { ui.min_rect().width().max(205.0) };
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 11.0), egui::Sense::hover());
                let color = crate::theme::Chrome::of(ui.visuals().dark_mode).separator;
                ui.painter().hline(rect.x_range().shrink(10.0), rect.center().y, egui::Stroke::new(1.0, color));
            }
            MenuItem::Submenu { title, items } => {
                if let Some(command) = submenu(ui, title, items) {
                    picked = Some(command);
                    ui.close();
                }
            }
            MenuItem::Item { title, command, hint, enabled, checked } => {
                let response = row(ui, title, Trailing::Shortcut(shortcut_text(command)), *checked == Some(true), *enabled, false).on_hover_text(*hint);
                if response.hovered() {
                    // Pointing at another item closes an open submenu, as in a system menu.
                    ui.ctx().data_mut(|d| d.remove::<(egui::Id, u64)>(open_key(ui)));
                }
                if response.clicked() {
                    picked = Some(command.clone());
                    ui.close();
                }
            }
        }
    }
    picked
}

/// The width the widest row of `items` needs: the title from its inset, at least 24 points of room, then the
/// shortcut (or a submenu's chevron) and the 10-point margin.
fn needed_width(ui: &egui::Ui, items: &[MenuItem], inset: f32) -> f32 {
    let font = egui::FontId::proportional(13.0);
    let measure = |text: &str| ui.painter().layout_no_wrap(text.to_string(), font.clone(), egui::Color32::WHITE).size().x;
    items
        .iter()
        .map(|item| match item {
            MenuItem::Item { title, command, .. } => {
                let keys = shortcut_text(command);
                inset + measure(title) + if keys.is_empty() { 10.0 } else { 24.0 + measure(&keys) + 10.0 }
            }
            MenuItem::Submenu { title, .. } => inset + measure(title) + 24.0 + 20.0,
            MenuItem::Separator => 0.0,
        })
        .fold(0.0, f32::max)
}

enum Trailing {
    Shortcut(String),
    Chevron,
}

/// One menu row as the Mac draws it: 24 pt high, the title 10 pt in (a check mark before it when on), the shortcut
/// right-aligned in grey or a chevron for a submenu, and an accent-filled rounded highlight under the pointer (or
/// while its submenu is open).
fn row(ui: &mut egui::Ui, title: &str, trailing: Trailing, checked: bool, enabled: bool, open: bool) -> egui::Response {
    let chrome = crate::theme::Chrome::of(ui.visuals().dark_mode);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    // A menu's rows span its width (its layout is justified); elsewhere at least the menu's usual width.
    let width = if ui.layout().horizontal_justify() { ui.available_width() } else { ui.min_rect().width().max(205.0) };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 24.0), sense);
    let lit = enabled && (response.hovered() || open);
    if lit {
        ui.painter().rect_filled(rect, 5.0, chrome.accent);
    }
    let text = if lit {
        egui::Color32::WHITE
    } else if enabled {
        chrome.text
    } else {
        chrome.secondary.gamma_multiply(0.75)
    };
    let quiet = if lit {
        egui::Color32::WHITE
    } else if enabled {
        chrome.secondary
    } else {
        text
    };
    let font = egui::FontId::proportional(13.0);
    let painter = ui.painter();
    if checked {
        painter.text(egui::pos2(rect.left() + 9.0, rect.center().y), egui::Align2::CENTER_CENTER, "✓", egui::FontId::proportional(12.0), text);
    }
    let inset = ui.data(|d| d.get_temp::<f32>(ui.scope_id().with("title-inset"))).unwrap_or(10.0);
    painter.text(egui::pos2(rect.left() + inset, rect.center().y), egui::Align2::LEFT_CENTER, title, font.clone(), text);
    match trailing {
        Trailing::Shortcut(keys) if !keys.is_empty() => {
            painter.text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, keys, font, quiet);
        }
        Trailing::Chevron => {
            let c = egui::pos2(rect.right() - 13.0, rect.center().y);
            let stroke = egui::Stroke::new(1.5, text);
            painter.add(egui::Shape::line(vec![c + egui::vec2(-2.0, -4.5), c + egui::vec2(2.5, 0.0), c + egui::vec2(-2.0, 4.5)], stroke));
        }
        Trailing::Shortcut(_) => {}
    }
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::MenuItem, enabled, title);
        if checked {
            info.selected = Some(true);
        }
        info
    });
    response
}

/// Where a menu remembers which of its submenus is open.
fn open_key(ui: &egui::Ui) -> egui::Id {
    ui.scope_id().with("open-submenu")
}

/// How long the pointer rests on a submenu's row before the submenu opens. A click opens it at once.
pub const SUBMENU_DELAY: f64 = 1.0;

/// A submenu row: opens after the pointer rests on it for a second, or at once on a click, on whichever side of the
/// menu has more room. (egui's own submenus always try the right first and, when no side fits, as with a long
/// submenu in a short window, end up over the menu itself.)
fn submenu(ui: &mut egui::Ui, title: &str, items: &[MenuItem]) -> Option<Command> {
    let id = ui.scope_id().with(("submenu", title));
    let key = open_key(ui);
    // The open submenu and the frame it was last drawn in: a menu closed and opened again starts with none open.
    let frame = ui.ctx().cumulative_frame_nr();
    let open = ui.ctx().data(|d| d.get_temp::<(egui::Id, u64)>(key)).is_some_and(|(open, drawn)| open == id && drawn + 1 >= frame);
    let response = row(ui, title, Trailing::Chevron, false, true, open);
    // When the pointer came to rest on this row; pointing at it closes any other open submenu.
    let rest_key = id.with("pointed-since");
    let now = ui.input(|i| i.time);
    let rested = if response.hovered() && !open {
        ui.ctx().data_mut(|d| d.remove::<(egui::Id, u64)>(key));
        let since = ui.ctx().data_mut(|d| *d.get_temp_mut_or_insert_with(rest_key, || now));
        let waited = now - since;
        if waited < SUBMENU_DELAY {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(SUBMENU_DELAY - waited));
        }
        waited >= SUBMENU_DELAY
    } else {
        if !response.hovered() {
            ui.ctx().data_mut(|d| d.remove::<f64>(rest_key));
        }
        false
    };
    if !(open || rested || response.clicked()) {
        return None;
    }
    ui.ctx().data_mut(|d| d.insert_temp(key, (id, frame)));
    let screen = ui.ctx().content_rect();
    let room_left = response.rect.left() - screen.left();
    let room_right = screen.right() - response.rect.right();
    let side = if room_right >= 240.0 || room_right >= room_left { egui::RectAlign::RIGHT_START } else { egui::RectAlign::LEFT_START };
    egui::Popup::from_response(&response)
        .id(id)
        .kind(egui::PopupKind::Menu)
        // The same look as the menu it comes from: rows the menu's full width, framed only under the pointer.
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .open(true)
        .align(side)
        .align_alternatives(&[])
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .show(|ui| show_scrolling(ui, items))
        .and_then(|inner| inner.inner)
}

/// Draws `items` as `show` does, scrolling when the menu is taller than the window, as the Mac's menus do when they
/// are taller than the screen: a long menu in a small window would otherwise be cut off at the bottom.
pub fn show_scrolling(ui: &mut egui::Ui, items: &[MenuItem]) -> Option<Command> {
    // The menu's frame and a small gap at the top and bottom of the window stay inside it.
    let room = (ui.ctx().content_rect().height() - 40.0).max(120.0);
    let height: f32 = items.iter().map(|i| if matches!(i, MenuItem::Separator) { 11.0 } else { 24.0 }).sum();
    if height <= room {
        return show(ui, items);
    }
    // A fixed height: the window moves the menu up until it fits.
    scrolling(ui, room, |ui| show(ui, items))
}

/// Draws a menu's `contents` in at most `room` points of height. As on the Mac, an arrow at a cut edge shows that
/// more items are that way, and pointing at it scrolls the menu.
pub fn scrolling<R>(ui: &mut egui::Ui, room: f32, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let key = ui.scope_id().with("menu-scroll-to");
    let mut area = egui::ScrollArea::vertical()
        .min_scrolled_height(room)
        .max_height(room)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if let Some(offset) = ui.data_mut(|d| d.remove_temp::<f32>(key)) {
        area = area.vertical_scroll_offset(offset);
    }
    let out = area.show(ui, contents);
    let view = out.inner_rect;
    let offset = out.state.clamped_offset().y;
    let most = (out.content_size.y - view.height()).max(0.0);
    let pointer = ui.ctx().pointer_hover_pos();
    for (down, shown) in [(false, offset > 0.5), (true, offset < most - 0.5)] {
        if !shown {
            continue;
        }
        let band = if down {
            egui::Rect::from_min_max(egui::pos2(view.left(), view.bottom() - SCROLL_ARROW), view.max)
        } else {
            egui::Rect::from_min_max(view.min, egui::pos2(view.right(), view.top() + SCROLL_ARROW))
        };
        let painter = ui.painter().clone().with_layer_id(ui.layer_id());
        painter.rect_filled(band, 0.0, ui.visuals().window_fill);
        let c = band.center();
        // A small filled triangle pointing the way the hidden items are.
        let sign = if down { 1.0 } else { -1.0 };
        let color = ui.visuals().text_color();
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(c.x - 5.0, c.y - 2.5 * sign), egui::pos2(c.x + 5.0, c.y - 2.5 * sign), egui::pos2(c.x, c.y + 3.0 * sign)],
            color,
            egui::Stroke::NONE,
        ));
        if pointer.is_some_and(|p| band.contains(p)) {
            let step = if down { 6.0 } else { -6.0 };
            ui.data_mut(|d| d.insert_temp(key, (offset + step).clamp(0.0, most)));
            ui.ctx().request_repaint();
        }
    }
    out.inner
}

/// The height of the arrow band at a scrolling menu's cut edge.
const SCROLL_ARROW: f32 = 18.0;

/// Every item's title path, for the test bridge (`menus`): "Shell ▸ Split Vertically".
pub fn flatten(items: &[MenuItem], prefix: &str, out: &mut Vec<serde_json::Value>) {
    for item in items {
        match item {
            MenuItem::Separator => {}
            MenuItem::Submenu { title, items } => flatten(items, &format!("{prefix}{title} ▸ "), out),
            MenuItem::Item { title, command, enabled, checked, .. } => out.push(serde_json::json!({
                "path": format!("{prefix}{title}"),
                "title": title,
                "shortcut": shortcut_text(command),
                "enabled": enabled,
                "checked": checked,
            })),
        }
    }
}

/// Finds an item by its title path ("Shell ▸ Split Vertically", or just a unique title).
pub fn find(items: &[MenuItem], path: &str) -> Option<Command> {
    let parts: Vec<&str> = path.split('▸').map(str::trim).collect();
    fn walk(items: &[MenuItem], parts: &[&str]) -> Option<Command> {
        for item in items {
            match item {
                MenuItem::Item { title, command, enabled, .. } if parts.len() == 1 && title_matches(title, parts[0]) => {
                    return enabled.then(|| command.clone());
                }
                MenuItem::Submenu { title, items } if parts.len() > 1 && title_matches(title, parts[0]) => {
                    if let Some(c) = walk(items, &parts[1..]) {
                        return Some(c);
                    }
                }
                MenuItem::Submenu { items, .. } if parts.len() == 1 => {
                    if let Some(c) = walk(items, parts) {
                        return Some(c);
                    }
                }
                _ => {}
            }
        }
        None
    }
    walk(items, &parts)
}

fn title_matches(title: &str, wanted: &str) -> bool {
    let clean = |s: &str| s.trim_end_matches('…').trim_end_matches("...").trim().to_lowercase();
    clean(title) == clean(wanted)
}
