# weavr

**An agent-first structured merge engine & TUI reviewer for Git and Jujutsu (`jj`).**

weavr treats merge conflicts as explicit, hash-guarded domain objects rather than raw text. It pairs deterministic AST structural merging with a structured JSON protocol for AI coding agents and a keyboard-driven terminal UI where proposals are reviewed with ghost text, confidence badges, and rationales—never silently auto-applied.

![weavr TUI proposal review demo](docs/assets/demo.gif)

## The 3-step merge workflow

1. **Deterministic AST pre-pass** — Clear unambiguous structural conflicts (imports, disjoint declarations, Rust intra-declaration fields/variants/match arms, and TOML/JSON manifests across Rust, C#, TypeScript, Go, TOML, and JSON) with zero tokens and zero hallucination risk, while preserving conflict markers for genuinely semantic conflicts:
   ```bash
   weavr --headless --strategy ast --partial
   ```
2. **Structured `inspect` / `resolve` with your coding agent** — Dump remaining hunks with surrounding context, deterministic 16-char `content_hash`es, and AST previews so any coding agent with full repository context can reason and emit a hash-guarded `version: 1` manifest:
   ```bash
   weavr inspect --context-lines 8 --include-ast-preview
   ```
   Use the portable [Agent Skill](skills/weavr/SKILL.md) (`skills/weavr/SKILL.md`) for shell-capable agents, or the optional stdio MCP server (`weavr mcp`) for sandboxed IDE hosts.
3. **Interactive TUI proposal review** — Review every proposed hunk side-by-side (Ours | Theirs | Result) with ghost-text previews, confidence scores, `?` rationale overlays, and stale-hash protection before anything is written:
   ```bash
   weavr --proposals .weavr-proposals.json
   ```
   Accept with `Enter`, inspect rationale with `?`, dismiss with `Esc`, override inline (`o`/`t`/`b`/`i`/`e`), batch-accept valid hunks with `:accept-all`, and save with `:wq`. When you explicitly want atomic non-interactive application, run `weavr resolve --resolutions .weavr-proposals.json --format=json`.

## Why weavr?

- **Agent-first, zero-HTTP by default** — Works with Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, or any script with zero LLM API keys or HTTP dependencies in default and release binaries
- **AST-aware by default** — Built-in structural merging (`ast-all`) for Rust (`syn`), C#, TypeScript, Go (`tree-sitter`), TOML (`Cargo.toml`), and JSON (`package.json`) with automatic graceful fallback to text
- **Explicit, hash-guarded resolutions** — Every hunk carries a deterministic `content_hash`; stale proposals are flagged and never silently applied
- **Native Git and Jujutsu (`jj`)** — Parses Git 2-way, Git diff3, `jj` snapshot, and `jj` diff conflict markers and integrates as a merge driver/tool
- **Terminal-first TUI** — Three-pane Ratatui merge view with Vim-style bindings, syntax highlighting, word-level diff, inline/`$EDITOR` editing, undo/redo, and 19 built-in themes

## Installation

### Prebuilt binaries (GitHub Releases)

Download a prebuilt archive for Linux (`x86_64` glibc/musl, `aarch64`), macOS (Apple Silicon & Intel), or Windows (`x86_64`) from [GitHub Releases](https://github.com/jcucci/weavr/releases). Prebuilt binaries include `jj`, `ast-all`, and `mcp` out of the box.

### From source (`cargo install`)

Requires Rust 1.99+ (and a C compiler for the default `tree-sitter` grammars; see [Installation](docs/installation.md) for pure-Rust builds):

```bash
# Default install: Jujutsu (jj) + all AST mergers (Rust, C#, TypeScript, Go, TOML, JSON)
cargo install weavr-cli

# Include the optional stdio MCP server (`weavr mcp`, zero extra dependencies)
cargo install weavr-cli --features mcp
```

### AI coding agent skill

Install the portable [Agent Skill](skills/weavr/SKILL.md) (`skills/weavr/SKILL.md`) for Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and other harnesses supporting the open `SKILL.md` standard:

```bash
npx skills add jcucci/weavr
```

Or copy/symlink `skills/weavr` into your harness's skills directory (`.agents/skills/weavr`, `.claude/skills/weavr`, `.codex/skills/weavr`, `.cursor/skills/weavr`, or `.gemini/skills/weavr`).

### Optional stdio MCP server (`weavr mcp`)

CLI + `SKILL.md` is the recommended zero-idle-context workflow for shell-capable agents. For sandboxed or IDE hosts with strict shell approval, configure `weavr mcp` (included in prebuilt release binaries, or built with `--features mcp`):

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

See [AI integration](docs/ai.md#optional-stdio-mcp-server-weavr-mcp) for exposed tools and annotations.

## Quick start

```bash
# 1. Initialize .weavr.toml and register Git / jj merge driver integration
weavr init

# 2. After a merge conflict, review manually in the TUI
weavr

# Or review agent-generated proposals with ghost text & rationale
weavr --proposals .weavr-proposals.json
```

See [Installation & quick start](docs/installation.md) for custom builds, merge-driver setup, and exit codes.

## Features

| Feature | Description | Docs |
|---------|-------------|------|
| TUI & Proposal Review | Three-pane merge view, `--proposals` ghost text, rationale overlay, inline editing, syntax highlighting | [TUI guide](docs/tui.md) |
| CLI & Headless Mode | `inspect`, `resolve`, `--check`, `--headless --strategy ast --partial`, `merge-driver`, `mcp` | [CLI reference](docs/cli.md) |
| Agent-First AI Workflow | Portable `SKILL.md`, hash-guarded manifests, optional `weavr mcp`, plus optional legacy direct API providers | [AI integration](docs/ai.md) |
| AST Merge | Language-aware structural merging for Rust, C#, TypeScript, Go, TOML, and JSON (enabled by default) | [AST merge](docs/ast-merge.md) |
| Git + Jujutsu (`jj`) | Native conflict parsing and merge driver/tool setup for Git and `jj` | [VCS integration](docs/vcs.md) |
| Themes | 19 built-in themes + custom inline TOML themes | [Themes](docs/themes.md) |
| Configuration | Layered TOML config (user XDG, `.weavr.toml`, `--config`, CLI flags) | [Configuration](docs/configuration.md) |

## Feature flags

| Flag | Description |
|------|-------------|
| `jj` | Jujutsu VCS support *(default)* |
| `ast-all` | All AST languages & manifests: Rust, C#, TypeScript, Go, TOML, JSON *(default)* |
| `ast-rust` | Rust AST merge (`syn`: imports, items, impl/struct/enum/match/literal) |
| `ast-csharp` | C# AST merge (`tree-sitter`) |
| `ast-typescript` | TypeScript AST merge (`tree-sitter`) |
| `ast-go` | Go AST merge (`tree-sitter`) |
| `ast-toml` | TOML manifest/config structural merge (pure Rust, zero C deps) |
| `ast-json` | JSON manifest/config structural merge (pure Rust, zero C deps) |
| `mcp` | Optional stdio MCP server (`weavr mcp`, zero extra dependencies; included in prebuilt releases) |
| `ai-claude` | Claude direct API provider *(optional, legacy)* |
| `ai-openai` | OpenAI direct API provider *(optional, legacy)* |
| `ai-local` | Local model direct API provider — Ollama *(optional, legacy)* |
| `ai-all` | All direct API providers *(optional, legacy)* |

```bash
# Minimal pure-Rust install with Rust, TOML, and JSON structural mergers (no C compiler needed)
cargo install weavr-cli --no-default-features --features jj,ast-rust,ast-toml,ast-json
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
- [Changelog](CHANGELOG.md)

## License

Licensed under either of:
- Apache License, Version 2.0
- MIT license

at your option.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and guidelines.
