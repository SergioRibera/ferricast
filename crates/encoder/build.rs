//! Turns the C-library backends on only where their libraries exist:
//! VA-API on Linux, x264 off Windows and Apple (no system libx264 there;
//! Media Foundation and VideoToolbox cover software H.264).

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let feature = |name: &str| std::env::var_os(format!("CARGO_FEATURE_{name}")).is_some();
    let linux = os == "linux";
    let apple = matches!(os.as_str(), "macos" | "ios");
    for (cfg, on) in [
        ("vaapi", feature("VAAPI") && linux),
        ("vaapi_hevc", feature("VAAPI_HEVC") && linux),
        ("x264", feature("X264") && os != "windows" && !apple),
    ] {
        println!("cargo::rustc-check-cfg=cfg({cfg})");
        if on {
            println!("cargo::rustc-cfg={cfg}");
        }
    }
}
