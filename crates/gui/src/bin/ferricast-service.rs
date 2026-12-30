//! The ferricast service: this host as a cast target and source, configured over
//! D-Bus, with no tray and no main window. Linux only for now.

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    ferricast_gui::service::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("the ferricast service runs on Linux only; use ferricast-gui")
}
