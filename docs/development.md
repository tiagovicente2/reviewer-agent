# Development

## Prerequisites

- Rust (stable toolchain with `cargo`)
- GitHub CLI (`gh`)
- At least one supported coding agent for live review generation: `pi`, `claude`, `opencode`, or `codex`.

## Run locally

```bash
cargo run
```

For an optimized release build:

```bash
cargo build --release
```

## Checks & Tests

```bash
cargo check --tests
cargo test
```

## Headless Inspection & Visual Snapshots

Because Reviewer Agent is built on Rune, every screen and scene can be rendered headlessly on a virtual clock without opening a desktop window:

```bash
# Dump the laid-out element tree as JSON
cargo run -- --scene changes --tree --size 1340x840

# Render PNG snapshots of each workspace scene
cargo run -- --scene overview --snap /tmp/overview.png --size 1340x840 --theme dark
cargo run -- --scene changes --snap /tmp/changes-unified.png --size 1340x840 --theme dark
cargo run -- --scene changes-split --snap /tmp/changes-split.png --size 1340x840 --theme dark
cargo run -- --scene composer --snap /tmp/composer.png --size 1340x840 --theme dark
cargo run -- --scene review --snap /tmp/review.png --size 1340x840 --theme dark
cargo run -- --scene generating --snap /tmp/generating.png --size 1340x840 --theme dark
cargo run -- --scene settings --snap /tmp/settings.png --size 1340x840 --theme dark
cargo run -- --scene onboarding --snap /tmp/onboarding.png --size 1340x840 --theme dark
```
