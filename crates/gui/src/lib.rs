//! ferricast's desktop app and the ferricast service, sharing one set
//! of modules: each binary is a thin entry point into this library.

mod app;
mod autostart;
mod cli;
#[cfg(target_os = "linux")]
mod client;
mod config;
#[cfg(target_os = "linux")]
mod daemon;
pub mod desktop;
mod device_name;
mod gallery;
#[cfg(target_os = "linux")]
mod handover;
mod library;
mod live;
mod local;
mod log_file;
mod notify;
mod pairing;
mod picker;
mod receiver;
mod receiver_window;
mod recorder;
mod runtime;
#[cfg(target_os = "linux")]
pub mod service;
mod services;
#[cfg(test)]
mod snapshots;
mod state;
mod system_sources;
mod theme;
mod tray;
mod ui;
mod updates;
mod window;
