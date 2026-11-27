//! Turns VA-API decoding on only on Linux, where libva exists.

fn main() {
    let linux = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux");
    let feature = |name: &str| std::env::var_os(format!("CARGO_FEATURE_{name}")).is_some();
    for (cfg, on) in [
        ("vaapi_decode", feature("VAAPI_DECODE") && linux),
        ("vaapi_hevc_decode", feature("VAAPI_HEVC_DECODE") && linux),
    ] {
        println!("cargo::rustc-check-cfg=cfg({cfg})");
        if on {
            println!("cargo::rustc-cfg={cfg}");
        }
    }
}
