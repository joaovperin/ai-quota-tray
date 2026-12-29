# AGENTS.md

Project conventions for agents working in `ai-quota-tray`.

## Release, Versioning & Git Workflow

Every push/merge to `main` triggers `.github/workflows/release.yml` (also runnable manually via `workflow_dispatch` with optional `draft` and `prerelease` flags). Each push to `main` requires a strictly higher SemVer version in `Cargo.toml` (matching tag `vX.Y.Z`), green tests, and a release built from that same commit without recycling published versions.

After completing any new feature (or user-facing change):

1. **Bump the version** in `Cargo.toml` following SemVer (`minor` for a new feature, `patch` for a fix/chore, `major` for breaking changes). Keep `Cargo.lock` in sync (`cargo check` or `cargo build --release`). `build.rs` reads `Cargo.toml` automatically for the Windows PE version info.
2. **Verify** with `cargo test --release` (all tests green).
3. **Commit** the completed change with a concise, descriptive commit message so no finished feature stays uncommitted in the working tree. Push only when requested.

## Signed Release Build

- **GitHub Actions CI (`.github/workflows/release.yml`):** builds, tests, signs `AI.Quota.Tray.exe` using repository secrets `WINDOWS_CERT_PFX_BASE64` and `WINDOWS_CERT_PASSWORD` (matching `CERT_SHA256` in `src/updater.rs`), validates the draft asset digest, and publishes the release.
- **Local build:** when generating or updating the distributable `AI Quota Tray.exe` locally, use `scripts/build-release-signed.ps1` (supports `-StopRunning` and `-InstallTrust`).
