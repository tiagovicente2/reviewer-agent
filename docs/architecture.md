# Architecture notes

## App shape

Reviewer Agent is a native Rust desktop application built on **[Rune](https://github.com/anomalyco/rune)** (`rune`, `rune-kit`, and `rune-theme-opencode`).

Key modules under `src/`:

- `src/main.rs` — Rune `App` entry point, window chrome setup, global keyboard shortcuts (`on_key`), background channel polling (`poll`), and headless snapshot scenes (`SCENES`).
- `src/model.rs` — Domain types, settings schemas, GitHub PR models, AI review findings, and transcript structures.
- `src/policy.rs` — Pure review policies: inline publishability rules (`is_publishable_finding`), comment deduplication keys, thread reconciliation (`reconcile_published_findings`), and review submission gating (`get_review_submission_policy`).
- `src/process.rs` — Subprocess execution with augmented `PATH`, timeout enforcement, stdin piping, and line-by-line stdout streaming for coding agent CLIs.
- `src/storage.rs` — Atomic JSON persistence in `~/.config/reviewer-agent/` (`settings.json`, `reviewer-instructions.json`, `pull-request-cache.json`, `generated-reviews.json`), LRU cache pruning, legacy SQLite migration, and Markdown export.
- `src/github.rs` — GitHub CLI (`gh`) integration for auth checks, GraphQL inbox queries, PR search, unified diff fetching, inline comment publishing, and review submission (`APPROVE` / `REQUEST_CHANGES`).
- `src/agent.rs` — Multi-agent runner (`pi`, `claude`, `opencode`, `codex`), model discovery, prompt builders, streaming JSON delta adapters, and NDJSON review assembler.
- `src/state.rs` — Central `AppState` owning Rune widget state (`PaneState`, `DiffState`, `TreeModel`, `TextEdit`), background worker channels (`mpsc::Receiver<BackgroundMsg>` + `rune::Waker`), and deterministic demo scenes.
- `src/view/` — Pure declarative Rune views (`view(&AppState, &mut Cx<AppState>) -> El`):
  - `mod.rs` — Root `SplitView` shell, `Dialog` modals, and `ToastRegion` overlays.
  - `sidebar.rs` — Left PR Inbox with search, `SearchMode` pills, `All / Direct / Team` filter, and status footer.
  - `workspace.rs` — Top `Toolbar`, PR metadata sub-header, tab switcher, and collapsible Live Agent Activity Drawer.
  - `overview.rs` — AI review verdict summary banner, `Markdown` PR description, and changed-files table.
  - `changes.rs` — Virtualized `DiffView` (Unified & Split side-by-side modes) with inline AI finding cards, GitHub review threads, and line-anchored comment composer.
  - `review_tab.rs` — Full AI Review report, findings filter, and GitHub review submission panel.
  - `inspector.rs` — Right Inspector with `FileTree` navigator, findings outline, and reviewer/thread status.
  - `settings.rs` — `shell::Page` settings screen for appearance, agent/model, language, custom instructions, and cache management.
  - `onboarding.rs` — First-run setup wizard.
  - `modals.rs` — Confirmation and editor `Dialog` overlays.
