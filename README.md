# Reviewer Agent

Local-first native desktop app built with **[Rune](https://github.com/anomalyco/rune)** (`rune`, `rune-kit`, `rune-theme-opencode`) in Rust for generating, inspecting, and publishing AI-assisted GitHub pull request reviews.

## What it does

Reviewer Agent provides a fast, keyboard-centric GPU-rendered workspace for pull requests requesting your review. Inspect PR descriptions, navigate unified or side-by-side split diffs, stream structured reviews from your local coding agent, edit suggested inline comments, and submit only the comments or review decisions you explicitly approve.

## Core features

- **Native Rune Desktop Shell**:
  - Three-pane `SplitView` workspace (`Sidebar` PR inbox, central `Overview` / `Changes` / `AI Review` tabs, and collapsible right `Inspector`).
  - Virtualized `DiffView` supporting both **Unified** and **Split (side-by-side)** modes, word-level diff highlights, syntax highlighting, `j`/`k` hunk navigation, and `]`/`[` file navigation.
  - Inline **AI Review Finding cards**, **GitHub Review Thread cards**, and an interactive **Inline Comment Composer** anchored directly beneath diff lines.
  - Virtualized `FileTree` navigator with per-file `+add / −del` counts and AI finding indicators.
  - Live **Agent Activity Drawer** streaming real-time `PROMPT`, `THINK`, `CHECK`, `FINDING`, and `SUMMARY` steps.
- **GitHub Integration (`gh`)**:
  - Direct vs. Team review request classification in the PR inbox.
  - Search by PR URL, `owner/repo#123`, or GitHub search modes (`All`, `Repo`, `Author`, `Title`, `Reviewer`).
  - GitHub-flavored Markdown PR descriptions with automatic relative asset URL rewriting.
- **Local Coding Agents**:
  - **Pi** (`pi`)
  - **Claude Code** (`claude`)
  - **OpenCode** (`opencode`)
  - **Codex** (`codex`)
- **Persistence & Safety**:
  - 100% compatible with `~/.config/reviewer-agent/settings.json`, `reviewer-instructions.json`, `pull-request-cache.json`, and `generated-reviews.json`.
  - Markdown review export (`review-<repo>-pr-<num>-<sha>.md`).
  - **Strict human-in-the-loop safety model**: never approves, requests changes, merges, or posts comments without explicit user action.

## Requirements

- Rust toolchain (`cargo` / `rustc`)
- [GitHub CLI (`gh`)](https://cli.github.com/) authenticated with access to target repositories:
  ```bash
  gh auth login --web --git-protocol https
  ```
- At least one supported coding agent installed and authenticated: `pi`, `claude`, `opencode`, or `codex`.

## Quick start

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
