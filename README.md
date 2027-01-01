# weavr

[![CI](https://github.com/jcucci/weavr/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/jcucci/weavr/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/weavr-cli.svg)](https://crates.io/crates/weavr-cli)
[![GitHub Release](https://img.shields.io/github/v/release/jcucci/weavr)](https://github.com/jcucci/weavr/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

**An agent-first structured merge engine & TUI reviewer for Git and Jujutsu (`jj`).**

Raw text merge conflicts are where coding agents burn tokens, silently drift outside conflict hunks, or force tedious manual cleanup. `weavr` treats conflicts as explicit, hash-guarded domain objects: a **deterministic AST pre-pass** clears unambiguous structural conflicts for zero tokens, your coding agent reasons over compact, symbol-scoped hunks via CLI or built-in MCP, and you review every proposal in a **keyboard-driven TUI** with ghost text, confidence badges, and rationales—never silently auto-applied.

> **Benchmark-proven ([216 A/B/C trials](docs/benchmarks.md)):** **`98.6%` strict pass rate** vs. `79.2%` isolated raw-agent baseline, and **`100%` clean-segment fidelity** with zero unintended edits outside conflict hunks.

![weavr TUI proposal review demo](docs/assets/demo.gif)

## Why `weavr`?

- **Deterministic AST merging by default (`ast-all`)** — Resolves imports, disjoint declarations, Rust intra-declaration items (`struct` fields, `enum` variants, `match` arms), and `Cargo.toml`/`package.json` manifests across **Rust, C#, TypeScript, Go, TOML, and JSON** with automatic graceful fallback to text.
- **Agent-first, zero-HTTP by default** — Bring your own coding agent (Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, or scripts) via structured `inspect`/`resolve` JSON, the portable [`SKILL.md`](skills/weavr/SKILL.md), or the built-in stdio MCP server (`weavr mcp`)—with zero LLM API keys or HTTP dependencies in default and release builds.
- **Explicit, hash-guarded resolutions** — Every hunk carries a deterministic 16-char `content_hash` and enclosing symbol scope; stale proposals are flagged and never silently written.
- **Native Git and Jujutsu (`jj`)** — Parses Git 2-way, Git diff3, `jj` snapshot, and `jj` diff conflict markers and integrates as a merge driver/tool (`weavr init`).
- **Terminal-first TUI** — Three-pane Ratatui merge view (`Ours | Theirs | Result` + optional diff3 `Base`) with Vim bindings, syntax highlighting, word-level diff, inline/`$EDITOR` editing, undo/redo, and 19 built-in themes.

## How It Works (3 Steps)

1. **Clear structural conflicts deterministically (0 tokens)** — Resolve unambiguous AST/manifest hunks and inspect whatever remains in one round trip (with enclosing symbol scope and 16-char `content_hash`es):
   ```bash
   weavr --headless --strategy ast --partial --inspect-remaining --context-lines 8 --include-scope
   ```
2. **Reason with your coding agent** — Your agent reads only the remaining semantic hunks (via CLI + [`skills/weavr/SKILL.md`](skills/weavr/SKILL.md), or `weavr mcp` for sandboxed IDE hosts) and emits a hash-guarded `version: 1` proposal manifest.
3. **Review and approve in the TUI** — Inspect every proposed hunk side-by-side with ghost text, confidence badges, `?` rationale overlays, and stale-hash protection before anything touches disk:
   ```bash
   weavr --proposals .weavr-proposals.json
   ```
   Accept (`Enter`), inspect rationale (`?`), dismiss (`Esc`), override inline (`o`/`t`/`b`/`i`/`e`), batch-accept valid proposals (`:accept-all`), and save (`:wq`). When you explicitly want atomic non-interactive application, run `weavr resolve --resolutions .weavr-proposals.json --format=json`.

## Installation

> **Note:** On `crates.io`, the package name is **`weavr-cli`** (unprefixed `weavr` is an unrelated crate). Both `cargo binstall weavr-cli` and `cargo install --locked weavr-cli` install the **`weavr`** binary with identical default features (`jj`, `ast-all`, `mcp`) and zero HTTP/LLM dependencies.

### Quick Binary Install via `cargo-binstall` (Recommended)

Downloads the pre-built release binary for your platform with no compilation:

```bash
cargo binstall weavr-cli
```

### Pre-built Binaries (GitHub Releases)

Download the archive for your platform from [GitHub Releases](https://github.com/jcucci/weavr/releases), verify against `SHA256SUMS`, and place `weavr` on your `PATH`:

| OS | Architecture | Target Triple | Archive |
| :--- | :--- | :--- | :--- |
| Linux | `x86_64` | `x86_64-unknown-linux-gnu` | `.tar.gz` |
| Linux (static musl) | `x86_64` | `x86_64-unknown-linux-musl` | `.tar.gz` |
| Linux | `aarch64` (ARM64) | `aarch64-unknown-linux-gnu` | `.tar.gz` |
| Linux (static musl) | `aarch64` (ARM64) | `aarch64-unknown-linux-musl` | `.tar.gz` |
| macOS | `x86_64` (Intel) | `x86_64-apple-darwin` | `.tar.gz` |
| macOS | `aarch64` (Apple Silicon) | `aarch64-apple-darwin` | `.tar.gz` |
| Windows | `x86_64` | `x86_64-pc-windows-msvc` | `.zip` |
| Windows | `aarch64` (ARM64) | `aarch64-pc-windows-msvc` | `.zip` |

```bash
# Example (Linux x86_64 — replace VERSION with the desired release tag)
VERSION=v1.0.0
curl -LO "https://github.com/jcucci/weavr/releases/download/${VERSION}/weavr-${VERSION}-x86_64-unknown-linux-gnu.tar.gz"
curl -LO "https://github.com/jcucci/weavr/releases/download/${VERSION}/SHA256SUMS"
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf "weavr-${VERSION}-x86_64-unknown-linux-gnu.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "weavr-${VERSION}-x86_64-unknown-linux-gnu/weavr" ~/.local/bin/weavr
```

### Install from `crates.io`

Requires Rust `1.99+` and a C compiler for the default `tree-sitter` grammars (see [Installation](docs/installation.md) for pure-Rust builds with no C compiler):

```bash
cargo install --locked weavr-cli
```

### Build from Source

```bash
git clone https://github.com/jcucci/weavr.git
cd weavr
cargo install --locked --path crates/weavr-cli
```

### AI Coding Agent Skill & MCP Server

Install the portable [Agent Skill](skills/weavr/SKILL.md) for Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and other harnesses supporting the open `SKILL.md` standard:

```bash
npx skills add jcucci/weavr
```

Or copy/symlink `skills/weavr` into your harness's skills directory (`.agents/skills/weavr`, `.claude/skills/weavr`, `.codex/skills/weavr`, `.cursor/skills/weavr`, or `.gemini/skills/weavr`).

For sandboxed or IDE hosts with strict shell approval, configure the built-in stdio MCP server (`weavr mcp`, included by default):

```json
{
  "mcpServers": {
    "weavr": {
      "command": "weavr",
      "args": ["mcp"]
    }
  }
}
```

See [AI integration](docs/ai.md#built-in-stdio-mcp-server-weavr-mcp) for exposed tools and annotations.

## Quick Start

```bash
# 1. Initialize .weavr.toml and register Git / jj merge driver integration
weavr init

# 2. After a merge conflict, resolve manually in the TUI
weavr

# Or review agent-generated proposals with ghost text & rationale
weavr --proposals .weavr-proposals.json
```

See [Installation & quick start](docs/installation.md) for custom feature builds, merge-driver setup, and exit codes.

## Features

| Feature | Description | Docs |
|---------|-------------|------|
| TUI & Proposal Review | Three-pane merge view, `--proposals` ghost text, rationale overlay, inline editing, syntax highlighting | [TUI guide](docs/tui.md) |
| CLI & Headless Mode | `inspect`, `resolve`, `--check`, `--headless --strategy ast --partial`, `merge-driver`, `mcp` | [CLI reference](docs/cli.md) |
| Agent-First AI Workflow | Portable `SKILL.md`, hash-guarded manifests, built-in `weavr mcp`, plus optional legacy direct API providers | [AI integration](docs/ai.md) |
| AST Merge | Language-aware structural merging for Rust, C#, TypeScript, Go, TOML, and JSON (enabled by default) | [AST merge](docs/ast-merge.md) |
| Git + Jujutsu (`jj`) | Native conflict parsing and merge driver/tool setup for Git and `jj` | [VCS integration](docs/vcs.md) |
| Themes | 19 built-in themes + custom inline TOML themes | [Themes](docs/themes.md) |
| Configuration | Layered TOML config (user XDG, `.weavr.toml`, `--config`, CLI flags) | [Configuration](docs/configuration.md) |

## Feature Flags

| Flag | Description |
|------|-------------|
| `jj` | Jujutsu VCS support *(default)* |
| `ast-all` | All AST languages & manifests: Rust, C#, TypeScript, Go, TOML, JSON *(default)* |
| `mcp` | Built-in stdio MCP server (`weavr mcp`, zero extra dependencies) *(default)* |
| `ast-rust` | Rust AST merge (`syn`: imports, items, impl/struct/enum/match/literal) |
| `ast-csharp` | C# AST merge (`tree-sitter`) |
| `ast-typescript` | TypeScript AST merge (`tree-sitter`) |
| `ast-go` | Go AST merge (`tree-sitter`) |
| `ast-toml` | TOML manifest/config structural merge (pure Rust, zero C deps) |
| `ast-json` | JSON manifest/config structural merge (pure Rust, zero C deps) |
| `ai-claude` | Claude direct API provider *(optional, legacy)* |
| `ai-openai` | OpenAI direct API provider *(optional, legacy)* |
| `ai-local` | Local model direct API provider — Ollama *(optional, legacy)* |
| `ai-all` | All direct API providers *(optional, legacy)* |

```bash
# Minimal pure-Rust install with Rust, TOML, and JSON structural mergers (no C compiler needed)
cargo install --locked weavr-cli --no-default-features --features jj,mcp,ast-rust,ast-toml,ast-json
```

## Documentation

- [Installation & quick start](docs/installation.md)
- [CLI reference](docs/cli.md)
- [TUI usage & keybindings](docs/tui.md)
- [AI integration & Agent Skill](docs/ai.md)
- [AST merge](docs/ast-merge.md)
- [VCS integration (Git & jj)](docs/vcs.md)
- [Configuration](docs/configuration.md)
- [Themes & customization](docs/themes.md)
- [Benchmarks & evaluation](docs/benchmarks.md)
- [Releasing](RELEASING.md)
- [Changelog](CHANGELOG.md)

## License

Licensed under either of:
- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT license ([`LICENSE-MIT`](LICENSE-MIT))

at your option.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and guidelines.
