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

    // The target's OS, not the host's: the Windows build is a cross build.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("windows/ferricast.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("the icon resource compiles");
    }
}
