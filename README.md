# Reviewer Agent

Local-first native desktop app built with **[Rune](https://github.com/anomalyco/rune)** in Rust for generating, inspecting, and publishing AI-assisted GitHub pull request reviews.

<img width="3200" height="1920" alt="image" src="https://github.com/user-attachments/assets/73acdbf0-594d-4e93-bd03-7d248c86b902" />

## What it does

Reviewer Agent gives you a fast, keyboard-centric inbox for GitHub pull requests requesting your review. Inspect PR summaries and unified or split diffs, generate draft reviews with a local coding agent or remote pre-review server, edit suggested comments, and submit only what you explicitly approve.

## Install

Linux / macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/tiagovicente2/reviewer-agent/main/scripts/install.sh | bash
```

Windows PowerShell:

```powershell
irm https://raw.githubusercontent.com/tiagovicente2/reviewer-agent/main/scripts/install.ps1 | iex
```

## Core features

- Review inbox grouped by repository with Direct / Team filters and manual PR lookup.
- Unified and side-by-side split diffs with syntax highlighting, inline findings, and comment threads.
- 2-column AI Review tab with inline code diff previews, follow-up Q&A, and one-click comment editing.
- Local agents (`pi`, `claude`, `opencode`, `codex`) with read-only git worktree inspection, or optional remote pre-review server.
- Explicit human-in-the-loop publishing: never approves, requests changes, or posts comments without your confirmation.
- Markdown review export and local review caching.

## Requirements

- [GitHub CLI (`gh`)](https://cli.github.com/) authenticated with access to target repositories:
  ```bash
  gh auth login --web --git-protocol https
  ```
- A connected remote pre-review server or at least one supported local agent (`pi`, `claude`, `opencode`, or `codex`).

## Build from source

Requires the Rust toolchain (`cargo` / `rustc`).

```bash
# Run the native desktop app
cargo run --release

# Run unit & headless UI tests
cargo test

# Render a deterministic headless PNG snapshot of any scene
cargo run -- --scene changes-split --snap /tmp/reviewer-split.png --size 1340x840 --theme dark
```

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `⇧⌘B` / `⌃⌘S` | Toggle left PR Inbox sidebar |
| `⌥⌘I` | Toggle right Inspector pane |
| `⌘1` / `⌘2` / `⌘3` | Switch between `Overview`, `Changes`, and `AI Review` tabs |
| `j` / `k` | Jump to next / previous diff hunk (in `Changes` tab) |
| `]` / `[` | Jump to next / previous changed file (in `Changes` tab) |
| `⌘R` | Refresh PR inbox |
| `⌘,` | Open / close Settings page |
| `Esc` | Dismiss active modal, inline comment composer, or Settings page |

## Documentation

- [Development](docs/development.md)
- [Architecture notes](docs/architecture.md)
- [Releases](docs/releases.md)
