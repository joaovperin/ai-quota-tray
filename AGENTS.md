# AGENTS.md

Project conventions for agents working in `ai-quota-tray`.

## Release, Versioning & Git Workflow

After completing any new feature (or user-facing change):

1. **Bump the version** in `Cargo.toml` following SemVer (`minor` for a new feature, `patch` for a fix/chore, `major` for breaking changes). Keep `Cargo.lock` in sync (`cargo check` or `cargo build --release`). `build.rs` reads `Cargo.toml` automatically for the Windows PE version info.
2. **Verify** with `cargo test --release` (all tests green).
3. **Commit** the completed change with a concise, descriptive commit message so no finished feature stays uncommitted in the working tree. Push only when requested.

## Signed Release Build

When generating or updating the distributable `AI Quota Tray.exe`, use `scripts/build-release-signed.ps1` (supports `-StopRunning` and `-InstallTrust`).
