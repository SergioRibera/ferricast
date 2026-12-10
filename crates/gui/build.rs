//! Embeds the Windows resources (the executable's icon) and, on every
//! platform, emits the app-side istmo metadata from `istmo.toml`.

fn main() {
    println!("cargo:rerun-if-changed=windows/ferricast.rc");
    println!("cargo:rerun-if-changed=../../assets/brand/icon/windows/ferricast.ico");
    println!("cargo:rerun-if-changed=istmo.toml");

    // Generates the autostart id, launcher label and bundle id every
    // istmo plugin reads at runtime; without this istmo-autostart does
    // not know what desktop entry to write.
    istmo_build::emit();

    // Settings · Capture names the capture provider with the version the
    // workspace resolved.
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let capture = std::fs::read_to_string("../../Cargo.lock")
        .ok()
        .and_then(|lock| locked_version(&lock, "istmo-screen-capture"))
        .unwrap_or_default();
    println!("cargo:rustc-env=FERRICAST_CAPTURE_PROVIDER_VERSION={capture}");

    // The target's OS, not the host's: the Windows build is a cross build.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("windows/ferricast.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("the icon resource compiles");
    }
}

/// The version `Cargo.lock` resolved for `package`.
fn locked_version(lock: &str, package: &str) -> Option<String> {
    let wanted = format!("name = \"{package}\"");
    let mut lines = lock.lines();
    lines.find(|line| line.trim() == wanted)?;
    lines
        .next()?
        .trim()
        .strip_prefix("version = \"")?
        .strip_suffix('"')
        .map(str::to_owned)
}
