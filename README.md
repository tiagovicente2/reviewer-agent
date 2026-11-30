# Reviewer Agent

Local-first native desktop app built with **[Rune](https://github.com/anomalyco/rune)** (`rune`, `rune-kit`, `rune-theme-opencode`) in Rust for generating, inspecting, and publishing AI-assisted GitHub pull request reviews.

## What it does

Reviewer Agent provides a fast, keyboard-centric GPU-rendered workspace for pull requests requesting your review. Inspect PR descriptions, navigate unified or side-by-side split diffs, stream structured reviews from a local coding agent or a remote pre-review server, edit suggested inline comments, and submit only the comments or review decisions you explicitly approve.

## Install

Prebuilt binaries are published to **GitHub Releases** automatically via GitHub Actions (`linux-x64`, `macos-arm64`, `windows-x64`) with `SHA256SUMS` verification.

**Linux / macOS:**

```bash
curl -fsSL https://raw.githubusercontent.com/tiagovicente2/reviewer-agent/main/scripts/install.sh | bash
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/tiagovicente2/reviewer-agent/main/scripts/install.ps1 | iex
```

On Linux (including Omarchy / Wayland), the installer places the binary in `~/.local/bin/reviewer-agent`, installs multi-size `hicolor` icons matching the Wayland app ID (`dev.local.reviewer-agent`), and creates the desktop launcher entry automatically.

To uninstall on Linux / macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/tiagovicente2/reviewer-agent/main/scripts/uninstall.sh | bash
```

## Core features

- **Native Rune Desktop Shell**:
  - Three-pane `SplitView` workspace (`Sidebar` PR inbox, central `Overview` / `Changes` / `AI Review` tabs, and collapsible right `Inspector`).
  - Virtualized `DiffView` supporting both **Unified** and **Split (side-by-side)** modes, word-level diff highlights, syntax highlighting, `j`/`k` hunk navigation, and `]`/`[` file navigation.
  - 2-column **AI Review** workspace with inline diff previews on findings, **Submit Review to GitHub**, and **Ask AI** follow-ups side-by-side.
  - Virtualized `FileTree` navigator with per-file `+add / −del` counts, AI finding indicators, and a deduplicated **People** panel.
  - Live **Agent Activity Drawer** streaming real-time `PROMPT`, `THINK`, `CHECK`, `FINDING`, and `SUMMARY` steps for both local and remote reviews.
- **GitHub Integration (`gh`) & Remote Pre-Reviewer**:
  - Direct vs. Team review request classification in the PR inbox, grouped by repository.
  - Optional connection to a remote `reviewer-agent-server` for automatic background pre-reviews, per-user review language sync, and `pi --fork` local follow-ups.
  - Search by PR URL, `owner/repo#123`, or GitHub search modes (`All`, `Repo`, `Author`, `Title`, `Reviewer`).
- **Local Coding Agents**:
  - **Pi** (`pi`)
  - **Claude Code** (`claude`)
  - **OpenCode** (`opencode`)
  - **Codex** (`codex`)
  - Read-only detached git worktree access so agents can inspect callers, types, and tests safely.
- **Persistence & Safety**:
  - Stores settings and cached reviews under `~/.config/reviewer-agent/`.
  - Markdown review export (`review-<repo>-pr-<num>-<sha>.md`).
  - **Strict human-in-the-loop safety model**: never approves, requests changes, merges, or posts comments without explicit user action.

## Requirements

- [GitHub CLI (`gh`)](https://cli.github.com/) authenticated with access to target repositories:
  ```bash
  gh auth login --web --git-protocol https
  ```
- Either a connected **Remote Pre-Review Server** or at least one supported local coding agent installed and authenticated: `pi`, `claude`, `opencode`, or `codex`.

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
