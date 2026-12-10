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

    emit_git_commit();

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

/// `FERRICAST_GIT_COMMIT` for Settings · About: `FERRICAST_GIT_REV` when
/// the packager sets it (a Nix build has no `.git`), else the checkout's
/// short hash, else `unknown`.
fn emit_git_commit() {
    println!("cargo:rerun-if-env-changed=FERRICAST_GIT_REV");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    // Rebuild when HEAD moves: HEAD itself (a checkout) and the refs it
    // points at (a commit). A worktree keeps the refs in the common dir.
    for dir in [
        git(&["rev-parse", "--absolute-git-dir"]),
        git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]),
    ]
    .into_iter()
    .flatten()
    {
        // A path that does not exist would rerun the script every build.
        ["HEAD", "refs/heads", "packed-refs"]
            .iter()
            .map(|name| std::path::Path::new(&dir).join(name))
            .filter(|path| path.exists())
            .for_each(|path| println!("cargo:rerun-if-changed={}", path.display()));
    }
    let commit = std::env::var("FERRICAST_GIT_REV")
        .ok()
        .filter(|rev| !rev.trim().is_empty())
        .or_else(|| git(&["rev-parse", "--short", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=FERRICAST_GIT_COMMIT={commit}");
}
