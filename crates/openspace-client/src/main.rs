//! OpenSpace game client entry point.

// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    openspace_client::app::run();
}
