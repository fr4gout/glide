//! The small glass panel near the clock and the app window. The cursor runs in its own small program; this one starts when one
//! of them is opened, stays ready for a few minutes so it opens at once the next time, and then leaves.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[allow(dead_code)]
mod settings;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod windows_panel;
#[cfg(windows)]
use windows_panel::main;

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    Err(std::process::Command::new("gnome-extensions").args(["prefs", "glide@glide.local"]).exec())
}
