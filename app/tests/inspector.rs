//! The terminal inspector shows a live terminal's facts, each value under its label, with nothing cut off.

mod common;

use common::{picture, shared, style};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use herbs_terminal::inspector_ui::Inspector;
use herbs_terminal::theme::Chrome;

#[test]
fn it_shows_each_fact_with_its_label() {
    for dark in [true, false] {
        let mut inspector = Inspector::new(1);
        inspector.groups = herbs_terminal::inspector_ui::sample();
        let size = inspector.size();
        let name = if dark { "inspector" } else { "light-inspector" };
        let _ = shared(name);
        let mut h = Harness::builder().with_size(size).with_pixels_per_point(2.0).renderer(common::gpu()).build_ui(move |ui| {
            style(ui.ctx(), dark);
            let full = ui.ctx().content_rect();
            let mut window = ui.new_child(egui::UiBuilder::new().max_rect(full));
            inspector.window(&mut window, &Chrome::of(dark));
        });
        h.run();
        let last = h.get_by_label("Line wrap: On").rect();
        assert!(last.bottom() <= size.y - 8.0, "the last row ({last:?}) runs past the window ({size:?})");
        h.get_by_label("Size: 80 × 24");
        picture(&mut h, &format!("{name}.png"));
    }
}
