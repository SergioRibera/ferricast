//! Embeds the Windows resources (the executable's icon). A no-op for
//! every other target.

fn main() {
    println!("cargo:rerun-if-changed=windows/ferricast.rc");
    println!("cargo:rerun-if-changed=../../assets/brand/icon/windows/ferricast.ico");
    // The target's OS, not the host's: the Windows build is a cross build.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("windows/ferricast.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("the icon resource compiles");
    }
}
