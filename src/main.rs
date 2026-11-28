//! Desktop entry point. Everything lives in the library (`src/lib.rs`), which
//! Android loads directly.

// No console window beside the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result {
    fpv_recorder::desktop_main()
}

#[cfg(target_os = "android")]
fn main() {}
