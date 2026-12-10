//! Emits the app-side istmo metadata from `istmo.toml`, which also
//! embeds the Windows executable's icon from `[app.icon] desktop`.

fn main() {
    println!("cargo:rerun-if-changed=istmo.toml");

    // Generates the autostart id, launcher label and bundle id every
    // istmo plugin reads at runtime; without this istmo-autostart does
    // not know what desktop entry to write.
    istmo_build::emit();

    emit_git_commit();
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
