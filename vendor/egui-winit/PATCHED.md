# egui-winit 0.38.1, patched

This is egui-winit 0.38.1 from crates.io (egui commit 4c9460b, `crates/egui-winit`), patched in through
`[patch.crates-io]` in the workspace's `Cargo.toml`. The crate is MIT OR Apache-2.0, as upstream.

## The change

One change, in `src/lib.rs`, marked "Herb's Terminal patch": the `State` remembers the inner size AccessKit last got in
a `Resized` event, and when it handles a frame's output and the window's inner size is different, it hands AccessKit a
`Resized` with the new size.

## Why

On Wayland, winit 0.30 applies a size asked for with `request_inner_size` at once, returns it, and sends no `Resized`
event. egui-winit's `ViewportCommand::InnerSize` then updates only egui's `ViewportInfo`, and accesskit_winit updates the
window's bounds only on `Moved` and `Resized`. So the window frame screen readers read through AT-SPI kept the size
the window was created at (826 x 519) after the app sized it to its 80 x 24 grid (605 x 423), and after every later
resize the app asks for. Feature test Y6 checks it (bug AF1 in `bugs.md`).

The fix can't go where the size is asked for: `process_viewport_command` has the window but not the AccessKit adapter,
which `State` owns, and eframe calls it directly. `State::handle_platform_output` runs every frame with the window, and
the request redraws the window, so the new size reaches AccessKit on the next frame. On the Mac and Windows, where a
`Resized` event comes, AccessKit is told nothing new: at most a repeat of the size it already has, such as
once on the first frame.

Reported upstream: https://github.com/emilk/egui/issues/9332

## When to drop it

When an egui-winit release hands AccessKit the size after `request_inner_size` applies it at once (or accesskit_winit
reads the size itself), or winit sends `Resized` on Wayland: remove `vendor/egui-winit` and the `[patch.crates-io]`
entry, update eframe, and run feature test Y6 on Linux.
