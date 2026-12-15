#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "macos"))]
fn main() {
    if let Some(status) = endling_launcher::microsoft_window_if_requested() {
        std::process::exit(status);
    }
    endling_launcher::run();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("The Endling launcher supports Windows and macOS.");
}
