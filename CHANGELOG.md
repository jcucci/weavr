# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.0] - 2026-12-31

### Added

- **Expanded deterministic AST & manifest structural mergers (`weavr-ast`)** — Added intra-declaration Rust merging (`struct` fields, `enum` variants, `match` arms, and literal collections) plus pure-Rust TOML (`Cargo.toml`) and JSON (`package.json`) structural mergers (`ast-toml`, `ast-json`), all included in `ast-all`
- **Enclosing symbol scope metadata in `weavr inspect` & MCP** — Added `--include-scope` (enabled by default in `weavr mcp`) to attach enclosing function/type/module signatures and scope context to conflicted hunks, reducing follow-up file reads by coding agents
- **Compound AST pre-pass + inspect workflow** — Added `--inspect-remaining` for headless partial AST merges, single-call `ast_merge_conflicts` with `inspect_remaining: true`, and post-resolve `remaining_repo_conflicts` summaries to cut agent round trips
- **Automated A/B/C evaluation harness & baseline benchmarks (`evals/`, `docs/benchmarks.md`)** — Added deterministic Git and Jujutsu (`jj`) merge-conflict scenarios (`S1`–`S6`), automated grading pipeline, and published 216-trial benchmark results across 4 models and 2 harnesses (`98.6%` strict pass rate, `100%` clean-segment fidelity)
- **`cargo-binstall` support & hardened release pipeline** — Added `[package.metadata.binstall]` to `weavr-cli`, expanded pre-built release targets to 8 platforms (adding `aarch64-unknown-linux-musl` and `aarch64-pc-windows-msvc`), added `SHA256SUMS` verification, `workflow_dispatch` dry-runs, changelog extraction (`scripts/extract-changelog.sh`), OIDC Trusted Publishing support for `crates.io`, and [`RELEASING.md`](RELEASING.md)

### Changed

- **Enabled `mcp` by default on `weavr-cli`** — `default = ["jj", "ast-all", "mcp"]` (zero extra dependencies) so `cargo binstall weavr-cli`, `cargo install --locked weavr-cli`, and pre-built GitHub Release binaries ship identical features out of the box
- **Packaged release archives & `crates.io` metadata** — Release archives now unpack into `weavr-vX.Y.Z-<target>/` with `LICENSE-MIT`, `LICENSE-APACHE`, `README.md`, and `CHANGELOG.md`, and all workspace crates include `readme` metadata

## [0.1.0] - 2026-12-25

### Added

- **Core merge engine (`weavr-core`)** — Pure, deterministic conflict domain model with explicit typed resolutions (`left`, `right`, `both` with ordering/deduplication, `manual`), undo/redo history, session lifecycle state machine, `HunkContext`, and full round-trip fidelity
- **Multi-VCS conflict parsing (`weavr-vcs`, `weavr-git`, `weavr-jj`)** — Native parsing of Git 2-way, Git diff3, Jujutsu (`jj`) snapshot, and `jj` diff conflict markers, with auto-detection (`--vcs auto|git|jj`), staging integration (`:wa`, `:wq`, `--auto-stage`, `--no-stage`), and `weavr init` setup for Git and `jj`
- **Default AST structural merging (`weavr-ast`, `ast-all`)** — Language-aware structural merging enabled by default for Rust (`syn`), C#, TypeScript, and Go (`tree-sitter`), wired into TUI (`a`/`A`), `weavr merge-driver --strategy ast`, `weavr resolve`, and `weavr --headless --strategy ast --partial` zero-token pre-pass
- **Agent-first multi-file protocol (`weavr inspect`, `weavr resolve`)** — Auto-discovering `weavr inspect --context-lines N --include-ast-preview` with deterministic 16-char `content_hash` per hunk, and atomic hash-guarded `version: 1` multi-file `weavr resolve` supporting `expected_hash`, `confidence`, and `rationale`
- **TUI proposal review mode (`weavr --proposals`)** — Review external agent manifests in the zero-HTTP default binary with ghost-text previews, confidence badges, `?` rationale overlays, `STALE PROPOSAL` hash-mismatch protection, `Enter`/`Esc` accept/dismiss, inline override (`i`), `:accept-all`, and multi-file state persistence
- **Portable Agent Skill (`skills/weavr/SKILL.md`)** — Open `SKILL.md` workflow for Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and other shell-capable coding agents (`npx skills add jcucci/weavr`)
- **Optional stdio MCP server (`weavr mcp`, `--features mcp`)** — Lightweight synchronous JSON-RPC 2.0 MCP server with zero extra crate dependencies exposing `list_conflicts`, `inspect_conflicts`, `ast_merge_conflicts`, `apply_resolutions`, and `check_conflicts` (included in prebuilt GitHub release binaries)
- **Interactive Terminal UI (`weavr-tui`)** — Ratatui three-pane merge view (Ours | Theirs | Result + optional diff3 Base pane), Vim-style keybindings, syntax highlighting, word-level diff toggle, inline and `$EDITOR` editing, multi-file workspace navigation (`:n`, `:prev`, `:files`, `:file N`), F1 help overlay, and 19 built-in themes plus custom theme support
- **CLI orchestration & configuration (`weavr-cli`)** — Headless mode, `--check` / `--list` modes, `weavr merge-driver`, JSON output formatting, and layered TOML configuration (user XDG, `.weavr.toml`, `--config`, CLI overrides)
- **Optional legacy direct API providers (`weavr-ai`)** — Opt-in `--features ai-claude|ai-openai|ai-local|ai-all` standalone direct LLM provider mode excluded from default and release builds
- **CI and release automation** — Cross-platform GitHub Actions CI, prebuilt multi-target release binaries with SHA-256 checksums, and tiered crates.io publishing workflow

[Unreleased]: https://github.com/jcucci/weavr/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/jcucci/weavr/compare/v0.1.0...v1.0.0
[0.1.0]: https://github.com/jcucci/weavr/releases/tag/v0.1.0
