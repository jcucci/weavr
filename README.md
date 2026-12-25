# weavr

A terminal-first merge conflict resolver that treats conflicts as structured data, not raw text.

weavr models each conflict hunk as an explicit domain object with typed resolution strategies, undo/redo, and deterministic output. It ships with a keyboard-driven TUI, a headless CLI for scripting and CI, and optional AI and AST-based merge assistance.

<!-- TODO: terminal screenshot / recording -->

## Why weavr?

- **Structured conflicts** — hunks are parsed into a domain model, not string-matched
- **Explicit resolutions** — every decision is visible, reversible, and replayable
- **Assistive, not opaque** — AI and AST suggestions are opt-in and never auto-apply
- **Terminal-first** — full keyboard-driven TUI with Vim-style bindings
- **Git and jj** — works as a merge driver for both Git and Jujutsu

## Quick start

```bash
# Install (Rust 1.99+)
cargo install weavr-cli

# Register as your Git merge driver
weavr init

# After a merge conflict, open the TUI
weavr
```

See [Installation](docs/installation.md) for feature flags and platform notes.

## AI coding agent skill

weavr ships a portable [Agent Skill](skills/weavr/SKILL.md) (`skills/weavr/SKILL.md`) for Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and other harnesses supporting the open `SKILL.md` standard:

```bash
# Install via the skills CLI
npx skills add jcucci/weavr
```

Or copy/symlink `skills/weavr` directly into your harness's skills directory (`.agents/skills/weavr`, `.claude/skills/weavr`, `.codex/skills/weavr`, `.cursor/skills/weavr`, or `.gemini/skills/weavr`). CLI + `SKILL.md` is the default, zero-idle-context workflow for shell-capable agents; for sandboxed or IDE hosts with strict shell approval, weavr also offers an optional feature-gated stdio MCP server (`cargo install weavr-cli --features mcp`, then `weavr mcp`). See [AI integration](docs/ai.md#optional-stdio-mcp-server-weavr-mcp) for details.

## Features

| Feature | Description | Docs |
|---------|-------------|------|
| TUI | Three-pane merge view, inline editing, syntax highlighting | [TUI guide](docs/tui.md) |
| Headless mode | Scriptable conflict resolution for CI pipelines | [CLI reference](docs/cli.md) |
| AI / agent workflow | Bring-your-own coding agent (`inspect` / `resolve` / `--proposals`), plus optional legacy direct API providers | [AI integration](docs/ai.md) |
| AST merge | Language-aware structural merging (Rust, C#, TypeScript, Go) | [AST merge](docs/ast-merge.md) |
| Themes | 19 built-in themes + custom theme support | [Themes](docs/themes.md) |
| Configuration | Layered TOML config with per-project overrides | [Configuration](docs/configuration.md) |
| Git + jj | Merge driver integration for Git and Jujutsu | [VCS integration](docs/vcs.md) |

## Feature flags

weavr uses Cargo feature flags for optional integrations:

| Flag | Description |
|------|-------------|
| `jj` | Jujutsu VCS support *(default)* |
| `ast-all` | All AST languages: Rust, C#, TypeScript, Go *(default)* |
| `ast-rust` | Rust AST merge (syn) |
| `ast-csharp` | C# AST merge (tree-sitter) |
| `ast-typescript` | TypeScript AST merge (tree-sitter) |
| `ast-go` | Go AST merge (tree-sitter) |
| `mcp` | Optional stdio MCP server (`weavr mcp`, zero extra dependencies) |
| `ai-claude` | Claude direct API provider *(optional, legacy)* |
| `ai-openai` | OpenAI direct API provider *(optional, legacy)* |
| `ai-local` | Local model direct API provider — Ollama *(optional, legacy)* |
| `ai-all` | All direct API providers *(optional, legacy)* |

```bash
# Default install includes Jujutsu (jj) and all AST language mergers
cargo install weavr-cli

# Minimal install with only Rust AST support
cargo install weavr-cli --no-default-features --features ast-rust
```

## Documentation

- [Installation & quick start](docs/installation.md)
- [CLI reference](docs/cli.md)
- [TUI usage & keybindings](docs/tui.md)
- [Configuration](docs/configuration.md)
- [Themes & customization](docs/themes.md)
- [AI integration](docs/ai.md)
- [AST merge](docs/ast-merge.md)
- [VCS integration](docs/vcs.md)

## License

Licensed under either of:
- Apache License, Version 2.0
- MIT license

at your option.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and guidelines.
