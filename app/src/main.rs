//! Herb's Terminal.

// On Windows the app is a windowed program: no console window opens beside it.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> eframe::Result {
    herbs_terminal::run()
}
