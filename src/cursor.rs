#![cfg_attr(windows, windows_subsystem = "windows")]

mod fx;
mod glide;
#[allow(dead_code)] // the settings window uses the rest
mod settings;
mod shape;
mod text;

#[cfg(windows)]
mod mic;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod pace;
#[cfg(windows)]
mod sense;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::main;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::main;
