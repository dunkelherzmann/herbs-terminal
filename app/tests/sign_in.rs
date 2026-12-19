//! The explorer's Sign in bar: where the explorer can't share the tab's login (Windows) and the user's key isn't let
//! in, it asks for the password before showing the host's files.

mod common;

use common::{picture, shared_in, style, temp_dir};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::explorer::Explorer;
use herbs_terminal::theme::Chrome;
use herbs_terminal::window::Shared;

struct State {
    shared: Shared,
    explorer: Explorer,
    dark: bool,
}

fn harness(dark: bool) -> Harness<'static, State> {
    let dir = temp_dir(if dark { "sign-in-dark" } else { "sign-in-light" });
    // An empty home: the tab's login was typed and the explorer hasn't logged in yet. Nothing connects until Sign In.
    let explorer = Explorer::new_remote(ht_core::ssh::Endpoint::new("192.0.2.10", 22, "herbs-test"), String::new(), String::new());
    let state = State { shared: shared_in(&dir), explorer, dark };
    let mut harness = Harness::builder()
        .with_size([826.0, 487.0])
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .renderer(common::gpu())
        .build_ui_state(
            |ui, state: &mut State| {
                let full = ui.ctx().content_rect();
                let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(full));
                ui.set_clip_rect(full);
                style(ui.ctx(), state.dark);
                let chrome = Chrome::of(state.dark);
                let _ = state.explorer.ui(ui, &mut state.shared, &chrome);
            },
            state,
        );
    harness.run();
    harness
}

/// Saves NAME.png and NAME.controls.json beside it: every named control's place in points, so spacing can be
/// measured (as the explorer's own pictures do).
fn shot(harness: &mut Harness<'static, State>, name: &str) {
    picture(harness, name);
    fn walk(node: egui_kittest::kittest::AccessKitNode<'_>, ppp: f64, out: &mut Vec<serde_json::Value>) {
        let label = node.label().filter(|l| !l.is_empty()).or_else(|| node.value()).unwrap_or_default();
        if let (false, Some(r)) = (label.is_empty(), node.bounding_box()) {
            let rect = [r.x0 / ppp, r.y0 / ppp, (r.x1 - r.x0) / ppp, (r.y1 - r.y0) / ppp];
            out.push(serde_json::json!({"role": format!("{:?}", node.role()), "label": label, "rect": rect}));
        }
        for child in node.children() {
            walk(child, ppp, out);
        }
    }
    let mut controls = Vec::new();
    let ppp = harness.ctx.pixels_per_point() as f64;
    walk(egui_kittest::kittest::NodeT::accesskit_node(&harness.root()), ppp, &mut controls);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pictures");
    let json = serde_json::json!({"controls": controls});
    std::fs::write(dir.join(name.replace(".png", ".controls.json")), serde_json::to_string_pretty(&json).unwrap()).unwrap();
}

/// The colours drawn for the Password field at `field`: its fill (inside, right of the hint), the window's (the empty
/// file area under the bar) and the hint's ink (the pixel farthest from the fill in the field's left half).
#[derive(Debug, Clone, Copy)]
struct Colours {
    fill: [u8; 3],
    window: [u8; 3],
    hint: [u8; 3],
}

fn colours(harness: &mut Harness<'static, State>, field: egui::Rect) -> Colours {
    let image = harness.render().expect("drawing off screen");
    let ppp = harness.ctx.pixels_per_point();
    let at = |x: f32, y: f32| {
        let p = image.get_pixel((x * ppp) as u32, (y * ppp) as u32).0;
        [p[0], p[1], p[2]]
    };
    let fill = at(field.right() - 10.0, field.center().y);
    let window = at(field.center().x, field.bottom() + 60.0);
    let mut hint = fill;
    let (mut x, inner) = (field.left() + 3.0, field.shrink2(egui::vec2(3.0, 4.0)));
    while x < field.center().x {
        let mut y = inner.top();
        while y < inner.bottom() {
            let ink = at(x, y);
            if contrast(ink, fill) > contrast(hint, fill) {
                hint = ink;
            }
            y += 0.5;
        }
        x += 0.5;
    }
    Colours { fill, window, hint }
}

