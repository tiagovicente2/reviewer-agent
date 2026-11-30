# Releases

Prebuilt binaries are built and published automatically by GitHub Actions (`.github/workflows/release.yml`) whenever a `v*` tag is pushed.

## Version bump

Update `version` in `Cargo.toml`, refresh `Cargo.lock`, and commit:

```bash
cargo check
git add Cargo.toml Cargo.lock
git commit -m "chore: release v0.x.x"
```

## Create and push a tag

```bash
git tag v0.x.x
git push origin main
git push origin v0.x.x
```

The `release` workflow builds `linux-x64` (`.tar.gz`), `macos-arm64` (`.tar.gz`), and `windows-x64` (`.zip`) archives, generates `SHA256SUMS`, and attaches all artifacts to the GitHub release so `scripts/install.sh` and `scripts/install.ps1` pick up the new version immediately.

## Manual test build

You can also trigger the `release` workflow manually from the GitHub Actions tab (`workflow_dispatch`) to verify cross-platform builds without publishing a release.
