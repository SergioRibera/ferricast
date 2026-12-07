set shell := ["bash", "-cu"]

build:
    cargo build --release -p ferricast-gui

test:
    cargo test --workspace --locked

fmt:
    cargo fmt --all

# What the CI gates run.
lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Nix build, served from attic when CI already built it.
nix:
    nix build -L .#ferricast

# The host's release bundles (nix/targets.nix), as the release workflow builds them.
bundles:
    nix build -L .#bundles -o result-bundles

# Tag a release (release.toml); dry run unless `--execute`: `just release "" --execute`, `just release minor --execute`.
release level="" *flags="":
    cargo release {{level}} --workspace {{flags}}

# Release notes since the last tag, as the release workflow writes them.
changelog:
    git cliff --unreleased --strip header