/// WCAG's contrast ratio of two sRGB colours.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let luminance = |c: [u8; 3]| {
        let lin = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    };
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[test]
fn a_typed_login_asks_for_the_password_before_showing_files() {
    for dark in [false, true] {
        let mut harness = harness(dark);
        // Sign In lines up with the field beside it.
        let (button, field) = (harness.get_by_label("Sign In").rect(), harness.get_by_label("Password").rect());
        assert_eq!((button.top(), button.bottom()), (field.top(), field.bottom()), "Sign In lines up with the field");
        let (heading, responses, fields) = harness.state().explorer.bridge_dialog().expect("the Sign in bar is a question");
        assert_eq!((heading.as_str(), responses, fields), ("Sign in to herbs-test@192.0.2.10", vec!["Sign In".to_string()], 1));
        // The sidebar's places list nothing before the sign-in: the question stays, no alert over it.
        harness.get_by_label("Home").click();
        harness.run();
        harness.state_mut().explorer.wait_idle();
        harness.run();
        assert_eq!(harness.state().explorer.bridge_dialog().map(|d| d.0), Some("Sign in to herbs-test@192.0.2.10".to_string()));
        let status = harness.state_mut().explorer.bridge_state()["status"].clone();
        assert!(status.as_str().is_none_or(|s| !s.contains("SFTP")), "no listing was tried: {status}");
        let mode = if dark { "dark" } else { "light" };
        // The pointer rests on empty space in the file area, off every control and text (the Home click left it on Home).
        let rest = |harness: &mut Harness<'static, State>| {
            harness.event(egui::Event::PointerMoved(egui::pos2(760.0, 460.0)));
            harness.run_steps(60);
        };
        rest(&mut harness);
        shot(&mut harness, &format!("sign-in-{}-{mode}.png", std::env::consts::OS));
        let resting = colours(&mut harness, field);
        for (control, name) in [("Password", "hover-password"), ("Sign In", "hover-sign-in")] {
            harness.get_by_label(control).hover();
            harness.run_steps(60);
            // The row keeps its height whichever control the pointer is on.
            let (b, f) = (harness.get_by_label("Sign In").rect(), harness.get_by_label("Password").rect());
            assert_eq!((b.top(), b.bottom(), f.top(), f.bottom()), (button.top(), button.bottom(), field.top(), field.bottom()), "the row stays put on hover over {control}");
            // The hover text is also each control's accessible description.
            let node = harness.get_by_label(control);
            let description = egui_kittest::kittest::NodeT::accesskit_node(&node).description().map(|d| d.to_string());
            assert!(description.as_deref().is_some_and(|d| d.starts_with(if control == "Sign In" { "Log the explorer in" } else { "Your password on" })), "{control}'s description is {description:?}");
            if control == "Sign In" {
                // Under the bar, ending at Sign In's right edge, no wider than the bar.
                let tip = harness.get_by_label_contains("Log the explorer in").rect();
                let margin = harness.ctx.global_style().spacing.menu_margin;
                let (left, right) = (tip.left() - margin.left as f32, tip.right() + margin.right as f32);
                assert!(tip.top() >= b.bottom() && left >= f.left() - 1.0 && right <= b.right() + 1.0, "Sign In's hover text frame spans {left}..{right} at {tip:?}, the bar {}..{}", f.left(), b.right());
            }
            if control == "Password" {
                // The hover text opens under the field, from its left edge, no wider than the bar (field and Sign In).
                let tip = harness.get_by_label_contains("kept in memory only").rect();
                let margin = harness.ctx.global_style().spacing.menu_margin;
                let (left, right) = (tip.left() - margin.left as f32, tip.right() + margin.right as f32);
                assert!(tip.top() >= f.bottom(), "the hover text at {tip:?} isn't under the field at {f:?}");
                assert!((left - f.left()).abs() <= 1.0 && right <= b.right() + 1.0, "the hover text's frame spans {left}..{right}, the bar {}..{}", f.left(), b.right());
            }
            shot(&mut harness, &format!("sign-in-{}-{mode}-{name}.png", std::env::consts::OS));
        }
        rest(&mut harness);
        // A password the host doesn't take (nothing answers at this test address): checking, then the error.
        assert!(harness.state_mut().explorer.bridge_answer("Sign In", &["not-the-password".into()]));
        harness.run_steps(20);
        assert_eq!(harness.state().explorer.bridge_dialog(), None, "no question while it checks");
        let f = harness.get_by_label("Password").rect();
        assert_eq!(f.height(), field.height(), "the field keeps its height");
        shot(&mut harness, &format!("sign-in-{}-{mode}-checking.png", std::env::consts::OS));
        // While it checks, the field keeps its resting fill at the disabled opacity, so its box stays at least half as
        // far from the window's colour as at rest (GNOME's disabled entries took the window's colour, about 1.05:1; the
        // Mac's field is the window's white, its outline marking the box), and the hint keeps its resting grey, at least
        // 4.5:1 on it.
        let checking = colours(&mut harness, f);
        let apart = |a: [u8; 3], b: [u8; 3]| (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum::<i32>();
        println!("{mode}: resting {resting:?}, checking {checking:?}, hint {:.2}:1", contrast(checking.hint, checking.fill));
        assert!(
            2 * apart(checking.fill, checking.window) >= apart(resting.fill, resting.window)
                && (resting.fill == resting.window || checking.fill != checking.window),
            "the checking field's fill {:?} nearly matches the window's {:?} ({mode}; at rest {:?})",
            checking.fill, checking.window, resting.fill
        );
        assert!(apart(checking.hint, resting.hint) <= 6, "the checking field's hint {:?} isn't the resting hint's grey {:?} ({mode})", checking.hint, resting.hint);
        assert!(contrast(checking.hint, checking.fill) >= 4.5, "the checking field's hint {:?} is {:.2}:1 on its fill {:?} ({mode})", checking.hint, contrast(checking.hint, checking.fill), checking.fill);
        harness.state_mut().explorer.wait_idle();
        harness.run();
        // The pointer leaves Sign In, as a person's would once they look at the message.
        rest(&mut harness);
        harness.get_by_label("That password wasn't accepted. Try again.");
        let f = harness.get_by_label("Password").rect();
        assert_eq!(f.height(), field.height(), "the field keeps its height");
        shot(&mut harness, &format!("sign-in-{}-{mode}-error.png", std::env::consts::OS));
        // A long typed password, resting and while it checks: its dots stay inside the field.
        let long = "a-long-password-that-runs-past-the-field-0123456789";
        harness.get_by_label("Password").click();
        harness.run();
        harness.get_by_label("Password").type_text(long);
        rest(&mut harness);
        assert_eq!(harness.get_by_label("Password").rect(), f, "a long password keeps the field's size");
        shot(&mut harness, &format!("sign-in-{}-{mode}-long.png", std::env::consts::OS));
        // Sign In takes the password out of the field (it is kept nowhere but in the login), so while it checks the
        // field is empty, as the checking picture shows.
        assert!(harness.state_mut().explorer.bridge_answer("Sign In", &[long.into()]));
        harness.run_steps(20);
        assert_eq!(harness.get_by_label("Password").rect().size(), f.size(), "a long password keeps the field's size while it checks");
        harness.state_mut().explorer.wait_idle();
        harness.run();
    }
}
