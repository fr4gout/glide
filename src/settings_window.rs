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
    let glide = std::env::current_exe()?.with_file_name("Glide");
    Err(std::process::Command::new("python3").args(["-I", "-c", include_str!("linux/panel.py")]).arg(glide).exec())
}
