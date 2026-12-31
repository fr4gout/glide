#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(target_os = "linux", allow(dead_code))]

mod fx;
mod glide;
mod shape;
mod text;

#[cfg(windows)]
mod mic;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod sense;
#[cfg(windows)]
#[allow(dead_code)]
mod settings;
#[cfg(windows)]
mod windows_cursor;
#[cfg(windows)]
use windows_cursor::main;

#[cfg(target_os = "linux")]
mod desktop;
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
mod preview;

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("--render") => desktop::run()?,
        Some("--x11") => desktop::run_x11()?,
        Some("--version") => println!("Glide {} ({})", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH),
        #[cfg(not(target_env = "musl"))]
        Some("--preview") | None => preview::main()?,
        #[cfg(target_env = "musl")]
        Some("--preview") | None => return Err("Run Glide --x11 on X11 or install the GNOME extension on Wayland.".into()),
        _ => return Err("Usage: Glide [--preview | --x11 [--no-shake] | --render]".into()),
    }
    Ok(())
}
