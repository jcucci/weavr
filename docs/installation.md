# Installation & Quick Start

## Prerequisites

- Rust 1.99 or later (install via [rustup](https://rustup.rs/))
- A C compiler (`cc`/`gcc`/`clang`, or MSVC Build Tools on Windows) for the default `tree-sitter` AST grammars (`ast-csharp`, `ast-typescript`, `ast-go`). For a pure-Rust build with no C compiler required, use `--no-default-features --features jj,ast-rust`.

## Install from source

Default installation (and prebuilt GitHub release binaries) includes Jujutsu (`jj`) support, all AST language mergers (`ast-all`: Rust, C#, TypeScript, Go), and full agent-first workflow support (`inspect`, `resolve`, `--proposals`) with zero HTTP or LLM API dependencies:

```bash
cargo install weavr-cli
```

### Custom feature flags

```bash
# Minimal build (no jj, no AST mergers)
cargo install weavr-cli --no-default-features

# Only Rust and TypeScript AST mergers
cargo install weavr-cli --no-default-features --features ast-rust,ast-typescript

# Add optional stdio MCP server (`weavr mcp`, zero extra dependencies)
cargo install weavr-cli --features mcp

# Add optional legacy direct AI providers (standalone mode without an external coding agent)
cargo install weavr-cli --features ai-claude

# Everything (jj, all AST languages, all optional legacy direct AI providers)
cargo install weavr-cli --features ai-all
```

See the [feature flags table](../README.md#feature-flags) for all available flags.

## Quick start

### 1. Register the merge driver

```bash
weavr init
```

This creates a `.weavr.toml` config file and registers weavr as a Git merge driver (and optionally as a jj merge tool). See [VCS integration](vcs.md) for details.

### 2. Trigger a merge conflict

```bash
git merge feature-branch
# or
jj new main feature-branch
```

### 3. Resolve conflicts

```bash
# Open the TUI
weavr

# Or resolve headlessly
weavr --headless --strategy left
```

In the TUI, navigate hunks with `j`/`k`, resolve with `o` (ours), `t` (theirs), or `b` (both), then save and quit with `:wq`. See [TUI usage](tui.md) for the full keybinding reference.

### 4. Done

weavr writes the resolved content back to the conflicted files. If `auto_stage` is enabled (or you confirm at the prompt), resolved files are staged automatically.

## Exit codes

| Code | Meaning |
|------|---------|
| `0` | All conflicts resolved successfully |
| `1` | Unresolved conflicts remain |
| `2` | Error (parse failure, IO error, etc.) |

## Platform notes

weavr builds on Linux, macOS, and Windows. The jj feature (enabled by default) requires the `jj` CLI to be installed separately for jj-specific workflows.
