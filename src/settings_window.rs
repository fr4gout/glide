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
#[path = "linux/menu.rs"]
mod menu;

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let panel = std::env::current_exe()?;
    let menu = menu::Menu::new()?;
    match std::env::args().nth(1).as_deref() {
        Some("--install") => menu.install(&panel),
        Some("--uninstall") => menu.uninstall(),
        _ => Err(std::process::Command::new("python3")
            .args(["-I", "-c", include_str!("linux/panel.py")])
            .arg(panel)
            .arg(menu.panel())
            .exec()),
    }
}
